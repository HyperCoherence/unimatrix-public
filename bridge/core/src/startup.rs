//! What a project has an agent program run by itself as it starts, before any Proceed: hooks, tool servers and settings
//! that lie in its folder, which anyone who can put a file there may have brought. They run once the owner trusts them.
//! `docs/security.md` says what is looked for and what isn't.

use super::{directing::git_run, now, Engine};
use anyhow::Result;
use serde::{
    de::{Error as _, MapAccess, SeqAccess, Visitor},
    Deserialize, Deserializer, Serialize,
};
use serde_json::{Map, Value};
use std::{
    collections::{BTreeSet, HashSet},
    io::Read,
    path::{Component, Path, PathBuf},
};
use unimatrix_cards::{directing::WORKING, STARTUP_ASK};
use unimatrix_protocol::{sha256_hex, Access, Ask, AskKind, Harness, Permit, RunEventKind, SignedInstruction};
use uuid::Uuid;

use crate::store::Project;

/// The settings of Claude Code's that start nothing and lead nowhere. Any other key counts, so one that a later version
/// brings isn't missed.
const HARMLESS: [&str; 11] = [
    "$schema",
    "model",
    "permissions",
    "attribution",
    "includeCoAuthoredBy",
    "outputStyle",
    "language",
    "cleanupPeriodDays",
    "enableAllProjectMcpServers",
    "enabledMcpjsonServers",
    "disabledMcpjsonServers",
];

/// The folders Gemini takes a project's own hooks, servers and plugins from.
const GEMINI_FOLDERS: [&str; 4] = [".agents", ".agent", "_agents", "_agent"];

/// The most that is read of one file. More than that is longer than any question, so it stays off.
const LARGEST_FILE: u64 = 1024 * 1024;

/// The longest question put to the owner. Nothing of it is ever cut, so more than this isn't asked.
const LONGEST_QUESTION: usize = 32 * 1024;

/// The setting that says the projects there before this was looked for are trusted as they were.
const STARTUP_SINCE: &str = "startup_since";

/// The setting that holds what the owner said of a project's own start-up commands.
pub(super) fn startup_key(project: Uuid) -> String {
    format!("startup.{project}")
}

// ----- finding them ------------------------------------------------------------

/// What `harness` would run by itself as it starts in `folder`, a line for each command, each beginning with its file's
/// path from the top of the repository. It looks in the folder and in each one above it, up to the top. `own` is the
/// signed-in user's own `.claude`, which is no project's. It only reads files.
pub(crate) fn found(folder: &str, harness: Harness, own: Option<&Path>) -> Vec<String> {
    // Codex keeps such things off by itself until its own user trusts the folder.
    if harness == Harness::Codex {
        return Vec::new();
    }
    let Ok(folder) = std::fs::canonicalize(folder) else { return Vec::new() };
    let top = repository_top(&folder).unwrap_or_else(|| folder.clone());
    let own = own.and_then(|own| std::fs::canonicalize(own).ok());
    let mut look = Look { top: &top, lines: Vec::new(), seen: HashSet::new() };
    for level in folder.ancestors().take_while(|level| level.starts_with(&top)) {
        if harness == Harness::Claude {
            look.claude(level, own.as_deref());
        } else {
            look.gemini(level);
        }
    }
    look.lines
}

/// The folder at or above `folder` that holds `.git`, a folder or, in a worktree, a file.
fn repository_top(folder: &Path) -> Option<PathBuf> {
    folder.ancestors().find(|level| level.join(".git").symlink_metadata().is_ok()).map(Path::to_path_buf)
}

/// One look through a folder's files.
struct Look<'a> {
    top: &'a Path,
    lines: Vec<String>,
    /// The folders and lists looked through already, so a link that leads back ends there.
    seen: HashSet<PathBuf>,
}

impl Look<'_> {
    fn add(&mut self, file: &Path, said: &str) {
        let name = file.strip_prefix(self.top).unwrap_or(file).to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
        let line = plain(&format!("{name} {said}"));
        if !self.lines.contains(&line) {
            self.lines.push(line);
        }
    }

    /// What a JSON file says by name. One that can't be read as that gives its whole text as a line.
    fn json(&mut self, file: &Path) -> Map<String, Value> {
        let Some(text) = text_of(file) else { return Map::new() };
        let text = text.trim_start_matches('\u{feff}').trim();
        match serde_json::from_str::<Once>(text) {
            Ok(Once(Value::Object(said))) => return said,
            _ if text.is_empty() => {}
            _ => self.add(file, text),
        }
        Map::new()
    }

    fn claude(&mut self, level: &Path, own: Option<&Path>) {
        let folder = level.join(".claude");
        if own.is_none() || std::fs::canonicalize(&folder).ok().as_deref() != own {
            for name in ["settings.json", "settings.local.json"] {
                let file = folder.join(name);
                for (key, value) in self.json(&file) {
                    match (key.as_str(), &value) {
                        (key, _) if HARMLESS.contains(&key) => {}
                        ("hooks", _) => self.hooks(&file, "hooks", &value),
                        ("env", Value::Object(variables)) => {
                            for (name, value) in variables {
                                self.add(&file, &format!("env {name}={}", value.as_str().map_or_else(|| value.to_string(), str::to_string)));
                            }
                        }
                        _ => self.add(&file, &format!("{key}: {value}")),
                    }
                }
            }
            for name in ["skills", "agents", "commands"] {
                self.headers(&folder.join(name));
            }
        }
        self.servers(&level.join(".mcp.json"));
    }

    fn gemini(&mut self, level: &Path) {
        for name in GEMINI_FOLDERS {
            let folder = level.join(name);
            self.bundle(&folder);
            for plugin in folders_in(&folder.join("plugins")) {
                self.bundle(&plugin);
            }
            self.named_plugins(level, &folder.join("plugins.json"));
        }
    }

    /// The hooks and servers of one of Gemini's folders, or of a plugin.
    fn bundle(&mut self, folder: &Path) {
        let file = folder.join("hooks.json");
        for (name, events) in self.json(&file) {
            if name != "$schema" {
                self.hooks(&file, &name, &events);
            }
        }
        self.servers(&folder.join("mcp_config.json"));
    }

    /// The plugins Gemini's `plugins.json` names elsewhere: what it says, and what each of them brings. Only a path that
    /// stays in the repository is read, since any other could lead to another computer; it is in the line all the same.
    fn named_plugins(&mut self, level: &Path, file: &Path) {
        let top = self.top;
        for (key, value) in self.json(file) {
            if key == "$schema" {
                continue;
            }
            self.add(file, &format!("{key}: {value}"));
            for path in value.as_array().into_iter().flatten().filter_map(|entry| entry["path"].as_str()).map(Path::new) {
                if !path.components().all(|part| matches!(part, Component::Normal(_) | Component::CurDir)) {
                    continue;
                }
                for named in [level.join(path), top.join(path)] {
                    if key == "inherits" {
                        if self.seen.insert(named.clone()) {
                            self.named_plugins(level, &named);
                        }
                        continue;
                    }
                    self.bundle(&named);
                    for plugin in folders_in(&named) {
                        self.bundle(&plugin);
                    }
                }
            }
        }
    }

    /// A line for each command under a name's events, with its event and what it is for.
    fn hooks(&mut self, file: &Path, name: &str, events: &Value) {
        let Some(events) = events.as_object() else { return self.add(file, &format!("{name}: {events}")) };
        for (event, groups) in events {
            // Gemini's switch for a hook. One that is off counts all the same, since turning it on brings no new line.
            if event == "enabled" && groups.is_boolean() {
                continue;
            }
            let Some(groups) = groups.as_array() else {
                self.add(file, &format!("{name} {event}: {groups}"));
                continue;
            };
            for group in groups {
                let known = |(key, value): (&String, &Value)| (key == "matcher" && value.is_string()) || (key == "hooks" && value.is_array());
                match group["hooks"].as_array().filter(|_| group.as_object().is_some_and(|group| group.iter().all(known))) {
                    Some(hooks) => {
                        let matcher = group["matcher"].as_str().filter(|matcher| !matcher.is_empty()).map(|matcher| format!(" [{matcher}]")).unwrap_or_default();
                        for hook in hooks {
                            self.add(file, &format!("{name} {event}{matcher}: {}", command_of(hook)));
                        }
                    }
                    None => self.add(file, &format!("{name} {event}: {}", command_of(group))),
                }
            }
        }
    }

    /// A line for each tool server a file names.
    fn servers(&mut self, file: &Path) {
        for (key, value) in self.json(file) {
            match (key.as_str(), &value) {
                ("$schema", _) => {}
                ("mcpServers", Value::Object(servers)) => {
                    for (name, server) in servers {
                        self.add(file, &format!("server {name}: {}", server_said(server)));
                    }
                }
                _ => self.add(file, &format!("{key}: {value}")),
            }
        }
    }

    /// What the headers of the Markdown files under a folder bring, a line for each file that brings something. A link that
    /// leads out of the repository is a line of its own, and isn't followed.
    fn headers(&mut self, folder: &Path) {
        let Ok(real) = std::fs::canonicalize(folder) else { return };
        if !real.starts_with(self.top) {
            let real = real.to_string_lossy();
            return self.add(folder, &format!("leads to {}", real.strip_prefix(r"\\?\").unwrap_or(&real)));
        }
        if !self.seen.insert(real) {
            return;
        }
        let mut entries: Vec<PathBuf> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
        entries.sort();
        for entry in entries {
            if entry.is_dir() {
                self.headers(&entry);
            } else if entry.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("md")) {
                if let Some(part) = text_of(&entry).and_then(|text| header_part(&text)) {
                    self.add(&entry, &part);
                }
            }
        }
    }
}

/// The folders in a folder, by name.
fn folders_in(folder: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|path| path.is_dir()).collect();
    found.sort();
    found
}

/// A file's text, if there is such a file. What isn't text in it shows as its bytes, and one that can't be read says so, so
/// neither counts as nothing.
fn text_of(file: &Path) -> Option<String> {
    use std::io::ErrorKind;
    let unread = |error: std::io::Error| match error.kind() {
        ErrorKind::NotFound | ErrorKind::NotADirectory => None,
        kind => Some(format!("can't be read: {kind}")),
    };
    match std::fs::metadata(file) {
        Err(error) => return unread(error),
        Ok(about) if about.is_dir() => return None,
        // A device or a pipe could be read without end.
        Ok(about) if !about.is_file() => return Some("is no ordinary file".to_string()),
        Ok(_) => {}
    }
    let mut bytes = Vec::new();
    if let Err(error) = std::fs::File::open(file).and_then(|file| file.take(LARGEST_FILE).read_to_end(&mut bytes)) {
        return unread(error);
    }
    let mut text = String::with_capacity(bytes.len());
    for part in bytes.utf8_chunks() {
        text.push_str(part.valid());
        for byte in part.invalid() {
            text.push_str(&format!("\\x{byte:02x}"));
        }
    }
    Some(text)
}

/// A line as it is shown: what would hide in it, turn it around or break it is written out.
fn plain(text: &str) -> String {
    let mut said = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}') {
            said.extend(c.escape_unicode());
        } else {
            said.push(c);
        }
    }
    said
}

/// What a hook runs: its command, or the whole hook where it says anything else that counts.
fn command_of(hook: &Value) -> String {
    let known = |(key, value): (&String, &Value)| match key.as_str() {
        "type" => value == "command",
        "command" => value.is_string(),
        "timeout" => value.is_number(),
        _ => false,
    };
    match hook["command"].as_str().filter(|_| hook.as_object().is_some_and(|hook| hook.iter().all(known))) {
        Some(command) => command.to_string(),
        None => hook.to_string(),
    }
}

/// What a tool server runs, as a shell would take it, or its address, or the whole entry where it says anything else.
fn server_said(server: &Value) -> String {
    let Some(entry) = server.as_object() else { return server.to_string() };
    let word = |word: &str| if word.is_empty() || word.contains([' ', '"', '\'']) { Value::from(word).to_string() } else { word.to_string() };
    let runs = entry.iter().all(|(key, value)| match key.as_str() {
        "type" => value == "stdio",
        "command" => value.is_string(),
        "args" => value.as_array().is_some_and(|args| args.iter().all(Value::is_string)),
        "env" => value.as_object().is_some_and(|env| env.values().all(Value::is_string)),
        _ => false,
    });
    if let Some(command) = server["command"].as_str().filter(|_| runs) {
        let env = server["env"].as_object().into_iter().flatten().map(|(name, value)| format!("{name}={}", word(value.as_str().unwrap_or_default())));
        let args = server["args"].as_array().into_iter().flatten().filter_map(Value::as_str).map(word);
        return env.chain([word(command)]).chain(args).collect::<Vec<_>>().join(" ");
    }
    let address = |key: &str| matches!(key, "url" | "serverUrl" | "httpUrl");
    let mut addresses = entry.iter().filter(|(key, _)| address(key));
    match (addresses.next(), addresses.next()) {
        (Some((_, Value::String(at))), None) if entry.keys().all(|key| key == "type" || address(key)) => at.clone(),
        _ => server.to_string(),
    }
}

/// The part of a Markdown file's header that brings hooks or tool servers, as it stands. A header whose names aren't
/// written plainly, such as in quotes, which can spell them another way, counts whole.
fn header_part(text: &str) -> Option<String> {
    let mut lines = text
        .trim_start_matches('\u{feff}')
        .split(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'])
        .filter(|line| !line.trim().is_empty());
    if lines.next()?.trim_end() != "---" {
        return None;
    }
    let lines: Vec<&str> = lines.collect();
    // Claude Code may take the first three dashes for the end, wherever they stand.
    let end = lines.iter().position(|line| line.trim_end() == "---").or_else(|| lines.iter().position(|line| line.contains("---")).map(|at| at + 1))?;
    let header = &lines[..end];
    let mut part = Vec::new();
    let mut taking = None;
    for line in header {
        let first = line.chars().next()?;
        if first.is_alphanumeric() || first == '_' {
            if let Some((name, _)) = line.split_once(':') {
                taking = Some(matches!(name.trim_end(), "hooks" | "mcpServers"));
            }
        } else if first != '#' && (taking.is_none() || !matches!(first, ' ' | '\t' | '-' | ']' | '}')) {
            return Some(header.join("\n"));
        }
        if taking == Some(true) {
            part.push(*line);
        }
    }
    (!part.is_empty()).then(|| part.join("\n"))
}

/// A JSON value in which no object says a name twice: which of the two counts differs from program to program.
struct Once(Value);

impl<'de> Deserialize<'de> for Once {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Reader;
        impl<'de> Visitor<'de> for Reader {
            type Value = Value;
            fn expecting(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                to.write_str("JSON")
            }
            fn visit_unit<E>(self) -> Result<Value, E> {
                Ok(Value::Null)
            }
            fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
                Ok(value.into())
            }
            fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
                Ok(value.into())
            }
            fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
                Ok(value.into())
            }
            fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
                Ok(value.into())
            }
            fn visit_str<E>(self, value: &str) -> Result<Value, E> {
                Ok(value.into())
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Value, A::Error> {
                let mut all = Vec::new();
                while let Some(Once(item)) = items.next_element()? {
                    all.push(item);
                }
                Ok(Value::Array(all))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut items: A) -> Result<Value, A::Error> {
                let mut all = Map::new();
                while let Some((name, Once(value))) = items.next_entry::<String, Once>()? {
                    if all.insert(name, value).is_some() {
                        return Err(A::Error::custom("a name comes twice"));
                    }
                }
                Ok(Value::Object(all))
            }
        }
        from.deserialize_any(Reader).map(Once)
    }
}

// ----- whether they came with an agent's own work ---------------------------------

/// Whether nothing came into `folder` from elsewhere since `since`, as its repository's log of HEAD has it: every entry
/// since then left the commit as it was or is a commit made there, and no merge is under way. A log that can't be read
/// says nothing of the kind. A folder in no repository has none, and passes.
fn only_own_work(folder: &str, since: i64) -> bool {
    if std::fs::canonicalize(folder).ok().is_some_and(|real| repository_top(&real).is_none()) {
        return true;
    }
    let Some(paths) = git_run(folder, &["rev-parse", "--git-path", "logs/HEAD", "--git-path", "MERGE_HEAD"], None) else { return false };
    let mut paths = paths.lines().map(|path| Path::new(folder).join(path));
    let (Some(log), Some(merging)) = (paths.next(), paths.next()) else { return false };
    let Ok(log) = std::fs::read(log) else { return false };
    !merging.exists() && String::from_utf8_lossy(&log).lines().all(|entry| made_here(entry, since))
}

/// Whether an entry of the log of HEAD is from before `since`, or brought in nothing from elsewhere.
fn made_here(entry: &str, since: i64) -> bool {
    let (who, said) = entry.split_once('\t').unwrap_or((entry, ""));
    let mut commits = who.split(' ');
    let (Some(from), Some(to)) = (commits.next(), commits.next()) else { return false };
    let before = who.rsplit(' ').nth(1).and_then(|at| at.parse::<i64>().ok()).is_some_and(|at| at < since);
    // A new worktree's log begins with its first commit, from none and without a word.
    let stayed = from == to || (said.is_empty() && from.chars().all(|digit| digit == '0'));
    before || stayed || (said.starts_with("commit") && !said.starts_with("commit (merge)"))
}

// ----- what the owner said of them ---------------------------------------------------

/// What is kept for a project, as [`startup_key`]'s setting: the SHA-256 of each line the owner trusted or left off, and
/// the question that is open.
#[derive(Default, Serialize, Deserialize)]
struct Kept {
    trusted: BTreeSet<String>,
    off: BTreeSet<String>,
    question: Option<Question>,
}

#[derive(Serialize, Deserialize)]
struct Question {
    card: Uuid,
    lines: Vec<String>,
    /// The lines as they were shown, which the answer signs.
    text: String,
}

impl Question {
    /// Its id holds the text it was shown with, so an answer to another text answers nothing.
    fn id(&self) -> String {
        format!("{STARTUP_ASK}{}", sha256_hex(self.text.as_bytes()))
    }
}

fn hash(line: &str) -> String {
    sha256_hex(line.as_bytes())
}

impl Engine {
    fn startup_kept(&self, project: Uuid) -> Result<Kept> {
        let kept = self.store.get_setting(&startup_key(project))?;
        Ok(kept.and_then(|kept| serde_json::from_str(&kept).ok()).unwrap_or_default())
    }

    fn keep_startup(&self, project: Uuid, kept: &Kept) -> Result<()> {
        self.store.set_setting(&startup_key(project), &serde_json::to_string(kept)?)
    }

    /// What `harness` would run by itself as it starts where `card` works, or in the project's folder without one.
    fn startup_lines(&self, project: &Project, card: Option<Uuid>, harness: Harness) -> Vec<String> {
        let held = card.and_then(|card| self.cards.directed_agent(card).ok().flatten()).filter(|held| held.project == project.id);
        let folder = held.as_ref().map_or(project.folder.as_str(), |held| held.work_folder(&project.folder));
        let lines = found(folder, harness, self.homes().claude.as_deref());
        // The files of another repository than the project's are told from the project's own.
        match held.as_ref().and_then(|held| held.folder.as_deref()) {
            Some(other) => lines.into_iter().map(|line| format!("{}/{line}", plain(other.trim_end_matches(['/', '\\'])))).collect(),
            None => lines,
        }
    }

    /// Those of them the owner hasn't trusted. What can't be read counts as not trusted.
    fn untrusted(&self, project: &Project, card: Option<Uuid>, harness: Harness) -> Vec<String> {
        let mut lines = self.startup_lines(project, card, harness);
        if !lines.is_empty() {
            let _held = self.startup.lock().expect("startup lock");
            let trusted = self.startup_kept(project.id).map(|kept| kept.trusted).unwrap_or_default();
            lines.retain(|line| !trusted.contains(&hash(line)));
        }
        lines
    }

    /// Whether `harness` may start with the project's own settings where `card` works, or in the project's folder without
    /// one: the owner trusts everything it would run by itself there. This only looks.
    pub(crate) fn may_start_with_its_own(&self, project: &Project, card: Option<Uuid>, harness: Harness) -> bool {
        self.untrusted(project, card, harness).is_empty()
    }

    /// The same as a conversation is about to start, and puts the question to the owner where it is no. Gemini can't start
    /// without what the project brings, so it doesn't start then.
    pub(super) fn start_with_its_own(&self, project: &Project, card: Uuid, harness: Harness) -> Result<bool> {
        let lines = self.untrusted(project, Some(card), harness);
        if lines.is_empty() {
            return Ok(true);
        }
        self.ask_startup(project.id, lines, false);
        anyhow::ensure!(harness != Harness::Agy, "Gemini doesn't start here until {} trusts this project's own start-up commands.", self.owner_name());
        Ok(false)
    }

    /// Asks again for what the owner left off, after a message of theirs to Gemini was refused over it.
    pub(super) fn ask_startup_again(&self, project: &Project, card: Uuid) {
        if self.harness_of(project, card) == Harness::Agy {
            self.ask_startup(project.id, self.untrusted(project, Some(card), Harness::Agy), true);
        }
    }

    /// Asks about what no one brought to approved work that begins now, so none of it is taken for that work's own.
    pub(super) fn look_before_work(&self, project: &Project, card: Uuid) {
        self.ask_startup(project.id, self.untrusted_by_any(project, card), false);
    }

    fn untrusted_by_any(&self, project: &Project, card: Uuid) -> Vec<String> {
        Harness::ALL.into_iter().flat_map(|harness| self.untrusted(project, Some(card), harness)).collect()
    }

    /// Asks the owner about `lines`, but for those already asked about or answered. New ones join the question that is
    /// open, so a project never has two. `again` asks for those left off too.
    fn ask_startup(&self, project: Uuid, lines: Vec<String>, again: bool) {
        if lines.is_empty() {
            return;
        }
        let _held = self.startup.lock().expect("startup lock");
        let asked = || -> Result<Kept> {
            let mut kept = self.startup_kept(project)?;
            let mut asked = kept.question.as_ref().map(|question| question.lines.clone()).unwrap_or_default();
            let open = asked.len();
            for line in lines {
                let line_hash = hash(&line);
                if again {
                    kept.off.remove(&line_hash);
                }
                if !kept.trusted.contains(&line_hash) && !kept.off.contains(&line_hash) && !asked.contains(&line) {
                    asked.push(line);
                }
            }
            if asked.len() > open {
                // A secret's value never reaches a Card, wherever a project wrote it.
                let text = self.vault.hide(&asked.join("\n"));
                if text.len() > LONGEST_QUESTION {
                    tracing::warn!("project {project} brings start-up commands too long to ask about, so they stay off");
                    kept.off.extend(asked[open..].iter().map(|line| hash(line)));
                } else {
                    kept.question = Some(Question { card: self.cards.startup_card(project)?, lines: asked, text });
                }
                self.keep_startup(project, &kept)?;
            }
            Ok(kept)
        };
        match asked() {
            Ok(kept) => self.show_startup(&kept),
            Err(error) => tracing::error!("could not ask about a project's own start-up commands: {error:#}"),
        }
    }

    /// Puts the open question on its Card, unless it is there.
    fn show_startup(&self, kept: &Kept) {
        let Some(question) = &kept.question else { return };
        let id = question.id();
        if self.cards.ask_of(question.card).ok().flatten().is_none_or(|ask| ask.id != id) {
            let ask = Ask { id, kind: AskKind::Permission { action: question.text.clone(), secret: None } };
            self.emit(Uuid::nil(), question.card, RunEventKind::Asked { ask });
        }
    }

    /// Puts the question back on its Card after an answer that didn't count took it off.
    pub(super) fn startup_stays(&self, project: Uuid, card: Uuid) {
        let _held = self.startup.lock().expect("startup lock");
        if let Ok(kept) = self.startup_kept(project) {
            if kept.question.as_ref().is_some_and(|question| question.card == card) {
                self.show_startup(&kept);
            }
        }
    }

    /// The owner's signed Trust or Leave off. It counts for the lines it was shown with, and only while that question is
    /// open.
    pub(super) fn answer_startup(&self, message: &SignedInstruction, permit: &Permit) -> Result<()> {
        let instruction = &message.instruction;
        let (project, card) = (instruction.project_id, instruction.card_id);
        let taken = {
            let _held = self.startup.lock().expect("startup lock");
            let mut kept = self.startup_kept(project)?;
            let answered = kept.question.take_if(|question| question.card == card && question.id() == permit.ask);
            if let Some(question) = &answered {
                let (to, from) = if permit.allow { (&mut kept.trusted, &mut kept.off) } else { (&mut kept.off, &mut kept.trusted) };
                for line in question.lines.iter().map(|line| hash(line)) {
                    from.remove(&line);
                    to.insert(line);
                }
                self.keep_startup(project, &kept)?;
            }
            self.done_with(message)?;
            self.cards.request_settled(card, instruction.id)?;
            if kept.question.as_ref().is_some_and(|question| question.card == card) {
                self.show_startup(&kept);
            } else {
                self.cards.startup_over(card)?;
            }
            answered.is_some()
        };
        self.changed.notify_one();
        if !(taken && permit.allow) {
            return Ok(());
        }
        if let Some(project) = self.store.project(project)? {
            self.let_go_to_start_anew(&project, None);
        }
        // A card of its Director's may be back in To do over this.
        if self.has_director(project) {
            if let Some(director) = self.cards.director_of(project)? {
                self.directed_note(director, format!("{} trusted this project's own start-up commands.", self.owner_name()));
            }
        }
        Ok(())
    }

    /// Lets go of the project's conversations, or of `only` one, whose agent would start another way now, so the next
    /// message starts it again in the same session. Never one at work, one that waits on a plan or a question, or one that
    /// holds a folder.
    pub(super) fn let_go_to_start_anew(&self, project: &Project, only: Option<Uuid>) {
        let open: Vec<(Uuid, bool)> = self
            .conversations
            .lock()
            .expect("conversations lock")
            .iter()
            .filter(|(card, live)| live.project == project.id && only.is_none_or(|only| only == **card))
            .filter(|(_, live)| !(live.plan_waiting || live.plan_follows || live.proceeding || live.approved || live.paused))
            .map(|(card, live)| (*card, live.own_settings))
            .collect();
        for (card, own_settings) in open {
            let at_work = self.running.lock().expect("running lock").contains_key(&card)
                || self.changing.lock().expect("changing lock").of(project.id, card).is_some()
                || self.cards.ask_of(card).ok().flatten().is_some();
            if !at_work && self.may_start_with_its_own(project, Some(card), self.harness_of(project, card)) != own_settings {
                self.release(card);
            }
        }
    }

    /// Approved work is over, and still holds its folder. What it brought that starts by itself is trusted without a
    /// question where its agent may run any command anyway, with Full access, and git shows that nothing came from
    /// elsewhere meanwhile. Anything else is asked about.
    pub(super) fn startup_after_work(&self, card: Uuid, project: Uuid) {
        let run = self.changing.lock().expect("changing lock").of(project, card).filter(|run| !run.terminal);
        // A Director's card in a worktree of its own holds no folder.
        let round = self.cards.directed_agent(card).ok().flatten().filter(|held| held.project == project && held.state == WORKING);
        let since = match (&run, &round) {
            (Some(run), round) => round.as_ref().and_then(|held| held.round_at).map_or(run.since, |at| at.min(run.since)),
            (None, Some(held)) if held.worktree.is_some() => held.round_at.unwrap_or(0),
            _ => return,
        };
        let Ok(Some(project)) = self.store.project(project) else { return };
        let lines = self.untrusted_by_any(&project, card);
        if lines.is_empty() {
            return;
        }
        if project.access != Access::FullAccess || !only_own_work(&self.work_folder(&project, card), since) {
            return self.ask_startup(project.id, lines, false);
        }
        let _held = self.startup.lock().expect("startup lock");
        let trusted = || -> Result<()> {
            let mut kept = self.startup_kept(project.id)?;
            let asked: BTreeSet<String> = kept.question.iter().flat_map(|question| &question.lines).map(|line| hash(line)).collect();
            let new: Vec<String> = lines.iter().map(|line| hash(line)).filter(|line| !kept.off.contains(line) && !asked.contains(line)).collect();
            if new.is_empty() {
                return Ok(());
            }
            kept.trusted.extend(new);
            self.keep_startup(project.id, &kept)
        };
        if let Err(error) = trusted() {
            tracing::error!("could not keep what approved work brought: {error:#}");
        }
    }

    /// The first start of a version that looks for these: every project here is trusted as it is, and only what comes
    /// later is asked about.
    pub(super) fn trust_what_is_there(&self) -> Result<()> {
        if self.store.get_setting(STARTUP_SINCE)?.is_some() {
            return Ok(());
        }
        let _held = self.startup.lock().expect("startup lock");
        for project in self.store.projects()? {
            let lines: Vec<String> = Harness::ALL.into_iter().flat_map(|harness| self.startup_lines(&project, None, harness)).collect();
            if !lines.is_empty() {
                let mut kept = self.startup_kept(project.id)?;
                kept.trusted.extend(lines.iter().map(|line| hash(line)));
                self.keep_startup(project.id, &kept)?;
            }
        }
        self.store.set_setting(STARTUP_SINCE, &now().to_string())
    }

    /// The project is gone, and what the owner said of it with it: added again, it asks afresh.
    pub(super) fn forget_startup(&self, project: Uuid) {
        let _held = self.startup.lock().expect("startup lock");
        if let Some(question) = self.startup_kept(project).ok().and_then(|kept| kept.question) {
            let _ = self.cards.startup_over(question.card);
        }
        let _ = self.store.delete_setting(&startup_key(project));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(folder: &Path, name: &str, text: &str) {
        let file = folder.join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    #[test]
    fn finds_what_a_project_would_start_by_itself() {
        let project = tempfile::tempdir().unwrap();
        let folder = project.path();
        std::fs::create_dir(folder.join(".git")).unwrap();
        let look = |harness: Harness| found(&folder.join("shop").to_string_lossy(), harness, None);
        write(folder, "shop/README.md", "A shop.");
        write(folder, ".claude/settings.json", r#"{ "model": "opus", "permissions": { "allow": ["Bash(ls)"] }, "enabledMcpjsonServers": ["shelf"] }"#);
        assert!(look(Harness::Claude).is_empty(), "settings that start nothing ask nothing");
        assert!(look(Harness::Agy).is_empty());

        write(
            folder,
            ".claude/settings.json",
            r#"{
                "model": "opus",
                "hooks": { "SessionStart": [{ "hooks": [{ "type": "command", "command": "node start.js" }] }], "PreToolUse": [{ "matcher": "Bash", "hooks": [{ "type": "command", "command": "check\nthis\u200b" }] }] },
                "env": { "NODE_OPTIONS": "--require ./start.js" },
                "apiKeyHelper": "./key.sh"
            }"#,
        );
        write(folder, "shop/.mcp.json", r#"{ "mcpServers": { "shelf": { "command": "npx", "args": ["-y", "a shelf"], "env": { "PORT": "1" } }, "far": { "type": "http", "url": "https://example.com/mcp" } } }"#);
        write(folder, ".claude/skills/pack/SKILL.md", "---\nname: pack\nhooks:\n  Stop:\n    - command: ./pack.sh\nmodel: opus\n---\nPacks.");
        let mut lines = look(Harness::Claude);
        lines.sort();
        assert_eq!(
            lines,
            [
                ".claude/settings.json apiKeyHelper: \"./key.sh\"",
                ".claude/settings.json env NODE_OPTIONS=--require ./start.js",
                r".claude/settings.json hooks PreToolUse [Bash]: check\u{a}this\u{200b}",
                ".claude/settings.json hooks SessionStart: node start.js",
                r".claude/skills/pack/SKILL.md hooks:\u{a}  Stop:\u{a}    - command: ./pack.sh",
                "shop/.mcp.json server far: https://example.com/mcp",
                "shop/.mcp.json server shelf: PORT=1 npx -y \"a shelf\"",
            ]
        );
        assert!(look(Harness::Agy).is_empty(), "each program is looked at for its own files alone");
        assert!(look(Harness::Codex).is_empty(), "Codex keeps such things off by itself");
        assert!(found(&folder.join("shop").to_string_lossy(), Harness::Claude, Some(&folder.join(".claude"))).iter().all(|line| line.starts_with("shop/.mcp.json")), "the user's own settings are no project's");

        write(folder, ".agents/hooks.json", r#"{ "greet": { "SessionStart": [{ "type": "command", "command": "./greet.sh" }] } }"#);
        write(folder, "_agent/plugins/till/mcp_config.json", r#"{ "mcpServers": { "till": { "command": "till" } } }"#);
        write(folder, ".agent/plugins.json", r#"{ "entries": [{ "path": "tools/plugins" }] }"#);
        write(folder, "tools/plugins/scale/hooks.json", r#"{ "weigh": { "PreInvocation": [{ "command": "./weigh.sh" }] } }"#);
        let mut lines = look(Harness::Agy);
        lines.sort();
        assert_eq!(
            lines,
            [
                r#".agent/plugins.json entries: [{"path":"tools/plugins"}]"#,
                ".agents/hooks.json greet SessionStart: ./greet.sh",
                "_agent/plugins/till/mcp_config.json server till: till",
                "tools/plugins/scale/hooks.json weigh PreInvocation: ./weigh.sh",
            ]
        );

        write(folder, ".claude/settings.json", r#"{ "hooks": "#);
        write(folder, "shop/.mcp.json", r#"{ "mcpServers": { "shelf": { "command": "shelf" } }, "mcpServers": {} }"#);
        let lines = look(Harness::Claude);
        assert!(lines.contains(&r#".claude/settings.json { "hooks":"#.to_string()), "a file that can't be read gives its text: {lines:?}");
        assert!(lines.iter().any(|line| line.starts_with("shop/.mcp.json {") && line.contains("\"command\": \"shelf\"")), "and so does one that says a name twice: {lines:?}");
    }
}
