//! The Project Agent sessions on this machine that started outside UniMatrix,
//! such as in a terminal.
//!
//! Claude Code and Codex keep every session as a file of JSON lines in the
//! user's home folder. Gemini (Antigravity's `agy`) keeps a list of its
//! conversations in a SQLite database, with the folder each started in, and a
//! transcript of JSON lines for each. They are read here, never written: a
//! session is continued by the harness itself, with `--resume`.

use anyhow::{anyhow, Result};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    ops::Range,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use unimatrix_cards::SessionMessage;
use unimatrix_protocol::{cut, Harness};

use crate::steps::{self, NewStep, Trail};

pub(crate) mod effort;

/// Sessions untouched for longer than this are not offered.
const RECENT: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// At most this many sessions are offered per project.
const MAX_LISTED: usize = 30;
/// A session written to this recently is probably open in a terminal right now. Only for Codex, and for
/// a Claude Code that keeps no record of its running sessions: the time a file was written is a guess,
/// which Claude Code's own bookkeeping, such as on closing, also sets off.
const LIVE_FOR: Duration = Duration::from_secs(120);
/// A Codex file written to this recently is asked at every look when it was last written. Longer than [`LIVE_FOR`], so one
/// that is live never waits for [`CODEX_ALL_EVERY`].
const CODEX_WATCHED: Duration = Duration::from_secs(5 * 60);
/// Every Codex file there is, however old, is asked this often, so a session taken up again is found by then.
const CODEX_ALL_EVERY: Duration = Duration::from_secs(10);
/// The same limit the Card store keeps, so a message reads the same in both.
const MAX_MESSAGE_CHARS: usize = 20_000;
/// How much of a live session's end is read for what it is doing now.
const NOW_BYTES: u64 = 256 * 1024;
/// A line of a Codex session longer than this is not read for a step from before that end. It is a tool's output.
const STEP_LINE: usize = 1024 * 1024;
/// How much of a session's start is read for the first thing typed in it.
const HEAD: u64 = 256 * 1024;
/// What a Codex session is called that has no name and whose first words lie further in than [`HEAD`].
const UNTITLED: &str = "Untitled session";
/// When this Bridge Service started, noted by [`note_start`].
static STARTED: LazyLock<SystemTime> = LazyLock::new(SystemTime::now);
/// Gemini transcripts whose process of the Bridge Service's own has ended, by path, with how far each has been read since.
static ENDED_HERE: LazyLock<Mutex<HashMap<PathBuf, u64>>> = LazyLock::new(Mutex::default);

/// Notes when the Bridge Service started, as its engine opens.
pub fn note_start() {
    LazyLock::force(&STARTED);
}

/// Notes that a Gemini process of the Bridge Service's own has ended, for the conversation whose transcript is `path`.
/// Gemini goes on saying a turn whose process was cut off still runs, until another of its processes starts. That turn
/// died with the process: until something is typed in the conversation again, as in a terminal, the conversation is
/// open nowhere. A missing file notes nothing.
pub fn ended_here(path: &Path) {
    let Ok(meta) = std::fs::metadata(path) else { return };
    if let Ok(mut marks) = ENDED_HERE.lock() {
        marks.insert(path.to_path_buf(), meta.len());
    }
}

/// Whether the Gemini conversation in `path` is one whose process the Bridge Service saw end, with nothing typed in it
/// since. Only what was written since the last look is read, whole lines only, so this is cheap to ask every few
/// seconds. A typed line, a file shorter than before or one that is gone ends the mark, and Gemini's word counts again.
fn ended_here_untyped(path: &Path) -> bool {
    let Some(from) = ENDED_HERE.lock().ok().and_then(|marks| marks.get(path).copied()) else { return false };
    // Moves the mark on, or ends it with `None`, unless it was set again meanwhile.
    let settle = |to: Option<u64>| {
        let Ok(mut marks) = ENDED_HERE.lock() else { return };
        if marks.get(path) == Some(&from) {
            match to {
                Some(to) => marks.insert(path.to_path_buf(), to),
                None => marks.remove(path),
            };
        }
    };
    let length = std::fs::metadata(path).map(|meta| meta.len()).ok();
    if length.is_none_or(|length| length < from) {
        settle(None);
        return false;
    }
    if length == Some(from) {
        return true;
    }
    let mut text = Vec::new();
    let read = File::open(path).and_then(|mut file| file.seek(SeekFrom::Start(from)).and_then(|_| file.read_to_end(&mut text)));
    if read.is_err() {
        return true;
    }
    let whole = text.iter().rposition(|byte| *byte == b'\n').map_or(0, |at| at + 1);
    if lines(&text[..whole]).any(|value| agy_typed(&value)) {
        settle(None);
        return false;
    }
    settle(Some(from + whole as u64));
    true
}

/// Where each harness keeps its sessions.
#[derive(Clone, Debug)]
pub struct Homes {
    pub claude: Option<PathBuf>,
    pub codex: Option<PathBuf>,
    /// Gemini's CLI data, `~/.gemini/antigravity-cli`.
    pub agy: Option<PathBuf>,
}

impl Homes {
    /// The signed-in user's, as Claude Code, Codex and Gemini find them themselves.
    pub fn of_user() -> Self {
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
        let from = |variable: &str, folder: &str| {
            std::env::var_os(variable).map(PathBuf::from).or_else(|| home.as_ref().map(|home| home.join(folder)))
        };
        Self {
            claude: from("CLAUDE_CONFIG_DIR", ".claude"),
            codex: from("CODEX_HOME", ".codex"),
            agy: home.as_ref().map(|home| home.join(".gemini").join("antigravity-cli")),
        }
    }
}

/// A session found on this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub id: String,
    pub title: String,
    /// When it was last written to, in seconds since 1970.
    pub updated_at: i64,
    /// Whether it is open in a terminal now.
    pub live: bool,
    /// Whether its agent is in use in that terminal, working or waiting on its user there, as Claude Code
    /// records it. `None` where there is no such record, so what the file says is all there is.
    pub busy: Option<bool>,
}

/// Takes out of a text what it may not show, such as a secret's value.
pub(crate) type Hide<'a> = &'a dyn Fn(&str) -> String;

/// What a session said from some point on, and where reading stopped.
#[derive(Debug, Default)]
pub struct Transcript {
    pub messages: Vec<SessionMessage>,
    /// A turn record in the newly read lines, with its level if the program reported one.
    pub(crate) reported_effort: Option<Option<String>>,
    /// Where the next read starts. A last line still being written is left for it.
    pub end: u64,
}

impl Transcript {
    pub fn last_answer(&self) -> Option<&str> {
        self.messages.iter().rev().find(|message| !message.from_user).map(|message| message.text.as_str())
    }
}

/// The sessions started in `folder`, newest first. Runs the Bridge Service
/// started itself, and a harness's own helpers, are left out.
pub fn list(homes: &Homes, harness: Harness, folder: &str) -> Vec<Found> {
    list_as(homes, harness, folder, &|title: &str| title.to_string()).into_iter().map(|(found, _)| found).collect()
}

/// The same, each with its file, and its title said through `hide` before it is cut, so nothing of a secret is left at
/// its end.
pub(crate) fn list_as(homes: &Homes, harness: Harness, folder: &str, hide: Hide<'_>) -> Vec<(Found, PathBuf)> {
    let mut found = match harness {
        Harness::Claude => homes.claude.as_deref().map(|home| list_claude(home, folder, hide)).unwrap_or_default(),
        Harness::Codex => homes.codex.as_deref().map(|home| list_codex(home, folder, hide)).unwrap_or_default(),
        Harness::Agy => homes.agy.as_deref().map(|home| list_agy(home, folder, hide)).unwrap_or_default(),
    };
    found.sort_by(|(a, _), (b, _)| b.updated_at.cmp(&a.updated_at));
    found.truncate(MAX_LISTED);
    found
}

/// The sessions started in `folder` that are open in a terminal now, with their files. For Claude Code
/// that is a running process it keeps a record of; for Codex, a file written in the last two minutes;
/// for Gemini, a conversation it says is running, written to since the Bridge Service started, or a
/// transcript written in the last two minutes, and not one whose process the Bridge Service ran has
/// ended with nothing typed in it since.
/// This is a [`Look`] of its own with nothing remembered, so it is exact. Whoever asks about many folders makes one look
/// for all of them.
pub fn live(homes: &Homes, harness: Harness, folder: &str) -> Vec<(Found, PathBuf)> {
    Look::new(homes, &mut CodexFiles::default(), SystemTime::now()).live(harness, folder)
}

/// One look at the sessions open in terminals now. What an agent program keeps of its sessions is read once, when the
/// look is first asked about that program, and serves every folder it is asked about after that.
pub(crate) struct Look<'a> {
    homes: &'a Homes,
    codex_files: &'a mut CodexFiles,
    at: SystemTime,
    claude: Option<Option<Vec<ClaudeRecord>>>,
    /// Each with the folder it was started in.
    codex: Option<Vec<(String, Found, PathBuf)>>,
    agy: Option<Vec<AgyConversation>>,
}

impl<'a> Look<'a> {
    /// A look `at` this time. `codex_files` is what the look before it noted, or nothing for one that asks every file.
    pub(crate) fn new(homes: &'a Homes, codex_files: &'a mut CodexFiles, at: SystemTime) -> Self {
        Self { homes, codex_files, at, claude: None, codex: None, agy: None }
    }

    /// The sessions started in `folder` that are open in a terminal, as [`live`] says.
    pub(crate) fn live(&mut self, harness: Harness, folder: &str) -> Vec<(Found, PathBuf)> {
        match harness {
            Harness::Claude => {
                let Some(home) = self.homes.claude.as_deref() else { return Vec::new() };
                let records = self.claude.get_or_insert_with(|| claude_records(home));
                live_claude(home, records.as_deref(), folder, &running)
            }
            Harness::Codex => {
                let Some(home) = self.homes.codex.as_deref() else { return Vec::new() };
                let sessions = self.codex.get_or_insert_with(|| live_codex(home, self.codex_files, self.at));
                let here = sessions.iter().filter(|(cwd, _, _)| same_folder(cwd, folder));
                here.map(|(_, found, path)| (found.clone(), path.clone())).collect()
            }
            Harness::Agy => {
                let Some(home) = self.homes.agy.as_deref() else { return Vec::new() };
                let conversations = self.agy.get_or_insert_with(|| all_agy_conversations(home));
                live_agy(home, conversations, folder)
            }
        }
    }
}

/// What a session is doing now, from the end of its file.
#[derive(Debug, Default)]
pub struct Now {
    pub(crate) helpers: crate::helpers::Tracker,
    pub effort: Option<String>,
    pub progress: Option<(usize, usize)>,
    pub outcome: Option<&'static str>,
    /// The steps since the user last typed.
    pub steps: Trail,
    /// Whether the agent is on its turn, rather than waiting for the user.
    pub working: bool,
    /// When the user last typed, which started the turn, in seconds since 1970.
    pub turn_started: Option<i64>,
}

/// How an agent's reply ends that ends its turn, rather than a tool call it waits on.
const FINISHED: [&str; 4] = ["end_turn", "stop_sequence", "max_tokens", "refusal"];
/// A session not written to for this long is over, whatever its last line says, as when its program was killed.
const STALE_TURN: Duration = Duration::from_secs(30 * 60);

/// Whether a turn under way when the session's file was `from` bytes long has ended since: the user
/// typed, the agent finished, or the user stopped it. Only what was written after `from` is read, and
/// how far it read is returned, so the next look starts there. A line still being written waits for then.
pub fn turn_ended_since(harness: Harness, path: &Path, from: u64) -> (bool, u64) {
    let Ok(mut file) = File::open(path) else { return (true, from) };
    let Ok(meta) = file.metadata() else { return (true, from) };
    let written = if harness == Harness::Codex { codex_written(path, &meta) } else { meta.modified().ok() };
    let stale = written.and_then(|at| SystemTime::now().duration_since(at).ok()).is_some_and(|age| age > STALE_TURN);
    // A file shorter than before is not the one the leave was given in.
    if stale || meta.len() < from || file.seek(SeekFrom::Start(from)).is_err() {
        return (true, from);
    }
    let mut text = Vec::new();
    let _ = file.read_to_end(&mut text);
    let whole = text.iter().rposition(|byte| *byte == b'\n').map_or(0, |at| at + 1);
    let ended = lines(&text[..whole]).any(|value| ends_turn(harness, &value));
    (ended, from + whole as u64)
}

fn ends_turn(harness: Harness, value: &Value) -> bool {
    match harness {
        Harness::Claude if value["isSidechain"] != true => match value["type"].as_str() {
            // Something typed while the agent works is handed to it inside the same turn, as an attachment.
            Some("user") => claude_said(value).iter().any(|(from_user, _)| *from_user) || interrupted(value),
            Some("assistant") => value["message"]["stop_reason"].as_str().is_some_and(|reason| FINISHED.contains(&reason)),
            _ => false,
        },
        Harness::Claude => false,
        Harness::Codex => value["type"] == "event_msg" && matches!(value["payload"]["type"].as_str(), Some("task_started" | "task_complete" | "turn_aborted")),
        Harness::Agy => agy_typed(value) || agy_finished(value),
    }
}

/// A line of Gemini's transcript with what the user typed.
fn agy_typed(value: &Value) -> bool {
    value["type"] == "USER_INPUT" && value["source"] == "USER_EXPLICIT"
}

/// An answer of Gemini's that ends its turn: words, and no tool call it waits on.
fn agy_finished(value: &Value) -> bool {
    value["type"] == "PLANNER_RESPONSE"
        && value["tool_calls"].as_array().is_none_or(Vec::is_empty)
        && value["content"].as_str().is_some_and(|text| !text.trim().is_empty())
}

/// What a line of a Codex session says of its steps. A script's call is written when it opens, what its tools did only
/// once each is done, and its output last, or before a command that goes on after it.
#[derive(Clone)]
enum Told {
    /// A call has opened. Its step holds a place until it is known what was done.
    Opened(NewStep),
    /// What was done, by a tool when `tool` is set, which shows nothing when there are no steps.
    Done { steps: Vec<NewStep>, tool: bool },
    /// The output of the call with this ID has come.
    Closed(String),
    /// The turn is over.
    Ended,
}

/// Such a line, with where it starts in the file, which gives its steps their numbers, and when it was.
#[derive(Clone)]
struct CodexLine {
    from: u64,
    at: i64,
    told: Told,
}

fn codex_line(from: u64, value: &Value, at: i64) -> Option<CodexLine> {
    let payload = &value["payload"];
    let told = match (value["type"].as_str(), payload["type"].as_str()) {
        _ if ends_turn(Harness::Codex, value) => Told::Ended,
        (Some("response_item"), Some("custom_tool_call_output" | "function_call_output")) => Told::Closed(payload["call_id"].as_str()?.to_string()),
        (kind, item) => match steps::codex_opened(value) {
            Some(step) => Told::Opened(step),
            None => {
                let steps = steps::codex(value);
                let tool = kind == Some("event_msg") && item == Some("item_completed") && steps::codex_used_a_tool(&payload["item"]);
                if steps.is_empty() && !tool {
                    return None;
                }
                Told::Done { steps, tool }
            }
        },
    };
    // An item is written once it is done, and says when it started.
    let at = payload["started_at_ms"].as_i64().map_or(at, |started| started / 1000);
    Some(CodexLine { from, at, told })
}

/// The call whose output a line holds that is too long to read, by how the line starts.
fn codex_long_output(line: &str) -> Option<String> {
    let start = &line[..line.char_indices().nth(1024).map_or(line.len(), |(end, _)| end)];
    let call = start.contains("\"custom_tool_call_output\"").then(|| start.split_once("\"call_id\":\""))??.1;
    Some(call.split_once('"')?.0.to_string())
}

/// The steps the lines of a Codex session tell of, oldest line first. The first thing a tool did in a call takes the
/// place the call held, with its number, and whatever comes after it is a step of its own. A place nothing has taken
/// goes with the call's output, so nothing stays that was not done.
fn codex_steps(lines: impl Iterator<Item = CodexLine>, folder: &str) -> Trail {
    let tidy = |mut step: NewStep| {
        step.text = steps::tidy(&step.text, folder);
        step
    };
    let mut trail = Trail::default();
    let mut open: Vec<String> = Vec::new();
    for CodexLine { from, at, told } in lines {
        match told {
            Told::Opened(step) => {
                open.extend(step.id.clone());
                trail.push_as(tidy(step), at, from);
            }
            Told::Done { steps, tool } => {
                let mut steps = (from..).zip(steps.into_iter().map(tidy));
                if tool && !open.is_empty() {
                    let call = open.remove(0);
                    let first = steps.next();
                    let taken = trail.settle(&call, first.clone().map(|(_, step)| step), at);
                    if let Some((seq, step)) = first.filter(|_| !taken) {
                        trail.push_as(step, at, seq);
                    }
                }
                for (seq, step) in steps {
                    trail.push_as(step, at, seq);
                }
            }
            Told::Closed(call) => {
                if let Some(index) = open.iter().position(|open| *open == call) {
                    trail.settle(&open.remove(index), None, at);
                }
            }
            Told::Ended => {
                for call in open.drain(..) {
                    trail.settle(&call, None, at);
                }
            }
        }
    }
    trail
}

/// What the session in `path` is doing now. Paths in its steps leave out `folder`. A step's number is where its line
/// starts in the file, so it is the same at every look and higher than that of every step before it.
pub fn now(harness: Harness, path: &Path, folder: &str) -> Option<Now> {
    let written = seconds(modified(path)?);
    let mut now = Now::default();
    let mut saw_boundary = false;
    let mut reported = None;
    let mut codex: Vec<CodexLine> = Vec::new();
    let (start, text) = tail(path, NOW_BYTES);
    // A line cut off where the read starts does not parse, and is skipped.
    for (from, value) in numbered_lines(&text, start) {
        let at = line_time(&value).unwrap_or(written);
        if let Some(level) = effort::record(harness, &value, false) {
            reported = Some(level);
        }
        if ends_turn(harness, &value) { now.helpers = Default::default(); }
        now.helpers.terminal(harness, &value);
        let found = match harness {
            Harness::Claude => {
                // A helper's lines are its own turns, but their steps are the agent's work.
                if value["isSidechain"] != true {
                    match value["type"].as_str() {
                        Some("user") if effort::starts_turn(harness, &value) => {
                            reported = None;
                            now.progress = None;
                            now.steps.clear();
                            now.working = true;
                            now.turn_started = Some(at);
                        }
                        Some("user") if interrupted(&value) => { now.working = false; now.outcome = Some("cancelled"); }
                        Some("assistant") => {
                            now.working = !value["message"]["stop_reason"].as_str().is_some_and(|reason| FINISHED.contains(&reason));
                        }
                        _ => {}
                    }
                }
                steps::claude(&value)
            }
            Harness::Codex => {
                if ends_turn(Harness::Codex, &value) {
                    saw_boundary = true;
                    now.working = effort::starts_turn(harness, &value);
                    now.outcome = match value["payload"]["type"].as_str() {
                        Some("turn_aborted") => Some("cancelled"),
                        Some("task_complete") => Some("done"),
                        _ => None,
                    };
                    if now.working {
                        reported = None;
                        now.progress = None;
                        codex.clear();
                        now.turn_started = Some(at);
                    }
                }
                codex.extend(codex_line(from, &value, at));
                Vec::new()
            }
            Harness::Agy => {
                if agy_typed(&value) {
                    now.progress = None;
                    now.steps.clear();
                    now.working = true;
                    now.turn_started = Some(at);
                } else if value["type"] == "PLANNER_RESPONSE" {
                    now.working = !agy_finished(&value);
                }
                steps::agy(&value)
            }
        };
        if now.working {
            now.outcome = None;
            let progress = match harness {
                Harness::Claude => steps::claude_progress(&value),
                Harness::Codex => steps::progress(&value["payload"]["plan"]).or_else(|| steps::progress(&value["item"]["items"])),
                Harness::Agy => steps::progress(&value["entries"]),
            };
            now.progress = progress.or(now.progress);
        } else if (harness == Harness::Agy && agy_finished(&value) && value["type"] == "PLANNER_RESPONSE")
            || (harness == Harness::Claude && value["type"] == "assistant" && value["isSidechain"] != true && value["message"]["stop_reason"] == "end_turn") {
            now.outcome = Some("done");
        }
        for (seq, mut step) in (from..).zip(found) {
            step.text = steps::tidy(&step.text, folder);
            now.steps.push_as(step, at, seq);
        }
    }
    // The lines from before the steps window that tell of steps, newest first.
    let mut earlier: Vec<CodexLine> = Vec::new();
    // A long tool result can push the whole turn, including its start, out of the steps window.
    // Only a real task_started after the last finish or cancellation makes the session eligible.
    if harness == Harness::Codex && !saw_boundary && std::fs::metadata(path).ok()?.len() > NOW_BYTES {
        // Reuse the backward boundary search. Keep only small lifecycle records,
        // never the potentially large tool outputs between a spawn and its report.
        let mut lifecycle = Vec::new();
        // The steps it has too few of are collected on the way, and never the outputs between them.
        let mut missing = steps::KEPT.saturating_sub(codex_steps(codex.iter().cloned(), folder).steps().len());
        let mut collecting = missing > 0;
        let boundary = last_line(path, 0..u64::MAX, NOW_BYTES, |from, line| {
            // Walking backwards we pass the turn's context before its task_started. Stop there,
            // even if this turn has no context yet. Keep a newer context from the steps window.
            if reported.is_none() && from < start && line.len() <= STEP_LINE && line.contains("turn_context") {
                if let Ok(value) = serde_json::from_str::<Value>(line) {
                    reported = effort::record(harness, &value, false);
                }
            }
            if collecting && from < start && (line.contains("item_completed") || line.contains("custom_tool_call")) {
                let told = if line.len() > STEP_LINE {
                    codex_long_output(line).map(|call| CodexLine { from, at: written, told: Told::Closed(call) })
                } else {
                    serde_json::from_str::<Value>(line).ok().and_then(|value| codex_line(from, &value, line_time(&value).unwrap_or(written)))
                };
                // Thinking that led to something is not kept.
                let told = told.filter(|line| !matches!(&line.told, Told::Done { steps, tool: false } if steps.iter().all(|step| step.text == steps::THINKING)));
                if let Some(line) = told {
                    if let Told::Done { steps, .. } = &line.told {
                        missing = missing.saturating_sub(steps.len());
                    }
                    // The oldest step has its number from the call that held its place, so that one is needed too.
                    let call = matches!(line.told, Told::Opened(_));
                    earlier.push(line);
                    collecting = missing > 0 || !call && earlier.len() < 8 * steps::KEPT;
                }
            }
            if line.len() < 65536 && line.contains("response_item") &&
                (line.contains("function_call") || line.contains("FINAL_ANSWER") || line.contains("subagent_notification")) {
                if let Ok(row) = serde_json::from_str::<Value>(line) {
                    let p = &row["payload"];
                    let relevant = match p["type"].as_str() {
                        Some("function_call") => matches!(p["name"].as_str(),Some("spawn_agent"|"wait"|"wait_agent"|"interrupt_agent"|"followup_task"|"close_agent")),
                        Some("function_call_output") => p["output"].as_str().is_some_and(|s|s.trim_start().starts_with('{')),
                        Some("message") => true,
                        _ => false,
                    };
                    if relevant { lifecycle.push(row); }
                }
            }
            if !["task_started", "task_complete", "turn_aborted"].iter().any(|kind| line.contains(kind)) {
                return None;
            }
            let value: Value = serde_json::from_str(line).ok()?;
            ends_turn(Harness::Codex, &value).then_some(value)
        });
        now.outcome = match boundary.as_ref().and_then(|value| value["payload"]["type"].as_str()) {
            Some("turn_aborted") => Some("cancelled"),
            Some("task_complete") => Some("done"),
            _ => None,
        };
        if let Some(value) = boundary.filter(|value| value["payload"]["type"] == "task_started") {
            now.working = true;
            now.helpers = Default::default();
            for row in lifecycle.iter().rev() { now.helpers.terminal(harness, row); }
            now.turn_started = Some(value["timestamp"].as_str().and_then(steps::unix_time).unwrap_or(written));
        }
    }
    if harness == Harness::Codex {
        now.steps = codex_steps(earlier.into_iter().rev().chain(codex), folder);
    }
    now.effort = reported.flatten();
    Some(now)
}

/// When a line of a session was written, as it says itself.
fn line_time(value: &Value) -> Option<i64> {
    [&value["timestamp"], &value["created_at"]].into_iter().find_map(Value::as_str).and_then(steps::unix_time)
}

/// The Claude Code session started in `folder` whose end mentions `needle`, such as the ID of a
/// tool call under way, among those written in the last two minutes. One a program started counts.
/// For Gemini, whose calls name their conversation, `needle` is that conversation, if it started in `folder`.
pub fn holding(homes: &Homes, harness: Harness, folder: &str, needle: &str) -> Option<(String, PathBuf)> {
    if harness == Harness::Agy {
        let home = homes.agy.as_deref()?;
        let started_here = agy_conversations(home, folder).into_iter().any(|conversation| conversation.id == needle);
        let path = agy_transcript(home, needle)?;
        return started_here.then(|| (needle.to_string(), path));
    }
    if harness != Harness::Claude {
        return None;
    }
    let entries = std::fs::read_dir(claude_folder(homes.claude.as_deref()?, folder)).ok()?;
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "jsonl"))
        .filter(|path| modified(path).is_some_and(|at| SystemTime::now().duration_since(at).is_ok_and(|age| age < LIVE_FOR)))
        .filter(|path| holds(path, needle))
        .find_map(|path| {
            let id = path.file_stem()?.to_string_lossy().into_owned();
            crate::harness::valid_session_id(&id).then_some((id, path))
        })
}

/// Whether the end of a session file mentions `needle`, such as the ID of a tool call under way.
pub fn holds(path: &Path, needle: &str) -> bool {
    !needle.is_empty() && tail(path, NOW_BYTES).1.windows(needle.len()).any(|window| window == needle.as_bytes())
}

/// The note Claude Code writes when the user stops the agent mid-turn.
fn interrupted(value: &Value) -> bool {
    let content = &value["message"]["content"];
    let texts: Vec<&str> = match content {
        Value::String(text) => vec![text.as_str()],
        Value::Array(parts) => parts.iter().filter_map(|part| part["text"].as_str()).collect(),
        _ => Vec::new(),
    };
    texts.iter().any(|text| text.trim_start().starts_with("[Request interrupted"))
}

/// The file that holds a session, if it is on this machine.
pub fn locate(homes: &Homes, harness: Harness, folder: &str, id: &str) -> Option<PathBuf> {
    if !crate::harness::valid_session_id(id) {
        return None;
    }
    match harness {
        Harness::Claude => {
            let path = claude_folder(homes.claude.as_deref()?, folder).join(format!("{id}.jsonl"));
            path.is_file().then_some(path)
        }
        Harness::Codex => {
            let ending = format!("{id}.jsonl");
            codex_paths(homes.codex.as_deref()?)
                .into_iter()
                .filter(|path| path.file_name().is_some_and(|name| name.to_string_lossy().ends_with(&ending)))
                .max_by_key(|path| modified(path))
        }
        Harness::Agy => agy_transcript(homes.agy.as_deref()?, id),
    }
}

/// The file that holds a session, by its ID alone, for one whose project is known already. Claude Code keeps a session
/// under the folder it ran in, which for a card's agent is a worktree.
pub(crate) fn locate_anywhere(homes: &Homes, harness: Harness, id: &str) -> Option<PathBuf> {
    if harness != Harness::Claude {
        return locate(homes, harness, "", id);
    }
    if !crate::harness::valid_session_id(id) {
        return None;
    }
    let folders = std::fs::read_dir(homes.claude.as_deref()?.join("projects")).ok()?;
    folders.flatten().map(|folder| folder.path().join(format!("{id}.jsonl"))).filter(|path| path.is_file()).max_by_key(|path| modified(path))
}

/// One session the user started in `folder`, by its ID, however long ago, with its file: as [`list_as`] gives it.
/// `None` for a session started in another folder, as for one there is not.
pub(crate) fn one(homes: &Homes, harness: Harness, folder: &str, id: &str, hide: Hide<'_>) -> Option<(Found, PathBuf)> {
    match harness {
        Harness::Claude => {
            let path = locate(homes, harness, folder, id)?;
            let open = claude_open(homes.claude.as_deref()?, folder, &running);
            Some((claude_found(&path, modified(&path)?, open.as_ref(), hide)?, path))
        }
        Harness::Codex => {
            let path = locate(homes, harness, folder, id)?;
            let at = codex_written(&path, &std::fs::metadata(&path).ok()?)?;
            let found = codex_found(&path, at, folder, &codex_names(homes.codex.as_deref()?), hide)?;
            // The end of another session's ID names no session.
            (found.id == id).then_some((found, path))
        }
        Harness::Agy => {
            let home = homes.agy.as_deref()?;
            let conversation = agy_conversations(home, folder).into_iter().find(|conversation| conversation.id == id)?;
            agy_found(home, &conversation, hide)
        }
    }
}

/// When the first line of a session that says when it was written was, and when the session was last written to.
pub(crate) fn times(harness: Harness, path: &Path) -> (Option<i64>, Option<i64>) {
    let began = lines(&head(path, HEAD)).find_map(|value| line_time(&value));
    let written = std::fs::metadata(path).ok().and_then(|meta| if harness == Harness::Codex { codex_written(path, &meta) } else { meta.modified().ok() });
    (began, written.map(seconds))
}

/// One line of a session that says something or tells of what the agent did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    /// The byte the line starts at in its file, which is the entry's number.
    pub(crate) from: u64,
    /// When the line was written, as it says itself.
    pub(crate) at: Option<i64>,
    /// When what the agent did began. Codex writes that down once it is done, and says when it started.
    pub(crate) began: Option<i64>,
    /// What was said in it, whole, and whether the user said it.
    pub(crate) said: Option<(bool, String)>,
    /// What the agent did, in the order it did it, each as its program words it: neither shortened nor hidden yet.
    pub(crate) steps: Vec<NewStep>,
}

/// Why a look back through a session ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Back {
    /// Whoever asked has enough.
    Enough,
    /// It came to the start of the file.
    Start,
    /// It read as much as it may. The next look goes on before this byte.
    Limit(u64),
}

/// Goes back through a session, the newest entry first, from the line before byte `before` or from the end, for as long
/// as `each` asks for more. It reads `limit` bytes at most, `block` at a time, so a file of any size is quick to ask. A
/// line longer than that is passed over.
pub(crate) fn back(harness: Harness, path: &Path, before: Option<u64>, limit: u64, block: u64, mut each: impl FnMut(Entry) -> bool) -> Result<Back> {
    let length = File::open(path)?.metadata()?.len();
    let end = before.unwrap_or(length).min(length);
    let floor = end.saturating_sub(limit);
    let mut oldest = end;
    let enough = last_line(path, floor..end, block, |from, line| {
        oldest = from;
        let entry = entry(harness, from, &serde_json::from_str(line).ok()?)?;
        (!each(entry)).then_some(())
    });
    Ok(match enough {
        Some(()) => Back::Enough,
        None if floor == 0 => Back::Start,
        None => Back::Limit(if oldest < end { oldest } else { floor }),
    })
}

/// The entry with this number, if a line that is one starts there and is no longer than `limit` bytes.
pub(crate) fn entry_at(harness: Harness, path: &Path, from: u64, limit: u64) -> Option<Entry> {
    let mut file = File::open(path).ok()?;
    if from > 0 {
        let mut before = [0];
        file.seek(SeekFrom::Start(from - 1)).ok()?;
        file.read_exact(&mut before).ok()?;
        if before != *b"\n" {
            return None;
        }
    }
    let mut line = Vec::new();
    BufReader::new(file.take(limit)).read_until(b'\n', &mut line).ok()?;
    entry(harness, from, &serde_json::from_slice(&line).ok()?)
}

fn entry(harness: Harness, from: u64, value: &Value) -> Option<Entry> {
    // A helper agent's lines are that helper's own conversation, and its steps are too.
    if value["isSidechain"] == true {
        return None;
    }
    let mut said: Option<(bool, String)> = None;
    for (from_user, text) in said_whole(harness, value).into_iter().filter(|(_, text)| !text.trim().is_empty()) {
        match &mut said {
            Some((_, words)) => {
                words.push('\n');
                words.push_str(&text);
            }
            None => said = Some((from_user, text)),
        }
    }
    let mut steps = match harness {
        Harness::Claude => steps::claude(value),
        Harness::Codex => steps::codex(value),
        Harness::Agy => steps::agy(value),
    };
    steps.retain(|step| step.text != steps::THINKING);
    if said.is_none() && steps.is_empty() {
        return None;
    }
    let at = line_time(value);
    let began = value["payload"]["started_at_ms"].as_i64().map(|started| started / 1000).or(at);
    Some(Entry { from, at, began, said, steps })
}

/// What the user and the Project Agent said in a session, from byte `from` on.
pub fn read(harness: Harness, path: &Path, from: u64) -> Result<Transcript> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(from))?;
    let mut reader = BufReader::new(file);
    let mut transcript = Transcript { end: from, ..Transcript::default() };
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line)?;
        if read == 0 || line.last() != Some(&b'\n') {
            break;
        }
        transcript.end += read as u64;
        if let Ok(value) = serde_json::from_slice::<Value>(&line) {
            if effort::starts_turn(harness, &value) {
                transcript.reported_effort = Some(None);
            } else if let Some(level) = effort::record(harness, &value, false) {
                transcript.reported_effort = Some(level);
            }
            transcript.messages.extend(said(harness, &value));
        }
    }
    Ok(transcript)
}

/// Opens a session in a terminal window on this machine, in its project folder. Without `own_settings` Claude Code leaves
/// out what the project brings, which the owner hasn't trusted.
/// Returns the window's process when its end can be followed.
pub fn open_in_terminal(harness: Harness, folder: &str, id: &str, own_settings: bool) -> Result<Option<std::process::Child>> {
    if !crate::harness::valid_session_id(id) {
        return Err(anyhow!("the session ID has an unexpected format"));
    }
    if !Path::new(folder).is_dir() {
        return Err(anyhow!("the project folder {folder} does not exist"));
    }
    let command = match harness {
        Harness::Claude if !own_settings => format!("claude --resume {id} --setting-sources user"),
        Harness::Claude => format!("claude --resume {id}"),
        Harness::Codex => format!("codex resume {id}"),
        Harness::Agy => format!("agy --conversation {id}"),
    };
    open_window(folder, &command)
}

#[cfg(windows)]
fn open_window(folder: &str, command: &str) -> Result<Option<std::process::Child>> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // A child started from here would be handed the Bridge Service's own output
    // handles and show nothing in a window of its own. `start` opens a proper
    // console window, and `/wait` keeps this hidden process alive until that
    // window closes, which is how its end is followed. The session ID was
    // checked, so nothing in the line can run as a command of its own. If the
    // harness cannot start, the window stays open to say why.
    // `cmd` looks in the folder it is in before the `PATH`, so a program in the project named as the harness would run
    // in its place. The setting stops that, for the inner one too, and both are named by their whole path.
    let cmd = crate::setup::system32("cmd.exe");
    let child = std::process::Command::new(&cmd)
        .raw_arg(format!("/c start \"UniMatrix\" /wait \"{}\" /c \"{command} || pause\"", cmd.display()))
        .current_dir(folder)
        .env("NoDefaultCurrentDirectoryInExePath", "1")
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|error| anyhow!("could not open a terminal: {error}"))?;
    Ok(Some(child))
}

#[cfg(target_os = "macos")]
fn open_window(folder: &str, command: &str) -> Result<Option<std::process::Child>> {
    // Terminal runs the line in a shell, so the folder is quoted for one; the
    // whole line then sits in an AppleScript string.
    let quoted = format!("'{}'", folder.replace('\'', "'\\''"));
    let line = format!("cd {quoted} && {command}").replace('\\', "\\\\").replace('"', "\\\"");
    std::process::Command::new("osascript")
        .args(["-e", &format!("tell application \"Terminal\" to do script \"{line}\""), "-e", "tell application \"Terminal\" to activate"])
        .spawn()
        .map_err(|error| anyhow!("could not open Terminal: {error}"))?;
    // Terminal owns the window, so when it closes cannot be followed.
    Ok(None)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn open_window(folder: &str, command: &str) -> Result<Option<std::process::Child>> {
    Err(anyhow!("Open a terminal in {folder} and run: {command}"))
}

// ----- reading what was said ---------------------------------------------------

/// What a line of a session says, whole, each with whether the user said it.
fn said_whole(harness: Harness, value: &Value) -> Vec<(bool, String)> {
    match harness {
        Harness::Claude => claude_said(value),
        Harness::Codex => codex_said(value),
        Harness::Agy => agy_said(value),
    }
}

fn said(harness: Harness, value: &Value) -> Vec<SessionMessage> {
    said_whole(harness, value)
        .into_iter()
        .filter_map(|(from_user, text)| {
            let text = cut(&text, MAX_MESSAGE_CHARS);
            (!text.is_empty()).then_some(SessionMessage { from_user, text })
        })
        .collect()
}

/// Commands, their output and the notes a harness adds are not what the user said.
fn typed_by_user(text: &str) -> bool {
    let text = text.trim();
    !text.is_empty() && !text.starts_with('<') && !text.starts_with("[Request interrupted")
}

fn claude_said(value: &Value) -> Vec<(bool, String)> {
    // Lines from a helper agent belong to that helper's own conversation. The summary Claude Code writes of a long
    // session when it runs out of room is its own, though it is written down as something typed.
    if value["isSidechain"] == true || value["isCompactSummary"] == true {
        return Vec::new();
    }
    let content = &value["message"]["content"];
    match value["type"].as_str() {
        Some("user") if value["isMeta"] != true && value["toolUseResult"].is_null() => {
            let text = match content {
                Value::String(text) => text.clone(),
                Value::Array(parts) => parts
                    .iter()
                    .filter(|part| part["type"] == "text")
                    .filter_map(|part| part["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => String::new(),
            };
            if typed_by_user(&text) { vec![(true, text)] } else { Vec::new() }
        }
        // Typed while the agent worked: Claude Code hands it over mid-turn and keeps it only here.
        Some("attachment") => {
            let attachment = &value["attachment"];
            let typed = attachment["type"] == "queued_command" && attachment["origin"]["kind"] == "human";
            match attachment["prompt"].as_str() {
                Some(text) if typed && typed_by_user(text) => vec![(true, text.to_string())],
                _ => Vec::new(),
            }
        }
        Some("assistant") => {
            // With thinking shown as updates, a thinking block that has text is a line the user
            // reads in the terminal. Otherwise thinking is the agent's own, and stays out.
            let updates = value["thinkingDisplay"] == "updates";
            content
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|part| match part["type"].as_str() {
                    Some("text") => part["text"].as_str(),
                    Some("thinking") if updates => part["thinking"].as_str(),
                    _ => None,
                })
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(|text| (false, text.to_string()))
                .collect()
        }
        _ => Vec::new(),
    }
}

fn codex_said(value: &Value) -> Vec<(bool, String)> {
    let item = &value["payload"];
    if value["type"] != "response_item" || item["type"] != "message" {
        return Vec::new();
    }
    let (from_user, kind) = match item["role"].as_str() {
        Some("user") => (true, "input_text"),
        Some("assistant") => (false, "output_text"),
        _ => return Vec::new(),
    };
    item["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|part| part["type"] == kind)
        .filter_map(|part| part["text"].as_str())
        .filter(|text| !from_user || typed_by_user(text))
        .map(|text| (from_user, text.to_string()))
        .collect()
}

/// What the user typed and what Gemini answered, from its transcript. What the user typed is wrapped in
/// `<USER_REQUEST>`, with notes of its own after it; notes of the system's are not the user's.
fn agy_said(value: &Value) -> Vec<(bool, String)> {
    let content = value["content"].as_str().unwrap_or_default();
    if agy_typed(value) {
        let typed = match content.split_once("<USER_REQUEST>") {
            Some((_, rest)) => rest.split("</USER_REQUEST>").next().unwrap_or_default(),
            None => content,
        };
        return if typed_by_user(typed) { vec![(true, typed.trim().to_string())] } else { Vec::new() };
    }
    if value["type"] == "PLANNER_RESPONSE" && !content.trim().is_empty() {
        return vec![(false, content.trim().to_string())];
    }
    Vec::new()
}

// ----- finding sessions ----------------------------------------------------------

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|meta| meta.modified()).ok()
}

fn seconds(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_secs() as i64).unwrap_or(0)
}

fn found(id: String, title: String, at: SystemTime) -> Found {
    let live = SystemTime::now().duration_since(at).is_ok_and(|age| age < LIVE_FOR);
    Found { id, title: cut(&title.replace(['\r', '\n'], " "), 120), updated_at: seconds(at), live, busy: None }
}

/// What Claude Code notes of a session in a terminal, whether or not its process still runs.
struct ClaudeRecord {
    pid: u32,
    /// When the process started, where Claude Code noted it.
    start: Option<String>,
    session: String,
    cwd: String,
    /// Whether its agent is working or waits on its user.
    busy: bool,
}

/// The records Claude Code keeps of its running sessions, each in `<home>/sessions/<pid>.json`, those of terminals only.
/// `None` when there are no records at all, as with a Claude Code from before them.
fn claude_records(home: &Path) -> Option<Vec<ClaudeRecord>> {
    let entries = std::fs::read_dir(home.join("sessions")).ok()?;
    let mut records = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("json") {
            continue;
        }
        let Some(record) = std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()) else {
            continue;
        };
        let (Some(pid), Some(session), Some(cwd)) = (record["pid"].as_u64(), record["sessionId"].as_str(), record["cwd"].as_str()) else {
            continue;
        };
        // The Bridge Service's own runs report themselves as the SDK, and background jobs are not a terminal.
        let a_program = record["entrypoint"].as_str().is_some_and(|entry| entry.starts_with("sdk"));
        let in_background = record["kind"].as_str().is_some_and(|kind| kind != "interactive");
        if a_program || in_background || !crate::harness::valid_session_id(session) {
            continue;
        }
        let waiting = record["waitingFor"].as_str().is_some_and(|what| !what.is_empty());
        records.push(ClaudeRecord {
            pid: u32::try_from(pid).unwrap_or(0),
            start: record["procStartFt"].as_str().or(record["procStart"].as_str()).map(str::to_string),
            session: session.to_string(),
            cwd: cwd.to_string(),
            busy: record["status"] == "busy" || waiting,
        });
    }
    Some(records)
}

/// The Claude Code sessions open in `folder` now, by ID, each with whether its agent is in use there.
/// Claude Code decides itself whether a session is held the same way: the process is running and is the
/// one that wrote the record. Only the processes of records of this folder are asked about.
fn claude_open_in(records: &[ClaudeRecord], folder: &str, running: &dyn Fn(u32, Option<&str>) -> bool) -> HashMap<String, bool> {
    let mut open = HashMap::new();
    for record in records.iter().filter(|record| same_folder(&record.cwd, folder)) {
        if running(record.pid, record.start.as_deref()) {
            *open.entry(record.session.clone()).or_insert(false) |= record.busy;
        }
    }
    open
}

/// The same, with the records read for it. `None` when there are none at all.
fn claude_open(home: &Path, folder: &str, running: &dyn Fn(u32, Option<&str>) -> bool) -> Option<HashMap<String, bool>> {
    Some(claude_open_in(&claude_records(home)?, folder, running))
}

/// Whether process `pid` is running and, where Claude Code noted when it started, is still that process
/// rather than a later one given the same number.
fn running(pid: u32, start: Option<&str>) -> bool {
    pid != 0 && process::running(pid, start)
}

#[cfg(target_os = "linux")]
mod process {
    /// The process's start, in clock ticks since boot: the 22nd field of `/proc/<pid>/stat`, counted
    /// after the name, which may itself hold spaces and brackets.
    pub fn start(pid: u32) -> Option<String> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let after_name = &stat[stat.rfind(')')? + 2..];
        after_name.split(' ').nth(19).map(str::to_string)
    }

    pub fn running(pid: u32, start: Option<&str>) -> bool {
        match (self::start(pid), start) {
            (None, _) => false,
            (Some(now), Some(noted)) => now == noted,
            (Some(_), None) => true,
        }
    }
}

#[cfg(windows)]
mod process {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME},
        System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };

    /// When the process started, as a FILETIME: 100-nanosecond steps since 1601.
    pub fn start(pid: u32) -> Option<u64> {
        // SAFETY: the handle is checked before use and closed after, and the times are written into locals.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return None;
            }
            let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
            let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
            let read = GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user);
            CloseHandle(handle);
            (read != 0).then(|| (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
        }
    }

    pub fn running(pid: u32, start: Option<&str>) -> bool {
        let Some(now) = self::start(pid) else { return false };
        let Some(noted) = start.and_then(|text| text.trim().parse::<u64>().ok()) else { return true };
        // Claude Code notes a FILETIME; a start in milliseconds, since 1601 or since 1970, is the same moment.
        const FROM_1601_TO_1970: u64 = 116_444_736_000_000_000;
        noted == now || noted == now / 10_000 || Some(noted) == now.checked_sub(FROM_1601_TO_1970).map(|since_1970| since_1970 / 10_000)
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
mod process {
    /// A Mac has no `/proc`, so the start is not compared: a running process with that number counts.
    pub fn running(pid: u32, _start: Option<&str>) -> bool {
        let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
        // SAFETY: signal 0 only asks whether the process exists; nothing is sent.
        unsafe { libc::kill(pid, 0) == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) }
    }
}

/// Claude Code keeps a folder's sessions in a folder named after it, with every
/// character other than a letter or digit turned into a dash.
fn claude_folder(home: &Path, folder: &str) -> PathBuf {
    let name: String = folder
        .trim_end_matches(['\\', '/'])
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    home.join("projects").join(name)
}

fn list_claude(home: &Path, folder: &str, hide: Hide<'_>) -> Vec<(Found, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(claude_folder(home, folder)) else {
        return Vec::new();
    };
    let mut files: Vec<(PathBuf, SystemTime)> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "jsonl"))
        .filter_map(|path| Some((modified(&path)?, path)))
        .filter(|(at, _)| SystemTime::now().duration_since(*at).is_ok_and(|age| age < RECENT))
        .map(|(at, path)| (path, at))
        .collect();
    files.sort_by(|a, b| b.1.cmp(&a.1));
    let open = claude_open(home, folder, &running);
    files.into_iter().filter_map(|(path, at)| Some((claude_found(&path, at, open.as_ref(), hide)?, path))).take(MAX_LISTED).collect()
}

/// The Claude Code session in `path`, last written `at`. `open` is what [`claude_open`] says of its folder.
fn claude_found(path: &Path, at: SystemTime, open: Option<&HashMap<String, bool>>, hide: Hide<'_>) -> Option<Found> {
    let id = path.file_stem()?.to_string_lossy().into_owned();
    if !crate::harness::valid_session_id(&id) {
        return None;
    }
    let mut session = found(id, hide(&claude_title(path)?), at);
    if let Some(open) = open {
        session.busy = open.get(&session.id).copied();
        session.live = session.busy.is_some();
    }
    Some(session)
}

/// The Claude Code sessions open in `folder` now, by what [`claude_records`] gave.
fn live_claude(home: &Path, records: Option<&[ClaudeRecord]>, folder: &str, running: &dyn Fn(u32, Option<&str>) -> bool) -> Vec<(Found, PathBuf)> {
    if let Some(records) = records {
        let place = claude_folder(home, folder);
        return claude_open_in(records, folder, running)
            .into_iter()
            .filter_map(|(id, busy)| {
                let path = place.join(format!("{id}.jsonl"));
                let at = modified(&path)?;
                let title = claude_title(&path)?;
                Some((Found { live: true, busy: Some(busy), ..found(id, title, at) }, path))
            })
            .collect();
    }
    let Ok(entries) = std::fs::read_dir(claude_folder(home, folder)) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "jsonl"))
        .filter_map(|path| Some((modified(&path)?, path)))
        .filter(|(at, _)| SystemTime::now().duration_since(*at).is_ok_and(|age| age < LIVE_FOR))
        .filter_map(|(at, path)| {
            let id = path.file_stem()?.to_string_lossy().into_owned();
            if !crate::harness::valid_session_id(&id) {
                return None;
            }
            let title = claude_title(&path)?;
            Some((found(id, title, at), path))
        })
        .collect()
}

/// The title Claude Code gave a session, or else the first thing the user typed.
/// `None` for a session the user never typed into, or one a program started.
fn claude_title(path: &Path) -> Option<String> {
    let mut first_prompt = None;
    for value in lines(&head(path, HEAD)) {
        // `claude -p`, as the Bridge Service and scripts use it, reports itself as the SDK.
        if value["entrypoint"].as_str().is_some_and(|entry| entry.starts_with("sdk")) {
            return None;
        }
        if let Some((_, text)) = claude_said(&value).into_iter().find(|(from_user, _)| *from_user) {
            first_prompt = Some(text);
            break;
        }
    }
    let named = lines(&tail(path, 256 * 1024).1).rev().find_map(|value| match value["type"].as_str() {
        Some("ai-title") => value["aiTitle"].as_str().map(str::to_string),
        Some("summary") => value["summary"].as_str().map(str::to_string),
        _ => None,
    });
    let first_prompt = first_prompt?;
    Some(named.filter(|title| !title.trim().is_empty()).unwrap_or(first_prompt))
}

/// Read backwards, keeping the part of a line split across blocks. A tool result alone can
/// span several blocks. The caller decides which JSON records matter, newest first, each
/// given with where its line starts in the file. Only `within` is read. Where that starts past the
/// start of the file it is a floor: the line there may be cut, and is not given.
fn last_line<T>(path: &Path, within: Range<u64>, block: u64, mut find: impl FnMut(u64, &str) -> Option<T>) -> Option<T> {
    let mut file = File::open(path).ok()?;
    let floor = within.start;
    let mut end = file.metadata().ok()?.len().min(within.end);
    let mut bytes = vec![0; block.min(end.saturating_sub(floor)) as usize];
    let mut suffix = Vec::new();
    while end > floor {
        let size = (end - floor).min(block);
        end -= size;
        file.seek(SeekFrom::Start(end)).ok()?;
        file.read_exact(&mut bytes[..size as usize]).ok()?;
        let mut parts = bytes[..size as usize].rsplit(|byte| *byte == b'\n').peekable();
        // Where the part before the last one ends, at the line break between the two.
        let mut break_at = size;
        while let Some(part) = parts.next() {
            let from = end + break_at - part.len() as u64;
            break_at = (break_at - part.len() as u64).saturating_sub(1);
            // Accumulate a split line backwards so even a multi-megabyte line is copied only once.
            if end != 0 && parts.peek().is_none() {
                suffix.extend(part.iter().rev().copied());
                break;
            }
            let line = if suffix.is_empty() {
                part
            } else {
                suffix.extend(part.iter().rev().copied());
                suffix.reverse();
                &suffix
            };
            if let Some(result) = std::str::from_utf8(line).ok().and_then(|line| find(from, line)) {
                return Some(result);
            }
            suffix.clear();
        }
    }
    None
}

/// Windows can keep reporting the write time from when Codex opened the file. The length
/// still changes on append. Cache just the time, so polling several projects every two
/// seconds does not read the end of every old transcript on each pass.
fn codex_written(path: &Path, meta: &std::fs::Metadata) -> Option<SystemTime> {
    let modified = meta.modified().ok()?;
    if !cfg!(any(windows, test)) || modified.elapsed().is_ok_and(|age| age < Duration::from_secs(1)) {
        return Some(modified);
    }
    type Times = HashMap<PathBuf, (u64, SystemTime, SystemTime)>;
    static TIMES: LazyLock<Mutex<Times>> = LazyLock::new(Mutex::default);
    if let Some(&(length, at, written)) = TIMES.lock().ok()?.get(path) {
        if length == meta.len() && at == modified {
            return Some(written);
        }
    }
    let written = last_line(path, 0..u64::MAX, 8192, |_, line| {
        let value: Value = serde_json::from_str(line).ok()?;
        let timestamp = steps::unix_time(value["timestamp"].as_str()?)?;
        UNIX_EPOCH.checked_add(Duration::from_secs(timestamp.try_into().ok()?))
    })
    .filter(|at| *at <= SystemTime::now() && *at > modified)
    .unwrap_or(modified);
    TIMES.lock().ok()?.insert(path.to_path_buf(), (meta.len(), modified, written));
    Some(written)
}

/// Every Codex session file there is. The folders' own listing tells files from folders, so no file is opened for it. Only
/// a link is followed, to see whether it leads to a folder.
fn codex_paths(home: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut folders = vec![home.join("sessions")];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_folder = match entry.file_type() {
                Ok(kind) if !kind.is_symlink() => kind.is_dir(),
                _ => path.is_dir(),
            };
            if is_folder {
                folders.push(path);
            } else if path.extension().is_some_and(|extension| extension == "jsonl") {
                files.push(path);
            }
        }
    }
    files
}

/// Every Codex session file, with when it was last written. With `since`, only
/// those written after it.
fn codex_files(home: &Path, since: Option<SystemTime>) -> Vec<(PathBuf, SystemTime)> {
    codex_paths(home)
        .into_iter()
        .filter_map(|path| {
            let meta = std::fs::metadata(&path).ok()?;
            let written = if since.is_some() { codex_written(&path, &meta) } else { meta.modified().ok() };
            let at = written.filter(|at| since.is_none_or(|since| *at >= since))?;
            Some((path, at))
        })
        .collect()
}

/// The Codex files a look found and when each was last written, for the next look. Codex keeps every session it ever had,
/// so an old file is asked again only every [`CODEX_ALL_EVERY`]. Empty, it knows no file, and the look asks them all.
#[derive(Default)]
pub(crate) struct CodexFiles {
    written: HashMap<PathBuf, SystemTime>,
    /// When every file was last asked.
    all_at: Option<SystemTime>,
}

impl CodexFiles {
    /// The files written in the last [`LIVE_FOR`] before `now`, with when. The folders are listed each time, so a new file
    /// is found at once, in whichever folder. When one was written is always asked of the file itself: on Windows the
    /// listing can be out of date for a file that is still open.
    fn live(&mut self, home: &Path, now: SystemTime) -> Vec<(PathBuf, SystemTime)> {
        let older = |at: SystemTime, than: Duration| now.duration_since(at).is_ok_and(|age| age > than);
        // A clock that was put back asks them all too.
        let all = self.all_at.is_none_or(|at| now.duration_since(at).map_or(true, |age| age >= CODEX_ALL_EVERY));
        if all {
            self.all_at = Some(now);
        }
        // What is not carried over is gone, and forgotten.
        let mut known = std::mem::take(&mut self.written);
        let mut live = Vec::new();
        for path in codex_paths(home) {
            let old = known.remove(&path).filter(|at| !all && older(*at, CODEX_WATCHED));
            let Some(at) = old.or_else(|| codex_written(&path, &std::fs::metadata(&path).ok()?)) else { continue };
            if !older(at, LIVE_FOR) {
                live.push((path.clone(), at));
            }
            self.written.insert(path, at);
        }
        live
    }
}

fn same_folder(a: &str, b: &str) -> bool {
    let tidy = |path: &str| {
        let path = path.strip_prefix(r"\\?\").unwrap_or(path).trim_end_matches(['\\', '/']).replace('\\', "/");
        if cfg!(windows) { path.to_lowercase() } else { path }
    };
    tidy(a) == tidy(b)
}

/// Codex names its sessions in an index, where the latest name wins.
fn codex_names(home: &Path) -> HashMap<String, String> {
    std::fs::read_to_string(home.join("session_index.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|entry| Some((entry["id"].as_str()?.to_string(), entry["thread_name"].as_str()?.to_string())))
        .filter(|(_, name)| !name.trim().is_empty())
        .collect()
}

/// The ID of the Codex session in `path` and the folder it was started in, if the user started it.
fn codex_session(path: &Path) -> Option<(String, String)> {
    let meta = first_line(path)?;
    let session = &meta["payload"];
    let (id, cwd) = (session["id"].as_str()?, session["cwd"].as_str()?);
    // `codex exec` runs, the Bridge Service's among them, and helper agents are not sessions to pick up.
    let started_by_a_program = session["originator"] == "codex_exec" || session["source"].is_object();
    if meta["type"] != "session_meta" || started_by_a_program || !crate::harness::valid_session_id(id) {
        return None;
    }
    Some((id.to_string(), cwd.to_string()))
}

fn list_codex(home: &Path, folder: &str, hide: Hide<'_>) -> Vec<(Found, PathBuf)> {
    let since = SystemTime::now().checked_sub(RECENT);
    let mut files = codex_files(home, since);
    files.sort_by(|a, b| b.1.cmp(&a.1));
    let names = codex_names(home);
    files.into_iter().filter_map(|(path, at)| Some((codex_found(&path, at, folder, &names, hide)?, path))).take(MAX_LISTED).collect()
}

/// The Codex session in `path`, last written `at`, if the user started it in `folder`: by its name, or else by the first
/// thing they typed. That is near the start, so a long session is not read whole for it: one with nothing typed in that
/// part is untitled. `None` for a session nothing was typed in.
fn codex_found(path: &Path, at: SystemTime, folder: &str, names: &HashMap<String, String>, hide: Hide<'_>) -> Option<Found> {
    let (id, _) = codex_session(path).filter(|(_, cwd)| same_folder(cwd, folder))?;
    let title = match names.get(&id) {
        Some(name) => name.clone(),
        None => {
            let start = head(path, HEAD);
            let typed = lines(&start).flat_map(|value| codex_said(&value)).find(|(from_user, _)| *from_user).map(|(_, text)| text);
            let longer = || std::fs::metadata(path).is_ok_and(|meta| meta.len() > HEAD);
            typed.or_else(|| longer().then(|| UNTITLED.to_string()))?
        }
    };
    Some(found(id, hide(&title), at))
}

/// The Codex sessions open in a terminal now, in whichever folder, each with that folder.
fn live_codex(home: &Path, files: &mut CodexFiles, now: SystemTime) -> Vec<(String, Found, PathBuf)> {
    let files = files.live(home, now);
    if files.is_empty() {
        return Vec::new();
    }
    let names = codex_names(home);
    files
        .into_iter()
        .filter_map(|(path, at)| {
            let (id, cwd) = codex_session(&path)?;
            // The first thing typed is near the start, so a long session is not read whole for it.
            let title = match names.get(&id) {
                Some(name) => name.clone(),
                None => lines(&head(&path, HEAD)).flat_map(|value| codex_said(&value)).find(|(from_user, _)| *from_user)?.1,
            };
            Some((cwd, found(id, title, at), path))
        })
        .collect()
}

/// A conversation Gemini lists in its database.
#[derive(Debug)]
struct AgyConversation {
    id: String,
    title: String,
    /// The folders it was started in.
    folders: Vec<String>,
    /// Whether it says the conversation is running a turn now.
    running: bool,
}

impl AgyConversation {
    fn started_in(&self, folder: &str) -> bool {
        self.folders.iter().any(|path| same_folder(path, folder))
    }
}

/// Gemini's top-level conversations started in `folder`.
fn agy_conversations(home: &Path, folder: &str) -> Vec<AgyConversation> {
    all_agy_conversations(home).into_iter().filter(|conversation| conversation.started_in(folder)).collect()
}

/// Gemini's top-level conversations, from the database it keeps of them. Its IDE's
/// conversations are kept there too, and helper agents' have a parent; neither is a terminal's.
fn all_agy_conversations(home: &Path) -> Vec<AgyConversation> {
    let read = || -> rusqlite::Result<Vec<(String, String, String, String)>> {
        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let db = rusqlite::Connection::open_with_flags(home.join("conversation_summaries.db"), flags)?;
        db.busy_timeout(Duration::from_secs(1))?;
        let mut statement = db.prepare(
            "SELECT conversation_id, title, workspace_uris, status FROM conversation_summaries \
             WHERE app_data_dir = 'antigravity-cli' AND parent_conversation_id = ''",
        )?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))?;
        rows.collect()
    };
    let rows = read().unwrap_or_else(|error| {
        tracing::debug!("could not read Gemini's conversations: {error}");
        Vec::new()
    });
    rows.into_iter()
        .filter(|(id, _, _, _)| crate::harness::valid_session_id(id))
        .map(|(id, title, workspaces, status)| {
            let folders = serde_json::from_str::<Vec<String>>(&workspaces).unwrap_or_default().iter().filter_map(|uri| file_uri_path(uri)).collect();
            AgyConversation { id, title, folders, running: status.contains("RUNNING") }
        })
        .collect()
}

/// The path a `file:///D:/My%20App` address names.
fn file_uri_path(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let bytes = rest.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = |offset: usize| bytes.get(at + offset).and_then(|byte| (*byte as char).to_digit(16));
        match (bytes[at], hex(1), hex(2)) {
            (b'%', Some(high), Some(low)) => {
                decoded.push((high * 16 + low) as u8);
                at += 3;
            }
            (byte, _, _) => {
                decoded.push(byte);
                at += 1;
            }
        }
    }
    let path = String::from_utf8(decoded).ok()?;
    // `/D:/x` on Windows is `D:/x`.
    let drive = path.len() >= 3 && path.as_bytes()[0] == b'/' && path.as_bytes()[2] == b':' && path.as_bytes()[1].is_ascii_alphabetic();
    Some(if drive { path[1..].to_string() } else { path })
}

/// The transcript Gemini keeps of a conversation, if it is on this machine.
fn agy_transcript(home: &Path, id: &str) -> Option<PathBuf> {
    if !crate::harness::valid_session_id(id) {
        return None;
    }
    let path = home.join("brain").join(id).join(".system_generated").join("logs").join("transcript.jsonl");
    path.is_file().then_some(path)
}

/// Its title, or else the first thing the user typed. `None` for a conversation the user never typed into.
fn agy_title(conversation: &AgyConversation, path: &Path) -> Option<String> {
    let typed = lines(&head(path, HEAD)).flat_map(|value| agy_said(&value)).find(|(from_user, _)| *from_user)?.1;
    Some(Some(conversation.title.clone()).filter(|title| !title.trim().is_empty()).unwrap_or(typed))
}

fn list_agy(home: &Path, folder: &str, hide: Hide<'_>) -> Vec<(Found, PathBuf)> {
    let recent = |path: &Path| modified(path).is_some_and(|at| SystemTime::now().duration_since(at).is_ok_and(|age| age < RECENT));
    agy_conversations(home, folder)
        .into_iter()
        .filter(|conversation| agy_transcript(home, &conversation.id).is_some_and(|path| recent(&path)))
        .filter_map(|conversation| agy_found(home, &conversation, hide))
        .collect()
}

/// A Gemini conversation as a session, with its transcript.
fn agy_found(home: &Path, conversation: &AgyConversation, hide: Hide<'_>) -> Option<(Found, PathBuf)> {
    let path = agy_transcript(home, &conversation.id)?;
    let at = modified(&path)?;
    let mut session = found(conversation.id.clone(), hide(&agy_title(conversation, &path)?), at);
    if ended_here_untyped(&path) {
        session.live = false;
        session.busy = None;
    } else if agy_running(conversation.running, at, *STARTED) {
        session.live = true;
        session.busy = Some(true);
    }
    Some((session, path))
}

/// Those of Gemini's `conversations` started in `folder` that are open in a terminal now.
fn live_agy(home: &Path, conversations: &[AgyConversation], folder: &str) -> Vec<(Found, PathBuf)> {
    conversations
        .iter()
        .filter(|conversation| conversation.started_in(folder))
        .filter_map(|conversation| {
            let path = agy_transcript(home, &conversation.id)?;
            if ended_here_untyped(&path) {
                return None;
            }
            let at = modified(&path)?;
            let recent = SystemTime::now().duration_since(at).is_ok_and(|age| age < LIVE_FOR);
            let running = agy_running(conversation.running, at, *STARTED);
            if !recent && !running {
                return None;
            }
            let title = agy_title(conversation, &path)?;
            let busy = running.then_some(true);
            Some((Found { live: true, busy, ..found(conversation.id.clone(), title, at) }, path))
        })
        .collect()
}

/// Whether a Gemini conversation that `said` it runs a turn, last written `written`, does. Gemini goes on
/// saying so after its process is cut off in a turn, as by a reboot or the Bridge Service stopping, which
/// ends the processes it runs, until another of its processes starts. So only a conversation written to
/// since the Bridge Service `started` runs, which one taken up in a terminal since is. A turn whose process
/// the Bridge Service saw end is settled by [`ended_here`] before this is asked.
fn agy_running(said: bool, written: SystemTime, started: SystemTime) -> bool {
    said && written >= started
}

// ----- reading parts of a file ---------------------------------------------------

fn first_line(path: &Path) -> Option<Value> {
    let mut line = Vec::new();
    BufReader::new(File::open(path).ok()?).read_until(b'\n', &mut line).ok()?;
    serde_json::from_slice(&line).ok()
}

fn head(path: &Path, bytes: u64) -> Vec<u8> {
    let mut text = Vec::new();
    if let Ok(file) = File::open(path) {
        let _ = file.take(bytes).read_to_end(&mut text);
    }
    text
}

/// The last so many bytes of a file, and where in it they start.
fn tail(path: &Path, bytes: u64) -> (u64, Vec<u8>) {
    let mut text = Vec::new();
    let mut start = 0;
    if let Ok(mut file) = File::open(path) {
        let length = file.metadata().map(|meta| meta.len()).unwrap_or(0);
        start = length.saturating_sub(bytes);
        if file.seek(SeekFrom::Start(start)).is_ok() {
            let _ = file.read_to_end(&mut text);
        }
    }
    (start, text)
}

/// The whole JSON lines in a piece of a file. A line cut off at either end does not parse and is skipped.
fn lines(text: &[u8]) -> impl DoubleEndedIterator<Item = Value> + '_ {
    text.split(|byte| *byte == b'\n').filter_map(|line| serde_json::from_slice(line).ok())
}

/// The same for a piece that starts at `start`, each line with where it starts in the file.
fn numbered_lines(text: &[u8], start: u64) -> impl Iterator<Item = (u64, Value)> + '_ {
    let mut next = start;
    text.split(|byte| *byte == b'\n').filter_map(move |line| {
        let from = next;
        next += line.len() as u64 + 1;
        Some((from, serde_json::from_slice(line).ok()?))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    fn write_lines(path: &Path, values: &[Value]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
        for value in values {
            writeln!(file, "{value}").unwrap();
        }
    }

    fn claude_user(text: &str, entry: &str) -> Value {
        json!({"type":"user","entrypoint":entry,"isSidechain":false,"message":{"role":"user","content":text}})
    }

    fn claude_agent(text: &str) -> Value {
        json!({"type":"assistant","isSidechain":false,"message":{"content":[{"type":"thinking","thinking":""},{"type":"text","text":text}]}})
    }

    #[test]
    fn reasoning_comes_from_the_agents_and_helpers_own_session_files() {
        let home = tempfile::tempdir().unwrap();
        let at = jiff::civil::date(2026, 10, 12).at(10, 30, 0, 0)
            .to_zoned(jiff::tz::TimeZone::system()).unwrap().timestamp().as_second();
        let day = home.path().join("sessions/2026/10/12");
        let codex = day.join("rollout-2026-10-12T10-30-00-shop-1.jsonl");
        write_lines(&codex, &[
            json!({"type":"turn_context","payload":{"effort":"low"}}),
            json!({"type":"turn_context","payload":{"effort":"ultra"}}),
            json!({"type":"event_msg","payload":{"type":"task_complete"}}),
        ]);
        assert_eq!(now(Harness::Codex, &codex, "").unwrap().effort.as_deref(), Some("ultra"));
        assert_eq!(effort::latest(Harness::Codex, &codex, 0, false).flatten().as_deref(), Some("ultra"));
        write_lines(&day.join("rollout-2026-10-12T10-31-00-child-1.jsonl"), &[
            json!({"type":"turn_context","payload":{"effort":"future"}}),
        ]);
        let files = effort::Files::Codex { home: home.path().to_owned(), since: at };
        let child = effort::helpers(&files, &["child-1".into()], at + 60, &mut Default::default());
        assert_eq!(child["child-1"].as_deref(), Some("future"));

        let claude = home.path().join("projects/Storefront/shop-2.jsonl");
        write_lines(&claude, &[
            json!({"type":"assistant","effort":"low","perTurnEffort":"xhigh","message":{"content":[]}}),
            json!({"type":"assistant","isSidechain":true,"effort":"medium","message":{"content":[]}}),
        ]);
        assert_eq!(now(Harness::Claude, &claude, "").unwrap().effort.as_deref(), Some("xhigh"));
        assert_eq!(effort::latest(Harness::Claude, &claude, 0, false).flatten().as_deref(), Some("xhigh"));
        let agents = claude.with_extension("").join("subagents");
        write_lines(&agents.join("agent-child-2.meta.json"), &[json!({"toolUseId":"call-2"})]);
        write_lines(&agents.join("agent-child-2.jsonl"), &[
            json!({"type":"assistant","isSidechain":true,"effort":"medium","message":{"content":[]}}),
        ]);
        let child = effort::helpers(&effort::Files::Claude(claude), &["call-2".into()], at, &mut Default::default());
        assert_eq!(child["call-2"].as_deref(), Some("medium"));

        let older = home.path().join("projects/Storefront/older.jsonl");
        write_lines(&older, &[claude_agent("The menu is ready.")]);
        assert_eq!(effort::latest(Harness::Claude, &older, 0, false), Some(None));
    }

    #[test]
    fn claude_sessions_of_a_folder_are_found_and_read() {
        let home = tempfile::tempdir().unwrap();
        let homes = Homes { claude: Some(home.path().to_path_buf()), codex: None, agy: None };
        let folder = r"D:\Work\My App";
        let place = home.path().join("projects").join("D--Work-My-App");
        assert_eq!(claude_folder(home.path(), &format!("{folder}\\")), place);

        let session = place.join("0a1b-2c3d.jsonl");
        write_lines(&session, &[
            json!({"type":"permission-mode","permissionMode":"default"}),
            claude_user("<command-name>/model</command-name>", "cli"),
            json!({"type":"user","isMeta":true,"message":{"content":"<local-command-caveat>"}}),
            claude_user("Fix the login bug", "cli"),
            claude_agent("Looking at it."),
            json!({"type":"user","toolUseResult":{"stdout":""},"message":{"content":[{"type":"tool_result","content":"ok"}]}}),
            json!({"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"helper talk"}]}}),
            claude_agent("Fixed. Commit it?"),
            json!({"type":"ai-title","aiTitle":"Login bug fix"}),
        ]);
        // A run the Bridge Service started, and a session nobody typed into.
        write_lines(&place.join("bridge-run.jsonl"), &[claude_user("This is a read-only check.", "sdk-cli")]);
        write_lines(&place.join("empty.jsonl"), &[json!({"type":"permission-mode"})]);

        let listed = list(&homes, Harness::Claude, folder);
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert_eq!((listed[0].id.as_str(), listed[0].title.as_str(), listed[0].live), ("0a1b-2c3d", "Login bug fix", true));

        let path = locate(&homes, Harness::Claude, folder, "0a1b-2c3d").unwrap();
        let transcript = read(Harness::Claude, &path, 0).unwrap();
        let said: Vec<(bool, &str)> = transcript.messages.iter().map(|m| (m.from_user, m.text.as_str())).collect();
        assert_eq!(said, vec![(true, "Fix the login bug"), (false, "Looking at it."), (false, "Fixed. Commit it?")]);
        assert_eq!(transcript.end, std::fs::metadata(&path).unwrap().len());
        assert_eq!(transcript.last_answer(), Some("Fixed. Commit it?"));

        // Carried on in the terminal: only what is new is read, and a half-written line waits.
        write_lines(&path, &[claude_user("Yes, commit", "cli"), claude_agent("Committed.")]);
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b"{\"type\":\"assist").unwrap();
        let more = read(Harness::Claude, &path, transcript.end).unwrap();
        assert_eq!(more.messages.len(), 2);
        assert_eq!(more.last_answer(), Some("Committed."));
        assert_eq!(read(Harness::Claude, &path, more.end).unwrap().messages, Vec::new());
        assert!(locate(&homes, Harness::Claude, folder, "../escape").is_none());
    }

    /// Claude Code's record of a running session, as `~/.claude/sessions/<pid>.json` holds it.
    fn record(home: &Path, pid: u32, session: &str, cwd: &str, extra: Value) {
        let mut value = json!({"pid": pid, "sessionId": session, "cwd": cwd, "kind": "interactive", "entrypoint": "cli",
            "procStartFt": format!("{pid}000"), "status": "idle"});
        value.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        std::fs::create_dir_all(home.join("sessions")).unwrap();
        std::fs::write(home.join("sessions").join(format!("{pid}.json")), value.to_string()).unwrap();
    }

    #[test]
    fn a_claude_session_is_open_while_its_process_runs_whenever_its_file_was_written() {
        let home = tempfile::tempdir().unwrap();
        let folder = "/home/me/app";
        let place = claude_folder(home.path(), folder);
        for id in ["open-idle", "open-busy", "asking", "closed", "reused", "elsewhere", "bridge-run", "background"] {
            write_lines(&place.join(format!("{id}.jsonl")), &[claude_user("Fix the jump", "cli")]);
        }
        // A process counts while it runs as the one that wrote the record: 1 to 5 run, 6 now belongs to another.
        let running = |pid: u32, start: Option<&str>| (1..=8).contains(&pid) && pid != 4 && start != Some("6000");
        record(home.path(), 1, "open-idle", folder, json!({}));
        record(home.path(), 2, "open-busy", &format!("{folder}/"), json!({"status": "busy"}));
        record(home.path(), 3, "asking", folder, json!({"waitingFor": "permission"}));
        record(home.path(), 4, "closed", folder, json!({}));
        record(home.path(), 6, "reused", folder, json!({}));
        record(home.path(), 5, "elsewhere", "/home/me/other", json!({}));
        record(home.path(), 7, "bridge-run", folder, json!({"entrypoint": "sdk-cli"}));
        record(home.path(), 8, "background", folder, json!({"kind": "bg"}));

        let look = |home: &Path| live_claude(home, claude_records(home).as_deref(), folder, &running);
        let mut open: Vec<(String, Option<bool>)> = look(home.path()).into_iter().map(|(found, _)| (found.id, found.busy)).collect();
        open.sort();
        let want = |id: &str, busy: bool| (id.to_string(), Some(busy));
        assert_eq!(open, vec![want("asking", true), want("open-busy", true), want("open-idle", false)]);

        // With no records at all, as from an older Claude Code, a file written lately is still taken as open.
        let older = tempfile::tempdir().unwrap();
        write_lines(&claude_folder(older.path(), folder).join("s1.jsonl"), &[claude_user("Fix the jump", "cli")]);
        let found = look(older.path());
        assert_eq!(found.iter().map(|(found, _)| (found.id.as_str(), found.busy)).collect::<Vec<_>>(), vec![("s1", None)]);
    }

    /// The first line of a Codex session started in `folder` in a terminal, and something typed in it.
    fn codex_begun(id: &str, folder: &str) -> [Value; 2] {
        [
            json!({"type":"session_meta","payload":{"id":id,"cwd":folder,"originator":"codex-tui","source":"cli"}}),
            json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Fix the jump"}]}}),
        ]
    }

    /// Every project is asked about in one look, so each gets its own sessions, and what a program keeps is read once.
    #[test]
    fn one_look_gives_each_folder_its_own_live_sessions() {
        let folders = if cfg!(windows) { [("shop", r"D:\Work\Shop"), ("game", r"D:\Work\Game")] } else { [("shop", "/work/Shop"), ("game", "/work/Game")] };
        let uris = if cfg!(windows) { [r#"["file:///d:/Work/Shop"]"#, r#"["file:///d:/Work/Game"]"#] } else { [r#"["file:///work/Shop"]"#, r#"["file:///work/Game"]"#] };
        let (claude_home, codex_home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let agy_home = gemini_home(&[
            ("agy-shop", "Fix the jump", uris[0], "CASCADE_RUN_STATUS_IDLE", "", "antigravity-cli"),
            ("agy-game", "Fix the jump", uris[1], "CASCADE_RUN_STATUS_IDLE", "", "antigravity-cli"),
        ]);
        let mut kept = vec![agy_home.path().join("conversation_summaries.db")];
        for (name, folder) in folders {
            let id = format!("claude-{name}");
            write_lines(&claude_folder(claude_home.path(), folder).join(format!("{id}.jsonl")), &[claude_user("Fix the jump", "cli")]);
            // Its program is this test's own process, which runs.
            let record = claude_home.path().join("sessions").join(format!("{name}.json"));
            write_lines(&record, &[json!({"pid":std::process::id(),"sessionId":id,"cwd":folder,"kind":"interactive","entrypoint":"cli","status":"idle"})]);
            let rollout = codex_home.path().join("sessions").join(format!("rollout-codex-{name}.jsonl"));
            write_lines(&rollout, &codex_begun(&format!("codex-{name}"), folder));
            gemini_transcript(agy_home.path(), &format!("agy-{name}"), &[json!({"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","content":"<USER_REQUEST>\nFix the jump\n</USER_REQUEST>"})]);
            kept.extend([record, rollout]);
        }
        let homes = Homes {
            claude: Some(claude_home.path().to_path_buf()),
            codex: Some(codex_home.path().to_path_buf()),
            agy: Some(agy_home.path().to_path_buf()),
        };
        let mut files = CodexFiles::default();
        let mut look = Look::new(&homes, &mut files, SystemTime::now());
        let mut live = |name: &str, folder: &str| {
            for harness in Harness::ALL {
                let found: Vec<(String, String)> = look.live(harness, folder).into_iter().map(|(found, _)| (found.id, found.title)).collect();
                assert_eq!(found, [(format!("{}-{name}", harness.as_str()), "Fix the jump".to_string())]);
            }
        };
        live(folders[0].0, folders[0].1);
        // The second folder is answered from what was read for the first.
        for path in kept {
            std::fs::remove_file(path).unwrap();
        }
        live(folders[1].0, folders[1].1);
    }

    /// Codex keeps every session it ever had, so the old files are not all asked at every look.
    #[test]
    fn an_old_codex_file_written_to_again_waits_for_the_next_look_at_all_and_a_new_one_does_not() {
        let home = tempfile::tempdir().unwrap();
        let homes = Homes { claude: None, codex: Some(home.path().to_path_buf()), agy: None };
        let folder = "/work/Shop";
        let file = |id: &str| home.path().join("sessions").join("2026").join("11").join("10").join(format!("rollout-2026-11-10T10-00-00-{id}.jsonl"));
        write_lines(&file("old"), &codex_begun("old", folder));
        let start = SystemTime::now();
        File::options().write(true).open(file("old")).unwrap().set_modified(start - Duration::from_secs(3600)).unwrap();
        let mut files = CodexFiles::default();
        let mut look = |after: Duration| {
            let live = Look::new(&homes, &mut files, start + after).live(Harness::Codex, folder);
            let mut ids: Vec<String> = live.into_iter().map(|(found, _)| found.id).collect();
            ids.sort();
            ids
        };
        assert!(look(Duration::ZERO).is_empty());

        // Taken up again, and beside it a new one in the same old day's folder.
        write_lines(&file("old"), &codex_begun("old", folder)[1..]);
        write_lines(&file("new"), &codex_begun("new", folder));
        assert_eq!(look(CODEX_ALL_EVERY - Duration::from_secs(1)), ["new"]);
        assert_eq!(live(&homes, Harness::Codex, folder).len(), 2, "a look that remembers nothing finds both");
        assert_eq!(look(CODEX_ALL_EVERY), ["new", "old"]);
    }

    #[test]
    fn this_process_is_running_as_itself_and_not_as_a_later_one() {
        let pid = std::process::id();
        assert!(running(pid, None));
        assert!(!running(0, None));
        #[cfg(any(target_os = "linux", windows))]
        {
            let start = process::start(pid).expect("its own start").to_string();
            assert!(running(pid, Some(&start)), "the start it noted");
            assert!(!running(pid, Some("1")), "another process given the same number");
        }
    }

    #[test]
    fn claude_updates_and_messages_typed_mid_turn_are_read() {
        let home = tempfile::tempdir().unwrap();
        let path = claude_folder(home.path(), "/home/me/app").join("s1.jsonl");
        let queued = |kind: &str, text: &str| json!({"type":"attachment","isSidechain":false,
            "attachment":{"type":"queued_command","prompt":text,"commandMode":"prompt","origin":{"kind":kind}}});
        write_lines(&path, &[
            claude_user("Fix the jump", "cli"),
            json!({"type":"assistant","isSidechain":false,"thinkingDisplay":"updates",
                "message":{"content":[{"type":"thinking","thinking":"Reading the jump code.\n\n"}]}}),
            json!({"type":"assistant","isSidechain":false,"thinkingDisplay":"updates",
                "message":{"content":[{"type":"thinking","thinking":""},{"type":"tool_use","name":"Read"}]}}),
            queued("human", "also check the double jump"),
            queued("task-notification", "<task-notification>done</task-notification>"),
            queued("peer", "a message from another session"),
            // Thinking that is not shown as updates is the agent's own.
            json!({"type":"assistant","isSidechain":false,"message":{"content":[{"type":"thinking","thinking":"private reasoning"}]}}),
            claude_agent("Both fixed."),
        ]);
        let said: Vec<(bool, String)> = read(Harness::Claude, &path, 0).unwrap().messages.into_iter().map(|m| (m.from_user, m.text)).collect();
        assert_eq!(said, vec![
            (true, "Fix the jump".to_string()),
            (false, "Reading the jump code.".to_string()),
            (true, "also check the double jump".to_string()),
            (false, "Both fixed.".to_string()),
        ]);
    }

    #[test]
    fn an_untitled_claude_session_is_named_by_its_first_prompt() {
        let home = tempfile::tempdir().unwrap();
        let homes = Homes { claude: Some(home.path().to_path_buf()), codex: None, agy: None };
        let place = claude_folder(home.path(), "/home/me/app");
        write_lines(&place.join("s1.jsonl"), &[claude_user("Add dark mode\nto the settings", "cli"), claude_agent("Done.")]);
        assert_eq!(list(&homes, Harness::Claude, "/home/me/app")[0].title, "Add dark mode to the settings");
    }

    #[test]
    fn codex_uses_the_last_real_turn_boundary_even_beyond_the_steps_window() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("rollout.jsonl");
        let event = |kind: &str| json!({"timestamp":"2026-11-18T10:00:00Z","type":"event_msg","payload":{"type":kind}});
        let output = json!({"type":"response_item","payload":{"type":"function_call_output","output":"x".repeat(NOW_BYTES as usize + 50)}});
        let status = || now(Harness::Codex, &path, "").unwrap();
        write_lines(&path, &[event("task_started"), output.clone(), event("token_count")]);
        assert_eq!(status().turn_started, steps::unix_time("2026-11-18T10:00:00Z"));
        assert!(status().working);
        let start = json!({"type":"response_item","payload":{"type":"function_call","name":"spawn_agent","call_id":"c","arguments":"{}"}});
        let ack = json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"c","output":json!({"task_name":"/root/review"}).to_string()}});
        write_lines(&path, &[event("task_started"),start,ack,output.clone()]);
        assert_eq!(status().helpers.list().len(),1);
        for kind in ["task_complete", "turn_aborted"] {
            write_lines(&path, &[event(kind), output.clone(), json!({"type":"response_item","payload":event("task_started")})]);
            assert!(!status().working);
            assert_eq!(status().outcome, Some(if kind == "turn_aborted" { "cancelled" } else { "done" }));
            write_lines(&path, &[event("task_started")]);
            assert!(status().working);
        }
        // A completion record itself may cross several blocks.
        let mut done = event("task_complete");
        done["payload"]["last_agent_message"] = json!("x".repeat(NOW_BYTES as usize * 2));
        write_lines(&path, &[done]);
        assert!(!status().working);
    }

    /// A line of a Codex session, as 0.179 writes it.
    fn codex(kind: &str, payload: Value) -> Value {
        json!({"timestamp":"2026-12-20T10:00:05.000Z","type":kind,"payload":payload})
    }

    fn codex_event(kind: &str) -> Value {
        codex("event_msg", json!({ "type": kind }))
    }

    /// A script's call, which does not say what it will run.
    fn codex_calls(call: &str) -> Value {
        codex("response_item", json!({"type":"custom_tool_call","name":"exec","call_id":call,"input":"await eval(load('step'))"}))
    }

    /// What one tool of a script did, written once it is done.
    fn codex_did(item: Value) -> Value {
        let started = steps::unix_time("2026-12-20T10:00:03Z").unwrap() * 1000 + 250;
        codex("event_msg", json!({"type":"item_completed","thread_id":"t1","turn_id":"u1","started_at_ms":started,"completed_at_ms":started + 900,"item":item}))
    }

    fn codex_ran(id: &str, command: &str, code: i64) -> Value {
        codex_did(json!({"type":"CommandExecution","id":id,"command":["C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe","-Command",command],
            "parsed_cmd":[{"type":"unknown","cmd":command}],"source":"unified_exec_startup","status":if code == 0 { "completed" } else { "failed" },"exit_code":code}))
    }

    fn codex_says(call: &str, output: &str) -> Value {
        codex("response_item", json!({"type":"custom_tool_call_output","call_id":call,"output":output}))
    }

    fn kinds_and_texts(doing: &Now) -> Vec<(&str, &str)> {
        doing.steps.steps().iter().map(|step| (step.kind, step.text.as_str())).collect()
    }

    /// A session file holds only finished commands, each with its exit code. They read as what was done, and not as
    /// "Command finished".
    #[test]
    fn a_codex_session_reads_as_what_its_agent_does() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("rollout.jsonl");
        let reasoning = [codex_did(json!({"type":"Reasoning","id":"r1"})), codex("response_item", json!({"type":"reasoning","summary":[]}))];
        write_lines(&path, &[codex_event("task_started"), reasoning[0].clone(), reasoning[1].clone(), codex_calls("call_1"),
            codex_ran("exec-1", "Get-Content cart.ts", 0), codex_ran("exec-2", "rg coupon src", 1), codex_says("call_1", "…"),
            codex_calls("call_2"), codex_did(json!({"type":"FileChange","id":"exec-3","changes":{r"D:\Work\Shop\src\cart.ts":{"type":"update"}}})), codex_says("call_2", "…"),
            codex_calls("call_3"), codex_ran("exec-4", "npm test", 1), codex_says("call_3", "…")]);
        let doing = now(Harness::Codex, &path, r"D:\Work\Shop").unwrap();
        assert_eq!(kinds_and_texts(&doing), [
            ("reading", "Running Get-Content cart.ts"), ("searching", "Running rg coupon src"), ("editing", "Editing src\\cart.ts"), ("testing", "Running npm test"), ("command_failed", "Command failed"),
        ]);
        assert_eq!(doing.steps.steps()[0].at, steps::unix_time("2026-12-20T10:00:03Z").unwrap(), "when it started, and not when it was written down");
        let numbers: Vec<u64> = doing.steps.steps().iter().map(|step| step.seq).collect();
        assert!(numbers.windows(2).all(|two| two[0] < two[1]), "{numbers:?}");

        write_lines(&path, &reasoning);
        assert_eq!(kinds_and_texts(&now(Harness::Codex, &path, "").unwrap()).last(), Some(&("thinking", "Thinking")));
    }

    /// While a script runs its session says only that it was called, so its step holds a place. The first thing done in
    /// it takes that place, and one that nothing took goes when the script's output comes.
    #[test]
    fn a_codex_script_under_way_holds_a_place_for_what_it_does() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("rollout.jsonl");
        let look = || now(Harness::Codex, &path, "").unwrap();
        write_lines(&path, &[codex_event("task_started"), codex_ran("exec-0", "ls", 0), codex_calls("call_1")]);
        let steps = || look().steps.steps().to_vec();
        let held = steps()[1].clone();
        assert_eq!((held.kind, held.text.as_str()), ("command", "Running a command"));

        write_lines(&path, &[codex_ran("exec-1", "Get-Content cart.ts", 0)]);
        let doing = look();
        assert_eq!(kinds_and_texts(&doing), [("listing", "Running ls"), ("reading", "Running Get-Content cart.ts")], "not beside it");
        assert_eq!(steps()[1].seq, held.seq);
        write_lines(&path, &[codex_ran("exec-2", "Get-Content tax.ts", 0), codex_says("call_1", "…")]);
        let known = steps();
        assert_eq!(known.iter().map(|step| step.count).collect::<Vec<_>>(), [1, 1, 2], "the next thing it did is a step of its own");

        // Nothing is known of what this one did, and the command it left running is told once, when it is done.
        write_lines(&path, &[codex_calls("call_2")]);
        assert_eq!(steps().len(), 4);
        write_lines(&path, &[codex_says("call_2", "Still running.")]);
        assert_eq!(steps(), known);
        write_lines(&path, &[codex_ran("exec-3", "npm run build", 0)]);
        assert_eq!(kinds_and_texts(&look())[3..], [("building", "Running npm run build")]);

        // What a script only says aloud is no step: not while it runs, nor in the place of one.
        let spoken = codex("response_item", json!({"type":"custom_tool_call","name":"exec","call_id":"call_3","input":"await tools.say({text:\"Looking.\",lang:\"en\"})"}));
        let say = codex_did(json!({"type":"DynamicToolCall","id":"exec-4","tool":"say","arguments":{"text":"Looking."}}));
        let known = steps();
        write_lines(&path, &[spoken]);
        assert_eq!(steps(), known);
        write_lines(&path, &[codex_says("call_3", "…"), codex_calls("call_4"), say]);
        assert_eq!(steps(), known);

        // Waiting on a command still running shows as one, until that is known or the wait is over.
        let waits = codex("response_item", json!({"type":"function_call","name":"wait","call_id":"call_5","arguments":"{\"cell_id\":\"7\"}"}));
        write_lines(&path, &[codex_says("call_4", "…"), waits]);
        assert_eq!(kinds_and_texts(&look()).last(), Some(&("command", "Running a command")));
        write_lines(&path, &[codex("response_item", json!({"type":"function_call_output","call_id":"call_5","output":"…"}))]);
        assert_eq!(steps(), known);

        // Nor does a call stay that the user stopped.
        write_lines(&path, &[codex_calls("call_6"), codex_event("turn_aborted")]);
        assert_eq!(steps(), known);
    }

    /// One output may be longer than what is read of a session's end. The steps before it are found all the same, with the
    /// numbers they had, and none from an earlier turn.
    #[test]
    fn a_long_output_loses_no_steps_of_a_codex_session() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("rollout.jsonl");
        let long = "x".repeat(NOW_BYTES as usize + 50);
        let look = || now(Harness::Codex, &path, "").unwrap();
        let steps = || look().steps.steps().to_vec();
        write_lines(&path, &[codex_event("task_started"), codex_calls("call_0"), codex_ran("exec-0", "Get-Content old.ts", 0), codex_says("call_0", "…"), codex_event("task_complete"), codex_event("task_started")]);
        for (call, command) in [("call_1", "Get-Content cart.ts"), ("call_2", "rg coupon src"), ("call_3", "npm test")] {
            write_lines(&path, &[codex_calls(call), codex_ran(&format!("exec-{call}"), command, 0)]);
            let before = steps();
            write_lines(&path, &[codex_says(call, &long)]);
            assert_eq!(steps(), before, "{call}");
        }
        assert_eq!(kinds_and_texts(&look()), [("reading", "Running Get-Content cart.ts"), ("searching", "Running rg coupon src"), ("testing", "Running npm test")]);
        assert_eq!(steps(), steps(), "the same at every look");

        // One of those outputs, longer than any line that is read, still ends its call. Codex writes the call's ID before it.
        write_lines(&path, &[codex_calls("call_4")]);
        let before = steps();
        let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(file, r#"{{"timestamp":"2026-12-20T10:00:06Z","type":"response_item","payload":{{"type":"custom_tool_call_output","call_id":"call_4","output":"{}"}}}}"#, "x".repeat(STEP_LINE)).unwrap();
        assert_eq!(steps(), before[..3]);

        // A new step has a higher number than every one before it, and theirs stay.
        write_lines(&path, &[codex_calls("call_5")]);
        let after = steps();
        assert_eq!(after[..3], before[..3]);
        assert!(after[3].seq > before[3].seq);
    }

    /// Claude Code's session file holds every call with its ID. Steps have their place in the file for a number.
    #[test]
    fn a_claude_session_counts_every_call_and_numbers_them_by_their_place() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("s1.jsonl");
        let read = |id: &str| json!({"type":"tool_use","id":id,"name":"Read","input":{"file_path":"cart.ts"}});
        let answer = |calls: &[Value]| json!({"type":"assistant","message":{"role":"assistant","stop_reason":"tool_use","content":calls}});
        write_lines(&path, &[claude_user("Fix the cart", "cli"), answer(&[read("c1"), read("c2")])]);
        let look = || now(Harness::Claude, &path, "").unwrap();
        let first = look().steps;
        assert_eq!(first.steps().iter().map(|step| step.count).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(first.steps()[1].seq, first.steps()[0].seq + 1, "two calls in one line");
        assert_eq!(look().steps, first);
        write_lines(&path, &[answer(&[read("c3")])]);
        let last = look().steps.steps().last().unwrap().clone();
        assert_eq!(last.count, 3);
        assert!(last.seq > first.steps()[1].seq);
    }

    #[test]
    fn codex_sessions_of_a_folder_are_found_and_read() {
        let home = tempfile::tempdir().unwrap();
        let homes = Homes { claude: None, codex: Some(home.path().to_path_buf()), agy: None };
        let day = home.path().join("sessions").join("2026").join("11").join("10");
        let meta = |id: &str, cwd: &str, originator: &str| json!({"type":"session_meta","payload":{"id":id,"cwd":cwd,"originator":originator,"source":"cli"}});
        let message = |role: &str, kind: &str, text: &str| json!({"type":"response_item","payload":{"type":"message","role":role,"content":[{"type":kind,"text":text}]}});
        write_lines(&day.join("rollout-2026-11-10T10-00-00-01a1-aaaa.jsonl"), &[
            meta("01a1-aaaa", r"\\?\C:\Work\Game\", "codex-tui"),
            message("developer", "input_text", "You are Codex."),
            message("user", "input_text", "<environment_context><cwd>C:\\Work\\Game</cwd></environment_context>"),
            message("user", "input_text", "Balance the units"),
            json!({"type":"response_item","payload":{"type":"reasoning","summary":[]}}),
            message("assistant", "output_text", "Balanced."),
        ]);
        write_lines(&day.join("rollout-2026-11-10T11-00-00-01a1-bbbb.jsonl"), &[meta("01a1-bbbb", r"C:\Work\Game", "codex_exec")]);
        write_lines(&day.join("rollout-2026-11-10T12-00-00-01a1-cccc.jsonl"), &[meta("01a1-cccc", r"C:\Elsewhere", "codex-tui")]);
        write_lines(&home.path().join("session_index.jsonl"), &[json!({"id":"01a1-aaaa","thread_name":"Unit balance"})]);

        let listed = list(&homes, Harness::Codex, r"c:\work\game");
        let expected_folder_match = cfg!(windows);
        assert_eq!(listed.len(), usize::from(expected_folder_match), "{listed:?}");
        let listed = list(&homes, Harness::Codex, r"C:\Work\Game");
        assert_eq!(listed.iter().map(|found| found.title.as_str()).collect::<Vec<_>>(), vec!["Unit balance"]);

        let path = locate(&homes, Harness::Codex, r"C:\Work\Game", "01a1-aaaa").unwrap();
        let said: Vec<(bool, String)> =
            read(Harness::Codex, &path, 0).unwrap().messages.into_iter().map(|m| (m.from_user, m.text)).collect();
        assert_eq!(said, vec![(true, "Balance the units".to_string()), (false, "Balanced.".to_string())]);
    }

    /// The first thing typed is near a session's start, so a long one is not read whole for its title. Where nothing was
    /// typed that early it stays listed, untitled, and a short one nothing was typed in is left out.
    #[test]
    fn an_unnamed_codex_session_is_titled_from_its_start() {
        let home = tempfile::tempdir().unwrap();
        let homes = Homes { claude: None, codex: Some(home.path().to_path_buf()), agy: None };
        let day = home.path().join("sessions").join("2026").join("12").join("20");
        let meta = |id: &str| json!({"type":"session_meta","payload":{"id":id,"cwd":"/work/Shop","originator":"codex-tui","source":"cli"}});
        let typed = |text: &str| json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":text}]}});
        let long = json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"c1","output":"x".repeat(HEAD as usize)}});
        let write = |id: &str, values: &[Value]| write_lines(&day.join(format!("rollout-2026-12-20T10-00-00-{id}.jsonl")), values);
        write("t1", &[meta("t1"), typed("Balance the units"), long.clone()]);
        write("t2", &[meta("t2"), long, typed("Too far in to be read")]);
        write("t3", &[meta("t3")]);
        write("t4", &[meta("t4"), typed(&format!("{} made-up-value", "x".repeat(110)))]);
        let hide = |text: &str| text.replace("made-up-value", "[KEY]");
        let mut listed: Vec<(String, String)> = list_as(&homes, Harness::Codex, "/work/Shop", &hide).into_iter().map(|(found, _)| (found.id, found.title)).collect();
        listed.sort();
        let hidden = format!("{} [KEY]", "x".repeat(110));
        assert_eq!(listed, [("t1", "Balance the units"), ("t2", UNTITLED), ("t4", hidden.as_str())].map(|(id, title)| (id.to_string(), title.to_string())), "hidden before it is cut");

        // One by its ID is the same session, and only in the folder it was started in, by its whole ID.
        let one = |folder: &str, id: &str| one(&homes, Harness::Codex, folder, id, &hide).map(|(found, _)| found.title);
        assert_eq!(one("/work/Shop", "t2").as_deref(), Some(UNTITLED));
        assert_eq!((one("/work/Other", "t2"), one("/work/Shop", "2"), one("/work/Shop", "t3")), (None, None, None));
    }

    /// Claude Code sums up a long session in a line written as something typed. It is not what the user said.
    #[test]
    fn a_compact_summary_is_not_the_owners_words() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("s1.jsonl");
        let summary = json!({"type":"user","isSidechain":false,"isVisibleInTranscriptOnly":true,"isCompactSummary":true,
            "message":{"role":"user","content":"This session is being continued from a previous conversation. Robin asked for a coupon."}});
        write_lines(&path, &[claude_user("Add a coupon", "cli"), claude_agent("Added."), summary, claude_user("And a second one", "cli")]);
        let said: Vec<(bool, String)> = read(Harness::Claude, &path, 0).unwrap().messages.into_iter().map(|m| (m.from_user, m.text)).collect();
        assert_eq!(said, [(true, "Add a coupon"), (false, "Added."), (true, "And a second one")].map(|(from_user, text)| (from_user, text.to_string())));
    }

    /// A session is read back from its end, or from before an entry, in blocks of any size. It never reads past its floor,
    /// a line cut there comes with the next look, and one line longer than a look holds up nothing.
    #[test]
    fn a_page_reads_back_from_an_offset_and_stops_at_its_floor() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("s1.jsonl");
        let call = json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"c1","name":"Read","input":{"file_path":"cart.ts"}}]}});
        let helper = json!({"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"A helper's words"}]}});
        write_lines(&path, &[claude_user("One", "cli"), claude_agent("Two"), call, helper, claude_user("Three", "cli"), claude_agent(&"x".repeat(500)), claude_agent("Four")]);
        let text = std::fs::read(&path).unwrap();
        let starts: Vec<u64> = std::iter::once(0).chain(text.iter().enumerate().filter(|(_, byte)| **byte == b'\n').map(|(at, _)| at as u64 + 1)).collect();
        for block in [7, 64, 4096] {
            let mut entries = Vec::new();
            let ended = back(Harness::Claude, &path, None, u64::MAX, block, |entry| { entries.push(entry); true }).unwrap();
            assert_eq!(ended, Back::Start);
            assert_eq!(entries.iter().map(|entry| entry.from).collect::<Vec<_>>(), [6, 5, 4, 2, 1, 0].map(|line| starts[line]), "no helper's lines");
            assert_eq!(entries[2].said, Some((true, "Three".to_string())));
            assert_eq!((entries[3].said.as_ref(), entries[3].steps[0].text.as_str(), entries[3].steps[0].id.as_deref()), (None, "Reading cart.ts", Some("c1")));

            let mut page = Vec::new();
            assert_eq!(back(Harness::Claude, &path, Some(starts[4]), u64::MAX, block, |entry| { page.push(entry.from); page.len() < 2 }).unwrap(), Back::Enough);
            assert_eq!(page, [starts[2], starts[1]]);

            // The floor lies inside the second line.
            let (mut page, limit) = (Vec::new(), starts[4] - starts[1] - 3);
            let ended = back(Harness::Claude, &path, Some(starts[4]), limit, block, |entry| { page.push(entry.from); true }).unwrap();
            assert_eq!((ended, page.as_slice()), (Back::Limit(starts[2]), &starts[2..3]));
            page.clear();
            assert_eq!(back(Harness::Claude, &path, Some(starts[2]), u64::MAX, block, |entry| { page.push(entry.from); true }).unwrap(), Back::Start);
            assert_eq!(page, [starts[1], starts[0]]);
        }

        let (mut before, mut met) = (starts[6], None);
        for _ in 0..10 {
            match back(Harness::Claude, &path, Some(before), 200, 64, |entry| { met = Some(entry.from); false }).unwrap() {
                Back::Limit(next) => {
                    assert!(next < before, "each look gets further");
                    before = next;
                }
                ended => {
                    assert_eq!(ended, Back::Enough);
                    break;
                }
            }
        }
        assert_eq!(met, Some(starts[4]), "past the long line, to the one before it");

        let at = |from: u64, limit: u64| entry_at(Harness::Claude, &path, from, limit).and_then(|entry| entry.said).map(|(_, text)| text);
        assert_eq!((at(0, 4096).as_deref(), at(starts[4], 4096).as_deref()), (Some("One"), Some("Three")));
        assert_eq!([at(starts[4] + 1, 4096), at(starts[3], 4096), at(starts[5], 100), at(starts[7], 4096), at(1 << 40, 4096)], [None, None, None, None, None]);
    }

    #[test]
    fn nothing_is_found_where_a_harness_keeps_nothing() {
        let homes = Homes { claude: None, codex: None, agy: None };
        assert!(list(&homes, Harness::Claude, "/x").is_empty());
        assert!(locate(&homes, Harness::Codex, "/x", "abc").is_none());
        assert!(list(&homes, Harness::Agy, "/x").is_empty());
        let empty = tempfile::tempdir().unwrap();
        let homes = Homes { claude: None, codex: None, agy: Some(empty.path().to_path_buf()) };
        assert!(list(&homes, Harness::Agy, "/x").is_empty(), "no database yet");
    }

    /// Gemini's database of conversations and a transcript, in the shapes `agy` 1.5.17 writes them.
    fn gemini_home(rows: &[(&str, &str, &str, &str, &str, &str)]) -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        let db = rusqlite::Connection::open(home.path().join("conversation_summaries.db")).unwrap();
        db.execute_batch(
            "CREATE TABLE `conversation_summaries` (`conversation_id` text,`title` text NOT NULL DEFAULT \"\",`preview` text NOT NULL DEFAULT \"\",\
             `step_count` integer NOT NULL DEFAULT 0,`last_modified_time` datetime NOT NULL DEFAULT '',`workspace_uris` text NOT NULL,\
             `status` text NOT NULL DEFAULT \"\",`source` text NOT NULL DEFAULT \"\",`project_id` text NOT NULL DEFAULT \"\",\
             `parent_conversation_id` text NOT NULL DEFAULT \"\",`app_data_dir` text NOT NULL DEFAULT \"\",PRIMARY KEY (`conversation_id`));",
        )
        .unwrap();
        for (id, title, workspaces, status, parent, data) in rows {
            db.execute(
                "INSERT INTO conversation_summaries (conversation_id, title, workspace_uris, status, parent_conversation_id, app_data_dir) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                [id, title, workspaces, status, parent, data],
            )
            .unwrap();
        }
        home
    }

    fn gemini_transcript(home: &Path, id: &str, lines: &[Value]) {
        write_lines(&home.join("brain").join(id).join(".system_generated").join("logs").join("transcript.jsonl"), lines);
    }

    #[test]
    fn gemini_conversations_of_a_folder_are_found_and_read() {
        note_start();
        let folder = if cfg!(windows) { r"D:\Work\My App" } else { "/work/My App" };
        let uri = if cfg!(windows) { r#"["file:///d:/Work/My%20App"]"# } else { r#"["file:///work/My%20App"]"# };
        let home = gemini_home(&[
            ("c1", "Fix The Cart", uri, "CASCADE_RUN_STATUS_IDLE", "", "antigravity-cli"),
            ("c2", "", uri, "CASCADE_RUN_STATUS_RUNNING", "", "antigravity-cli"),
            ("c3", "A helper's", uri, "CASCADE_RUN_STATUS_IDLE", "c1", "antigravity-cli"),
            ("c4", "Its IDE's", uri, "", "", "antigravity"),
            ("c5", "Elsewhere", r#"["file:///d:/Other"]"#, "CASCADE_RUN_STATUS_IDLE", "", "antigravity-cli"),
            ("c6", "Cut Off", uri, "CASCADE_RUN_STATUS_RUNNING", "", "antigravity-cli"),
        ]);
        let typed = |text: &str| json!({"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","created_at":"2026-11-25T10:00:00Z",
            "content":format!("<USER_REQUEST>\n{text}\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is ...\n</ADDITIONAL_METADATA>")});
        let reading = json!({"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-11-25T10:00:05Z","model":"gemini-4-neon-high",
            "thinking":"Looking.","tool_calls":[{"name":"read_file","args":{"Path":"\"src/cart.ts\""}}]});
        let tool = json!({"step_index":2,"source":"MODEL","type":"GENERIC","status":"DONE","created_at":"2026-11-25T10:00:06Z","content":"Created At: ..."});
        let system = json!({"step_index":3,"source":"SYSTEM","type":"SYSTEM_MESSAGE","status":"DONE","content":"The following is a <SYSTEM_MESSAGE> not actually sent by the user."});
        let answered = json!({"step_index":4,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-11-25T10:00:09Z","content":"The cart is fixed."});
        for id in ["c1", "c3", "c4", "c5"] {
            gemini_transcript(home.path(), id, &[typed("Fix the cart"), reading.clone(), tool.clone(), system.clone(), answered.clone()]);
        }
        gemini_transcript(home.path(), "c2", &[typed("Count the lines"), reading.clone()]);
        let transcript = |id: &str| home.path().join("brain").join(id).join(".system_generated").join("logs").join("transcript.jsonl");
        let dated = |id: &str, at: SystemTime| File::options().write(true).open(transcript(id)).unwrap().set_modified(at).unwrap();
        dated("c2", SystemTime::now());
        // Cut off in its turn an hour ago, before the Bridge Service started: Gemini's list still says it runs.
        gemini_transcript(home.path(), "c6", &[typed("Train the model"), reading.clone()]);
        dated("c6", SystemTime::now() - Duration::from_secs(3600));
        let homes = Homes { claude: None, codex: None, agy: Some(home.path().to_path_buf()) };

        let listed = list(&homes, Harness::Agy, folder);
        let mut titles: Vec<(&str, &str, Option<bool>)> = listed.iter().map(|found| (found.id.as_str(), found.title.as_str(), found.busy)).collect();
        titles.sort();
        assert_eq!(
            titles,
            vec![("c1", "Fix The Cart", None), ("c2", "Count the lines", Some(true)), ("c6", "Cut Off", None)],
            "named by its title, or else by what was typed"
        );

        // Both were written just now; the running one says so itself. The one cut off is not live.
        let live = live(&homes, Harness::Agy, folder);
        assert_eq!(live.len(), 2);
        let (running, path) = live.iter().find(|(found, _)| found.id == "c2").unwrap();
        assert_eq!(running.busy, Some(true));
        let doing = now(Harness::Agy, path, folder).unwrap();
        assert!(doing.working);
        assert_eq!(doing.steps.steps().last().unwrap().text, "Reading src/cart.ts");
        assert_eq!(doing.turn_started, steps::unix_time("2026-11-25T10:00:00Z"));

        let path = locate(&homes, Harness::Agy, folder, "c1").unwrap();
        let said: Vec<(bool, String)> = read(Harness::Agy, &path, 0).unwrap().messages.into_iter().map(|m| (m.from_user, m.text)).collect();
        assert_eq!(said, vec![(true, "Fix the cart".to_string()), (false, "The cart is fixed.".to_string())]);
        assert!(!now(Harness::Agy, &path, folder).unwrap().working, "its answer ended the turn");
        assert!(turn_ended_since(Harness::Agy, &path, 0).0);

        // Its calls name their conversation, which holds the call if it started in the folder.
        assert_eq!(holding(&homes, Harness::Agy, folder, "c1").map(|(id, _)| id), Some("c1".to_string()));
        assert_eq!(holding(&homes, Harness::Agy, folder, "c5"), None, "a conversation elsewhere gets nothing");
        assert_eq!(holding(&homes, Harness::Agy, folder, "x & del"), None);
    }

    /// Gemini goes on saying a turn runs after the Bridge Service's own process for it ended. That turn runs nowhere until
    /// something is typed in its conversation again, whatever the dying process still wrote. A terminal's turn beside
    /// it runs as Gemini says.
    #[test]
    fn a_gemini_turn_that_died_with_the_bridge_services_process_runs_nowhere() {
        note_start();
        let folder = if cfg!(windows) { r"D:\Work\Shop" } else { "/work/Shop" };
        let uri = if cfg!(windows) { r#"["file:///d:/Work/Shop"]"# } else { r#"["file:///work/Shop"]"# };
        let home = gemini_home(&[
            ("c1", "Train the model", uri, "CASCADE_RUN_STATUS_RUNNING", "", "antigravity-cli"),
            ("c2", "Count the lines", uri, "CASCADE_RUN_STATUS_RUNNING", "", "antigravity-cli"),
        ]);
        let typed = |text: &str| json!({"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","content":format!("<USER_REQUEST>\n{text}\n</USER_REQUEST>")});
        let calling = json!({"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"python train.py\""}}]});
        let transcript = |id: &str| home.path().join("brain").join(id).join(".system_generated").join("logs").join("transcript.jsonl");
        let touch = |id: &str| File::options().write(true).open(transcript(id)).unwrap().set_modified(SystemTime::now()).unwrap();
        let append = |id: &str, text: &str| std::fs::OpenOptions::new().append(true).open(transcript(id)).unwrap().write_all(text.as_bytes()).unwrap();
        gemini_transcript(home.path(), "c1", &[typed("Train the model"), calling.clone()]);
        gemini_transcript(home.path(), "c2", &[typed("Count the lines"), calling.clone()]);
        touch("c1");
        touch("c2");
        let homes = Homes { claude: None, codex: None, agy: Some(home.path().to_path_buf()) };
        let running = || {
            let mut found: Vec<(String, Option<bool>)> = live(&homes, Harness::Agy, folder).into_iter().map(|(found, _)| (found.id, found.busy)).collect();
            found.sort();
            found
        };
        let want = |ids: &[&str]| ids.iter().map(|id| (id.to_string(), Some(true))).collect::<Vec<_>>();
        assert_eq!(running(), want(&["c1", "c2"]), "Gemini says both run");

        ended_here(&transcript("c1"));
        assert_eq!(running(), want(&["c2"]), "the Bridge Service's turn died with its process; the terminal's runs");
        let listed = list(&homes, Harness::Agy, folder);
        let ended = listed.iter().find(|found| found.id == "c1").expect("still listed");
        assert_eq!((ended.live, ended.busy), (false, None));

        // What the dying process still wrote is nothing typed.
        let step = json!({"source":"MODEL","type":"GENERIC","status":"DONE","content":"Created At: ..."});
        let system = json!({"source":"SYSTEM","type":"SYSTEM_MESSAGE","status":"DONE","content":"The following is a <SYSTEM_MESSAGE> not actually sent by the user."});
        gemini_transcript(home.path(), "c1", &[step, system]);
        touch("c1");
        assert_eq!(running(), want(&["c2"]), "a late write");

        // Typed in again, as in a terminal: once the line is whole, Gemini's word counts, and goes on counting.
        let carry_on = format!("{}\n", typed("Carry on"));
        let (start, rest) = carry_on.split_at(24);
        append("c1", start);
        touch("c1");
        assert_eq!(running(), want(&["c2"]), "half a line is not read yet");
        append("c1", rest);
        touch("c1");
        assert_eq!(running(), want(&["c1", "c2"]));
        assert_eq!(running(), want(&["c1", "c2"]), "the mark is gone");

        // A file shorter than when the process ended is another transcript.
        ended_here(&transcript("c1"));
        assert_eq!(running(), want(&["c2"]));
        std::fs::write(transcript("c1"), format!("{}\n{calling}\n", typed("Start over"))).unwrap();
        touch("c1");
        assert_eq!(running(), want(&["c1", "c2"]), "a shorter file");

        // So is a file that is gone, and a missing file notes nothing.
        ended_here(&transcript("c1"));
        std::fs::remove_file(transcript("c1")).unwrap();
        assert!(!ended_here_untyped(&transcript("c1")));
        let missing = home.path().join("brain").join("c9").join(".system_generated").join("logs").join("transcript.jsonl");
        ended_here(&missing);
        let marks = ENDED_HERE.lock().unwrap();
        assert!(!marks.contains_key(&transcript("c1")) && !marks.contains_key(&missing));
    }

    #[test]
    fn gemini_runs_only_if_written_to_since_the_bridge_service_started() {
        let started = UNIX_EPOCH + Duration::from_secs(1_796_763_027);
        assert!(agy_running(true, started + Duration::from_secs(5), started), "written since, as in a terminal");
        assert!(agy_running(true, started, started));
        assert!(!agy_running(true, started - Duration::from_secs(420), started), "cut off before the restart");
        assert!(!agy_running(false, started + Duration::from_secs(5), started), "it does not say it runs");
    }

    #[test]
    fn a_file_address_reads_back_as_its_path() {
        assert_eq!(file_uri_path("file:///D:/My%20App").as_deref(), Some("D:/My App"));
        assert_eq!(file_uri_path("file:///home/me/app").as_deref(), Some("/home/me/app"));
        assert_eq!(file_uri_path("https://example.com"), None);
    }
}
