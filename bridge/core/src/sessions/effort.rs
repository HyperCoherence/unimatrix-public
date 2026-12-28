//! Reported reasoning levels. A level can be newer than the pickers, so it isn't a setting to validate against them.
use super::{claude_folder, head, last_line, Homes};
use crate::harness::valid_session_id;
use serde_json::Value;
use std::{collections::HashMap, path::{Path, PathBuf}, time::SystemTime};
use unimatrix_protocol::Harness;

pub(crate) fn level(value: &Value) -> Option<&str> {
    let name = value.as_str()?.trim();
    (!name.is_empty() && name.len() <= 64 && !name.contains(char::is_control)).then_some(name)
}

pub(crate) fn claude(value: &Value) -> Option<&str> {
    level(&value["perTurnEffort"]).or_else(|| level(&value["effort"]))
}

pub(super) fn starts_turn(harness: Harness, value: &Value) -> bool {
    match harness {
        Harness::Claude => value["type"] == "user" && super::claude_said(value).iter().any(|(typed, _)| *typed),
        Harness::Codex => value["type"] == "event_msg" && value["payload"]["type"] == "task_started",
        Harness::Agy => false,
    }
}

/// The latest matching record counts even if it has no level. Never borrow a previous turn's level or a child's.
pub(super) fn record(harness: Harness, value: &Value, helper: bool) -> Option<Option<String>> {
    let reported = match harness {
        Harness::Claude if value["type"] == "assistant"
            && (helper || (value["isSidechain"] != true && !value["parent_tool_use_id"].is_string())) => claude(value),
        Harness::Codex if value["type"] == "turn_context" => level(&value["payload"]["effort"]),
        _ => return None,
    };
    Some(reported.map(str::to_string))
}

/// Claude writes a level with each reply. A Codex turn context can be further back, before a long tool result.
/// Search in small blocks with a hard floor, never before the part added in this turn.
pub(crate) fn latest(harness: Harness, path: &Path, from: u64, helper: bool) -> Option<Option<String>> {
    let (kind, start_kind, limit) = match harness {
        Harness::Claude => ("assistant", "user", super::NOW_BYTES),
        Harness::Codex => ("turn_context", "task_started", 2 * 1024 * 1024),
        Harness::Agy => return None,
    };
    let end = path.metadata().ok()?.len();
    if end <= from {
        return None;
    }
    // Include the line break before the first new record so last_line knows it is whole.
    let start = end.saturating_sub(limit).max(from.saturating_sub(1));
    last_line(path, start..end, 32 * 1024, |_, line| {
        if !line.contains(kind) && !line.contains(start_kind) {
            return None;
        }
        let value = serde_json::from_str(line).ok()?;
        // Stop at the start even if the first reply or turn context is still to come.
        if starts_turn(harness, &value) { return Some(None); }
        record(harness, &value, helper).map(Some)
    }).flatten()
}

/// Claude's session file or the span of Codex day folders in which this turn can start helpers.
#[derive(Clone)]
pub(crate) enum Files {
    Claude(PathBuf),
    Codex { home: PathBuf, since: i64 },
}

impl Files {
    pub(crate) fn for_run(homes: Homes, harness: Harness, folder: &str, id: &str, since: i64) -> Option<Self> {
        if !valid_session_id(id) { return None; }
        match harness {
            Harness::Claude => Some(Self::Claude(claude_folder(&homes.claude?, folder).join(format!("{id}.jsonl")))),
            Harness::Codex => Some(Self::Codex { home: homes.codex?, since }),
            Harness::Agy => None,
        }
    }

    fn parent(&self, id: &str, new_session: bool, at: i64) -> Option<PathBuf> {
        match self {
            Self::Claude(path) => Some(path.clone()),
            Self::Codex { home, since } => {
                let suffix = format!("-{id}.jsonl");
                // A resumed thread lives on the day it was created. For an older, undated ID
                // use the ordinary session locator once, when taking the parent's snapshot.
                let (first, last) = if new_session {
                    (*since, at)
                } else if let Some(created) = uuid::Uuid::parse_str(id).ok().and_then(|id| id.get_timestamp()) {
                    let created = i64::try_from(created.to_unix().0).ok()?;
                    (created, created)
                } else {
                    let homes = Homes { codex: Some(home.clone()), claude: None, agy: None };
                    return super::locate(&homes, Harness::Codex, "", id);
                };
                rollouts(home, first, last).find(|path| path.file_name().is_some_and(|name| name.to_string_lossy().ends_with(&suffix)))
            }
        }
    }
}

/// Snapshot the file once per Working, including when a pause ends. Only a new session
/// whose file hasn't appeared yet can be read from zero without a snapshot.
pub(crate) struct TurnFile {
    files: Files,
    id: String,
    path: Option<PathBuf>,
    from: u64,
    created: Option<SystemTime>,
}

impl TurnFile {
    pub(crate) fn start(files: Files, id: String, new_session: bool, at: i64) -> Option<Self> {
        let path = files.parent(&id, new_session, at);
        let meta = path.as_deref().and_then(|path| path.metadata().ok());
        if !new_session && meta.is_none() { return None; }
        let from = meta.as_ref().map_or(0, std::fs::Metadata::len);
        let created = meta.and_then(|meta| meta.created().ok());
        Some(Self { files, id, path, from, created })
    }

    pub(crate) fn read(&mut self, at: i64) -> Option<Option<String>> {
        if self.path.is_none() {
            self.path = self.files.parent(&self.id, true, at);
        }
        let path = self.path.as_deref()?;
        let meta = path.metadata().ok()?;
        if meta.len() < self.from || self.created.is_some_and(|created| meta.created().ok() != Some(created)) {
            return Some(None);
        }
        let harness = match &self.files { Files::Claude(_) => Harness::Claude, Files::Codex { .. } => Harness::Codex };
        latest(harness, path, self.from, false)
    }
}

/// Codex uses the local date in the rollout path. Include both days of a turn over midnight.
fn rollouts(home: &Path, since: i64, at: i64) -> impl Iterator<Item = PathBuf> {
    let zone = jiff::tz::TimeZone::system();
    let day = |seconds| jiff::Timestamp::from_second(seconds).ok().map(|time| time.to_zoned(zone.clone()).date());
    let last = day(at);
    let first = day(since.clamp(at.saturating_sub(super::RECENT.as_secs() as i64), at));
    let root = home.join("sessions");
    std::iter::successors(first, move |date| {
        if Some(*date) < last { date.tomorrow().ok() } else { None }
    }).flat_map(move |date| {
        let folder = root.join(date.to_string().replace('-', "/"));
        std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path())
    })
}

/// No entry while the helper is starting. An entry without a level means its program didn't say,
/// so an older version's file needn't be read again for the rest of the turn.
pub(crate) type HelperLevels = HashMap<String, Option<String>>;

/// Successfully read Claude sidecars, by file stem. Only the matching tool ID is kept.
pub(crate) type Sidecars = HashMap<String, Option<String>>;

/// Look for just the helpers we haven't heard from yet. A Claude foreground call has a tool use ID
/// in the parent and an agent ID in the filename. Only its sidecar connects the two.
pub(crate) fn helpers(files: &Files, ids: &[String], at: i64, sidecars: &mut Sidecars) -> HelperLevels {
    let mut found = HashMap::new();
    if ids.is_empty() {
        return found;
    }
    let mut read = |harness, id: &str, path: &Path| {
        if let Some(level) = latest(harness, path, 0, true) {
            found.insert(id.to_string(), level);
        }
    };
    match files {
        Files::Claude(parent) => {
            let folder = parent.with_extension("").join("subagents");
            let mut calls = Vec::new();
            for id in ids {
                if !valid_session_id(id) {
                    continue;
                }
                let path = folder.join(format!("agent-{id}.jsonl"));
                if path.is_file() {
                    read(Harness::Claude, id, &path);
                } else {
                    calls.push(id.as_str());
                }
            }
            if !calls.is_empty() {
                for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
                    let name = entry.file_name();
                    let Some(stem) = name.to_str().and_then(|name| name.strip_suffix(".meta.json")) else { continue };
                    if !stem.strip_prefix("agent-").is_some_and(valid_session_id) {
                        continue;
                    }
                    if !sidecars.contains_key(stem) {
                        let Ok(meta) = serde_json::from_slice::<Value>(&head(&entry.path(), 16 * 1024)) else { continue };
                        let call = meta["toolUseId"].as_str().filter(|id| valid_session_id(id));
                        sidecars.insert(stem.to_string(), call.map(str::to_string));
                    }
                    let Some(call) = sidecars[stem].as_deref() else { continue };
                    if let Some(index) = calls.iter().position(|id| *id == call) {
                        read(Harness::Claude, call, &folder.join(format!("{stem}.jsonl")));
                        calls.swap_remove(index);
                        if calls.is_empty() {
                            break;
                        }
                    }
                }
            }
        }
        Files::Codex { home, since } => {
            let mut endings: Vec<_> = ids.iter().filter(|id| valid_session_id(id))
                .map(|id| (id, format!("-{id}.jsonl"))).collect();
            if endings.is_empty() { return found; }
            for path in rollouts(home, *since, at) {
                let Some(name) = path.file_name().and_then(|name| name.to_str()) else { continue };
                if let Some(index) = endings.iter().position(|(_, suffix)| name.ends_with(suffix.as_str())) {
                    let (id, _) = endings.swap_remove(index);
                    read(Harness::Codex, id, &path);
                    if endings.is_empty() { break; }
                }
            }
        }
    }
    found
}
