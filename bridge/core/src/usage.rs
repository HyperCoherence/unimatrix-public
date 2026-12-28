//! How much of each agent program's plan is left, read through the program's own sign-in: no model
//! turn, and nothing used of the plan.
//!
//! An App is answered at once from what was last read, and the programs are read behind that answer:
//! one slower than 8 s would have the App take the whole machine for silent. They are read only while
//! an App asks, and seldom, since Claude Code's figures come from an address that refuses being asked often.
//!
//! Whose plan it is never leaves this module: an account is known only by a few digits of a hash, and
//! nothing a program answered is logged, since Claude Code's answer names its owner.

use serde_json::{json, Map, Value};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout, Command as Process},
};
use unimatrix_protocol::{sha256_hex, Harness};
use uuid::Uuid;

use crate::{harness, run_folder::RunFolder, steps};

/// The longest one program's read may take.
const READ_LIMIT: Duration = Duration::from_secs(30);
/// How long after a read the next one waits, in seconds: after one that worked, after one that failed, and at the
/// least, which is enough for Refresh and for a window that has begun again since.
const AFTER_WORKED: i64 = 5 * 60;
const AFTER_FAILED: i64 = 15 * 60;
const AT_LEAST: i64 = 60;

const FIVE_HOURS: i64 = 300;
const WEEK: i64 = 7 * 24 * 60;

/// The first `agy` that answers `/usage` itself. An older one would take it for a prompt, and use the plan up for it.
const AGY_FLOOR: AgyVersion = (1, 1, 11);
type AgyVersion = (u32, u32, u32);

/// One limit of a plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Window {
    /// What it covers, when that is not the whole program, or the program's own word for a length not known here.
    pub name: Option<String>,
    pub bucket: Option<String>,
    pub minutes: Option<i64>,
    /// Whether it covers the whole program, and not some of its models only.
    pub whole: bool,
    /// What is left of it, in percent.
    pub left: u8,
    /// When it begins again, in Unix seconds.
    pub resets_at: Option<i64>,
}

/// How a program answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Reading {
    Read { account: Option<String>, windows: Vec<Window> },
    /// It is signed in without a plan's quota, as with an API key, so there is nothing to show.
    NoQuota,
    /// Why, in words of this module's own, which can be logged.
    Failed(&'static str),
}

pub(crate) type Asked = Pin<Box<dyn Future<Output = Reading> + Send>>;
/// Reads one program: the one on this machine, or a stand-in in the tests.
pub(crate) type Reader = Arc<dyn Fn(Harness) -> Asked + Send + Sync>;

/// What is known of one program's plan.
#[derive(Default)]
struct Held {
    /// When the last read began, and how it went.
    tried: Option<i64>,
    failed: bool,
    no_quota: bool,
    reading: bool,
    /// The last figures read, which stay after a read that failed, and when they were.
    read_at: Option<i64>,
    account: Option<String>,
    windows: Vec<Window>,
}

impl Held {
    /// Takes in how a read that began at `at` went.
    fn take(&mut self, reading: Reading, at: i64) {
        self.reading = false;
        self.failed = matches!(reading, Reading::Failed(_));
        match reading {
            Reading::Read { account, windows } => {
                self.no_quota = false;
                self.read_at = Some(at);
                self.account = account;
                self.windows = windows;
            }
            // What an account before this one had left says nothing now.
            Reading::NoQuota => {
                self.no_quota = true;
                self.read_at = Some(at);
                self.account = None;
                self.windows.clear();
            }
            Reading::Failed(_) => {}
        }
    }
}

/// What is left of each program's plan, as last read.
#[derive(Clone)]
pub(crate) struct Usage {
    held: Arc<Mutex<HashMap<&'static str, Held>>>,
    reader: Reader,
    pub changed: Arc<tokio::sync::Notify>,
    runtime: Arc<std::sync::OnceLock<tokio::runtime::Handle>>,
    wake_at: Arc<Mutex<Option<i64>>>,
}

#[derive(Clone, Debug)]
pub(crate) struct Snapshot {
    windows: Vec<Window>,
    age: Option<i64>,
    reading: bool,
    failed: bool,
    unlimited: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Admission {
    Off,
    Pending,
    Unknown,
    NoQuota,
    Ready,
    Low(String),
}

impl Admission {
    pub fn hold(&self) -> Option<String> {
        match self {
            Self::Low(reason) => Some(reason.clone()),
            Self::Pending => Some("Pending usage read".into()),
            _ => None,
        }
    }
}

fn applies(bucket: &str, model: &str) -> bool {
    let tokens = |s: &str| s.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_ascii_lowercase).collect::<Vec<_>>();
    let b = tokens(bucket);
    let m = tokens(model);
    if b.is_empty() || m.is_empty() { return false; }
    match b[0].as_str() {
        "3p" => matches!(m[0].as_str(), "claude" | "gpt" | "opus" | "sonnet"),
        "gemini" if b.len() == 1 => m[0] == "gemini",
        _ => {
            for family in ["opus", "sonnet", "haiku"] {
                if b.iter().any(|w| w == family) && b.iter().all(|w| w == family || matches!(w.as_str(), "claude" | "weekly" | "models") || w.parse::<u32>().is_ok()) {
                    return m.iter().any(|w| w == family)
                        && m.iter().all(|w| w == family || matches!(w.as_str(), "claude" | "latest" | "thinking" | "1m") || w.parse::<u32>().is_ok());
                }
            }
            b == m
        }
    }
}

impl Window {
    fn label(&self) -> String {
        let name = self.bucket.as_deref().or(self.name.as_deref()).unwrap_or("whole");
        let length = self.minutes.map(|n| format!(" {n}m")).unwrap_or_default();
        let reset = self.resets_at.map(|at| format!(" resets {}", unimatrix_cards::schedule::utc(at))).unwrap_or_default();
        format!("{name}{length} {}%{reset}", self.left)
    }
}

impl Snapshot {
    fn fresh(&self) -> bool {
        !self.failed && self.age.is_some_and(|age| (0..AFTER_WORKED).contains(&age))
    }

    fn decide(&self, model: Option<&str>, floor: u8, now: i64) -> Admission {
        if floor == 0 { return Admission::Off; }
        let mut active = Vec::new();
        if self.fresh() {
            for w in &self.windows {
                if w.resets_at.is_some_and(|at| at <= now) { continue; }
                let matches = match w.bucket.as_deref() {
                    Some("gemini") => model.is_none_or(|m| applies("gemini", m)),
                    Some(id) if w.whole || id == "3p" => model.is_some_and(|m| applies(id, m)),
                    _ => w.whole || model.is_some_and(|m| [w.bucket.as_deref(), w.name.as_deref()].into_iter().flatten().any(|b| applies(b, m))),
                };
                if matches { active.push(w); }
            }
        }
        active.sort_by_key(|w| w.left);
        let blocked: Vec<_> = active.iter().take_while(|w| w.left < floor).map(|w| w.label()).collect();
        if !blocked.is_empty() { return Admission::Low(format!("Held below {floor}%: {}", blocked.join(", "))); }
        if self.reading { return Admission::Pending; }
        if self.unlimited && self.fresh() { return Admission::NoQuota; }
        if active.is_empty() { Admission::Unknown } else { Admission::Ready }
    }

    pub fn status(&self) -> String {
        let state = if self.failed { "unknown (failed)" } else if !self.fresh() { "unknown" }
            else if self.unlimited { "no quota" } else { "read" };
        let age = self.age.map(|s| format!(" {s}s ago")).unwrap_or_default();
        let reading = if self.reading { " refreshing" } else { "" };
        let windows = self.windows.iter().map(Window::label).collect::<Vec<_>>().join(", ");
        format!("{state}{age}{reading} {windows}")
    }
}

impl Usage {
    pub fn attach(&self) {
        let _ = self.runtime.set(tokio::runtime::Handle::current());
    }

    fn runtime(&self) -> Option<tokio::runtime::Handle> {
        self.runtime.get().cloned().or_else(|| tokio::runtime::Handle::try_current().ok())
    }

    fn wake(&self, now: i64, at: i64) {
        let Some(runtime) = self.runtime() else { return };
        let mut next = self.wake_at.lock().expect("usage wake");
        if next.is_some_and(|previous| previous <= at && previous > now) { return; }
        *next = Some(at);
        let (wake_at, changed) = (self.wake_at.clone(), self.changed.clone());
        runtime.spawn(async move {
            tokio::time::sleep(Duration::from_secs(at.saturating_sub(now).max(1) as u64)).await;
            let mut scheduled = wake_at.lock().expect("usage wake");
            if *scheduled == Some(at) {
                *scheduled = None;
                changed.notify_one();
            }
        });
    }

    pub fn snapshot(&self, harness: Harness, now: i64, read: bool) -> Snapshot {
        let mut held = self.held.lock().expect("usage lock");
        let one = held.entry(harness.as_str()).or_default();
        if read && !one.reading && due(one.tried, one.failed, &one.windows, now, false) && self.runtime().is_some() {
            one.tried = Some(now);
            one.reading = true;
            self.read_behind(harness, now);
        }
        Snapshot {
            windows: one.windows.clone(),
            age: one.read_at.map(|at| now.saturating_sub(at)),
            reading: one.reading, failed: one.failed, unlimited: one.no_quota,
        }
    }

    pub fn admission(&self, harness: Harness, model: Option<&str>, floor: u8, now: i64) -> Admission {
        if floor == 0 { return Admission::Off; }
        let snapshot = self.snapshot(harness, now, true);
        let decision = snapshot.decide(model, floor, now);
        if matches!(decision, Admission::Low(_)) {
            let due = now.saturating_add(AFTER_WORKED - snapshot.age.unwrap_or_default());
            let next = snapshot.windows.iter().filter_map(|w| w.resets_at).filter(|at| *at > now).min().unwrap_or(due);
            self.wake(now, next.min(due));
        }
        decision
    }

    #[cfg(test)]
    pub(crate) fn sample(&self, h: Harness, left: u8, at: i64) {
        let mut held = self.held.lock().unwrap();
        let one = held.entry(h.as_str()).or_default();
        one.tried = Some(at);
        one.take(Reading::Read { account: None, windows: vec![Window { bucket: None, name: None, minutes: None, whole: true, left, resets_at: None }] }, at);
    }

    #[cfg(test)]
    pub(crate) fn offline(now: i64) -> Self {
        let usage = Self::read_by(Arc::new(|_| Box::pin(async { Reading::Failed("offline") })));
        for h in Harness::ALL {
            let mut held = usage.held.lock().unwrap();
            let one = held.entry(h.as_str()).or_default();
            one.tried = Some(now);
            one.take(Reading::Failed("offline"), now);
        }
        usage
    }

    pub(crate) fn read_by(reader: Reader) -> Self {
        Self { held: Arc::default(), reader, changed: Arc::default(), runtime: Arc::default(), wake_at: Arc::default() }
    }

    /// A row for each of `offered` with a plan's quota, as last read, after starting a read of each that is due one.
    /// Called on the async runtime only, since the reads go on there behind the answer.
    pub(crate) fn rows(&self, machine_id: Uuid, machine_name: &str, offered: &[Harness], now: i64, refresh: bool) -> Vec<Value> {
        let mut held = self.held.lock().expect("usage lock");
        let mut rows = Vec::new();
        for harness in offered.iter().copied() {
            let one = held.entry(harness.as_str()).or_default();
            if !one.reading && due(one.tried, one.failed, &one.windows, now, refresh) {
                one.reading = true;
                one.tried = Some(now);
                self.read_behind(harness, now);
            }
            if one.no_quota {
                continue;
            }
            let windows: Vec<Value> = one
                .windows
                .iter()
                .map(|window| json!({ "name": window.name, "minutes": window.minutes, "whole": window.whole, "left": window.left, "resets_at": window.resets_at }))
                .collect();
            rows.push(json!({
                "harness": harness.as_str(), "machine_id": machine_id, "machine_name": machine_name, "account": one.account,
                "read_at": one.read_at, "failed": one.failed, "refreshing": one.reading, "windows": windows,
            }));
        }
        rows
    }

    fn read_behind(&self, harness: Harness, now: i64) {
        let changed = self.changed.clone();
        let (held, asked) = (self.held.clone(), (self.reader)(harness));
        self.runtime().expect("usage runtime").spawn(async move {
            let reading = tokio::time::timeout(READ_LIMIT, asked).await.unwrap_or(Reading::Failed("it did not answer in time"));
            if let Reading::Failed(why) = &reading {
                tracing::warn!("could not read what is left of {}'s plan: {why}", harness.name());
            }
            held.lock().expect("usage lock").entry(harness.as_str()).or_default().take(reading, now);
            changed.notify_one();
        });
    }
}

/// Whether a program is read again now, by when its last read began, how that went and what it brought.
fn due(tried: Option<i64>, failed: bool, windows: &[Window], now: i64, refresh: bool) -> bool {
    let Some(tried) = tried else { return true };
    let wait = if refresh {
        AT_LEAST
    } else if failed {
        AFTER_FAILED
    } else if windows.iter().any(|window| window.resets_at.is_some_and(|at| at <= now)) {
        AT_LEAST
    } else {
        AFTER_WORKED
    };
    let waited = now.saturating_sub(tried);
    // A clock set back says nothing of how long it was.
    waited < 0 || waited >= wait
}

/// The programs on this machine, each asked with its own sign-in. `agy` writes its log in `data_dir`, and each starts in
/// an empty folder there, since it would take settings from the one it starts in.
pub(crate) fn programs(data_dir: &Path) -> Reader {
    let log = data_dir.join("agy-usage.log");
    let run_folder = RunFolder::of(data_dir);
    let refused: Arc<Mutex<HashSet<AgyVersion>>> = Arc::default();
    Arc::new(move |harness: Harness| -> Asked {
        let (log, refused, run_folder) = (log.clone(), refused.clone(), run_folder.clone());
        Box::pin(async move {
            let Ok((program, args)) = harness::resolve(harness) else { return Reading::Failed("it was not found") };
            let Ok(place) = run_folder.empty() else { return Reading::Failed("it had no folder to start in") };
            match harness {
                Harness::Claude => claude(program, args, &place).await,
                Harness::Codex => codex(program, args, &place).await,
                Harness::Agy => agy(program, args, &place, &log, &refused).await,
            }
        })
    })
}

// ----- what the three answers have in common -------------------------------------------

/// A whole percent from 0 to 100.
fn percent(of: f64) -> u8 {
    of.round().clamp(0.0, 100.0) as u8
}

/// What stands for an account: enough to tell two apart, and nothing to read it from.
fn account_of(parts: &[&str]) -> Option<String> {
    if parts.iter().all(|part| part.is_empty()) {
        return None;
    }
    Some(sha256_hex(parts.join("\n").as_bytes())[..16].to_string())
}

/// What the limits a program listed come to. None listed is a plan without any.
fn read(account: Option<String>, listed: usize, windows: Vec<Window>) -> Reading {
    match (listed, windows.is_empty()) {
        (0, _) => Reading::NoQuota,
        (_, true) => Reading::Failed("none of its limits could be read"),
        _ => Reading::Read { account, windows },
    }
}

/// The Unix seconds of a date and time such as `2026-12-21T10:00:00+00:00`, its offset counted in.
fn unix_at(text: &str) -> Option<i64> {
    let local = steps::unix_time(text)?;
    let zone = text.get(19..)?.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let ahead = match zone.chars().next() {
        Some('+') => 1,
        Some('-') => -1,
        _ => return Some(local),
    };
    let digits: String = zone.chars().filter(char::is_ascii_digit).collect();
    let part = |range: std::ops::Range<usize>| digits.get(range).map_or(Some(0), |part| part.parse::<i64>().ok());
    Some(local - ahead * (part(0..2)? * 3600 + part(2..4)? * 60))
}

/// Starts a program in `place`, with pipes of its own and no window. Whatever it starts goes with the tree it comes with.
fn start(program: PathBuf, args: Vec<String>, place: &Path) -> Option<(Child, harness::ProcessTree)> {
    let mut command = Process::new(program);
    command
        .args(args)
        .current_dir(place)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    #[cfg(unix)]
    command.process_group(0);
    let child = command.spawn().ok()?;
    let tree = harness::ProcessTree::adopt(&child).ok()?;
    Some((child, tree))
}

/// A program that is asked and answers in lines of JSON. It ends when this is dropped.
struct Talk {
    _child: Child,
    _tree: harness::ProcessTree,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
}

impl Talk {
    fn with(program: PathBuf, args: Vec<String>, place: &Path) -> Option<Self> {
        let (mut child, tree) = start(program, args, place)?;
        let (stdin, stdout) = (child.stdin.take()?, child.stdout.take()?);
        Some(Self { _child: child, _tree: tree, stdin, lines: BufReader::new(stdout).lines() })
    }

    async fn say(&mut self, asks: &[Value]) -> Option<()> {
        let lines: String = asks.iter().map(|ask| format!("{ask}\n")).collect();
        self.stdin.write_all(lines.as_bytes()).await.ok()?;
        self.stdin.flush().await.ok()
    }

    /// Its next line that is JSON, or `None` once it has ended.
    async fn hear(&mut self) -> Option<Value> {
        loop {
            let line = self.lines.next_line().await.ok()??;
            if let Ok(value) = serde_json::from_str(&line) {
                return Some(value);
            }
        }
    }
}

// ----- Claude Code ----------------------------------------------------------------------

/// Claude Code answers control requests before any message, so no turn begins.
async fn claude(program: PathBuf, mut args: Vec<String>, place: &Path) -> Reading {
    args.extend(
        ["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--no-session-persistence", "--strict-mcp-config", "--tools", ""]
            .map(str::to_string),
    );
    let Some(mut talk) = Talk::with(program, args, place) else { return Reading::Failed("it could not be started") };
    let asks = [
        json!({ "type": "control_request", "request_id": "init", "request": { "subtype": "initialize" } }),
        json!({ "type": "control_request", "request_id": "usage", "request": { "subtype": "get_usage", "skip_behaviors": true } }),
    ];
    if talk.say(&asks).await.is_none() {
        return Reading::Failed("it could not be asked");
    }
    let (mut init, mut usage) = (None, None);
    while init.is_none() || usage.is_none() {
        let Some(mut line) = talk.hear().await else { break };
        if line["type"] != "control_response" {
            continue;
        }
        let answer = line["response"].take();
        match answer["request_id"].as_str() {
            Some("init") => init = Some(answer),
            Some("usage") => usage = Some(answer),
            _ => {}
        }
    }
    match usage {
        Some(usage) => claude_reading(&init.unwrap_or_default(), &usage),
        None => Reading::Failed("it ended without an answer"),
    }
}

/// What Claude Code's answers to `initialize` and `get_usage` say.
fn claude_reading(init: &Value, usage: &Value) -> Reading {
    if usage["subtype"] != "success" {
        return Reading::Failed("it answered with an error");
    }
    let said = &usage["response"];
    if said["rate_limits_available"] == false {
        return Reading::NoQuota;
    }
    let limits = &said["rate_limits"];
    if !limits.is_object() {
        return Reading::Failed("it named no limits");
    }
    let owner = &init["response"]["account"];
    let account = account_of(&[owner["email"].as_str().unwrap_or_default(), owner["organization"].as_str().unwrap_or_default()]);
    if let Some(listed) = limits["limits"].as_array().filter(|listed| !listed.is_empty()) {
        return read(account, listed.len(), listed.iter().filter_map(claude_limit).collect());
    }
    // An answer without the list names its two windows apart. One the plan does not have is null.
    let apart: Vec<(&Value, i64)> = [("five_hour", FIVE_HOURS), ("seven_day", WEEK)].map(|(name, minutes)| (&limits[name], minutes)).into_iter().filter(|(window, _)| !window.is_null()).collect();
    let windows = apart
        .iter()
        .filter_map(|(window, minutes)| {
            Some(Window { bucket: None, name: None, minutes: Some(*minutes), whole: true, left: percent(100.0 - window["utilization"].as_f64()?), resets_at: window["resets_at"].as_str().and_then(unix_at) })
        })
        .collect();
    read(account, apart.len(), windows)
}

fn claude_limit(limit: &Value) -> Option<Window> {
    let used = limit["percent"].as_f64()?;
    let kind = limit["kind"].as_str().filter(|kind| !kind.is_empty());
    // `session` is its own name for the 5-hour limit.
    let minutes = match kind {
        Some("session") => Some(FIVE_HOURS),
        Some(kind) if kind.starts_with("weekly") => Some(WEEK),
        _ if limit["group"] == "weekly" => Some(WEEK),
        _ => None,
    };
    let whole = limit["scope"].is_null();
    let name = if whole {
        kind.filter(|_| minutes.is_none())
    } else {
        limit["scope"]["model"]["display_name"].as_str().filter(|name| !name.is_empty()).or(kind)
    };
    let bucket = limit["scope"]["model"]["id"].as_str().filter(|id| !id.is_empty()).map(str::to_string);
    Some(Window { bucket, name: name.map(str::to_string), minutes, whole, left: percent(100.0 - used), resets_at: limit["resets_at"].as_str().and_then(unix_at) })
}

// ----- Codex ----------------------------------------------------------------------------

/// Codex's app-server says what is left without a thread.
async fn codex(program: PathBuf, mut args: Vec<String>, place: &Path) -> Reading {
    args.push("app-server".to_string());
    let Some(mut talk) = Talk::with(program, args, place) else { return Reading::Failed("it could not be started") };
    let asks = [
        json!({ "id": 1, "method": "initialize", "params": { "clientInfo": { "name": "unimatrix", "version": unimatrix_version::version() } } }),
        json!({ "method": "initialized" }),
        json!({ "id": 2, "method": "account/rateLimits/read" }),
    ];
    if talk.say(&asks).await.is_none() {
        return Reading::Failed("it could not be asked");
    }
    while let Some(line) = talk.hear().await {
        // A request of its own may carry the same number.
        if line["id"] == 2 && line["method"].is_null() {
            return codex_reading(&line);
        }
    }
    Reading::Failed("it ended without an answer")
}

/// What Codex's answer to `account/rateLimits/read` says.
fn codex_reading(answer: &Value) -> Reading {
    if !answer["error"].is_null() {
        let without = answer["error"]["message"].as_str().is_some_and(|why| why.contains("authentication required to read rate limits"));
        return if without { Reading::NoQuota } else { Reading::Failed("it answered with an error") };
    }
    let result = &answer["result"];
    let main = &result["rateLimits"];
    if !main.is_object() {
        return Reading::Failed("it named no limits");
    }
    let (mut listed, mut windows) = (0, Vec::new());
    let mut take = |limit: &Value, name: Option<&str>, bucket: Option<&str>| {
        // Either may be missing, and which of them is the week differs by plan.
        for window in [&limit["primary"], &limit["secondary"]].into_iter().filter(|window| !window.is_null()) {
            listed += 1;
            let Some(used) = window["usedPercent"].as_f64() else { continue };
            windows.push(Window {
                bucket: bucket.filter(|id| Some(*id) != name).map(str::to_string),
                name: name.map(str::to_string),
                minutes: window["windowDurationMins"].as_i64(),
                whole: name.is_none(),
                left: percent(100.0 - used),
                resets_at: window["resetsAt"].as_i64().filter(|at| *at > 0),
            });
        }
    };
    take(main, None, None);
    let given = main["limitId"].as_str().unwrap_or("codex");
    for (key, limit) in result["rateLimitsByLimitId"].as_object().unwrap_or(&Map::new()) {
        let id = limit["limitId"].as_str().unwrap_or(key);
        if id != given {
            take(limit, Some(limit["limitName"].as_str().filter(|name| !name.is_empty()).unwrap_or(id)), Some(id));
        }
    }
    read(account_of(&[result["accountId"].as_str().unwrap_or_default()]), listed, windows)
}

// ----- Gemini ---------------------------------------------------------------------------

/// `agy` answers `/usage` in its print mode, from 1.1.11 on. Its version is asked first, each time, since it updates itself.
async fn agy(program: PathBuf, args: Vec<String>, place: &Path, log: &Path, refused: &Mutex<HashSet<AgyVersion>>) -> Reading {
    let with = |more: &[&str]| args.iter().cloned().chain(more.iter().map(|arg| arg.to_string())).collect::<Vec<_>>();
    let Some((_, version)) = printed(program.clone(), with(&["--version"]), place).await else { return Reading::Failed("it could not be started") };
    // Without a log file of ours every run leaves another in its own folder.
    let log = log.to_string_lossy();
    let ask = with(&["--log-file", log.as_ref(), "-p", "/usage", "--output-format", "json"]);
    agy_asked(&version, refused, || printed(program, ask, place)).await
}

/// Runs a program to its end: its exit code, and what it printed.
async fn printed(program: PathBuf, args: Vec<String>, place: &Path) -> Option<(Option<i32>, String)> {
    let (mut child, _tree) = start(program, args, place)?;
    drop(child.stdin.take());
    let output = child.wait_with_output().await.ok()?;
    Some((output.status.code(), String::from_utf8_lossy(&output.stdout).into_owned()))
}

/// Asks an `agy` that said it is `version` for its usage, unless it is one that would take that for a prompt: too
/// old, or one in `refused`, which did.
async fn agy_asked<F>(version: &str, refused: &Mutex<HashSet<AgyVersion>>, ask: impl FnOnce() -> F) -> Reading
where
    F: Future<Output = Option<(Option<i32>, String)>>,
{
    let Some(version) = agy_version(version).filter(|version| *version >= AGY_FLOOR) else { return Reading::NoQuota };
    let left_alone = refused.lock().expect("refused lock").contains(&version);
    if left_alone {
        return Reading::Failed("this version does not know the command");
    }
    let Some((code, text)) = ask().await else { return Reading::Failed("it could not be started") };
    // How it says that it is signed in with an API key, which has no plan.
    if code == Some(2) {
        return Reading::NoQuota;
    }
    let answer = serde_json::from_str::<Value>(&text).ok();
    // Nothing printed and an error code is no answer, as without a network. Anything else has to be the command's.
    if answer.is_none() && code != Some(0) {
        return Reading::Failed("it ended without an answer");
    }
    let answer = answer.unwrap_or_default();
    if answer["num_turns"] != 0 || answer["command"]["name"] != "usage" {
        refused.lock().expect("refused lock").insert(version);
        return Reading::Failed("it did not take /usage as a command");
    }
    agy_reading(&answer)
}

/// The first three numbers of the version a program prints, with or without words around it.
fn agy_version(said: &str) -> Option<AgyVersion> {
    said.split_whitespace().find_map(|word| {
        let word = word.trim_start_matches('v');
        let numbers = word.split(|c: char| !c.is_ascii_digit() && c != '.').next()?;
        let mut parts = numbers.split('.').map(|part| part.parse::<u32>().ok());
        Some((parts.next()??, parts.next()??, parts.next()??))
    })
}

/// What the answer to `/usage` says.
fn agy_reading(answer: &Value) -> Reading {
    let Some(groups) = answer["command"]["data"]["groups"].as_array() else { return Reading::Failed("it named no limits") };
    let buckets: Vec<(&Value, &Value)> = groups.iter().flat_map(|group| group["buckets"].as_array().into_iter().flatten().map(move |bucket| (group, bucket))).collect();
    let windows = buckets
        .iter()
        .filter_map(|(group, bucket)| {
            let left = bucket["remaining_fraction"].as_f64()?;
            let id = bucket["id"].as_str().unwrap_or_default();
            let whole = id.to_ascii_lowercase().starts_with("gemini-");
            let scope = id.to_ascii_lowercase();
            let suffix = format!("-{}", bucket["window"].as_str().unwrap_or_default().to_ascii_lowercase());
            let scope = scope.strip_suffix(&suffix).or_else(|| scope.strip_suffix("-weekly")).or_else(|| scope.strip_suffix("-5h")).unwrap_or(&scope);
            let group_name = group["name"].as_str().unwrap_or_default().to_ascii_lowercase();
            let scope = if group_name == "claude and gpt models" && !whole && !scope.starts_with("claude") && !scope.starts_with("gpt") { "3p" } else { scope };
            Some(Window {
                bucket: Some(scope.to_string()),
                name: (!whole).then(|| group["name"].as_str().unwrap_or(id).to_string()),
                minutes: bucket["window"].as_str().and_then(window_minutes),
                whole,
                left: percent(left * 100.0),
                // A time in 1970 is how it says there is none.
                resets_at: bucket["reset_time"].as_str().and_then(unix_at).filter(|at| *at >= 365 * 86_400),
            })
        })
        .collect();
    // The answer names no account.
    read(None, buckets.len(), windows)
}

/// How long a window such as `weekly` or `5h` is.
fn window_minutes(window: &str) -> Option<i64> {
    match window {
        "weekly" => Some(WEEK),
        _ => window.strip_suffix('h')?.parse::<i64>().ok().map(|hours| hours * 60),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::mpsc;

    /// 21 December 2026, 10:00 UTC.
    const MONDAY: i64 = 1_797_847_200;

    fn window(name: Option<&str>, minutes: Option<i64>, left: u8, resets_at: Option<i64>) -> Window {
        Window { bucket: None, name: name.map(str::to_string), minutes, whole: name.is_none(), left, resets_at }
    }

    fn windows(reading: &Reading) -> &[Window] {
        match reading {
            Reading::Read { windows, .. } => windows,
            other => panic!("{other:?}"),
        }
    }

    // ----- the answers -------------------------------------------------------------------

    /// As Claude Code 2.1.352 answered on 19 December 2026, with a made-up owner.
    fn claude_init() -> Value {
        json!({ "subtype": "success", "request_id": "init", "response": { "account": { "email": "robin@example.com", "organization": "Robin's Organization" } } })
    }

    fn claude_usage() -> Value {
        json!({ "subtype": "success", "request_id": "usage", "response": {
            "rate_limits_available": true, "rate_limits": {
                "five_hour": null,
                "seven_day": { "utilization": 75, "resets_at": "2026-12-21T10:00:00+00:00" },
                "limits": [
                    { "kind": "weekly_all", "group": "weekly", "percent": 75, "resets_at": "2026-12-21T10:00:00+00:00", "scope": null },
                    { "kind": "weekly_scoped", "group": "weekly", "percent": 73, "resets_at": "2026-12-21T10:00:00+00:00", "scope": { "model": { "display_name": "Fable" } } },
                ],
            },
        } })
    }

    /// What those come to: 25% of the week left, and 27% of Fable's.
    pub(crate) fn claude_sample() -> Reading {
        claude_reading(&claude_init(), &claude_usage())
    }

    fn claude_limits(limits: Value) -> Reading {
        claude_reading(&claude_init(), &json!({ "subtype": "success", "response": { "rate_limits_available": true, "rate_limits": limits } }))
    }

    #[test]
    fn claude_codes_limits_are_what_is_left_of_the_program_and_of_one_model() {
        let reading = claude_sample();
        assert_eq!(windows(&reading), [window(None, Some(WEEK), 25, Some(MONDAY)), window(Some("Fable"), Some(WEEK), 27, Some(MONDAY))]);
        let Reading::Read { account: Some(account), .. } = &reading else { panic!("{reading:?}") };
        assert!(account.len() == 16 && account.chars().all(|c| c.is_ascii_hexdigit()), "{account}");
        assert!(!format!("{reading:?}").to_lowercase().contains("robin"), "{reading:?}");
        // The same address in another organization is another plan.
        let mut moved = claude_init();
        moved["response"]["account"]["organization"] = json!("Another");
        let Reading::Read { account: other, .. } = claude_reading(&moved, &claude_usage()) else { panic!("not read") };
        assert!(other.is_some() && other.as_ref() != Some(account));
        // Without an answer to `initialize` the figures still count, for an account nobody named.
        assert!(matches!(claude_reading(&Value::Null, &claude_usage()), Reading::Read { account: None, .. }));
    }

    #[test]
    fn claude_codes_limits_are_read_whatever_is_missing_or_new() {
        // The 5-hour limit, more used than there is, and kinds not known here, with a scope and without.
        let reading = claude_limits(json!({ "limits": [
            { "kind": "session", "group": "session", "percent": 12.4, "resets_at": "2026-12-21T12:00:00+02:00", "scope": null },
            { "kind": "weekly_all", "percent": 130, "resets_at": null },
            { "kind": "monthly_all", "group": "monthly", "percent": 5, "resets_at": "soon", "scope": null },
            { "kind": "monthly_scoped", "group": "monthly", "percent": 40, "scope": { "model": { "display_name": "Fable" } } },
            { "kind": "daily_scoped", "percent": 50, "scope": { "surface": "web" } },
            { "kind": "weekly_lost", "group": "weekly", "percent": null, "scope": null },
        ] }));
        let monthly = Window { bucket: None, name: Some("monthly_all".into()), minutes: None, whole: true, left: 95, resets_at: None };
        assert_eq!(windows(&reading), [
            window(None, Some(FIVE_HOURS), 88, Some(MONDAY)), window(None, Some(WEEK), 0, None), monthly,
            window(Some("Fable"), None, 60, None), window(Some("daily_scoped"), None, 50, None),
        ]);
        // Without the list its two windows are read, and a null one is left out.
        let apart = claude_limits(json!({ "five_hour": { "utilization": 10.0, "resets_at": "2026-12-21T10:00:00Z" }, "seven_day": { "utilization": 75 } }));
        assert_eq!(windows(&apart), [window(None, Some(FIVE_HOURS), 90, Some(MONDAY)), window(None, Some(WEEK), 25, None)]);
        let week = claude_limits(json!({ "five_hour": null, "seven_day": { "utilization": 75, "resets_at": null } }));
        assert_eq!(windows(&week), [window(None, Some(WEEK), 25, None)]);
    }

    #[test]
    fn claude_code_without_a_quota_is_told_from_one_that_failed() {
        let none = json!({ "subtype": "success", "response": { "rate_limits_available": false, "rate_limits": null } });
        assert_eq!(claude_reading(&claude_init(), &none), Reading::NoQuota);
        assert_eq!(claude_limits(json!({ "five_hour": null, "seven_day": null, "limits": [] })), Reading::NoQuota, "a plan with no limits has nothing to show");
        for failed in [
            json!({ "subtype": "error", "request_id": "usage", "error": "Request failed with status code 429" }),
            json!({ "subtype": "success", "response": { "rate_limits_available": true, "rate_limits": null } }),
            json!({ "subtype": "success", "response": {} }),
            json!({ "subtype": "success", "response": { "rate_limits_available": true, "rate_limits": { "limits": [{ "kind": "weekly_all" }] } } }),
        ] {
            assert!(matches!(claude_reading(&claude_init(), &failed), Reading::Failed(_)), "{failed}");
        }
    }

    /// As Codex 0.178 answered on 19 December 2026, with a made-up account.
    fn codex_answer() -> Value {
        let limit = json!({ "limitId": "codex", "limitName": null, "primary": { "usedPercent": 30, "windowDurationMins": 10080, "resetsAt": 1_797_890_086 }, "secondary": null });
        json!({ "id": 2, "result": { "accountId": "account-of-robin", "rateLimits": limit, "rateLimitsByLimitId": { "codex": limit } } })
    }

    #[test]
    fn codexs_limits_are_read_once_whichever_of_them_is_the_week() {
        let reading = codex_reading(&codex_answer());
        assert_eq!(windows(&reading), [window(None, Some(WEEK), 70, Some(1_797_890_086))]);
        assert!(matches!(&reading, Reading::Read { account: Some(account), .. } if account.len() == 16));
        assert!(!format!("{reading:?}").contains("robin"), "{reading:?}");

        // A 5-hour window before the week, and limits of their own for some models.
        let main = json!({ "limitId": "codex", "primary": { "usedPercent": 18, "windowDurationMins": 300, "resetsAt": MONDAY }, "secondary": { "usedPercent": 101.5, "windowDurationMins": 10080, "resetsAt": null } });
        let answer = json!({ "id": 2, "result": { "rateLimits": main, "rateLimitsByLimitId": {
            "codex": main,
            "codex_a": { "limitId": "codex_a", "limitName": "GPT-6-Astra", "primary": { "usedPercent": 1, "windowDurationMins": 10080, "resetsAt": MONDAY }, "secondary": null },
            "codex_b": { "limitId": "codex_b", "limitName": null, "primary": null, "secondary": { "usedPercent": 2, "windowDurationMins": 1440, "resetsAt": MONDAY } },
        } } });
        let reading = codex_reading(&answer);
        assert_eq!(windows(&reading), [
            window(None, Some(FIVE_HOURS), 82, Some(MONDAY)), window(None, Some(WEEK), 0, None),
            Window { bucket: Some("codex_a".into()), ..window(Some("GPT-6-Astra"), Some(WEEK), 99, Some(MONDAY)) }, window(Some("codex_b"), Some(1440), 98, Some(MONDAY)),
        ]);
        assert!(matches!(reading, Reading::Read { account: None, .. }), "no account named");
    }

    #[test]
    fn codex_without_a_quota_is_told_from_one_that_failed() {
        let error = |why: &str| codex_reading(&json!({ "id": 2, "error": { "code": -32600, "message": why } }));
        assert_eq!(error("chatgpt authentication required to read rate limits"), Reading::NoQuota);
        assert!(matches!(error("failed to fetch codex rate limits: 503"), Reading::Failed(_)));
        assert!(matches!(codex_reading(&json!({ "id": 2, "result": {} })), Reading::Failed(_)));
        assert_eq!(codex_reading(&json!({ "id": 2, "result": { "rateLimits": { "limitId": "codex", "primary": null, "secondary": null } } })), Reading::NoQuota);
    }

    /// As `agy` 1.5.20 answered on 19 December 2026.
    fn agy_answer() -> Value {
        json!({ "status": "SUCCESS", "num_turns": 0, "command": { "name": "usage", "data": { "groups": [
            { "name": "Gemini Models", "buckets": [
                { "id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0.4496, "reset_time": "2026-12-21T19:46:58Z" },
                { "id": "gemini-5h", "window": "5h", "remaining_fraction": 0.6962, "reset_time": "2026-12-19T02:58:30Z" },
            ] },
            { "name": "Claude and GPT models", "buckets": [
                { "id": "3p-weekly", "window": "weekly", "remaining_fraction": 1, "reset_time": "1970-01-01T00:00:00Z" },
                { "id": "3p-5h", "window": "5h", "remaining_fraction": 1, "reset_time": "1970-01-01T00:00:00Z" },
            ] },
        ] } } })
    }

    #[test]
    fn geminis_buckets_are_what_is_left_and_the_other_models_are_named() {
        let reading = agy_reading(&agy_answer());
        assert_eq!(windows(&reading), [
            Window { bucket: Some("gemini".into()), ..window(None, Some(WEEK), 45, Some(1_797_882_418)) }, Window { bucket: Some("gemini".into()), ..window(None, Some(FIVE_HOURS), 70, Some(1_797_649_110)) },
            Window { bucket: Some("3p".into()), ..window(Some("Claude and GPT models"), Some(WEEK), 100, None) }, Window { bucket: Some("3p".into()), ..window(Some("Claude and GPT models"), Some(FIVE_HOURS), 100, None) },
        ]);
        assert!(matches!(reading, Reading::Read { account: None, .. }), "it names no account");
        // A bucket that does not say what remains is left out, and one past its ends is held to them.
        let mut odd = agy_answer();
        odd["command"]["data"]["groups"][0]["buckets"] = json!([
            { "id": "gemini-weekly", "window": "weekly", "reset_time": "2026-12-21T19:46:58Z" },
            { "id": "gemini-5h", "window": "5h", "remaining_fraction": -0.2 },
        ]);
        assert_eq!(windows(&agy_reading(&odd))[0], Window { bucket: Some("gemini".into()), ..window(None, Some(FIVE_HOURS), 0, None) });
        assert!(matches!(agy_reading(&json!({ "command": { "name": "usage", "data": null } })), Reading::Failed(_)));
        assert_eq!(agy_reading(&json!({ "command": { "name": "usage", "data": { "groups": [] } } })), Reading::NoQuota);
    }

    #[test]
    fn an_agys_version_is_read_from_what_it_prints() {
        for (said, version) in [
            ("1.1.10", Some((1, 1, 10))), ("1.1.11\n", Some((1, 1, 11))), ("agy version 1.5.20 (windows/amd64)", Some((1, 5, 20))), ("v1.6.1-beta.2", Some((1, 6, 1))),
            ("", None), ("unknown", None), ("1.5", None), ("flag provided but not defined: -version", None),
        ] {
            assert_eq!(agy_version(said), version, "{said:?}");
        }
        assert!(agy_version("1.1.10") < Some(AGY_FLOOR) && agy_version("1.1.11") == Some(AGY_FLOOR) && agy_version("1.5.20") > Some(AGY_FLOOR));
    }

    /// An `agy` that says it is `version` and answers with `answer`: how it was read, and whether it was asked at all.
    async fn agy_said(version: &str, refused: &Mutex<HashSet<AgyVersion>>, code: i32, answer: &str) -> (Reading, bool) {
        let mut asked = false;
        let reading = agy_asked(version, refused, || {
            asked = true;
            std::future::ready(Some((Some(code), answer.to_string())))
        })
        .await;
        (reading, asked)
    }

    #[tokio::test]
    async fn only_an_agy_that_knows_the_command_is_asked() {
        let refused = Mutex::default();
        let answer = agy_answer().to_string();
        for version in ["1.1.10", "1.0.99", "who knows"] {
            assert_eq!(agy_said(version, &refused, 0, &answer).await, (Reading::NoQuota, false), "{version}");
        }
        for version in ["1.1.11", "1.5.20", "1.6.1"] {
            let (reading, asked) = agy_said(version, &refused, 0, &answer).await;
            assert!(asked && windows(&reading).len() == 4, "{version}: {reading:?}");
        }
        assert_eq!(agy_said("1.5.20", &refused, 2, "").await, (Reading::NoQuota, true), "an API key");
        // No answer at all, as without a network, is tried again.
        assert!(matches!(agy_said("1.5.20", &refused, 1, "").await, (Reading::Failed(_), true)));
        assert!(matches!(agy_said("1.5.20", &refused, 0, &answer).await, (Reading::Read { .. }, true)));
    }

    #[tokio::test]
    async fn an_agy_that_took_the_command_for_a_prompt_is_left_alone_until_it_is_another_version() {
        let answer = agy_answer();
        let (mut a_turn, mut another, mut unsaid) = (answer.clone(), answer.clone(), answer.clone());
        a_turn["num_turns"] = json!(1);
        another["command"]["name"] = json!("stats");
        unsaid.as_object_mut().unwrap().remove("num_turns");
        for wrong in [a_turn.to_string(), another.to_string(), unsaid.to_string(), "Here is how to see your usage.".to_string()] {
            let refused = Mutex::default();
            assert!(matches!(agy_said("1.5.20", &refused, 0, &wrong).await, (Reading::Failed(_), true)), "{wrong}");
            assert!(matches!(agy_said("1.5.20", &refused, 0, &answer.to_string()).await, (Reading::Failed(_), false)), "asked again after {wrong}");
            assert!(matches!(agy_said("1.5.21", &refused, 0, &answer.to_string()).await, (Reading::Read { .. }, true)), "a newer one is tried");
        }
    }

    #[test]
    fn times_are_read_with_their_offset() {
        for text in ["2026-12-21T10:00:00Z", "2026-12-21T10:00:00+00:00", "2026-12-21T10:00:00.123456+00:00", "2026-12-21T12:30:00+02:30", "2026-12-21T05:00:00-0500", "2026-12-21T11:00:00+01"] {
            assert_eq!(unix_at(text), Some(MONDAY), "{text}");
        }
        assert_eq!(unix_at("soon"), None);
    }

    // ----- when a program is read ---------------------------------------------------------

    #[test]
    fn a_program_is_read_again_by_how_its_last_read_went() {
        let now = 1_000_000;
        let none: &[Window] = &[];
        let resets = |at: i64| [window(None, Some(FIVE_HOURS), 50, Some(at))];
        // Never tried: now.
        assert!(due(None, false, none, now, false) && due(None, false, none, now, true));
        // After one that worked, 5 minutes.
        assert!(!due(Some(now - 299), false, &resets(now + 10), now, false) && due(Some(now - 300), false, &resets(now + 10), now, false));
        assert!(!due(Some(now - 299), false, none, now, false) && due(Some(now - 300), false, none, now, false), "also one that found no quota");
        // A minute once a window has begun again.
        assert!(!due(Some(now - 59), false, &resets(now), now, false) && due(Some(now - 60), false, &resets(now), now, false));
        // After one that failed, 15 minutes, whatever began again meanwhile.
        assert!(!due(Some(now - 899), true, &resets(now - 10), now, false) && due(Some(now - 900), true, &resets(now - 10), now, false));
        // Refresh: a minute, whatever the last one came to.
        for failed in [false, true] {
            assert!(!due(Some(now - 59), failed, none, now, true) && due(Some(now - 60), failed, none, now, true));
        }
        // A clock set back does not hold it up.
        assert!(due(Some(now + 7_200), true, none, now, false));
    }

    /// Usage read by a stand-in that answers each read with what the test sends next, and counts them.
    #[tokio::test]
    async fn admission_without_an_app_shares_the_read_and_ignores_history() {
        let (usage, says, reads) = played();
        let ask = |floor, at| usage.admission(Harness::Claude, Some("claude-opus-4-6"), floor, at);
        assert_eq!(ask(0, 100), Admission::Off);
        assert_eq!(reads.load(Ordering::SeqCst), 0);
        assert_eq!(ask(10, 100), Admission::Pending);
        assert_eq!(ask(10, 100), Admission::Pending);
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        says.send(Reading::Read { account: None, windows: vec![
            window(None, None, 11, None), window(Some("Opus"), None, 9, Some(160)),
            window(Some("Sonnet"), None, 0, None), window(Some("opuses"), None, 0, None),
        ] }).unwrap();
        settled(&usage, 100).await;
        assert_eq!(ask(9, 100), Admission::Ready);
        assert!(matches!(ask(10, 100), Admission::Low(_)));
        assert!(matches!(ask(100, 160), Admission::Low(_)));
        says.send(Reading::Failed("offline")).unwrap();
        settled(&usage, 160).await;
        assert_eq!(ask(100, 161), Admission::Unknown);
        assert_eq!(ask(100, 160 + AFTER_FAILED), Admission::Pending);
        says.send(Reading::NoQuota).unwrap();
        settled(&usage, 160 + AFTER_FAILED).await;
        assert_eq!(ask(100, 160 + AFTER_FAILED), Admission::NoQuota);
        assert_eq!(ask(100, 0), Admission::Pending);
    }

    #[test]
    fn a_successful_read_without_a_quota_replaces_low_figures() {
        let usage = Usage::offline(50);
        usage.sample(Harness::Claude, 0, 50);
        assert!(matches!(usage.admission(Harness::Claude, None, 10, 50), Admission::Low(_)));
        usage.held.lock().unwrap().get_mut(Harness::Claude.as_str()).unwrap().take(Reading::NoQuota, 51);
        assert_eq!(usage.admission(Harness::Claude, None, 100, 51), Admission::NoQuota);
        assert!(asked_at(&usage, 51, false).is_empty());
    }

    #[test]
    fn provider_scopes_keep_token_boundaries() {
        assert!(applies("Claude Sonnet 4.5", "sonnet"));
        assert!(!applies("opus", "notopus"));
        assert!(!applies("opus", "gpt-opus"));
        assert!(!applies("gemini-3-pro", "gemini-3-flash"));
        assert!(applies("3p", "GPT-6"));
        assert!(!applies("3p", "gemini-3-pro"));
    }

    #[test]
    fn expired_windows_are_independent_and_stale_or_future_data_never_blocks() {
        let mut sample = Snapshot {
            windows: vec![window(None, Some(300), 0, Some(20)), window(Some("Opus"), Some(WEEK), 9, None)],
            age: Some(0), reading: false, failed: false, unlimited: false,
        };
        let Admission::Low(why) = sample.decide(Some("opus"), 10, 19) else { panic!("both limits apply") };
        assert!(why.contains("0%") && why.contains("9%"));
        assert_eq!(sample.decide(None, 10, 20), Admission::Unknown);
        assert!(matches!(sample.decide(Some("opus"), 10, 20), Admission::Low(_)));
        for age in [-1, AFTER_WORKED, AFTER_WORKED + 1] {
            sample.age = Some(age);
            assert_eq!(sample.decide(Some("opus"), 10, 19), Admission::Unknown);
        }
    }

    #[test]
    fn gemini_display_windows_are_scoped_for_launches() {
        let mut answer = agy_answer();
        answer["command"]["data"]["groups"][0]["buckets"][0]["id"] = json!("gemini-3-pro-weekly");
        let reading = agy_reading(&answer);
        let sample = Snapshot { windows: windows(&reading).to_vec(), age: Some(0), reading: false, failed: false, unlimited: false };
        assert!(matches!(sample.decide(Some("GEMINI-3-PRO"), 50, 0), Admission::Low(_)));
        assert_eq!(sample.decide(Some("gemini-3-flash"), 50, 0), Admission::Ready);
        assert_eq!(sample.decide(Some("claude-sonnet-4"), 90, 0), Admission::Ready);
        assert_eq!(sample.decide(None, 50, 0), Admission::Ready);
    }

    fn played() -> (Usage, mpsc::UnboundedSender<Reading>, Arc<AtomicUsize>) {
        let (says, said) = mpsc::unbounded_channel();
        let (said, reads) = (Arc::new(tokio::sync::Mutex::new(said)), Arc::new(AtomicUsize::new(0)));
        let counted = reads.clone();
        let usage = Usage::read_by(Arc::new(move |_: Harness| -> Asked {
            counted.fetch_add(1, Ordering::SeqCst);
            let said = said.clone();
            Box::pin(async move {
                let answer = said.lock().await.recv().await;
                answer.unwrap_or(Reading::Failed("the test has ended"))
            })
        }));
        (usage, says, reads)
    }

    fn asked_at(usage: &Usage, now: i64, refresh: bool) -> Vec<Value> {
        usage.rows(Uuid::nil(), "STUDIO-PC", &[Harness::Claude], now, refresh)
    }

    /// The rows once the read under way has ended. Asked at the time that read began, which starts no other.
    async fn settled(usage: &Usage, at: i64) -> Vec<Value> {
        for _ in 0..500 {
            let rows = asked_at(usage, at, false);
            if rows.iter().all(|row| row["refreshing"] == false) {
                return rows;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("the read did not end");
    }

    #[tokio::test]
    async fn figures_show_at_once_stay_after_a_failure_and_are_read_no_more_often_than_they_should() {
        let (usage, says, reads) = played();
        let count = || reads.load(Ordering::SeqCst);
        let first = asked_at(&usage, 1_000, false);
        assert_eq!(first, [json!({ "harness": "claude", "machine_id": Uuid::nil(), "machine_name": "STUDIO-PC", "account": null, "read_at": null, "failed": false, "refreshing": true, "windows": [] })]);
        // Asked again while that read goes on, also with Refresh and much later: one read at a time.
        assert_eq!(asked_at(&usage, 9_000, true)[0]["refreshing"], true);
        assert_eq!(count(), 1);

        says.send(claude_sample()).unwrap();
        let rows = settled(&usage, 1_000).await;
        assert_eq!((&rows[0]["read_at"], &rows[0]["failed"]), (&json!(1_000), &json!(false)));
        assert_eq!(rows[0]["windows"], json!([
            { "name": null, "minutes": 10080, "whole": true, "left": 25, "resets_at": MONDAY },
            { "name": "Fable", "minutes": 10080, "whole": false, "left": 27, "resets_at": MONDAY },
        ]));
        let said = serde_json::to_string(&rows).unwrap().to_lowercase();
        assert!(!said.contains("robin") && !said.contains("example.com") && !said.contains("\"id\""), "{said}");

        // Nothing is read before its time, and then the figures before stay through a failure.
        assert_eq!(asked_at(&usage, 1_299, false)[0]["refreshing"], false);
        assert_eq!(count(), 1);
        let again = asked_at(&usage, 1_300, false);
        assert_eq!((&again[0]["refreshing"], &again[0]["windows"], count()), (&json!(true), &rows[0]["windows"], 2));
        says.send(Reading::Failed("the test said so")).unwrap();
        let failed = settled(&usage, 1_300).await;
        assert_eq!((&failed[0]["failed"], &failed[0]["read_at"], &failed[0]["windows"], &failed[0]["account"]), (&json!(true), &json!(1_000), &rows[0]["windows"], &rows[0]["account"]));

        // Refresh is taken after a minute, and an account without a quota has no row.
        assert_eq!((asked_at(&usage, 1_359, true)[0]["refreshing"].clone(), count()), (json!(false), 2));
        assert_eq!((asked_at(&usage, 1_360, true)[0]["refreshing"].clone(), count()), (json!(true), 3));
        says.send(Reading::NoQuota).unwrap();
        assert!(settled(&usage, 1_360).await.is_empty());
        assert!(asked_at(&usage, 1_700, false).is_empty(), "nor while it is looked at again");
        assert_eq!(count(), 4);
        says.send(codex_reading(&codex_answer())).unwrap();
        for _ in 0..500 {
            if !asked_at(&usage, 1_700, false).is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let back = asked_at(&usage, 1_700, false);
        assert_eq!((&back[0]["failed"], &back[0]["windows"][0]["left"]), (&json!(false), &json!(70)));
        assert!(!serde_json::to_string(&back).unwrap().contains("robin"), "{back:?}");
    }

    /// A program that never answers is given up after half a minute, so it neither says it is being read for ever nor
    /// holds up the next read.
    #[tokio::test(start_paused = true)]
    async fn a_read_that_hangs_is_given_up() {
        let (usage, _says, reads) = played();
        assert_eq!(asked_at(&usage, 1_000, false)[0]["refreshing"], true);
        tokio::time::sleep(READ_LIMIT - Duration::from_secs(1)).await;
        assert_eq!(asked_at(&usage, 1_029, false)[0]["refreshing"], true);
        tokio::time::sleep(Duration::from_secs(2)).await;
        let rows = asked_at(&usage, 1_031, false);
        assert_eq!(usage.admission(Harness::Claude, None, 100, 1_031), Admission::Unknown);
        assert_eq!((&rows[0]["refreshing"], &rows[0]["failed"], &rows[0]["read_at"]), (&json!(false), &json!(true), &Value::Null));
        assert_eq!(reads.load(Ordering::SeqCst), 1);
    }

    /// The programs on this machine, each with its own sign-in, without a turn and without using any of their plans:
    /// `cargo test -p unimatrix-bridge-core -- --ignored live_usage --nocapture`
    #[tokio::test]
    #[ignore = "reads the plans of the agent programs on this machine"]
    async fn live_usage_is_read_without_a_turn() {
        let dir = tempfile::tempdir().unwrap();
        let reader = programs(dir.path());
        for harness in Harness::ALL.into_iter().filter(|harness| harness::is_available(*harness)) {
            let reading = tokio::time::timeout(READ_LIMIT, reader(harness)).await.unwrap_or_else(|_| panic!("{} did not answer in time", harness.name()));
            let windows = match reading {
                Reading::Read { windows, .. } => windows,
                Reading::NoQuota => panic!("{} has no plan's quota here", harness.name()),
                Reading::Failed(why) => panic!("{}: {why}", harness.name()),
            };
            for window in &windows {
                println!("{}: {}% left, resets {:?}", harness.name(), window.left, window.resets_at);
            }
            assert!(windows.iter().any(|window| window.whole), "{} named no limit of the whole program", harness.name());
        }
    }
}
