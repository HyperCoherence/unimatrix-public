//! What a Project Agent is doing, a step at a time: the lines Home shows under
//! an agent while it works, such as "Running npm test" or "Editing src/cart.ts".
//!
//! Claude Code, Codex and Gemini report every tool call, both in a run's output
//! and in the session files they keep. A step has its exact words, which the App
//! shows in a tooltip, and a kind, such as `reading`, which it puts in plain words
//! on screen. A command's kind is worked out from what it runs; one that isn't
//! known for sure stays a `command`.
//!
//! Steps are held in memory only, and only the last few, since they are there to
//! show the work moving, not to record it. Each has a number, so that the App
//! can tell a new one from the last, also when both say the same.

use serde::{Serialize, Serializer};
use serde_json::Value;
use unimatrix_protocol::cut;

/// A step is one line on a tile.
pub const MAX_CHARS: usize = 80;
/// How many steps are kept and sent: the one under way and those before it.
pub const KEPT: usize = 8;

/// A step as an agent's program reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewStep {
    /// The tool call it belongs to, when the program names it. The same call again tells more of the same step.
    pub id: Option<String>,
    /// What is being done, in one word, such as `reading` or `command`.
    pub kind: &'static str,
    /// What is being done, with what it acts on.
    pub text: String,
}

impl NewStep {
    pub(crate) fn new(kind: &'static str, text: impl Into<String>) -> NewStep {
        NewStep { id: None, kind, text: text.into() }
    }

    /// The same step, of the tool call with this ID.
    pub(crate) fn of(mut self, id: Option<&str>) -> NewStep {
        self.id = id.filter(|id| !id.is_empty()).map(str::to_string);
        self
    }
}

/// A step in UniMatrix's own words, whose kind they tell.
impl From<String> for NewStep {
    fn from(text: String) -> NewStep {
        NewStep { id: None, kind: activity_kind(&text), text }
    }
}

impl From<&str> for NewStep {
    fn from(text: &str) -> NewStep {
        text.to_string().into()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Step {
    pub text: String,
    /// When it started, in seconds since 1970, by this machine's clock.
    pub at: i64,
    /// Its number, higher than that of every step before it. Only the order means anything.
    pub seq: u64,
    pub kind: &'static str,
    /// How many steps of this kind in a row end with this one, also when the first of them are no longer kept.
    pub count: u32,
    #[serde(skip)]
    id: Option<String>,
}

/// The last few steps, oldest first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trail {
    steps: Vec<Step>,
    /// The highest number a step was given.
    seq: u64,
}

impl Serialize for Trail {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.steps.serialize(serializer)
    }
}

impl Trail {
    /// Adds a step of a run, numbered one after the last.
    pub fn push(&mut self, step: NewStep, at: i64) {
        self.push_as(step, at, self.seq + 1);
    }

    /// Adds a step with its own number. A tool call that is here already tells more of its step, and one that is not
    /// is a step of its own, also with the same words as the last. Without a call, the same words twice in a row count
    /// once. Thinking is only ever the step under way: what it led to takes its place.
    pub fn push_as(&mut self, step: NewStep, at: i64, seq: u64) {
        if step.text.is_empty() {
            return;
        }
        let known = step.id.as_ref().and_then(|id| self.steps.iter().position(|known| known.id.as_ref() == Some(id)));
        if let Some(index) = known {
            self.steps[index].text = step.text;
            self.becomes(index, step.kind);
            return;
        }
        if step.id.is_none() && self.steps.last().is_some_and(|last| last.text == step.text) {
            return;
        }
        if self.steps.last().is_some_and(|last| last.text == THINKING) {
            self.steps.pop();
        }
        self.steps.push(Step { text: step.text, at, seq, kind: step.kind, count: 1, id: step.id });
        self.count_from(self.steps.len() - 1);
        self.seq = self.seq.max(seq);
        if self.steps.len() > KEPT {
            self.steps.remove(0);
        }
    }

    /// Puts what a step turned out to be in the place it held, with its number, or takes the step away when that is
    /// nothing to show. False when the step of that call is not here.
    pub fn settle(&mut self, id: &str, step: Option<NewStep>, at: i64) -> bool {
        let Some(index) = self.steps.iter().position(|known| known.id.as_deref() == Some(id)) else { return false };
        match step {
            Some(step) => {
                let place = &mut self.steps[index];
                (place.text, place.at, place.id) = (step.text, at, step.id);
                self.becomes(index, step.kind);
            }
            None => {
                self.steps.remove(index);
                // What the first one kept counts of those before it, it goes on counting.
                if index > 0 {
                    self.count_from(index);
                }
            }
        }
        true
    }

    /// Gives a step another kind, and those after it their counts.
    fn becomes(&mut self, index: usize, kind: &'static str) {
        if self.steps[index].kind != kind {
            self.steps[index].kind = kind;
            self.count_from(index);
        }
    }

    /// Counts the steps from this one on, each by the one before it.
    fn count_from(&mut self, first: usize) {
        for index in first..self.steps.len() {
            let kind = self.steps[index].kind;
            let before = index.checked_sub(1).map(|before| &self.steps[before]).filter(|before| before.kind == kind);
            let count = before.map_or(0, |before| before.count) + 1;
            self.steps[index].count = count;
        }
    }

    /// The same steps, each said through `hide`.
    pub fn hidden(&self, hide: impl Fn(&str) -> String) -> Trail {
        Trail { steps: self.steps.iter().map(|step| Step { text: hide(&step.text), ..step.clone() }).collect(), seq: self.seq }
    }

    pub fn clear(&mut self) {
        self.steps.clear();
    }

    pub fn steps(&self) -> &[Step] {
        &self.steps
    }
}

/// The steps in a line of Claude Code's output or of its session file: every
/// tool call of an answer in order, or that it is thinking.
pub fn claude(value: &Value) -> Vec<NewStep> {
    let mut steps = Vec::new();
    if value["type"] != "assistant" {
        return steps;
    }
    let mut thinking = false;
    for part in value["message"]["content"].as_array().into_iter().flatten() {
        match part["type"].as_str() {
            Some("tool_use") => {
                if let Some(step) = claude_tool(part["name"].as_str().unwrap_or_default(), &part["input"]) {
                    steps.push(step.of(part["id"].as_str()));
                    thinking = false;
                }
            }
            Some("thinking" | "redacted_thinking") => thinking = true,
            _ => {}
        }
    }
    if thinking {
        steps.push(THINKING.into());
    }
    steps
}

pub(crate) const THINKING: &str = "Thinking";

/// A verb and what it acts on, or the verb's own wording when there is nothing to name.
fn doing(kind: &'static str, verb: &str, what: &str, otherwise: &str) -> NewStep {
    let what = what.trim();
    NewStep::new(kind, if what.is_empty() { otherwise.to_string() } else { format!("{verb} {what}") })
}

/// A piece of work in the agent's own words. Their verb says nothing sure about what is being done.
fn own_words(words: &str, otherwise: &str) -> NewStep {
    let words = words.trim();
    NewStep::new("working", if words.is_empty() { otherwise } else { words })
}

/// A tool call of Claude Code's. Nothing for one that shows nothing.
fn claude_tool(name: &str, input: &Value) -> Option<NewStep> {
    let field = |key: &str| input[key].as_str().unwrap_or_default();
    Some(match name {
        "Bash" | "PowerShell" => running(field("command")),
        "Read" => doing("reading", "Reading", field("file_path"), "Reading a file"),
        "Edit" | "MultiEdit" => doing("editing", "Editing", field("file_path"), "Editing a file"),
        "NotebookEdit" => doing("editing", "Editing", field("notebook_path"), "Editing a notebook"),
        "Write" => doing("writing", "Writing", field("file_path"), "Writing a file"),
        "Grep" => doing("searching", "Searching for", field("pattern"), "Searching the project"),
        "Glob" => doing("listing", "Looking for", field("pattern"), "Looking for files"),
        "WebFetch" => doing("browsing", "Reading", field("url"), "Reading a web page"),
        "WebSearch" => doing("browsing", "Searching the web for", field("query"), "Searching the web"),
        // A helper's work is the agent's own, so it reads as what is being done.
        "Task" | "Agent" => own_words(field("description"), "Working on part of it"),
        "TodoWrite" => planned(&input["todos"], "activeForm", "content", "status", "in_progress"),
        "ExitPlanMode" => "Finishing its plan".into(),
        "Skill" => doing("tool", "Using", field("skill"), "Using a skill"),
        _ => match name.strip_prefix("mcp__").and_then(|rest| rest.split_once("__")) {
            Some((server, tool)) => return mcp_step(server, tool, input),
            None => doing("tool", "Using", name, "Working"),
        },
    })
}

/// UniMatrix's own tools that are no step: what `say` says is heard.
const SILENT: &[&str] = &["say"];

/// One of UniMatrix's own tools, by what it does. Every program's calls of them read the same. Only `ask` starts with
/// "Asking": whom it names is whose agent is being asked.
fn own_tool(tool: &str, input: &Value) -> Option<NewStep> {
    let text = match tool {
        // Asking another project's agent, in a room or outside one.
        "ask" => return Some(doing("asking", "Asking", input["member"].as_str().unwrap_or_default(), "Asking another agent")),
        "whiteboard_look" => "Looking at the whiteboard",
        "whiteboard_edit" => "Drawing on the whiteboard",
        "whiteboard_choices" => "Putting choices on the whiteboard",
        "picture_look" => "Looking at a picture",
        "file_read" => "Reading a file",
        "sessions_list" => "Looking through earlier sessions",
        "session_read" => "Reading an earlier session",
        "board_list" => "Looking at the board",
        "board_history" => "Reading card history",
        "board_read" => "Reading a board card",
        "board_add" => "Adding a board card",
        "board_update" => "Updating a board card",
        "board_start" => "Starting board cards",
        "show_image" => "Showing an image",
        // Never which: a secret's name is for whoever is asked to allow it.
        "secret" => "Requesting a secret",
        "notes_read" => "Reading its notes",
        "notes_write" => "Writing its notes",
        "notes_archive" => "Archiving its notes",
        "notes_search" => "Searching its notes",
        "git_status" | "git_diff" | "git_log" => "Checking the repository",
        "hand_out" => "Handing out cards",
        "review" => "Reviewing a card",
        "answer_agent" => "Answering an agent",
        "tell_agent" => "Telling an agent",
        "decision_put" => "Putting a decision",
        "decision_settle" => "Settling a decision",
        _ => return None,
    };
    Some(NewStep::new("tool", text))
}

/// A tool of an MCP server, by what it does when it is one of UniMatrix's own, else by its name and server's. A
/// conversation's own server reads as `unimatrix-bridge`, without the suffix a Gemini process gives it. Codex's
/// scripts write the names with underscores.
fn mcp_step(server: &str, tool: &str, input: &Value) -> Option<NewStep> {
    let name = server.replace('_', "-");
    let conversation = crate::vault::is_conversation_server(&name);
    if conversation || name == "unimatrix" {
        if SILENT.contains(&tool) {
            return None;
        }
        if let Some(step) = own_tool(tool, input) {
            return Some(step);
        }
    }
    let server = if conversation { crate::vault::CONVERSATION_SERVER } else { server };
    Some(NewStep::new("tool", format!("Using {tool} ({server})")))
}

/// A tool the Bridge Service gives Codex itself, without an MCP server.
fn given_tool(tool: &str, input: &Value) -> Option<NewStep> {
    if SILENT.contains(&tool) {
        return None;
    }
    Some(own_tool(tool, input).unwrap_or_else(|| doing("tool", "Using", tool, "Using a tool")))
}

/// The item of a to-do list under way, as the agent words it.
fn planned(items: &Value, wording: &str, fallback: &str, state: &str, under_way: &str) -> NewStep {
    let items = items.as_array().map(Vec::as_slice).unwrap_or_default();
    items
        .iter()
        .find(|item| item[state] == under_way)
        .and_then(|item| item[wording].as_str().or_else(|| item[fallback].as_str()))
        .filter(|text| !text.trim().is_empty())
        .map_or_else(|| NewStep::new("planning", "Planning its work"), |text| own_words(text, ""))
}

/// "Running" and the command as the user would type it: its first line with
/// words in it, without the shell it was wrapped in, the change of folder in
/// front of it, or the settings it was given for its environment. Its kind is
/// what the whole of it does.
fn running(command: &str) -> NewStep {
    let line = command.lines().map(str::trim).find(|line| line.chars().any(|c| c.is_ascii_alphabetic())).unwrap_or_default();
    let mut typed = unwrap_shell(line);
    while let Some((first, rest)) = typed.split_once("&&") {
        let first = first.trim();
        if !(first.starts_with("cd ") || first.starts_with("Set-Location ") || first.starts_with("pushd ")) {
            break;
        }
        typed = rest.trim();
    }
    doing(command_kind(command), "Running", without_settings(typed), "Running a command")
}

/// A command without `NAME=value` in front of it, unless that is all there is.
fn without_settings(command: &str) -> &str {
    let mut rest = command;
    loop {
        let name_end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(rest.len());
        let is_setting = name_end > 0 && !rest.as_bytes()[0].is_ascii_digit() && rest[name_end..].starts_with('=');
        if !is_setting {
            break;
        }
        let value = &rest[name_end + 1..];
        let value_end = match value.chars().next() {
            Some(quote @ ('"' | '\'')) => value[1..].find(quote).map(|end| end + 2),
            _ => value.find(char::is_whitespace),
        };
        match value_end {
            Some(end) if !value[end..].trim().is_empty() => rest = value[end..].trim_start(),
            _ => return command,
        }
    }
    rest
}

/// The command inside `bash -lc "…"` or `powershell.exe -Command "…"`.
fn unwrap_shell(command: &str) -> &str {
    for flag in [" -lc ", " -c ", " -Command ", " /c ", " /C "] {
        if let Some((shell, inner)) = command.split_once(flag) {
            let shell = shell.trim_matches('"').replace('\\', "/").to_ascii_lowercase();
            let name = shell.rsplit('/').next().unwrap_or_default();
            if ["bash", "sh", "zsh", "pwsh", "pwsh.exe", "powershell", "powershell.exe", "cmd", "cmd.exe"].contains(&name) {
                return strip_quotes(inner.trim());
            }
        }
    }
    command
}

fn strip_quotes(text: &str) -> &str {
    for quote in ['"', '\''] {
        if let Some(inner) = text.strip_prefix(quote).and_then(|rest| rest.strip_suffix(quote)) {
            return inner;
        }
    }
    text
}

/// A command as the user reads it where it is allowed, without the shell it runs in. The shell goes only from the very
/// front, with its flag right after it, so that nothing else the line runs is left out with it.
pub(crate) fn command_line(command: &Value) -> String {
    let runs = |program: &str, flag: &str| SHELLS.contains(&program_name(program).as_str()) && ["-Command", "-lc", "-c", "/c", "/C"].contains(&flag);
    match command {
        Value::String(line) => {
            let (program, rest) = first_word(line);
            let (flag, inner) = first_word(rest);
            let shown = if runs(program, flag) && !inner.trim().is_empty() { strip_quotes(inner.trim()) } else { line.trim() };
            shown.to_string()
        }
        Value::Array(words) => {
            let words: Vec<&str> = words.iter().filter_map(Value::as_str).collect();
            match words.as_slice() {
                [program, flag, inner @ ..] if runs(program, flag) && !inner.is_empty() => inner.join(" "),
                _ => words.join(" "),
            }
        }
        _ => String::new(),
    }
}

/// A command given as its words, with the shell's own in front when there is one.
fn command_text(command: &Value) -> String {
    match command {
        // Codex's app-server gives the whole shell line, such as `"C:\…\powershell.exe" -Command 'npm test'`.
        Value::String(text) => {
            let is_shell = |program: &str| {
                let name = program.trim().trim_matches('"').rsplit(['\\', '/']).next().unwrap_or_default().to_ascii_lowercase();
                ["powershell", "pwsh", "bash", "sh", "zsh", "cmd"].contains(&name.trim_end_matches(".exe"))
            };
            let inner = [" -Command ", " -lc ", " -c ", " /c ", " /C "]
                .iter()
                .find_map(|flag| text.split_once(flag).filter(|(program, _)| is_shell(program)).map(|(_, rest)| rest.trim()))
                .unwrap_or(text.as_str());
            let quoted = inner.len() >= 2 && (inner.starts_with('\'') && inner.ends_with('\'') || inner.starts_with('"') && inner.ends_with('"'));
            if quoted { inner[1..inner.len() - 1].to_string() } else { inner.to_string() }
        }
        Value::Array(words) => {
            let words: Vec<&str> = words.iter().filter_map(Value::as_str).collect();
            match words.iter().position(|word| ["-lc", "-c", "-Command", "/c", "/C"].contains(word)) {
                Some(flag) if flag + 1 < words.len() => words[flag + 1..].join(" "),
                _ => words.join(" "),
            }
        }
        _ => String::new(),
    }
}

const SHELLS: &[&str] = &["bash", "sh", "zsh", "pwsh", "powershell", "cmd"];
/// Commands that only set the scene for the others, or shape what they say, with PowerShell's short names for them.
const SCENE: &[&str] = &[
    "cd", "chdir", "sl", "set-location", "pushd", "push-location", "popd", "pop-location", "echo", "write-output", "write-host", "sleep", "start-sleep",
    "select", "select-object", "where", "where-object", "?", "foreach", "foreach-object", "%", "measure", "measure-object", "sort", "sort-object",
    "out-string", "out-null", "convertto-json", "convertfrom-json", "join-path", "split-path",
];
/// Words in front of a command, or of a condition.
const LEADING: &[&str] = &["if", "elseif", "elif", "else", "while", "until", "do", "then"];
/// Words whose own line runs nothing.
const CONTROL: &[&str] = &[
    "for", "foreach", "switch", "case", "esac", "function", "param", "return", "exit", "break", "continue", "throw", "done", "fi", "try", "catch", "finally",
    "begin", "process", "end", "in", "default", "set", "export", "local", "true", "false",
];
const TESTERS: &[&str] = &["pytest", "vitest", "jest", "ctest"];
const BUILDERS: &[&str] = &["tsc", "make", "msbuild", "rustc"];
/// Tools that test or build by the words after them.
const TOOLS: &[&str] = &["cargo", "npm", "pnpm", "yarn", "go", "dotnet", "node"];

/// What a command does, in one word, as far as its words tell for sure: `testing` or `building` when any part of it
/// does, `reading`, `searching` or `listing` when every part only looks, by the first of them, else `command`. An edit
/// is never guessed.
pub(crate) fn command_kind(command: &str) -> &'static str {
    let script = without_here_text(inside_shell(command.trim()));
    // A backslash before a quote is a path's end in PowerShell and an escape in bash. A quote that stays open either
    // way leaves it unknown where one command ends and the next begins.
    let Some(pieces) = commands_in(&script, false).or_else(|| commands_in(&script, true)) else { return "command" };
    let kinds: Vec<&'static str> = pieces.iter().filter_map(piece_kind).collect();
    if let Some(kind) = ["testing", "building", "debugging"].into_iter().find(|kind| kinds.contains(kind)) {
        return kind;
    }
    match kinds.first() {
        Some(&first) if !kinds.contains(&"command") => first,
        _ => "command",
    }
}

/// The text a shell is given to run, as in `bash -lc "…"`, or the command itself when it starts no shell.
fn inside_shell(command: &str) -> &str {
    let (program, mut rest) = first_word(command);
    if !SHELLS.contains(&program_name(program).as_str()) {
        return command;
    }
    let mut after_flag = false;
    loop {
        let (word, after) = first_word(rest);
        if ["-lc", "-c", "-command", "/c"].contains(&word.to_ascii_lowercase().as_str()) {
            return strip_quotes(after.trim());
        }
        // A flag may have its value after it, as in `-ExecutionPolicy Bypass`.
        let is_flag = word.starts_with(['-', '/']);
        if word.is_empty() || !(is_flag || after_flag) {
            return command;
        }
        after_flag = is_flag;
        rest = after;
    }
}

/// The first word of a command, without quotes around it, and what follows it.
fn first_word(text: &str) -> (&str, &str) {
    let text = text.trim_start();
    if let Some(quote @ ('"' | '\'')) = text.chars().next() {
        if let Some(end) = text[1..].find(quote) {
            return (&text[1..end + 1], &text[end + 2..]);
        }
    }
    text.split_at(text.find(char::is_whitespace).unwrap_or(text.len()))
}

/// A program's bare name, as in `C:\Tools\rg.exe`.
fn program_name(program: &str) -> String {
    let name = program.rsplit(['\\', '/']).next().unwrap_or_default().to_ascii_lowercase();
    let bare = [".exe", ".cmd", ".ps1"].into_iter().find_map(|ending| name.strip_suffix(ending));
    bare.unwrap_or(name.as_str()).to_string()
}

/// A script without what its here-strings and here-documents hold, which is text it passes on and not what it runs.
fn without_here_text(script: &str) -> String {
    let lines: Vec<&str> = script.lines().collect();
    let mut kept = String::with_capacity(script.len());
    let mut at = 0;
    while at < lines.len() {
        let mut line = lines[at].trim_end().to_string();
        at += 1;
        // In PowerShell `@'` at the end of a line opens one, and `'@` at the start of another closes it.
        loop {
            let held = ["'", "\""].into_iter().find_map(|quote| {
                let before = line.strip_suffix(format!("@{quote}").as_str())?;
                let end = at + lines[at..].iter().position(|line| line.starts_with(format!("{quote}@").as_str()))?;
                Some((format!("{before}''{}", lines[end][2..].trim_end()), end + 1))
            });
            let Some((joined, next)) = held else { break };
            line = joined;
            at = next;
        }
        // In bash `<<WORD` takes the lines up to the one that only says WORD.
        let held = line.split_once("<<").and_then(|(before, rest)| {
            let word = rest.trim_start_matches('-').trim_start().trim_start_matches(['"', '\'', '\\']);
            let (word, after) = word.split_at(word.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(word.len()));
            let length = lines[at..].iter().position(|line| !word.is_empty() && line.trim() == word)?;
            Some((format!("{before} {}", after.trim_start_matches(['"', '\''])), at + length + 1))
        });
        if let Some((joined, next)) = held {
            line = joined;
            at = next;
        }
        kept.push_str(&line);
        kept.push('\n');
    }
    kept
}

/// One command of a script.
#[derive(Default)]
struct Piece {
    text: String,
    /// The same with what its quotes hold blanked out, for what the shell itself reads.
    bare: String,
}

/// The commands of a script, split where one ends, at a pipe and at a block's braces, never inside quotes. Nothing when
/// a quote stays open. `escapes` says whether a backslash keeps the quote after it from closing.
fn commands_in(script: &str, escapes: bool) -> Option<Vec<Piece>> {
    let chars: Vec<char> = script.chars().collect();
    let mut pieces = Vec::new();
    let mut piece = Piece::default();
    let mut quote: Option<char> = None;
    let mut blocks = 0;
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        let ahead = chars.get(at + 1).copied();
        if let Some(open) = quote {
            let next = ahead.filter(|_| open == '"' && (c == '`' || c == '\\' && escapes));
            piece.text.push(c);
            piece.bare.push(if c == open && next.is_none() { c } else { '_' });
            at += 1;
            if let Some(next) = next {
                piece.text.push(next);
                piece.bare.push('_');
                at += 1;
            } else if c == open {
                quote = None;
            }
            continue;
        }
        let before = piece.text.chars().next_back().unwrap_or(' ');
        let spaced = before.is_whitespace();
        at += 1;
        let ends = match c {
            ';' | '|' | '\n' => true,
            '&' if ahead == Some('&') => {
                at += 1;
                true
            }
            // On its own, it leaves what is before it running in bash. In front, PowerShell calls what follows.
            '&' => spaced && !piece.text.trim().is_empty() && ahead.is_none_or(char::is_whitespace),
            '{' if spaced || matches!(before, '(' | ')' | '=' | ',' | '@') => {
                blocks += 1;
                true
            }
            '}' if blocks > 0 => {
                blocks -= 1;
                true
            }
            _ => false,
        };
        if ends {
            pieces.push(std::mem::take(&mut piece));
            continue;
        }
        // A line carried on in the next one.
        if matches!(c, '\\' | '`') && spaced && ahead == Some('\n') {
            at += 1;
            piece.text.push(' ');
            piece.bare.push(' ');
            continue;
        }
        if c == '#' && spaced {
            while at < chars.len() && chars[at] != '\n' {
                at += 1;
            }
            continue;
        }
        if matches!(c, '"' | '\'') {
            quote = Some(c);
        }
        piece.text.push(c);
        piece.bare.push(c);
    }
    pieces.push(piece);
    quote.is_none().then_some(pieces)
}

/// What one command of a script does, `command` when that isn't known, or nothing when it only sets the scene.
fn piece_kind(piece: &Piece) -> Option<&'static str> {
    let (command, called) = from_its_program(&piece.text);
    if command.is_empty() {
        return None;
    }
    let writes = writes_a_file(&piece.bare);
    if !called && is_value(command, &piece.bare) {
        return writes.then_some("command");
    }
    let (program, after) = first_word(command);
    let name = program_name(program);
    let name = name.as_str();
    let words: Vec<&str> = after.split_whitespace().map(|word| word.trim_matches(['"', '\''])).collect();
    let near = || words.iter().take(3).copied();
    let tool = TOOLS.contains(&name);
    let module = if matches!(name, "python" | "python3" | "py") && words.first() == Some(&"-m") { words.get(1).copied() } else { None };
    if TESTERS.contains(&module.unwrap_or(name)) || tool && near().any(|word| matches!(word, "test" | "nextest" | "--test") || word.starts_with("test:")) {
        return Some("testing");
    }
    if BUILDERS.contains(&name) || name == "cmake" && words.contains(&"--build") || tool && near().any(|word| matches!(word, "build" | "check" | "clippy")) {
        return Some("building");
    }
    if writes {
        return Some("command");
    }
    if SCENE.contains(&name) || name.starts_with("format-") {
        return None;
    }
    let has = |wanted: &[&str]| words.iter().any(|word| wanted.contains(word));
    Some(match name {
        "gdb" | "lldb" => "debugging",
        "get-content" | "gc" | "cat" | "type" | "head" | "tail" | "bat" => "reading",
        "sed" if has(&["-n"]) && !words.iter().any(|word| word.starts_with("-i") || word.starts_with("--in-place")) => "reading",
        "rg" if has(&["--files"]) => "listing",
        "rg" | "grep" | "findstr" | "select-string" | "sls" => "searching",
        "git" if words.iter().find(|word| !word.starts_with('-')) == Some(&"grep") => "searching",
        "find" | "fd" if has(&["-exec", "-execdir", "-ok", "-okdir", "-delete", "-x", "-X", "--exec", "--exec-batch"]) => "command",
        "get-childitem" | "gci" | "ls" | "dir" | "find" | "fd" | "tree" | "get-item" | "test-path" | "resolve-path" => "listing",
        _ => "command",
    })
}

/// A command from its program on, and whether PowerShell's `&` calls it. Left out is what may stand in front: a bracket,
/// the variable its answer goes to, settings for its environment, a word such as `then`, and a program that only starts
/// the next. Nothing is left of a condition or of a line that only steers the script.
fn from_its_program(piece: &str) -> (&str, bool) {
    let mut rest = piece.trim();
    let mut called = false;
    loop {
        let before = rest.len();
        called = called || rest.starts_with('&');
        rest = rest.trim_start_matches(['&', '(', '!']).trim_start();
        rest = rest.strip_prefix("$(").or_else(|| rest.strip_prefix("@(")).unwrap_or(rest);
        rest = after_setting(rest).unwrap_or(rest);
        let (word, after) = rest.split_at(rest.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(rest.len()));
        let whole = after.chars().next().is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | '{'));
        let after = after.trim_start();
        match word.to_ascii_lowercase().as_str() {
            word if !whole || word.is_empty() => {}
            word if LEADING.contains(&word) => rest = if after.starts_with(['(', '[']) { "" } else { after },
            word if CONTROL.contains(&word) => rest = "",
            "npx" | "sudo" | "time" | "env" => rest = after,
            _ => {}
        }
        if rest.len() == before {
            return (rest, called);
        }
    }
}

/// What follows a variable or a setting: the command whose answer goes to `$name =`, the one `NAME=value` is set for, or
/// a table's value.
fn after_setting(text: &str) -> Option<&str> {
    let (name, value) = text.split_once('=')?;
    if text.starts_with(['$', '[']) {
        let name = name.trim_end_matches('+').trim_end();
        let is_name = name.chars().all(|c| c.is_alphanumeric() || "$[]{}_:.'\"".contains(c));
        return (is_name && !value.starts_with('=')).then(|| value.trim_start());
    }
    let is_name = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && name.trim_end().chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !is_name {
        return None;
    }
    let spaced = name.ends_with(char::is_whitespace) || value.starts_with(char::is_whitespace);
    Some(if spaced { value.trim_start() } else { first_word(value).1.trim_start() })
}

/// Whether a piece is only a value a script works with, such as a variable, a text or a number, and not a program. One
/// told to do something, as in `$file.Delete()`, may do anything, other than setting how text is encoded.
fn is_value(command: &str, bare: &str) -> bool {
    let (word, after) = first_word(command);
    let after = after.trim_start();
    match command.chars().next() {
        Some('$' | '[') => {
            let acts = bare.match_indices('(').any(|(at, _)| {
                let called = bare[..at].trim_end_matches(|c: char| c.is_alphanumeric() || c == '_');
                called.len() < at && called.ends_with(['.', ':'])
            });
            let goes_on = after.is_empty() || after.starts_with(['-', '+', '*', '.', ',', ')', ']', '[', '$']);
            goes_on && (!acts || bare.to_ascii_lowercase().contains("encoding"))
        }
        Some('"' | '\'') => after.is_empty() || after.starts_with(['+', '*', '.', ',', ')', ']', '[']) || after.starts_with("-f ") || after.starts_with("-join "),
        Some('-' | '+' | ',' | ')' | ']' | '}' | '@' | '<') => true,
        _ => word.chars().all(|c| c.is_ascii_digit() || ".,)".contains(c)),
    }
}

/// Whether a command puts what it says into a file. Throwing it away or joining its two streams is not that.
fn writes_a_file(bare: &str) -> bool {
    bare.split('>').skip(1).any(|to| {
        let to = to.trim_start().to_ascii_lowercase();
        let nowhere = ["&1", "&2", "/dev/null", "$null"].into_iter().any(|place| to.starts_with(place)) || to.split_whitespace().next() == Some("nul");
        // Between the two signs of `>>` there is nothing.
        !to.is_empty() && !nowhere
    })
}

/// Counts only. The contents of a model's plan are never animation data.
pub(crate) fn progress(items: &Value) -> Option<(usize, usize)> {
    let list = items.as_array().filter(|list| !list.is_empty())?;
    let done = list.iter().filter(|item| item["completed"] == true || item["status"] == "completed").count();
    Some((done, list.len()))
}

pub(crate) fn claude_progress(value: &Value) -> Option<(usize, usize)> {
    value["message"]["content"].as_array()?.iter().rev().find_map(|part| {
        if part["type"] == "tool_use" && part["name"] == "TodoWrite" {
            progress(&part["input"]["todos"])
        } else { None }
    })
}

/// The kind a step's words tell, for steps in UniMatrix's own words and for an App that reads `activity_kind`.
/// No arguments, filenames, command output or reasoning cross this boundary.
pub(crate) fn activity_kind(step: &str) -> &'static str {
    let lower = step.to_ascii_lowercase();
    let words: Vec<_> = lower.split_whitespace().collect();
    match words.first().copied().unwrap_or("") {
        "thinking" => "thinking",
        "reading" if lower.contains("http") || lower.contains("web page") => "browsing",
        "reading" => "reading",
        "editing" | "updating" | "adding" | "deleting" | "changing" => "editing",
        "writing" | "finishing" if lower.contains("plan") => "planning",
        "writing" => "writing",
        "searching" if lower.contains("web") => "browsing",
        "searching" | "looking" => "searching",
        "asking" => "asking",
        "planning" => "planning",
        "making" if lower.contains("image") => "image",
        "command" if lower == "command failed" => "command_failed",
        "command" if lower == "command finished" => "command_finished",
        "running" if words.iter().any(|w| matches!(*w,"test"|"pytest"|"vitest"|"jest"|"ctest")) => "testing",
        "running" if words.iter().any(|w| matches!(*w,"build"|"make"|"compile"|"check")) => "building",
        "running" if words.iter().any(|w| matches!(*w,"gdb"|"lldb"|"debug")) => "debugging",
        "running" => "command",
        _ => "working",
    }
}

/// The word `/v1/activity` gives a whole item's last step. It keeps to the words it had before steps had kinds of their
/// own, as those who read it know no others.
pub(crate) fn activity_word(step: &Step) -> &'static str {
    match step.kind {
        "listing" | "deleting" | "viewing" | "tool" | "working" => activity_kind(&step.text),
        kind => kind,
    }
}

/// The steps in a line of `codex exec --json`, or of a Codex session file.
pub fn codex(value: &Value) -> Vec<NewStep> {
    let one = |step: Option<NewStep>| -> Vec<NewStep> { step.into_iter().collect() };
    match value["type"].as_str() {
        Some("item.started" | "item.updated" | "item.completed") => codex_done(&value["item"]),
        Some("event_msg") => {
            let event = &value["payload"];
            match event["type"].as_str() {
                Some("item_started" | "item_completed") => codex_done(&event["item"]),
                Some("exec_command_begin") => one(Some(codex_command(event).of(codex_id(event)))),
                Some("exec_command_end") => one(codex_failure(event)),
                Some("patch_apply_begin") => one(Some(changed_files(&event["changes"]).of(codex_id(event)))),
                Some("agent_reasoning") => vec![THINKING.into()],
                _ => Vec::new(),
            }
        }
        Some("response_item") => {
            let item = &value["payload"];
            let step = match item["type"].as_str() {
                Some("reasoning") => return vec![THINKING.into()],
                Some("local_shell_call") => Some(running(&command_text(&item["action"]["command"]))),
                Some("web_search_call") => Some(doing("browsing", "Searching the web for", item["action"]["query"].as_str().unwrap_or_default(), "Searching the web")),
                Some("function_call") => {
                    let arguments = read_arguments(&item["arguments"]);
                    match item["name"].as_str() {
                        Some("shell" | "shell_command" | "exec_command" | "container.exec") => {
                            let command = [&arguments["command"], &arguments["cmd"]].into_iter().find(|value| !value.is_null());
                            command.map(|command| running(&command_text(command)))
                        }
                        Some("apply_patch") => Some(patched(arguments["input"].as_str().unwrap_or_default())),
                        Some("update_plan") => Some(planned(&arguments["plan"], "step", "step", "status", "in_progress")),
                        _ => None,
                    }
                }
                Some("custom_tool_call") if item["name"] == "apply_patch" => Some(patched(item["input"].as_str().unwrap_or_default())),
                _ => None,
            };
            one(step.map(|step| step.of(item["call_id"].as_str())))
        }
        _ => Vec::new(),
    }
}

/// The step Codex's session file shows while a tool call of its own is open, as the items that say what it did come only
/// once they are done: the tool its script names, or that it waits on a command still running. With the call's ID.
pub(crate) fn codex_opened(value: &Value) -> Option<NewStep> {
    let item = &value["payload"];
    if value["type"] != "response_item" {
        return None;
    }
    let step = match (item["type"].as_str()?, item["name"].as_str()?) {
        ("custom_tool_call", "exec") => scripted(item["input"].as_str().unwrap_or_default())?,
        // With `ids` it waits for helpers, which are shown on their own.
        ("function_call", "wait") if read_arguments(&item["arguments"])["ids"].is_null() => a_command(),
        _ => return None,
    };
    Some(step.of(Some(item["call_id"].as_str()?)))
}

/// The ID of an item of Codex's work, or of the call an older event belongs to.
fn codex_id(item: &Value) -> Option<&str> {
    item["id"].as_str().or_else(|| item["call_id"].as_str())
}

/// A tool's arguments, which some programs write as JSON in a string.
fn read_arguments(arguments: &Value) -> Value {
    match arguments.as_str() {
        Some(text) => serde_json::from_str(text).unwrap_or_default(),
        None => arguments.clone(),
    }
}

/// The type of an item of Codex's work, or of one of its parts, without the case and underscores by which its
/// app-server, `codex exec --json` and session files differ.
fn codex_type(value: &Value) -> String {
    value.as_str().unwrap_or_default().chars().filter(|c| *c != '_').collect::<String>().to_ascii_lowercase()
}

/// Whether an item of Codex's work is a tool's, and not its thinking, its words or a message to it.
pub(crate) fn codex_used_a_tool(item: &Value) -> bool {
    matches!(
        codex_type(&item["type"]).as_str(),
        "commandexecution" | "filechange" | "mcptoolcall" | "dynamictoolcall" | "collabagenttoolcall" | "websearch" | "imageview" | "imagegeneration" | "extension" | "sleep"
    )
}

/// An item of Codex's work from a line of its own: what it did, and that it failed once that is known.
fn codex_done(item: &Value) -> Vec<NewStep> {
    codex_item(item).into_iter().chain(codex_failure(item)).collect()
}

/// The step an item of Codex's work is, the same from a live run and from a session file.
pub(crate) fn codex_item(item: &Value) -> Option<NewStep> {
    let field = |key: &str| item[key].as_str().unwrap_or_default();
    let step = match codex_type(&item["type"]).as_str() {
        // Looking at what a command still running says is no new one.
        "commandexecution" if looks_at_a_running_command(item) => return None,
        "commandexecution" => codex_command(item),
        "filechange" => changed_files(&item["changes"]),
        "mcptoolcall" => mcp_step(field("server"), field("tool"), &read_arguments(&item["arguments"]))?,
        "dynamictoolcall" => given_tool(field("tool"), &read_arguments(&item["arguments"]))?,
        // Never what the helper was told.
        "collabagenttoolcall" => NewStep::new(
            "working",
            match codex_type(&item["tool"]).as_str() {
                "spawnagent" | "resumeagent" => "Starting a helper",
                "wait" => "Waiting for helpers",
                "sendinput" | "sendmessage" | "followuptask" => "Messaging a helper",
                "closeagent" | "interruptagent" => "Stopping a helper",
                _ => return None,
            },
        ),
        "websearch" => searched_the_web(item),
        "extension" if codex_type(&item["kind"]) == "web.search" => searched_the_web(item),
        "extension" if field("kind").starts_with("image_gen") => "Making an image".into(),
        "imagegeneration" => "Making an image".into(),
        "todolist" => {
            let open = item["items"].as_array().into_iter().flatten().find(|entry| entry["completed"] != true);
            open.and_then(|entry| entry["text"].as_str()).map_or_else(|| NewStep::new("planning", "Planning its work"), |text| own_words(text, "Planning its work"))
        }
        "imageview" => doing("viewing", "Looking at", field("path").trim_start_matches("file:///"), "Looking at an image"),
        "contextcompaction" => "Summarizing the conversation".into(),
        "enteredreviewmode" => "Reviewing the changes".into(),
        // Thinking is no call: the next one takes its place.
        "reasoning" => return Some(THINKING.into()),
        _ => return None,
    };
    Some(step.of(codex_id(item)))
}

/// That a command of Codex's failed, a step of its own after the command's. Only its exit code says so, never what it
/// printed. A search that ends with 1 found nothing, which is no failure.
pub(crate) fn codex_failure(item: &Value) -> Option<NewStep> {
    let code = item["exitCode"].as_i64().or_else(|| item["exit_code"].as_i64())?;
    if code == 0 || looks_at_a_running_command(item) || code == 1 && codex_command(item).kind == "searching" {
        return None;
    }
    Some(NewStep::new("command_failed", "Command failed").of(codex_id(item).map(|id| format!("{id}:failed")).as_deref()))
}

fn looks_at_a_running_command(item: &Value) -> bool {
    codex_type(&item["source"]) == "unifiedexecinteraction"
}

/// A command of Codex's. What it does is as Codex itself read it, when it knows every part, else as its words tell.
fn codex_command(item: &Value) -> NewStep {
    let step = running(&command_text(&item["command"]));
    let read = ["commandActions", "command_actions", "parsed_cmd", "parsedCmd"].into_iter().find_map(|key| item[key].as_array());
    let kinds: Option<Vec<&'static str>> = read.into_iter().flatten().map(|action| match codex_type(&action["type"]).as_str() {
        "read" => Some("reading"),
        "search" => Some("searching"),
        "listfiles" => Some("listing"),
        _ => None,
    }).collect();
    match kinds.unwrap_or_default().first() {
        Some(&kind) => NewStep { kind, ..step },
        None => step,
    }
}

/// A search of the web, or a page it opened.
fn searched_the_web(item: &Value) -> NewStep {
    match codex_type(&item["action"]["type"]).as_str() {
        "openpage" | "findinpage" => NewStep::new("browsing", "Reading a web page"),
        _ => doing("browsing", "Searching the web for", item["query"].as_str().unwrap_or_default(), "Searching the web"),
    }
}

/// The files a change touches, as a list of `{path, kind}` or a map from path to `{type}`. A list's `kind` is a word or
/// `{type}`.
fn changed_files(changes: &Value) -> NewStep {
    let (path, change, count) = match changes {
        Value::Array(items) => {
            let first = &changes[0];
            let change = first["kind"].as_str().or_else(|| first["kind"]["type"].as_str());
            (first["path"].as_str().unwrap_or_default(), change.unwrap_or_default(), items.len())
        }
        Value::Object(items) => {
            let (path, change) = items.iter().next().map_or(("", ""), |(path, change)| (path.as_str(), change["type"].as_str().unwrap_or_default()));
            (path, change, items.len())
        }
        _ => ("", "", 0),
    };
    let (kind, verb) = match change {
        "add" => ("writing", "Writing"),
        "delete" => ("deleting", "Deleting"),
        _ => ("editing", "Editing"),
    };
    let more = if count > 1 { format!(" and {} more", count - 1) } else { String::new() };
    doing(kind, verb, &format!("{path}{more}"), "Editing files")
}

/// The first file a patch in Codex's own format touches.
fn patched(patch: &str) -> NewStep {
    for line in patch.lines() {
        for (marker, kind, verb) in [("*** Update File: ", "editing", "Editing"), ("*** Add File: ", "writing", "Writing"), ("*** Delete File: ", "deleting", "Deleting")] {
            if let Some(path) = line.strip_prefix(marker) {
                return doing(kind, verb, path, "Editing files");
            }
        }
    }
    NewStep::new("editing", "Editing files")
}

/// A command nothing more is known of.
fn a_command() -> NewStep {
    NewStep::new("command", "Running a command")
}

/// What a script for Codex's `exec` tool does, by the first tool it names that shows anything, or that it runs a command
/// when it names none. Nothing when all it names shows nothing.
fn scripted(script: &str) -> Option<NewStep> {
    let mut named = false;
    for call in script.split("tools.").skip(1) {
        let (tool, call) = call.split_at(call.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(call.len()));
        if tool.is_empty() || !call.trim_start().starts_with('(') {
            continue;
        }
        named = true;
        let argument = |name: &str| call.split_once(name).and_then(|(_, after)| script_text(after)).unwrap_or_default();
        let step = match tool {
            "exec_command" => Some(running(&argument("cmd:"))),
            // It looks at a command still running, or answers it.
            "write_stdin" => Some(a_command()),
            "apply_patch" => Some(patched(script)),
            "view_image" => Some(doing("viewing", "Looking at", &argument("path:"), "Looking at an image")),
            "update_plan" => Some(NewStep::new("planning", "Planning its work")),
            _ if tool.starts_with("web__") => Some(NewStep::new("browsing", "Searching the web")),
            _ if tool.starts_with("image_gen") => Some("Making an image".into()),
            _ => {
                let input = serde_json::json!({ "member": argument("member:") });
                match tool.strip_prefix("mcp__").and_then(|rest| rest.split_once("__")) {
                    Some((server, tool)) => mcp_step(server, tool, &input),
                    None => given_tool(tool, &input),
                }
            }
        };
        if step.is_some() {
            return step;
        }
    }
    (!named).then(a_command)
}

/// The text a script gives where `after` starts, when it is written out there.
fn script_text(after: &str) -> Option<String> {
    let after = after.trim_start();
    let quote = after.chars().next().filter(|c| matches!(c, '"' | '\'' | '`'))?;
    let mut text = String::new();
    let mut chars = after[1..].chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => text.push(match chars.next()? {
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                other => other,
            }),
            _ if c == quote => return Some(text),
            _ => text.push(c),
        }
    }
    None
}

/// The steps in a line of Gemini's transcript (Antigravity's `agy`): every tool call of an answer in order,
/// or that it is thinking. Its transcript writes each argument's value as JSON in a string.
pub fn agy(value: &Value) -> Vec<NewStep> {
    if value["type"] != "PLANNER_RESPONSE" {
        return Vec::new();
    }
    match value["tool_calls"].as_array().filter(|calls| !calls.is_empty()) {
        Some(calls) => calls
            .iter()
            .filter_map(|call| Some(agy_tool(call["name"].as_str().unwrap_or_default(), &agy_arguments(&call["args"]))?.of(call["id"].as_str())))
            .collect(),
        None if value["content"].as_str().is_none_or(|text| text.trim().is_empty()) && value.get("thinking").is_some() => vec![THINKING.into()],
        None => Vec::new(),
    }
}

/// A transcript's tool arguments with each value read back from the JSON it was written as.
pub(crate) fn agy_arguments(args: &Value) -> Value {
    let Some(fields) = args.as_object() else { return args.clone() };
    Value::Object(
        fields
            .iter()
            .map(|(key, value)| {
                let read = value.as_str().and_then(|text| serde_json::from_str::<Value>(text).ok());
                (key.clone(), read.unwrap_or_else(|| value.clone()))
            })
            .collect(),
    )
}

/// A tool call of Gemini's, as it reports it while it works and as its transcript keeps it. Nothing for one that shows
/// nothing.
pub(crate) fn agy_tool(name: &str, input: &Value) -> Option<NewStep> {
    let field = |keys: &[&str]| keys.iter().find_map(|key| input[*key].as_str()).unwrap_or_default();
    let path = || field(&["Path", "AbsolutePath", "TargetFile", "File", "path"]);
    Some(match name {
        "run_command" => running(field(&["CommandLine", "Command", "command"])),
        "read_file" | "view_file" | "view_file_outline" | "view_code_item" => doing("reading", "Reading", path(), "Reading a file"),
        // A plan or a note it keeps for itself, outside the project.
        "write_file" | "write_to_file" if input["ArtifactMetadata"]["RequestFeedback"] == true => "Writing its plan".into(),
        "write_file" | "write_to_file" if input["ArtifactMetadata"].is_object() => "Taking notes".into(),
        "write_file" | "write_to_file" => doing("writing", "Writing", path(), "Writing a file"),
        "edit_file" | "replace_file_content" | "multi_replace_file_content" if input["ArtifactMetadata"]["RequestFeedback"] == true => "Writing its plan".into(),
        "edit_file" | "replace_file_content" | "multi_replace_file_content" if input["ArtifactMetadata"].is_object() => "Taking notes".into(),
        "edit_file" | "replace_file_content" | "multi_replace_file_content" | "sed_file" | "notebook_edit" => doing("editing", "Editing", path(), "Editing a file"),
        "list_dir" => doing("listing", "Looking in", field(&["DirectoryPath", "Path", "SearchDirectory"]), "Looking at the folder"),
        "grep_search" => doing("searching", "Searching for", field(&["Query", "Pattern", "query"]), "Searching the project"),
        "find_by_name" => doing("listing", "Looking for", field(&["Pattern", "SearchPattern", "Query"]), "Looking for files"),
        "search_web" => doing("browsing", "Searching the web for", field(&["query", "Query"]), "Searching the web"),
        "read_url_content" | "open_browser_url" | "read_browser_page" => doing("browsing", "Reading", field(&["Url", "url", "URL"]), "Reading a web page"),
        "ask_question" => "Asking a question".into(),
        "update_steps" => planned(&input["steps"], "title", "title", "status", "in_progress"),
        "generate_image" => "Making an image".into(),
        "invoke_subagent" | "browser_subagent" | "define_subagent" => own_words(field(&["Role", "Task", "TaskDescription", "Description", "Prompt"]), "Working on part of it"),
        "call_mcp_tool" => return mcp_step(field(&["ServerName", "server_name", "Server"]), field(&["ToolName", "tool_name", "Tool"]), &input["Arguments"]),
        _ if name.starts_with("browser_") || name.contains("_browser_") => "Using the browser".into(),
        _ => match name.strip_prefix("mcp_").and_then(|rest| rest.split_once('_')) {
            Some((server, tool)) => return mcp_step(server, tool, input),
            None => doing("tool", "Using", name, "Working"),
        },
    })
}

/// A step as it is shown: on one line, with the project folder left off the
/// paths in it, and no longer than a tile has room for.
pub fn tidy(text: &str, folder: &str) -> String {
    let mut text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let folder = folder.trim_end_matches(['\\', '/']);
    if !folder.is_empty() {
        for variant in [folder.to_string(), folder.replace('\\', "/"), folder.replace('/', "\\")] {
            for separator in ['\\', '/'] {
                text = remove_ignoring_case(&text, &format!("{variant}{separator}"));
            }
        }
    }
    cut(&text, MAX_CHARS)
}

/// Removes every copy of `part`, ignoring the case of ASCII letters, as Windows does in paths.
fn remove_ignoring_case(text: &str, part: &str) -> String {
    let (lower, part) = (text.to_ascii_lowercase(), part.to_ascii_lowercase());
    let mut kept = String::with_capacity(text.len());
    let mut from = 0;
    while let Some(found) = lower[from..].find(&part) {
        kept.push_str(&text[from..from + found]);
        from += found + part.len();
    }
    kept.push_str(&text[from..]);
    kept
}

/// Seconds since 1970 from a time such as `2026-11-15T08:25:54.123Z`.
pub fn unix_time(text: &str) -> Option<i64> {
    let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    if text.as_bytes().get(10) != Some(&b'T') || !(1..=12).contains(&month) {
        return None;
    }
    // Days from 1970 to the date, by the proleptic Gregorian calendar.
    let (year, month) = if month <= 2 { (year - 1, month + 9) } else { (year, month - 3) };
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let of_year = (153 * month + 2) / 5 + day - 1;
    let of_cycle = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
    let days = era * 146_097 + of_cycle - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The words of steps, and nothing for none.
    fn texts(steps: Vec<NewStep>) -> Vec<String> {
        steps.into_iter().map(|step| step.text).collect()
    }

    /// The one step there is, by its kind and words.
    fn only(steps: impl IntoIterator<Item = NewStep>) -> (&'static str, String) {
        let mut steps: Vec<NewStep> = steps.into_iter().collect();
        assert_eq!(steps.len(), 1, "{steps:?}");
        let step = steps.remove(0);
        (step.kind, step.text)
    }

    fn is(kind: &'static str, text: &str) -> (&'static str, String) {
        (kind, text.to_string())
    }

    fn claude_calls(name: &str, input: Value) -> (&'static str, String) {
        only(claude(&json!({"type":"assistant","message":{"content":[{"type":"text","text":"Let me look."},{"type":"tool_use","name":name,"input":input}]}})))
    }

    fn gemini_calls(name: &str, input: Value) -> (&'static str, String) {
        only(agy_tool(name, &input))
    }

    #[test]
    fn activity_hints_do_not_claim_success_for_steps_in_progress() {
        assert_eq!(progress(&json!([{"status":"completed"},{"status":"in_progress"}])), Some((1,2)));
        assert_eq!(activity_kind("Running cargo test"), "testing");
        assert_eq!(activity_kind("Reading notes.txt"), "reading");
        assert_eq!(only(codex_failure(&json!({"exitCode":1}))), is("command_failed", "Command failed"));
        assert_eq!(codex_failure(&json!({"text":"success"})), None);
    }

    #[test]
    fn claude_tool_calls_read_as_what_the_agent_is_doing() {
        assert_eq!(claude_calls("Bash", json!({"command":"cd /d/Shop && npm test -- cart\nnpm run lint","description":"Run the tests"})), is("testing", "Running npm test -- cart"));
        assert_eq!(claude_calls("Bash", json!({"command":"CMAKE_GENERATOR=\"Visual Studio 17 2022\" RUST_LOG=info cargo test"})), is("testing", "Running cargo test"));
        assert_eq!(claude_calls("Bash", json!({"command":"FOO=bar"})), is("command", "Running FOO=bar"));
        assert_eq!(claude_calls("PowerShell", json!({"command":"@'\nprint('hi')\n'@ | python -"})), is("command", "Running print('hi')"));
        assert_eq!(claude_calls("Read", json!({"file_path":"src/cart.ts"})), is("reading", "Reading src/cart.ts"));
        assert_eq!(claude_calls("Edit", json!({"file_path":"src/cart.ts"})), is("editing", "Editing src/cart.ts"));
        assert_eq!(claude_calls("Write", json!({})), is("writing", "Writing a file"));
        assert_eq!(claude_calls("Grep", json!({"pattern":"coupon"})), is("searching", "Searching for coupon"));
        assert_eq!(claude_calls("Glob", json!({"pattern":"**/*.ts"})), is("listing", "Looking for **/*.ts"));
        assert_eq!(claude_calls("WebFetch", json!({"url":"docs.example/cart"})), is("browsing", "Reading docs.example/cart"));
        assert_eq!(claude_calls("Task", json!({"description":"Find where coupons are checked"})), is("working", "Find where coupons are checked"));
        // An agent's own words for its work say nothing sure about what it does.
        let todos = json!({"todos":[{"content":"Add test","status":"completed","activeForm":"Adding a test"},{"content":"Read it","status":"in_progress","activeForm":"Reading up on the cart"}]});
        assert_eq!(claude_calls("TodoWrite", todos), is("working", "Reading up on the cart"));
        assert_eq!(claude_calls("mcp__github__create_issue", json!({})), is("tool", "Using create_issue (github)"));
        let thinking = json!({"type":"assistant","message":{"content":[{"type":"thinking","thinking":""}]}});
        assert_eq!(only(claude(&thinking)), is("thinking", "Thinking"));
        let words_only = json!({"type":"assistant","message":{"content":[{"type":"text","text":"Done."}]}});
        assert!(claude(&words_only).is_empty());
        assert!(claude(&json!({"type":"user","message":{"content":"Fix it"}})).is_empty());
    }

    /// An answer may call several tools at once. Each is a step of its own, in order and with its call's ID.
    #[test]
    fn every_tool_call_of_an_answer_is_a_step() {
        let answer = json!({"type":"assistant","message":{"content":[
            {"type":"thinking","thinking":"…"},
            {"type":"tool_use","id":"c1","name":"Read","input":{"file_path":"a.rs"}},
            {"type":"tool_use","id":"c2","name":"mcp__unimatrix__say","input":{"text":"Looking."}},
            {"type":"tool_use","id":"c3","name":"Read","input":{"file_path":"a.rs"}}
        ]}});
        let steps = claude(&answer);
        assert_eq!(steps.iter().map(|step| (step.id.as_deref(), step.text.as_str())).collect::<Vec<_>>(), [(Some("c1"), "Reading a.rs"), (Some("c3"), "Reading a.rs")]);
        // What is only said aloud leaves the thinking before it on screen.
        let said = json!({"type":"assistant","message":{"content":[{"type":"thinking","thinking":""},{"type":"tool_use","id":"c4","name":"mcp__unimatrix-bridge__say","input":{}}]}});
        assert_eq!(texts(claude(&said)), ["Thinking"]);

        // In Gemini's transcript every value is written as JSON in a string.
        let line = json!({"type":"PLANNER_RESPONSE","tool_calls":[{"id":"g1","name":"read_file","args":{"Path":"\"README.md\""}},{"name":"run_command","args":{"CommandLine":"\"cargo test\"","WaitMsBeforeAsync":"5000"}}]});
        let steps = agy(&line);
        assert_eq!(steps.iter().map(|step| (step.id.as_deref(), step.text.as_str())).collect::<Vec<_>>(), [(Some("g1"), "Reading README.md"), (None, "Running cargo test")]);
    }

    #[test]
    fn codex_work_reads_the_same_from_a_run_and_from_a_session_file() {
        let run = json!({"type":"item.started","item":{"type":"command_execution","command":"bash -lc 'cargo test'","status":"in_progress"}});
        assert_eq!(only(codex(&run)), is("testing", "Running cargo test"));
        let change = json!({"type":"item.completed","item":{"type":"file_change","changes":[{"path":"src/a.rs","kind":"update"},{"path":"src/b.rs","kind":"add"}]}});
        assert_eq!(only(codex(&change)), is("editing", "Editing src/a.rs and 1 more"));
        let patch = json!({"type":"response_item","payload":{"type":"custom_tool_call","name":"apply_patch","input":"*** Begin Patch\n*** Update File: src/main.rs\n@@"}});
        assert_eq!(only(codex(&patch)), is("editing", "Editing src/main.rs"));
        let older = json!({"type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{\"command\":[\"bash\",\"-lc\",\"ls -la\"]}"}});
        assert_eq!(only(codex(&older)), is("listing", "Running ls -la"));
        let other = json!({"type":"item.started","item":{"type":"mcpToolCall","server":"github","tool":"create_issue"}});
        assert_eq!(only(codex(&other)), is("tool", "Using create_issue (github)"));
        assert!(codex(&json!({"type":"item.completed","item":{"type":"agent_message","text":"Done"}})).is_empty());
        assert!(codex(&json!({"type":"item.completed","item":{"type":"Plan","text":"1. Fix it"}})).is_empty());
        assert_eq!(only(codex(&json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"Reasoning","id":"r1"}}}))), is("thinking", "Thinking"));
    }

    /// A session file holds only finished commands, each with its exit code. They read as what they did, and one that
    /// failed is followed by that. None is ever "Command finished", which is all an agent in a terminal used to show.
    #[test]
    fn a_finished_command_reads_as_what_it_did() {
        let done = |command: &str, code: Value| {
            json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"CommandExecution","id":"exec-1",
                "command":["C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe","-Command",command],"parsed_cmd":[{"type":"unknown","cmd":command}],"exit_code":code}}})
        };
        let steps = |command: &str, code: Value| codex(&done(command, code)).into_iter().map(|step| (step.kind, step.text, step.id.unwrap())).collect::<Vec<_>>();
        let read = ("reading", "Running Get-Content README.md".to_string(), "exec-1".to_string());
        let failed = ("command_failed", "Command failed".to_string(), "exec-1:failed".to_string());
        assert_eq!(steps("Get-Content README.md", json!(0)), [read.clone()]);
        assert_eq!(steps("Get-Content README.md", json!(1)), [read, failed.clone()]);
        // A search that ends with 1 found nothing. With anything else it failed.
        let searched = ("searching", "Running rg coupon src".to_string(), "exec-1".to_string());
        assert_eq!(steps("rg coupon src", json!(1)), [searched.clone()]);
        assert_eq!(steps("rg coupon src", json!(2)), [searched, failed.clone()]);
        // One that could not start has -1, and one the user declined no exit code at all.
        assert_eq!(steps("npm run deploy", json!(-1))[1], failed);
        assert_eq!(steps("npm run deploy", Value::Null).len(), 1);

        let ended = json!({"type":"event_msg","payload":{"type":"exec_command_end","call_id":"call_1","command":["bash","-lc","make it"],"exit_code":2}});
        assert_eq!(codex(&ended)[0].id.as_deref(), Some("call_1:failed"), "from an older Codex");
        let looked = json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"CommandExecution","id":"exec-1","command":["bash","-lc","npm run dev"],"source":"unified_exec_interaction","exit_code":1}}});
        assert!(codex(&looked).is_empty(), "only looks at a command still running");
    }

    /// Codex reads some commands itself. What it makes of them comes first, in the words of its app-server and of its
    /// session files, unless it doesn't know a part.
    #[test]
    fn codexs_own_reading_of_a_command_comes_first() {
        let live = |actions: Value| only(codex_item(&json!({"type":"commandExecution","command":"python look.py","commandActions":actions}))).0;
        let filed = |actions: Value| only(codex_item(&json!({"type":"CommandExecution","command":["bash","-lc","python look.py"],"parsed_cmd":actions}))).0;
        assert_eq!(live(json!([{"type":"read","command":"cat a.rs","path":"a.rs"}])), "reading");
        assert_eq!(live(json!([{"type":"listFiles","command":"ls"},{"type":"read","command":"cat a.rs"}])), "listing");
        assert_eq!(live(json!([{"type":"search","command":"rg a","query":"a"}])), "searching");
        assert_eq!(filed(json!([{"type":"list_files","cmd":"ls"}])), "listing");
        assert_eq!(filed(json!([{"type":"search","cmd":"rg a"}])), "searching");
        assert_eq!(live(json!([{"type":"read","command":"cat a.rs"},{"type":"unknown","command":"python look.py"}])), "command");
        assert_eq!(live(json!([])), "command");
        let unknown = json!({"type":"commandExecution","command":"cargo test","commandActions":[{"type":"unknown","command":"cargo test"}]});
        assert_eq!(only(codex_item(&unknown)), is("testing", "Running cargo test"), "then its words tell");
    }

    /// The app-server gives each change's kind as `{type}`, `codex exec --json` as a word, and a session file a map.
    #[test]
    fn a_file_change_says_whether_it_adds_edits_or_deletes() {
        let listed = |kind: Value| only(codex_item(&json!({"type":"fileChange","id":"f1","changes":[{"path":"notes.md","kind":kind,"diff":""}]})));
        assert_eq!(listed(json!({"type":"add"})), is("writing", "Writing notes.md"));
        assert_eq!(listed(json!({"type":"delete"})), is("deleting", "Deleting notes.md"));
        assert_eq!(listed(json!({"type":"update","move_path":null})), is("editing", "Editing notes.md"));
        assert_eq!(listed(json!("add")), is("writing", "Writing notes.md"));
        let mapped = json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"FileChange","changes":{"notes.md":{"type":"add","content":""}}}}});
        assert_eq!(only(codex(&mapped)), is("writing", "Writing notes.md"));
        assert_eq!(only(codex_item(&json!({"type":"fileChange","changes":[]}))), is("editing", "Editing files"));
    }

    /// UniMatrix's own tools read the same whichever program calls them, and however it names them.
    #[test]
    fn its_own_tools_read_the_same_in_every_program() {
        let every = [
            ("whiteboard_look", "Looking at the whiteboard"), ("whiteboard_edit", "Drawing on the whiteboard"), ("whiteboard_choices", "Putting choices on the whiteboard"),
            ("board_list", "Looking at the board"), ("board_read", "Reading a board card"), ("board_history", "Reading card history"), ("board_add", "Adding a board card"),
            ("board_update", "Updating a board card"), ("board_start", "Starting board cards"), ("show_image", "Showing an image"), ("secret", "Requesting a secret"),
            ("notes_read", "Reading its notes"), ("notes_write", "Writing its notes"), ("notes_archive", "Archiving its notes"),
            ("notes_search", "Searching its notes"), ("git_status", "Checking the repository"), ("git_diff", "Checking the repository"),
            ("git_log", "Checking the repository"), ("hand_out", "Handing out cards"), ("review", "Reviewing a card"), ("answer_agent", "Answering an agent"),
            ("tell_agent", "Telling an agent"),
            ("sessions_list", "Looking through earlier sessions"), ("session_read", "Reading an earlier session"),
            ("decision_put", "Putting a decision"), ("decision_settle", "Settling a decision"),
        ];
        let input = json!({ "name": "DEPLOY_KEY", "member": "Robin" });
        let calls = |tool: &str| {
            [
                claude(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":format!("mcp__unimatrix-bridge__{tool}"),"input":input}]}})).pop(),
                claude_tool(&format!("mcp__unimatrix__{tool}"), &input),
                agy_tool(&format!("mcp_unimatrix-bridge-0123abcd_{tool}"), &input),
                agy_tool("call_mcp_tool", &json!({"ServerName":"unimatrix","ToolName":tool,"Arguments":input})),
                codex_item(&json!({"type":"dynamicToolCall","tool":tool,"arguments":input})),
                codex_item(&json!({"type":"McpToolCall","server":"unimatrix-bridge","tool":tool,"arguments":input.to_string()})),
                scripted(&format!("text(await tools.mcp__unimatrix_bridge__{tool}({{member:\"Robin\"}}));")),
                scripted(&format!("await tools.{tool}({{member: 'Robin'}})")),
            ]
        };
        for (tool, text) in every {
            for step in calls(tool) {
                let step = step.unwrap_or_else(|| panic!("{tool} is a step"));
                assert_eq!((step.kind, step.text.as_str()), ("tool", text), "{tool}");
                assert!(!step.text.starts_with("Asking"), "only ask names an agent that is asked");
            }
        }
        for step in calls("ask") {
            assert_eq!(only(step), is("asking", "Asking Robin"));
        }
        assert!(calls("say").iter().all(Option::is_none), "what is said is heard");
        // One without words of its own goes by its name. A Gemini process's server shows without its suffix.
        assert_eq!(gemini_calls("mcp_unimatrix-bridge-0123abcd_check", json!({})), is("tool", "Using check (unimatrix-bridge)"));
        assert_eq!(only(codex_item(&json!({"type":"dynamicToolCall","tool":"check","arguments":{}}))), is("tool", "Using check"));
        // Another server's tool of the same name is not one of them.
        assert_eq!(claude_calls("mcp__github__review", json!({})), is("tool", "Using review (github)"));
        assert_eq!(claude_calls("mcp__phone__say", json!({})), is("tool", "Using say (phone)"));
    }

    #[test]
    fn codexs_other_items_read_as_what_they_are() {
        let item = |value: Value| codex_item(&value);
        let helper = |tool: &str| item(json!({"type":"collabAgentToolCall","id":"h1","tool":tool,"prompt":"Find the coupon check"}));
        for (tool, text) in [
            ("spawnAgent", "Starting a helper"), ("resumeAgent", "Starting a helper"), ("wait", "Waiting for helpers"), ("sendInput", "Messaging a helper"),
            ("sendMessage", "Messaging a helper"), ("followupTask", "Messaging a helper"), ("closeAgent", "Stopping a helper"), ("interruptAgent", "Stopping a helper"),
        ] {
            assert_eq!(only(helper(tool)).1, text);
        }
        assert_eq!(helper("listAgents"), None);
        assert_eq!(item(json!({"type":"subAgentActivity","kind":"started"})), None, "helpers are shown on their own");
        assert_eq!(only(item(json!({"type":"webSearch","query":"axum sse"}))), is("browsing", "Searching the web for axum sse"));
        assert_eq!(only(item(json!({"type":"webSearch","query":"","action":{"type":"openPage","url":"https://docs.example"}}))), is("browsing", "Reading a web page"));
        assert_eq!(only(item(json!({"type":"Extension","kind":"web.search","query":"axum sse","action":{"type":"search"}}))), is("browsing", "Searching the web for axum sse"));
        assert_eq!(only(item(json!({"type":"Extension","kind":"web.search","action":{"type":"findInPage"}}))), is("browsing", "Reading a web page"));
        assert_eq!(only(item(json!({"type":"Extension","kind":"image_gen.generation"}))), is("image", "Making an image"));
        assert_eq!(only(item(json!({"type":"imageGeneration"}))), is("image", "Making an image"));
        assert_eq!(only(item(json!({"type":"imageView","path":"shots/cart.png"}))), is("viewing", "Looking at shots/cart.png"));
        assert_eq!(only(item(json!({"type":"contextCompaction"}))).1, "Summarizing the conversation");
        assert_eq!(only(item(json!({"type":"enteredReviewMode"}))).1, "Reviewing the changes");
        assert_eq!(item(json!({"type":"exitedReviewMode"})), None);
        assert_eq!(item(json!({"type":"sleep","durationMs":50})), None);
    }

    /// While a script runs its session file says only what the script is, so its step is the tool it names.
    #[test]
    fn a_script_under_way_reads_as_the_tool_it_names() {
        let opened = |script: &str| codex_opened(&json!({"type":"response_item","payload":{"type":"custom_tool_call","name":"exec","call_id":"call_1","input":script}}));
        assert_eq!(only(opened("text(await tools.exec_command({cmd:\"npm run build\",\"max_output_tokens\":4000}));")), is("building", "Running npm run build"));
        assert_eq!(only(opened("await tools.exec_command({ cmd: `rg \"coupon\" src` })")), is("searching", "Running rg \"coupon\" src"));
        assert_eq!(only(opened("await tools.view_image({path:\"shots/cart.png\"})")), is("viewing", "Looking at shots/cart.png"));
        assert_eq!(only(opened("await tools.web__run({})")), is("browsing", "Searching the web"));
        for script in ["await eval(load('x'))", "await tools.write_stdin({session_id: 4})", "const cmd = line(); await tools.exec_command({cmd})"] {
            assert_eq!(only(opened(script)), is("command", "Running a command"), "{script}");
        }
        assert_eq!(opened("await tools.say({text:\"Looking.\", lang:\"en\"})"), None);
        assert_eq!(only(opened("await tools.say({text:\"Looking.\"}); await tools.board_list({})")).1, "Looking at the board");
        assert_eq!(opened("await eval(load('x'))").unwrap().id.as_deref(), Some("call_1"));

        let waits = |arguments: &str| codex_opened(&json!({"type":"response_item","payload":{"type":"function_call","name":"wait","call_id":"call_2","arguments":arguments}}));
        assert_eq!(only(waits("{\"cell_id\":\"7\"}")), is("command", "Running a command"));
        assert_eq!(waits("{\"ids\":[\"agent-1\"]}"), None, "it waits for helpers");
    }

    #[test]
    fn gemini_work_reads_the_same_while_it_works_and_from_its_transcript() {
        assert_eq!(gemini_calls("run_command", json!({"CommandLine":"Get-ChildItem -Force","WaitMsBeforeAsync":5000})), is("listing", "Running Get-ChildItem -Force"));
        assert_eq!(gemini_calls("read_file", json!({"Path":"D:\\Shop\\src\\cart.ts"})), is("reading", "Reading D:\\Shop\\src\\cart.ts"));
        assert_eq!(gemini_calls("edit_file", json!({"Path":"src/cart.ts","Target":"a","Replacement":"b"})), is("editing", "Editing src/cart.ts"));
        assert_eq!(gemini_calls("list_dir", json!({"DirectoryPath":"src"})), is("listing", "Looking in src"));
        assert_eq!(gemini_calls("find_by_name", json!({"Pattern":"*.ts"})), is("listing", "Looking for *.ts"));
        let plan = json!({"ArtifactMetadata":{"RequestFeedback":true,"Summary":"…"},"Content":"# Plan","Path":"C:\\Users\\u\\.gemini\\antigravity-cli\\brain\\x\\implementation_plan.md"});
        assert_eq!(gemini_calls("write_file", plan.clone()), is("planning", "Writing its plan"));
        assert_eq!(gemini_calls("edit_file", plan), is("planning", "Writing its plan"));
        assert_eq!(gemini_calls("write_file", json!({"Path":"notes.md","Content":"x"})), is("writing", "Writing notes.md"));
        assert_eq!(gemini_calls("update_steps", json!({"steps":[{"title":"Read code","status":"done"},{"title":"Run unit tests","status":"in_progress"}]})), is("working", "Run unit tests"));
        assert_eq!(gemini_calls("invoke_subagent", json!({"Role":"Codebase Researcher","Prompt":"Search everything..."})), is("working", "Codebase Researcher"));
        assert_eq!(gemini_calls("search_web", json!({"query":"axum sse"})), is("browsing", "Searching the web for axum sse"));
        assert_eq!(gemini_calls("browser_click_element", json!({})).1, "Using the browser");
        assert_eq!(texts(agy(&json!({"type":"PLANNER_RESPONSE","thinking":"Looking at it."}))), ["Thinking"]);
        assert!(agy(&json!({"type":"PLANNER_RESPONSE","content":"Done."})).is_empty());
        assert!(agy(&json!({"type":"USER_INPUT","content":"<USER_REQUEST>\nFix it\n</USER_REQUEST>"})).is_empty());
    }

    #[test]
    fn a_command_that_only_looks_has_the_kind_of_its_first_look() {
        for (command, kind) in [
            ("Get-Content README.md", "reading"),
            ("gc README.md -TotalCount 20", "reading"),
            ("cat a.rs b.rs", "reading"),
            ("sed -n '1,80p' src/cart.ts", "reading"),
            ("rg coupon src", "searching"),
            ("git grep -n coupon", "searching"),
            ("Select-String -Path *.ts -Pattern coupon", "searching"),
            ("rg --files src", "listing"),
            ("Get-ChildItem -Recurse | Select-Object -First 20", "listing"),
            ("find . -name '*.ts'", "listing"),
            ("Test-Path dist", "listing"),
            // The scene around it says nothing, nor does what shapes its answer.
            ("cd src; Get-Content cart.ts | Select-Object -First 40 | Out-String", "reading"),
            ("Set-Location D:\\Shop\nWrite-Output 'cart'\nrg coupon", "searching"),
            ("$text = Get-Content cart.ts -Raw; $text.Length", "reading"),
            ("$files = @(Get-ChildItem src); foreach ($file in $files) { Get-Content $file }", "listing"),
            ("if (Test-Path a.md) { Get-Content a.md } else { Write-Output 'none' }", "reading"),
            ("(Get-Content cart.ts).Count", "reading"),
            ("[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new(); Get-Content a.md", "reading"),
            ("# Where is it\nrg coupon", "searching"),
            ("if [ -f a.md ]; then cat a.md; fi", "reading"),
            // Only the first look gives it its name.
            ("rg coupon src; Get-Content src/cart.ts", "searching"),
            ("C:\\Tools\\RG.EXE coupon", "searching"),
            ("& 'C:\\Program Files\\Git\\usr\\bin\\cat.exe' a.md", "reading"),
            // Through a shell, also one with flags in front.
            ("bash -lc 'cat a.md'", "reading"),
            ("powershell.exe -NoProfile -ExecutionPolicy Bypass -Command \"Get-Content a.md\"", "reading"),
        ] {
            assert_eq!(command_kind(command), kind, "{command}");
        }
    }

    #[test]
    fn a_command_that_tests_or_builds_says_so_whatever_is_around_it() {
        for (command, kind) in [
            ("cargo test -p shop", "testing"),
            ("npm run test:unit", "testing"),
            ("pnpm vitest; vitest run", "testing"),
            ("node --test tests/", "testing"),
            ("cargo +nightly nextest run", "testing"),
            ("python -m pytest -q", "testing"),
            ("npx jest cart", "testing"),
            ("Get-Content a.md; cargo build; dotnet test", "testing"),
            ("cargo test > out.txt 2>&1", "testing"),
            ("$env:RUST_LOG = 'info'; cargo test", "testing"),
            ("RUST_LOG=info CARGO_TERM_COLOR=never cargo test", "testing"),
            ("cargo build --release", "building"),
            ("cargo clippy", "building"),
            ("npm run build && echo done", "building"),
            ("cmake --build out", "building"),
            ("npx tsc --noEmit", "building"),
            ("make", "building"),
            ("lldb target/debug/shop", "debugging"),
            // Far from the tool's name it is an argument.
            ("npm run lint -- --fix test", "command"),
            ("cargo run", "command"),
            // Only said, not run.
            ("echo cargo test; rg coupon", "searching"),
            ("rg 'cargo test; npm test' docs", "searching"),
        ] {
            assert_eq!(command_kind(command), kind, "{command}");
        }
    }

    #[test]
    fn a_command_that_may_change_something_stays_a_command() {
        for command in [
            "cat > notes.md", "Get-Content a.md > b.md", "rg coupon >> found.txt", "echo hi > notes.md", "'hi' > notes.md",
            "Get-Content a.md | Set-Content b.md", "Get-ChildItem *.tmp | ForEach-Object { Remove-Item $_ }", "Get-ChildItem *.tmp | ForEach-Object { $_.Delete() }",
            "[IO.File]::WriteAllText('a.md', 'x'); Get-Content a.md", "find . -name '*.tmp' -delete", "find . -name '*.ts' -exec rm {} \\;", "sed -i 's/a/b/' a.md",
            "if (Test-Path dist) { Remove-Item dist -Recurse }", "if rm a.md; then cat b.md; fi", "python look.py", "git commit -m 'Read the cart'", "'C:/Tools/deploy.exe' now; cat a.md",
            "cd src", "", "rg coupon; Remove-Item a.md",
            // Where a quote stays open, nothing tells one command from the next.
            "rg \"coupon",
        ] {
            assert_eq!(command_kind(command), "command", "{command}");
        }
    }

    #[test]
    fn what_a_command_only_quotes_or_passes_on_is_no_command() {
        for (command, kind) in [
            ("rg \"a > b; rm c | d\" src", "searching"),
            ("rg 'it''s; cargo test' docs", "searching"),
            ("Get-Content \"C:\\Shop\\\"; rg coupon", "reading"),
            ("grep \"a\\\"b\" cart.ts", "searching"),
            ("rg coupon 2>/dev/null", "searching"),
            ("rg coupon 2>$null | Out-String", "searching"),
            ("Get-Content a.md 2>&1", "reading"),
            ("rg coupon > $null", "searching"),
            ("rg --glob '*.{ts,js}' coupon", "searching"),
            ("Get-Content ${env:TEMP}\\a.md", "reading"),
            ("$notes = @'\ncargo test\nRemove-Item a.md\n'@; Get-Content a.md", "reading"),
            ("$notes = @\"\ncargo test\n\"@\nGet-Content a.md", "reading"),
            ("cat <<'EOF'\ncargo test\nrm a.md\nEOF\nrg coupon", "reading"),
            ("cat > notes.md <<EOF\ncargo test\nEOF", "command"),
            ("@'\nimport pytest\n'@ | python -", "command"),
            ("Get-Content a.md `\n  -Raw", "reading"),
        ] {
            assert_eq!(command_kind(command), kind, "{command}");
        }
    }

    #[test]
    fn a_whole_items_word_keeps_to_those_it_always_had() {
        let word = |step: NewStep| {
            let mut trail = Trail::default();
            trail.push(step, 1);
            activity_word(&trail.steps()[0])
        };
        assert_eq!(word(running("Get-Content a.md")), "reading");
        assert_eq!(word(running("ls src")), "command");
        assert_eq!(word(doing("listing", "Looking for", "*.ts", "")), "searching");
        assert_eq!(word(doing("deleting", "Deleting", "a.md", "")), "editing");
        assert_eq!(word(doing("viewing", "Looking at", "a.png", "")), "searching");
        assert_eq!(word(own_tool("board_read", &Value::Null).unwrap()), "reading");
        assert_eq!(word(own_tool("whiteboard_edit", &Value::Null).unwrap()), "working");
        assert_eq!(word(own_words("Updating the cart", "")), "editing");
        assert_eq!(word("Finishing its plan".into()), "planning");
    }

    #[test]
    fn a_step_is_one_short_line_without_the_project_folder() {
        assert_eq!(tidy("Editing D:\\Work\\Shop\\src\\cart.ts", "d:\\work\\shop\\"), "Editing src\\cart.ts");
        assert_eq!(tidy("Reading D:/Work/Shop/src/cart.ts", r"D:\Work\Shop"), "Reading src/cart.ts");
        assert_eq!(tidy("Running npm\n  test", "/home/me/shop"), "Running npm test");
        let long = tidy(&format!("Running {}", "x".repeat(200)), "");
        assert_eq!(long.chars().count(), MAX_CHARS);
        assert!(long.ends_with('…'));
    }

    fn kept(trail: &Trail) -> Vec<(&str, u64, u32)> {
        trail.steps().iter().map(|step| (step.text.as_str(), step.seq, step.count)).collect()
    }

    #[test]
    fn the_trail_keeps_the_last_few_steps_once_each() {
        let mut trail = Trail::default();
        for (text, at) in [("A", 1), ("A", 2), ("B", 3), ("C", 4), ("D", 5), ("E", 6), ("F", 7), ("G", 8), ("H", 9), ("I", 10)] {
            trail.push(text.into(), at);
        }
        let last: Vec<(&str, i64)> = trail.steps().iter().map(|step| (step.text.as_str(), step.at)).collect();
        assert_eq!(last, [("B", 3), ("C", 4), ("D", 5), ("E", 6), ("F", 7), ("G", 8), ("H", 9), ("I", 10)]);
        trail.push("Thinking".into(), 11);
        trail.push("Thinking".into(), 12);
        assert_eq!(trail.steps().last().map(|step| (step.text.as_str(), step.at)), Some(("Thinking", 11)), "once");
        trail.push("J".into(), 13);
        let last: Vec<&str> = trail.steps().iter().map(|step| step.text.as_str()).collect();
        assert_eq!(last, ["C", "D", "E", "F", "G", "H", "I", "J"], "what it led to takes its place");
        assert_eq!(serde_json::to_value(&trail).unwrap()[7], json!({"text":"J","at":13,"seq":11,"kind":"working","count":10}));
    }

    #[test]
    fn a_tool_call_is_one_step_however_often_it_is_told() {
        let read = |id: &str, path: &str| doing("reading", "Reading", path, "Reading a file").of(Some(id));
        let mut trail = Trail::default();
        trail.push(read("c1", "a.rs"), 1);
        trail.push(read("c2", "a.rs"), 2);
        assert_eq!(kept(&trail), [("Reading a.rs", 1, 1), ("Reading a.rs", 2, 2)], "two calls on one file are two steps");
        trail.push(read("c2", "b.rs"), 3);
        assert_eq!(kept(&trail), [("Reading a.rs", 1, 1), ("Reading b.rs", 2, 2)], "the same call tells more of its step");
        assert_eq!(trail.steps()[1].at, 2);
        // A step earlier on that turns out to be another kind leaves the later ones their own count.
        trail.push(doing("editing", "Editing", "a.rs", "").of(Some("c1")), 4);
        assert_eq!(kept(&trail), [("Editing a.rs", 1, 1), ("Reading b.rs", 2, 1)]);
        trail.push(read("c3", "c.rs"), 5);
        assert_eq!(kept(&trail)[2], ("Reading c.rs", 3, 2), "numbered one after the last");
    }

    #[test]
    fn a_count_goes_on_past_what_is_kept_and_across_thinking() {
        let mut trail = Trail::default();
        for number in 1..=12 {
            trail.push(doing("reading", "Reading", &format!("{number}.rs"), ""), number);
            trail.push(THINKING.into(), number);
        }
        assert_eq!(kept(&trail).last(), Some(&("Thinking", 24, 1)));
        trail.push(doing("reading", "Reading", "13.rs", ""), 13);
        assert_eq!(kept(&trail).last(), Some(&("Reading 13.rs", 25, 13)));
        trail.push(doing("searching", "Searching for", "coupon", ""), 14);
        assert_eq!(kept(&trail).last(), Some(&("Searching for coupon", 26, 1)));
        assert!(trail.steps().len() <= KEPT);
    }

    /// What a step that only held a place turned out to be takes that place, or nothing does.
    #[test]
    fn a_place_held_for_a_step_is_taken_or_given_back() {
        let mut trail = Trail::default();
        trail.push_as(doing("reading", "Reading", "a.rs", ""), 1, 100);
        trail.push_as(a_command().of(Some("call_1")), 2, 200);
        assert!(trail.settle("call_1", Some(doing("reading", "Running Get-Content", "b.rs", "").of(Some("exec-1"))), 3));
        assert_eq!(kept(&trail), [("Reading a.rs", 100, 1), ("Running Get-Content b.rs", 200, 2)]);
        assert_eq!(trail.steps()[1].at, 3);
        assert!(!trail.settle("call_1", None, 4), "taken");
        trail.push_as(a_command().of(Some("call_2")), 5, 300);
        assert!(trail.settle("call_2", None, 6));
        assert_eq!(kept(&trail).len(), 2, "nothing stays that was not done");
    }

    #[test]
    fn a_hidden_trail_keeps_all_but_the_words() {
        let mut trail = Trail::default();
        trail.push(doing("reading", "Reading", "keys.env", "").of(Some("c1")), 1);
        trail.push(doing("reading", "Reading", "cart.ts", "").of(Some("c2")), 2);
        let hidden = trail.hidden(|text| text.replace("keys.env", "…"));
        assert_eq!(kept(&hidden), [("Reading …", 1, 1), ("Reading cart.ts", 2, 2)]);
        assert_eq!(hidden.steps()[0].kind, "reading");
    }

    #[test]
    fn times_in_session_files_are_read() {
        assert_eq!(unix_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix_time("2026-11-15T07:25:51.723Z"), Some(1_794_727_551));
        assert_eq!(unix_time("2024-02-29T12:00:00Z"), Some(1_709_208_000));
        assert_eq!(unix_time("yesterday"), None);
    }
}
