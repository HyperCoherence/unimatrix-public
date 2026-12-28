//! Looks for a newer version, and keeps what came of it for a program's window.
//!
//! It is silent: offline, a 404 or a manifest that is not in order shows nothing and changes
//! nothing. The App and the Bridge Service each look by themselves and share a folder, so that one
//! switch turns both off, and a version is announced once on this computer.

use crate::{
    download::{self, Trouble},
    offer, platform, Answer, Offer, KEY, MANIFEST,
};
use serde::Serialize;
use std::{
    fs, io,
    future::Future,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(crate) const USER_AGENT: &str = "UniMatrix";
/// How often the clock is looked at.
const TICK: Duration = Duration::from_secs(60);
/// How long an answer lasts, in seconds, and how long nobody answering does.
const EVERY: u64 = 4 * 60 * 60;
const AGAIN: u64 = 15 * 60;
const LONGEST_MANIFEST: usize = 64 * 1024;

/// The folder both programs keep the switch in, and which versions were announced.
/// `UNIMATRIX_UPDATES_DIR` puts it elsewhere.
pub fn folder() -> Option<PathBuf> {
    let from = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    if let Some(folder) = from("UNIMATRIX_UPDATES_DIR") {
        return Some(folder);
    }
    if cfg!(windows) {
        Some(from("LOCALAPPDATA")?.join("UniMatrix").join("updates"))
    } else if cfg!(target_os = "macos") {
        Some(from("HOME")?.join("Library/Application Support/UniMatrix/updates"))
    } else {
        Some(from("HOME")?.join(".local/share/UniMatrix/updates"))
    }
}

/// What came of asking for the manifest.
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    /// Nobody answered: this computer is offline, or the connection broke.
    Nobody,
    /// An answer without a manifest, such as a 404.
    Refused,
    /// What was served.
    Body(Vec<u8>),
}

/// How far an offer has come.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    #[default]
    Offered,
    Downloading,
    /// Downloaded and checked, so it can be opened.
    Ready,
    Failed,
}

/// The offer as a window shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Shown {
    pub version: String,
    pub date: String,
    pub note: String,
    pub phase: Phase,
    /// How much of the installer has arrived.
    pub percent: u8,
    pub error: Option<&'static str>,
}

/// What a window shows of updates: the switch, and a newer version if there is one.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct View {
    pub on: bool,
    pub offer: Option<Shown>,
}

/// The offer held, and what was done with it.
#[derive(Default)]
struct Held {
    offer: Option<Offer>,
    phase: Phase,
    percent: u8,
    error: Option<&'static str>,
    /// The installer, once it is downloaded and checked.
    file: Option<PathBuf>,
    /// Windows is asking whether the installer may run, so another press opens no second one.
    opening: bool,
}

struct Inner {
    folder: PathBuf,
    key: &'static str,
    /// The version of this program.
    running: &'static str,
    platform: &'static str,
    may_check: Box<dyn Fn() -> bool + Send + Sync>,
    changed: Box<dyn Fn() + Send + Sync>,
    held: Mutex<Held>,
    /// What the window was last told of, so it hears only of what changed.
    told: Mutex<View>,
    /// The version this program last claimed, so its folder is asked once.
    claimed: Mutex<Option<String>>,
}

/// One program's look for updates. A clone is the same one.
#[derive(Clone)]
pub struct Updates(Arc<Inner>);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Updates {
    /// Keeps its files in `folder`. Nothing is read or offered while `may_check` says no, which is
    /// asked each time, and `changed` is called whenever `view` has changed, whichever thread that
    /// happens on.
    pub fn new(folder: PathBuf, may_check: impl Fn() -> bool + Send + Sync + 'static, changed: impl Fn() + Send + Sync + 'static) -> Self {
        Self::reading(KEY, unimatrix_version::NUMBER, platform().unwrap_or_default(), folder, may_check, changed)
    }

    /// As `new`, for a program of another version, on another platform, with another key.
    fn reading(
        key: &'static str,
        running: &'static str,
        platform: &'static str,
        folder: PathBuf,
        may_check: impl Fn() -> bool + Send + Sync + 'static,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let updates = Self(Arc::new(Inner {
            folder,
            key,
            running,
            platform,
            may_check: Box::new(may_check),
            changed: Box::new(changed),
            held: Mutex::default(),
            told: Mutex::new(View { on: true, offer: None }),
            claimed: Mutex::default(),
        }));
        *lock(&updates.0.told) = updates.view();
        updates
    }

    /// What the window shows now. While it may not check, there is no offer to show either.
    pub fn view(&self) -> View {
        let on = self.on();
        let shown = on && (self.0.may_check)();
        let held = lock(&self.0.held);
        let offer = held.offer.as_ref().filter(|_| shown).map(|offer| Shown {
            version: offer.version.clone(),
            date: offer.date.clone(),
            note: offer.note.clone(),
            phase: held.phase,
            percent: held.percent,
            error: held.error,
        });
        View { on, offer }
    }

    /// Switches the check on or off for both programs. The other one notices within a minute.
    pub fn set_on(&self, on: bool) -> io::Result<()> {
        let off = self.off();
        if on {
            match fs::remove_file(off) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        } else {
            fs::create_dir_all(&self.0.folder)?;
            fs::write(off, "")?;
        }
        self.tell();
        Ok(())
    }

    /// Whether this program is the one to announce a version: the first on this computer to ask.
    /// Nobody is, for a version announced before, or while the folder can't be written.
    pub fn claim(&self, version: &str) -> bool {
        {
            let mut claimed = lock(&self.0.claimed);
            if claimed.as_deref() == Some(version) {
                return false;
            }
            *claimed = Some(version.to_string());
        }
        let _ = fs::create_dir_all(&self.0.folder);
        fs::OpenOptions::new().write(true).create_new(true).open(self.0.folder.join(format!("notified-{version}"))).is_ok()
    }

    /// Looks for updates for as long as the program runs.
    pub async fn run(&self) {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .build();
        match client {
            Ok(client) => self.follow(now, || ask(client.clone())).await,
            Err(error) => tracing::debug!("no look for updates: {error}"),
        }
    }

    /// The loop, by the wall clock in seconds that `clock` tells and the answers that `fetch` gets.
    /// The clock is looked at every minute rather than slept through, so a computer that was asleep
    /// looks within a minute of waking.
    pub async fn follow<R: Future<Output = Reply>>(&self, clock: impl Fn() -> u64, fetch: impl Fn() -> R) {
        // When it last looked, and how long that lasts.
        let mut last: Option<(u64, u64)> = None;
        loop {
            if self.on() && (self.0.may_check)() {
                let now = clock();
                // A clock set back would otherwise put the next look off by as much.
                if last.is_none_or(|(at, lasts)| now < at || now - at >= lasts) {
                    let reply = fetch().await;
                    last = Some((now, if reply == Reply::Nobody { AGAIN } else { EVERY }));
                    self.hear(&reply);
                }
            }
            // The other program may have switched it, or this one's Task Hub.
            self.tell();
            tokio::time::sleep(TICK).await;
        }
    }

    /// Takes in an answer. Only a sound manifest changes what is offered.
    fn hear(&self, reply: &Reply) {
        let Reply::Body(body) = reply else { return };
        let answer = offer(body, self.0.key, self.0.running, self.0.platform);
        let mut held = lock(&self.0.held);
        match answer {
            Answer::Broken => tracing::debug!("the manifest of the latest release is not in order"),
            Answer::Nothing => *held = Held::default(),
            Answer::Newer(offer) => {
                // The same installer keeps how far it has come.
                if !held.offer.as_ref().is_some_and(|had| had.same_file(&offer)) {
                    *held = Held::default();
                }
                held.offer = Some(offer);
            }
        }
    }

    /// Downloads the installer offered into `folder`, and checks it.
    pub async fn download(&self, folder: &Path) {
        let Some(offer) = self.begin() else { return };
        let ended = download::fetch(&offer, folder, |percent| self.change(&offer, |held| held.percent = percent)).await;
        self.change(&offer, |held| match ended {
            Ok(file) => {
                (held.phase, held.percent) = (Phase::Ready, 100);
                held.file = Some(file);
            }
            Err(trouble) => held.fail(trouble),
        });
    }

    /// The offer to download, unless that is under way.
    fn begin(&self) -> Option<Offer> {
        let offer = self.view().offer.and_then(|_| {
            let mut held = lock(&self.0.held);
            if held.phase == Phase::Downloading {
                return None;
            }
            (held.phase, held.percent) = (Phase::Downloading, 0);
            (held.error, held.file) = (None, None);
            held.offer.clone()
        });
        self.tell();
        offer
    }

    /// Opens the installer downloaded, if it is still the one that was checked. Windows asks for
    /// permission meanwhile, and this comes back with the answer.
    pub async fn install(&self) {
        self.install_with(download::open).await;
    }

    async fn install_with(&self, open: impl FnOnce(&Path) -> Result<(), Trouble> + Send + 'static) {
        let Some((offer, file)) = self.ready() else { return };
        let checked = offer.clone();
        let opened = tokio::task::spawn_blocking(move || download::open_checked(&file, &checked, open)).await;
        self.change(&offer, |held| {
            held.opening = false;
            match opened.unwrap_or(Err(Trouble::Unopened)) {
                Ok(()) => held.error = None,
                // It is still there and in order, so it can be tried again.
                Err(Trouble::Unopened) => held.error = Some(Trouble::Unopened.text()),
                Err(trouble) => held.fail(trouble),
            }
        });
    }

    /// The installer to open, unless Windows is asking about it already.
    fn ready(&self) -> Option<(Offer, PathBuf)> {
        self.view().offer?;
        let mut held = lock(&self.0.held);
        if held.phase != Phase::Ready || held.opening {
            return None;
        }
        let ready = (held.offer.clone()?, held.file.clone()?);
        held.opening = true;
        Some(ready)
    }

    /// Changes how far `offer` has come. Once another one is held, or none, there is nothing to change.
    fn change(&self, offer: &Offer, change: impl FnOnce(&mut Held)) {
        {
            let mut held = lock(&self.0.held);
            if !held.offer.as_ref().is_some_and(|had| had.same_file(offer)) {
                return;
            }
            change(&mut held);
        }
        self.tell();
    }

    /// Tells the window, if what it shows has changed. No lock is held meanwhile, since the window
    /// asks what to show.
    fn tell(&self) {
        let view = self.view();
        {
            let mut told = lock(&self.0.told);
            if *told == view {
                return;
            }
            *told = view;
        }
        (self.0.changed)();
    }

    fn off(&self) -> PathBuf {
        self.0.folder.join("off")
    }

    fn on(&self) -> bool {
        !self.off().exists()
    }
}

impl Held {
    fn fail(&mut self, trouble: Trouble) {
        (self.phase, self.percent) = (Phase::Failed, 0);
        (self.error, self.file) = (Some(trouble.text()), None);
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// Asks the CDN for the manifest. The request carries nothing of this computer or its owner.
async fn ask(client: reqwest::Client) -> Reply {
    let nobody = |error: reqwest::Error| {
        tracing::debug!("the manifest of the latest release did not come: {error}");
        Reply::Nobody
    };
    let mut response = match client.get(MANIFEST).send().await {
        Ok(response) => response,
        Err(error) => return nobody(error),
    };
    if response.status() != reqwest::StatusCode::OK {
        tracing::debug!("asked for the manifest of the latest release, the CDN answered {}", response.status());
        return Reply::Refused;
    }
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) if body.len() + chunk.len() > LONGEST_MANIFEST => {
                tracing::debug!("what the CDN served is too long for a manifest");
                return Reply::Refused;
            }
            Ok(Some(chunk)) => body.extend_from_slice(&chunk),
            Ok(None) => return Reply::Body(body),
            Err(error) => return nobody(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};

    const HOUR: u64 = 60 * 60;

    /// The App or the Bridge Service, as version 0.7.149. The test gives the answers it gets, and
    /// moves its clock, which otherwise goes on with the paused time.
    struct Program {
        updates: Updates,
        reply: Arc<Mutex<Reply>>,
        clock: Arc<AtomicU64>,
        /// Whether its Task Hub is on.
        hub: Arc<AtomicBool>,
        asked: Arc<AtomicU64>,
        told: Arc<AtomicU64>,
    }

    impl Program {
        fn new(folder: &Path) -> Self {
            let (hub, told) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicU64::new(0)));
            let (may, tell) = (hub.clone(), told.clone());
            let updates = Updates::reading(
                sample::KEY,
                "0.7.149",
                sample::PLATFORM,
                folder.to_path_buf(),
                move || may.load(SeqCst),
                move || {
                    tell.fetch_add(1, SeqCst);
                },
            );
            Self {
                updates,
                reply: Arc::new(Mutex::new(Reply::Body(sample::ENVELOPE.into()))),
                clock: Arc::new(AtomicU64::new(1_800_000_000)),
                hub,
                asked: Arc::default(),
                told,
            }
        }

        /// Starts its loop.
        fn start(&self) {
            let (updates, reply, clock, asked) = (self.updates.clone(), self.reply.clone(), self.clock.clone(), self.asked.clone());
            let began = tokio::time::Instant::now();
            tokio::spawn(async move {
                let wall = move || clock.load(SeqCst) + began.elapsed().as_secs();
                let fetch = move || {
                    asked.fetch_add(1, SeqCst);
                    let reply = lock(&reply).clone();
                    async move { reply }
                };
                updates.follow(wall, fetch).await;
            });
        }

        fn answers(&self, reply: Reply) {
            *lock(&self.reply) = reply;
        }

        fn asked(&self) -> u64 {
            self.asked.load(SeqCst)
        }

        /// The version offered, if one is.
        fn offered(&self) -> Option<String> {
            self.updates.view().offer.map(|offer| offer.version)
        }
    }

    async fn pass(seconds: u64) {
        tokio::time::sleep(Duration::from_secs(seconds)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn it_checks_at_the_start_and_every_four_hours() {
        let folder = tempfile::tempdir().unwrap();
        let program = Program::new(folder.path());
        assert_eq!(program.updates.view(), View { on: true, offer: None });
        program.start();
        pass(1).await;
        assert_eq!(program.asked(), 1, "at the start");
        let offer = program.updates.view().offer.expect("the newer version is offered");
        assert_eq!(
            serde_json::to_value(&offer).unwrap(),
            serde_json::json!({ "version": "0.7.150", "date": "2026-12-22", "note": "Sample note.", "phase": "offered", "percent": 0, "error": null })
        );
        assert_eq!(program.told.load(SeqCst), 1);
        pass(4 * HOUR - 120).await;
        assert_eq!(program.asked(), 1, "not before four hours are over");
        pass(240).await;
        assert_eq!(program.asked(), 2, "after four hours");
        pass(4 * HOUR).await;
        assert_eq!(program.asked(), 3, "and four more");
        assert_eq!(program.told.load(SeqCst), 1, "the same offer is no news");
    }

    #[tokio::test(start_paused = true)]
    async fn a_computer_that_slept_checks_within_a_minute() {
        let folder = tempfile::tempdir().unwrap();
        let program = Program::new(folder.path());
        program.start();
        pass(90).await;
        assert_eq!(program.asked(), 1);
        // Asleep, no time passed for the program, and the clock is five hours on.
        program.clock.fetch_add(5 * HOUR, SeqCst);
        pass(61).await;
        assert_eq!(program.asked(), 2);
        // A short sleep changes nothing.
        program.clock.fetch_add(HOUR, SeqCst);
        pass(180).await;
        assert_eq!(program.asked(), 2);
        // A clock set back a day would put the next check off by a day.
        program.clock.fetch_sub(24 * HOUR, SeqCst);
        pass(61).await;
        assert_eq!(program.asked(), 3);
        pass(180).await;
        assert_eq!(program.asked(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn an_offline_machine_tries_again_and_stays_silent() {
        let folder = tempfile::tempdir().unwrap();
        let program = Program::new(folder.path());
        program.answers(Reply::Nobody);
        program.start();
        pass(1).await;
        assert_eq!(program.asked(), 1);
        pass(13 * 60).await;
        assert_eq!(program.asked(), 1);
        pass(3 * 60).await;
        assert_eq!(program.asked(), 2, "a quarter of an hour later");
        assert_eq!((program.offered(), program.told.load(SeqCst)), (None, 0), "nothing is said about it");

        // Online again, and offline once more: the offer stands.
        program.answers(Reply::Body(sample::ENVELOPE.into()));
        pass(16 * 60).await;
        assert_eq!((program.asked(), program.offered().as_deref()), (3, Some("0.7.150")));
        program.answers(Reply::Nobody);
        pass(4 * HOUR + 60).await;
        assert!(program.asked() > 3);
        assert_eq!((program.offered().as_deref(), program.told.load(SeqCst)), (Some("0.7.150"), 1));

        // A 404 is an answer, so the next look is four hours away again.
        program.answers(Reply::Refused);
        pass(16 * 60).await;
        let asked = program.asked();
        pass(3 * HOUR).await;
        assert_eq!(program.asked(), asked);
        assert_eq!((program.offered().as_deref(), program.told.load(SeqCst)), (Some("0.7.150"), 1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_broken_manifest_leaves_the_offer() {
        let folder = tempfile::tempdir().unwrap();
        let program = Program::new(folder.path());
        program.start();
        pass(1).await;
        let offered = program.updates.view();
        assert!(offered.offer.is_some());
        let foreign = sample::signed_with([7; 32], &sample::manifest().to_string());
        let mut another_format = sample::manifest();
        another_format["format"] = 2.into();
        for (at, broken) in [b"<html>".to_vec(), foreign, sample::signed(&another_format.to_string())].into_iter().enumerate() {
            program.answers(Reply::Body(broken));
            pass(4 * HOUR + 60).await;
            assert_eq!(program.asked(), at as u64 + 2);
            assert_eq!(program.updates.view(), offered);
        }
        assert_eq!(program.told.load(SeqCst), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn going_back_takes_the_offer_away() {
        let folder = tempfile::tempdir().unwrap();
        let program = Program::new(folder.path());
        program.start();
        pass(1).await;
        assert_eq!(program.offered().as_deref(), Some("0.7.150"));
        // A newer one takes its place, and a release taken back leaves nothing to offer.
        program.answers(Reply::Body(sample::released_as("0.7.151")));
        pass(4 * HOUR + 60).await;
        assert_eq!(program.offered().as_deref(), Some("0.7.151"));
        program.answers(Reply::Body(sample::released_as("0.7.149")));
        pass(4 * HOUR + 60).await;
        assert_eq!((program.offered(), program.told.load(SeqCst)), (None, 3));
    }

    #[tokio::test(start_paused = true)]
    async fn switched_off_it_fetches_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let (app, bridge) = (Program::new(folder.path()), Program::new(folder.path()));
        app.updates.set_on(false).unwrap();
        app.start();
        bridge.start();
        pass(5 * HOUR).await;
        assert_eq!((app.asked(), bridge.asked()), (0, 0), "one switch is both programs'");
        assert_eq!(bridge.updates.view(), View { on: false, offer: None });

        bridge.updates.set_on(true).unwrap();
        pass(61).await;
        assert_eq!((app.asked(), bridge.asked()), (1, 1));
        assert_eq!(app.offered().as_deref(), Some("0.7.150"));
        // Switched off, the offer goes at once here, and the other program's window hears of it.
        let heard = bridge.told.load(SeqCst);
        app.updates.set_on(false).unwrap();
        assert_eq!(app.offered(), None);
        pass(61).await;
        assert_eq!((bridge.offered(), bridge.told.load(SeqCst)), (None, heard + 1));
        app.updates.set_on(true).unwrap();
        app.updates.set_on(true).unwrap();
        assert_eq!(app.offered().as_deref(), Some("0.7.150"));

        // A program whose Task Hub is off reads nothing and offers nothing, whatever the switch says.
        app.hub.store(false, SeqCst);
        assert_eq!(app.updates.view(), View { on: true, offer: None });
        pass(5 * HOUR).await;
        assert_eq!((app.asked(), bridge.asked()), (1, 2));
    }

    #[test]
    fn two_programs_notify_once_for_a_version() {
        let folder = tempfile::tempdir().unwrap();
        let shared = folder.path().join("updates");
        let (app, bridge) = (Program::new(&shared).updates, Program::new(&shared).updates);
        assert!(app.claim("0.7.150"));
        assert!(!bridge.claim("0.7.150"));
        assert!(!app.claim("0.7.150"));
        assert!(!Program::new(&shared).updates.claim("0.7.150"), "nor after a restart");
        assert!(bridge.claim("0.7.151"), "the next version is news again");
        assert!(!app.claim("0.7.151"));

        // Where nothing can be written, nobody would remember, so nobody notifies.
        let file = folder.path().join("a file");
        fs::write(&file, "").unwrap();
        assert!(!Program::new(&file.join("updates")).updates.claim("0.7.150"));
    }

    /// The offer goes through its phases, and a file changed after it was checked fails it.
    #[tokio::test]
    async fn a_download_is_ready_until_its_file_changes() {
        let folder = tempfile::tempdir().unwrap();
        let program = Program::new(&folder.path().join("updates"));
        let phase = || program.updates.view().offer.map(|offer| (offer.phase, offer.error));
        // Without an offer there is nothing to download or to open.
        program.updates.download(folder.path()).await;
        program.updates.install_with(|_| panic!("nothing to open")).await;
        assert_eq!(phase(), None);

        program.updates.hear(&Reply::Body(sample::ENVELOPE.into()));
        // Nothing listens at this address, should it be asked after all.
        lock(&program.updates.0.held).offer.as_mut().unwrap().url = "http://127.0.0.1:9/".into();
        program.updates.install_with(|_| panic!("not downloaded yet")).await;
        assert_eq!(phase(), Some((Phase::Offered, None)));

        // The file is there from before, so the download is ready without a request.
        let file = folder.path().join("UniMatrix-Setup-0.7.150-x64.exe");
        fs::write(&file, sample::FILE).unwrap();
        program.updates.download(folder.path()).await;
        assert_eq!(phase(), Some((Phase::Ready, None)));
        program.updates.install_with(|_| Err(Trouble::Unopened)).await;
        assert_eq!(phase(), Some((Phase::Ready, Some(Trouble::Unopened.text()))), "it can be tried again");
        program.updates.install_with(|_| Ok(())).await;
        assert_eq!(phase(), Some((Phase::Ready, None)));

        fs::write(&file, b"Hello earth").unwrap();
        program.updates.install_with(|_| panic!("opened a file that was not signed")).await;
        assert_eq!(phase(), Some((Phase::Failed, Some("The download did not match the release, so it was deleted."))));
        assert!(!file.exists());
    }
}
