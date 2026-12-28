//! Installs Claude Code, Codex and Gemini, and signs in to them, on a press in the Bridge Service's own window. Nothing
//! else may call this module: no App, member, agent or control command installs or signs in.
//!
//! Everything it can run is a constant in this file, and a `Harness` is all it is given: no text from the window, the
//! network or a file goes into a command. Installing runs the maker's documented command, as pasting it would.
//!
//! The window is answered at once, and what has to be asked of a program is asked behind that answer. What a program says
//! of its sign-in is never kept or logged, since it names the account.

use anyhow::{Context, Result};
use serde::Serialize;
use std::{
    collections::HashMap,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command as Process,
    task::JoinHandle,
    time::Instant,
};
use unimatrix_protocol::Harness;

use crate::{harness, run_folder::RunFolder};

/// The longest an installer, the status command and a sign-in in the browser may take.
const INSTALLING: Duration = Duration::from_secs(15 * 60);
const ASKING: Duration = Duration::from_secs(20);
const SIGNING_IN: Duration = Duration::from_secs(10 * 60);
/// How old "not signed in" gets before it is asked again, so a sign-in in a terminal is noticed, and how long after no
/// answer the next try is.
const ASK_AGAIN: Duration = Duration::from_secs(30);
/// How much is kept of what a program writes, in bytes, and how long the rest of it is waited for once it has ended.
const KEPT: usize = 4096;
const LAST_WORDS: Duration = Duration::from_millis(500);

/// What a maker documents for its program. The command to install it is made from the script's address by `installer`.
struct Maker {
    windows_script: &'static str,
    unix_script: &'static str,
    /// What the maker pipes `unix_script` into.
    shell: &'static str,
    /// Ends with 0 when signed in and with 1 when not.
    status: &'static [&'static str],
    sign_in: &'static [&'static str],
    install_page: &'static str,
    sign_in_page: &'static str,
    /// Variables with a key in them, which `status` does not count or does not say.
    keys: &'static [&'static str],
}

static CLAUDE: Maker = Maker {
    windows_script: "https://claude.ai/install.ps1",
    unix_script: "https://claude.ai/install.sh",
    shell: "bash",
    status: &["auth", "status"],
    sign_in: &["auth", "login"],
    install_page: "https://code.claude.com/docs/en/setup",
    sign_in_page: "https://code.claude.com/docs/en/authentication",
    keys: &[],
};

static CODEX: Maker = Maker {
    windows_script: "https://chatgpt.com/codex/install.ps1",
    unix_script: "https://chatgpt.com/codex/install.sh",
    shell: "sh",
    status: &["login", "status"],
    sign_in: &["login"],
    install_page: "https://developers.openai.com/codex/cli",
    sign_in_page: "https://developers.openai.com/codex/auth",
    keys: &["CODEX_API_KEY", "OPENAI_API_KEY"],
};

static GEMINI: Maker = Maker {
    windows_script: "https://antigravity.google/cli/install.ps1",
    unix_script: "https://antigravity.google/cli/install.sh",
    shell: "bash",
    // `agy` before 1.5.28 does not know it and ends with 2.
    status: &["login", "--status"],
    sign_in: &["login"],
    install_page: "https://antigravity.google/docs/getting-started?tab=cli",
    sign_in_page: "https://antigravity.google/docs/cli/install",
    keys: &["GEMINI_API_KEY", "AGY_ADC_AUTH"],
};

fn maker(harness: Harness) -> &'static Maker {
    match harness {
        Harness::Claude => &CLAUDE,
        Harness::Codex => &CODEX,
        Harness::Agy => &GEMINI,
    }
}

impl Maker {
    fn script(&self) -> &'static str {
        if cfg!(windows) { self.windows_script } else { self.unix_script }
    }

    /// The script's host, such as `claude.ai`.
    fn host(&self) -> &'static str {
        self.script().split('/').nth(2).unwrap_or_default()
    }
}

/// What a program is run for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Install,
    Status,
    SignIn,
}

/// How a run ended.
#[derive(Debug)]
struct Ran {
    /// `None` where it did not start, or was ended by something else.
    code: Option<i32>,
    /// The last lines it wrote, to say why it failed. Nothing of the status command's.
    said: String,
}

type Running = Pin<Box<dyn Future<Output = Ran> + Send>>;
/// Runs one step for a program: on this machine, or a stand-in in the tests. Dropped before it ends, the run is ended.
type Runner = Arc<dyn Fn(Harness, Step) -> Running + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupState {
    /// There, and signed in as far as it is known.
    Ready,
    Missing,
    Installing,
    InstallFailed,
    /// There, but not signed in, also while a sign-in waits for the browser.
    SignedOut,
    SignInFailed,
}

/// How far a program is with being installed and signed in, for the window.
#[derive(Debug, Serialize)]
pub struct AgentSetup {
    pub harness: Harness,
    pub state: SetupState,
    /// Why it failed, where it did.
    pub reason: Option<String>,
    /// The host the installer comes from, such as `claude.ai`.
    pub from: &'static str,
}

/// What is known of one program.
#[derive(Default)]
struct Program {
    installing: bool,
    install_failed: Option<String>,
    /// Its last answer was "not signed in". No answer leaves this as it was.
    signed_out: bool,
    /// It answered anything else when it was last asked, so it is not asked again.
    signed_in: bool,
    /// When it was last asked and that was over, with an answer or without.
    asked: Option<Instant>,
    asking: bool,
    /// How often it was asked. Only the latest answer counts.
    asks: u64,
    signing_in: Option<JoinHandle<()>>,
    sign_in_failed: Option<String>,
}

impl Program {
    fn state(&self, there: bool) -> (SetupState, Option<String>) {
        if self.installing {
            return (SetupState::Installing, None);
        }
        if !there {
            return match &self.install_failed {
                Some(reason) => (SetupState::InstallFailed, Some(reason.clone())),
                None => (SetupState::Missing, None),
            };
        }
        match &self.sign_in_failed {
            _ if !self.signed_out => (SetupState::Ready, None),
            Some(reason) => (SetupState::SignInFailed, Some(reason.clone())),
            None => (SetupState::SignedOut, None),
        }
    }

    /// Whether to ask now if it is signed in. Seldom: asking may renew the sign-in, which can go wrong.
    fn due(&self) -> bool {
        let waited = self.asked.is_none_or(|asked| asked.elapsed() >= ASK_AGAIN);
        !self.installing && !self.asking && !self.signed_in && waited
    }

    /// Takes in what the status command ended with, or `None` where it gave no answer. `failed` is why the sign-in that has
    /// just ended failed, if the program is still not signed in. What is still being asked counts for nothing after this.
    fn take(&mut self, code: Option<i32>, failed: Option<String>) {
        self.asks += 1;
        self.asking = false;
        self.asked = Some(Instant::now());
        self.signed_in = code.is_some_and(|code| code != 1);
        if let Some(code) = code {
            self.signed_out = code == 1;
        }
        if !self.signed_out {
            self.sign_in_failed = None;
        } else if failed.is_some() {
            self.sign_in_failed = failed;
        }
    }
}

#[derive(Clone)]
pub struct Setup {
    programs: Arc<Mutex<HashMap<&'static str, Program>>>,
    run: Runner,
    there: Arc<dyn Fn(Harness) -> bool + Send + Sync>,
    installed: Arc<dyn Fn() + Send + Sync>,
}

impl Setup {
    /// `installed` is called each time a program was installed. `data_dir` is the Bridge Service's data folder, which has
    /// the empty one each step starts in.
    pub fn new(data_dir: &Path, installed: impl Fn() + Send + Sync + 'static) -> Self {
        let run_folder = RunFolder::of(data_dir);
        let run = move |harness: Harness, step: Step| -> Running { Box::pin(run(harness, step, run_folder.clone())) };
        Self { programs: Arc::default(), run: Arc::new(run), there: Arc::new(harness::is_available), installed: Arc::new(installed) }
    }

    fn of<T>(&self, harness: Harness, look: impl FnOnce(&mut Program) -> T) -> T {
        look(self.programs.lock().expect("setup lock").entry(harness.as_str()).or_default())
    }

    /// Every program, as last known. Called on the async runtime only, since the asking goes on there behind the answer.
    pub fn view(&self) -> Vec<AgentSetup> {
        Harness::ALL
            .into_iter()
            .map(|harness| {
                let there = (self.there)(harness);
                let ((state, reason), due) = self.of(harness, |program| {
                    if there {
                        // Put in by hand since, so nothing failed any more.
                        program.install_failed = None;
                    }
                    (program.state(there), there && program.due())
                });
                if due {
                    self.ask(harness, None);
                }
                AgentSetup { harness, state, reason, from: maker(harness).host() }
            })
            .collect()
    }

    /// Runs the maker's installer. Nothing where the program is there, or its installer is running already.
    pub fn install(&self, harness: Harness) {
        if (self.there)(harness) || self.of(harness, |program| std::mem::replace(&mut program.installing, true)) {
            return;
        }
        let setup = self.clone();
        tokio::spawn(async move {
            tracing::info!("installing {} with the installer from {}", harness.name(), maker(harness).host());
            let ran = tokio::time::timeout(INSTALLING, (setup.run)(harness, Step::Install)).await;
            // It worked if the program is there now: `curl … | bash` ends with 0 also when the download failed.
            let there = (setup.there)(harness);
            let failed = match ran {
                _ if there => None,
                Err(_) => Some("It took longer than 15 minutes".to_string()),
                Ok(ran) if ran.said.is_empty() => Some("The installer finished, but the program was not found".to_string()),
                Ok(ran) => Some(ran.said),
            };
            match &failed {
                Some(reason) => tracing::warn!("{} could not be installed: {reason}", harness.name()),
                None => {
                    tracing::info!("{} was installed", harness.name());
                    (setup.installed)();
                }
            }
            // Still installing until it is known whether it is signed in, or it would be shown as done for a moment first.
            let code = if there { setup.status(harness).await } else { None };
            setup.of(harness, |program| {
                program.installing = false;
                program.install_failed = failed;
                if there {
                    program.take(code, None);
                }
            });
        });
    }

    /// Opens the program's sign-in in the browser. Pressed again, the run before it is ended and counts for nothing, so a
    /// browser tab closed too early is no dead end.
    pub fn sign_in(&self, harness: Harness) {
        let setup = self.clone();
        self.of(harness, |program| {
            if !program.signed_out {
                return;
            }
            let before = program.signing_in.take();
            if let Some(before) = &before {
                before.abort();
            }
            // Neither does what was being asked when it ended.
            program.asks += 1;
            program.asking = false;
            program.sign_in_failed = None;
            program.signing_in = Some(tokio::spawn(async move {
                // Gone before the next one starts, which may wait for the browser at the same address.
                if let Some(before) = before {
                    let _ = before.await;
                }
                let failed = match tokio::time::timeout(SIGNING_IN, (setup.run)(harness, Step::SignIn)).await {
                    // Nobody came back from the browser, so it is not signed in as before, and that is no error.
                    Err(_) => None,
                    Ok(ran) if ran.said.is_empty() => Some("It ended before the sign-in was done".to_string()),
                    Ok(ran) => Some(ran.said),
                };
                setup.ask(harness, failed);
            }));
        });
    }

    /// What a program's status command ends with, or `None` where it gave no answer in time.
    async fn status(&self, harness: Harness) -> Option<i32> {
        tokio::time::timeout(ASKING, (self.run)(harness, Step::Status)).await.ok()?.code
    }

    /// Asks a program whether it is signed in, behind the answer. `failed` is as in `Program::take`.
    fn ask(&self, harness: Harness, failed: Option<String>) {
        let mine = self.of(harness, |program| {
            program.asking = true;
            program.asks += 1;
            program.asks
        });
        let setup = self.clone();
        tokio::spawn(async move {
            let code = setup.status(harness).await;
            setup.of(harness, |program| {
                if program.asks == mine {
                    program.take(code, failed);
                }
            });
        });
    }
}

/// Opens the maker's page on installing the program by hand, or on signing in to it, in the browser.
pub fn open_page(harness: Harness, sign_in: bool) -> Result<()> {
    let maker = maker(harness);
    let page = if sign_in { maker.sign_in_page } else { maker.install_page };
    let mut command = if cfg!(windows) {
        let mut command = std::process::Command::new(system32("rundll32.exe"));
        command.arg("url.dll,FileProtocolHandler");
        command
    } else {
        std::process::Command::new(if cfg!(target_os = "macos") { "/usr/bin/open" } else { "xdg-open" })
    };
    let mut child = command
        .arg(page)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("could not open {page}"))?;
    // Waited for, or it would stay listed as a process that has ended.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// A program of Windows itself by its whole path, so none of the same name on `PATH` runs in its place.
pub(crate) fn system32(program: &str) -> PathBuf {
    let windows = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    windows.join("System32").join(program)
}

/// The maker's documented command.
fn installer(maker: &Maker) -> (PathBuf, Vec<String>) {
    let script = maker.script();
    if cfg!(windows) {
        // Windows PowerShell may ask before `Invoke-WebRequest`, which some of the scripts call plainly, and nobody could
        // answer here. This setting is Microsoft's way around that: https://support.microsoft.com/help/5074596
        let command = format!("$PSDefaultParameterValues['Invoke-WebRequest:UseBasicParsing']=$true; irm {script} | iex");
        let args = ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &command].map(str::to_string);
        return (system32(r"WindowsPowerShell\v1.0\powershell.exe"), args.into());
    }
    // The scripts take either themselves, and a fresh Linux may have only wget.
    let command = format!("if command -v curl >/dev/null; then curl -fsSL {script}; else wget -qO- {script}; fi | {}", maker.shell);
    (PathBuf::from("/bin/sh"), vec!["-c".to_string(), command])
}

/// Runs one step on this machine, without a window. It starts in an empty folder only the Bridge Service writes to, since
/// an agent program would take settings from the one it starts in.
async fn run(harness: Harness, step: Step, run_folder: RunFolder) -> Ran {
    let maker = maker(harness);
    let place = match run_folder.empty() {
        Ok(place) => place,
        Err(error) => return Ran { code: None, said: format!("There was no folder to start it in: {error}") },
    };
    let (program, args) = match step {
        Step::Install => installer(maker),
        Step::Status | Step::SignIn => {
            let has_key = |name: &&str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
            if step == Step::Status && maker.keys.iter().any(has_key) {
                // It works with the key, so it answers as one signed in, and is not asked.
                return Ran { code: Some(0), said: String::new() };
            }
            let Ok((program, mut args)) = harness::resolve(harness) else {
                return Ran { code: None, said: format!("{} was not found", harness.name()) };
            };
            let asked = if step == Step::Status { maker.status } else { maker.sign_in };
            args.extend(asked.iter().map(|arg| arg.to_string()));
            (program, args)
        }
    };
    // What the status command says names the account, so it goes nowhere.
    let written = || if step == Step::Status { Stdio::null() } else { Stdio::piped() };
    let mut command = Process::new(program);
    command
        .args(args)
        .current_dir(place)
        .stdin(if step == Step::SignIn { Stdio::piped() } else { Stdio::null() })
        .stdout(written())
        .stderr(written())
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .kill_on_drop(true);
    if step == Step::Install {
        // A PowerShell 7 that started the Bridge Service would pass its own on, and Windows PowerShell cannot load those.
        command.env_remove("PSModulePath");
        if harness == Harness::Codex {
            // Its script asks otherwise whether to start Codex.
            command.env("CODEX_NON_INTERACTIVE", "1");
        }
    }
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    #[cfg(unix)]
    command.process_group(0);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return Ran { code: None, said: format!("It could not be started: {error}") },
    };
    // Whatever it started goes with it, but not for a sign-in: the browser it opened may be its own child, and ending that
    // would close the user's other tabs.
    let _tree = if step == Step::SignIn { None } else { harness::ProcessTree::adopt(&child).ok() };
    // Held open until it ends: `claude auth login` reads from it, and could end early on a closed one.
    let _input = child.stdin.take();
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let (mut output, mut errors) = (Vec::new(), Vec::new());
    let ended = {
        let mut reading = std::pin::pin!(async {
            tokio::join!(keep_last(stdout, &mut output), keep_last(stderr, &mut errors));
        });
        let mut read = false;
        loop {
            tokio::select! {
                ended = child.wait() => {
                    // Its output may never end, if something it left running holds it open.
                    if !read {
                        let _ = tokio::time::timeout(LAST_WORDS, reading.as_mut()).await;
                    }
                    break ended;
                }
                _ = reading.as_mut(), if !read => read = true,
            }
        }
    };
    let code = ended.ok().and_then(|status| status.code());
    let mut said = last_lines(&errors);
    // What it wrote as it went is no reason where it ended well.
    if said.is_empty() && code != Some(0) {
        said = last_lines(&output);
    }
    Ran { code, said }
}

/// Reads a pipe until it ends, and keeps the last of it.
async fn keep_last(pipe: Option<impl AsyncRead + Unpin>, kept: &mut Vec<u8>) {
    let Some(mut pipe) = pipe else { return };
    let mut piece = [0u8; 1024];
    loop {
        match pipe.read(&mut piece).await {
            Ok(0) | Err(_) => return,
            Ok(read) => {
                kept.extend_from_slice(&piece[..read]);
                let over = kept.len().saturating_sub(KEPT);
                kept.drain(..over);
            }
        }
    }
}

/// The last lines a program wrote, without colours and without the lines PowerShell puts under an error, which begin with
/// a plus and say where in the command it was.
fn last_lines(written: &[u8]) -> String {
    let text = without_colours(&String::from_utf8_lossy(written));
    let lines: Vec<String> = text
        .split(['\n', '\r'])
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('+'))
        .map(|line| line.chars().take(300).collect())
        .collect();
    lines[lines.len().saturating_sub(4)..].join("\n")
}

fn without_colours(text: &str) -> String {
    let mut plain = String::new();
    let mut chars = text.chars();
    while let Some(char) = chars.next() {
        if char != '\u{1b}' {
            plain.push(char);
        } else if chars.next() == Some('[') {
            // The sequence ends with its first letter.
            let _ = chars.by_ref().find(|char| char.is_ascii_alphabetic());
        }
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tokio::sync::Notify;

    fn ran(code: Option<i32>) -> Ran {
        Ran { code, said: String::new() }
    }

    /// Claude Code's state once everything begun has ended. The stand-ins wait for nothing but each other.
    async fn settled(setup: &Setup) -> SetupState {
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
        setup.view()[0].state
    }

    #[tokio::test]
    async fn an_install_worked_if_the_program_is_there_afterwards() {
        for (code, leaves, state) in [(0, false, SetupState::InstallFailed), (0, true, SetupState::Ready), (1, true, SetupState::Ready)] {
            let there = Arc::new(AtomicBool::new(false));
            let (runs, installed) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
            let finish = Arc::new(Notify::new());
            let run = {
                let (there, runs, finish) = (there.clone(), runs.clone(), finish.clone());
                move |_: Harness, step: Step| -> Running {
                    if step != Step::Install {
                        return Box::pin(async { ran(Some(0)) });
                    }
                    runs.fetch_add(1, Ordering::SeqCst);
                    let (there, finish) = (there.clone(), finish.clone());
                    Box::pin(async move {
                        finish.notified().await;
                        there.store(leaves, Ordering::SeqCst);
                        ran(Some(code))
                    })
                }
            };
            let counted = installed.clone();
            let setup = Setup {
                programs: Arc::default(),
                run: Arc::new(run),
                there: Arc::new(move |_| there.load(Ordering::SeqCst)),
                installed: Arc::new(move || {
                    counted.fetch_add(1, Ordering::SeqCst);
                }),
            };
            assert_eq!(settled(&setup).await, SetupState::Missing);

            setup.install(Harness::Claude);
            assert_eq!(settled(&setup).await, SetupState::Installing);
            setup.install(Harness::Claude);
            assert_eq!(settled(&setup).await, SetupState::Installing);
            assert_eq!(runs.load(Ordering::SeqCst), 1, "a second press starts nothing");

            finish.notify_one();
            assert_eq!(settled(&setup).await, state, "it ended with {code} and left {leaves}");
            assert_eq!(setup.view()[0].reason.is_some(), !leaves);
            assert_eq!(installed.load(Ordering::SeqCst), usize::from(leaves));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn only_exit_code_1_means_not_signed_in() {
        // What it ends with each time it is asked, and where that leaves it.
        for (codes, state) in [
            (vec![Some(0)], SetupState::Ready),
            (vec![Some(1)], SetupState::SignedOut),
            (vec![Some(2)], SetupState::Ready),
            (vec![None], SetupState::Ready),
            (vec![Some(1), None], SetupState::SignedOut),
        ] {
            let left = Mutex::new(codes.clone().into_iter());
            let setup = Setup {
                programs: Arc::default(),
                run: Arc::new(move |_: Harness, _: Step| -> Running {
                    let code = left.lock().unwrap().next().expect("asked more often than it should be");
                    Box::pin(async move { ran(code) })
                }),
                there: Arc::new(|harness| harness == Harness::Claude),
                installed: Arc::new(|| {}),
            };
            assert_eq!(setup.view()[0].state, SetupState::Ready, "it is asked behind the answer");
            for _ in 1..codes.len() {
                settled(&setup).await;
                tokio::time::advance(ASK_AGAIN).await;
                setup.view();
            }
            assert_eq!(settled(&setup).await, state, "{codes:?}");
        }
    }
}
