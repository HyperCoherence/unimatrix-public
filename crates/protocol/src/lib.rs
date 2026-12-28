//! Types and cryptography shared by the App, the Task Hub and the Bridge Service.
//!
//! The Task Hub only carries [`SignedInstruction`]s. It holds no signing key, so it
//! cannot create one that a Bridge Service will accept.

pub mod direct;
pub mod pairing;
pub mod rooms;
pub mod seal;

pub use seal::{
    EphemeralSent, EPHEMERAL_CAPABILITY, MAX_EPHEMERAL_BYTES, MAX_EPHEMERAL_PLAIN,
    cut, Alert, Counter, Envelope, Opened, RelayBatch, RelayItem, RelayReceive, RelaySend, SealError, Sealed, SealingKey, Unsealed,
};

use data_encoding::BASE32_NOPAD;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

pub const DEFAULT_POLL_SECS: u64 = 10;

/// How long a device waits before it tries the Task Hub again. It differs each
/// time, so devices that lost the Task Hub in the same moment do not all come
/// back in the same moment.
pub fn retry_delay() -> std::time::Duration {
    use rand::Rng;
    std::time::Duration::from_millis(rand::thread_rng().gen_range(2_000..6_000))
}

/// A machine refuses work approved longer ago than this. Queued work can wait for
/// a machine that is switched off, but an old approval cannot turn up for ever.
pub const MAX_INSTRUCTION_AGE_SECS: i64 = 7 * 24 * 60 * 60;

// v2 added the names shown on screen, the time of signing and the withdrawn instruction.
// v3 added the Project Agent message the instruction answers.
const INSTRUCTION_DOMAIN: &[u8] = b"unimatrix-instruction-v3\n";
const REGISTER_DOMAIN: &[u8] = b"unimatrix-register-v1\n";
// An App registers the way a machine does, under a domain of its own, so neither's signature
// registers the other.
const REGISTER_APP_DOMAIN: &[u8] = b"unimatrix-register-app-v1\n";
// v2 added the key that sealed messages are encrypted to.
const PAIRING_DOMAIN: &[u8] = b"unimatrix-pairing-v2\n";

/// Turning a recording into text can take as long as the recording on a busy machine,
/// and a recording may last five minutes. An App waits this long for it, as long as the
/// machine itself tries, and a machine answers it apart from other requests, so it holds
/// none of them up.
pub const TRANSCRIBE_WAIT_SECS: u64 = 300;

/// Whether a request asks a machine to turn a recording into text.
pub fn transcribes(path: &str) -> bool {
    path.ends_with("/voice/transcribe")
}

/// Saying a sentence takes about a fifth of its length on a machine's processor. An App
/// waits this long for one.
pub const SPEAK_WAIT_SECS: u64 = 60;

/// Whether a request asks a machine to say a sentence for an agent.
pub fn speaks(path: &str) -> bool {
    path.ends_with("/voice/speak")
}

/// Whether a request is voice work, which a machine answers apart from other requests,
/// so it holds none of them up.
pub fn voice_work(path: &str) -> bool {
    transcribes(path) || speaks(path)
}

/// An image's display copy or its thumbnail can take a while on a slow link. An App waits this long
/// for one, and a machine answers it apart from other requests.
pub const IMAGE_WAIT_SECS: u64 = 60;
/// An original may be 4 MB, about 7 MB on the wire, which took 59 s at 1 Mbit/s on the emulator
/// (`docs/image-delivery.md`). It is only fetched when the user asks for it, so it is waited for
/// down to about a third of that speed.
pub const ORIGINAL_WAIT_SECS: u64 = 180;

/// How long an App waits for an image an agent showed, `/v1/cards/{card}/images/{id}`, or one of
/// its copies, that and `/thumb` or `/display`, or for a picture it sends in, which is as large as an
/// original: one for a message, `/v1/cards/{card}/pictures`, for a post, `/v1/rooms/{room}/pictures`, or
/// for a whiteboard, `/v1/cards/{card}/whiteboard/pictures` or `/snapshot`. A text file is as large, on its
/// way in with a message, `/v1/cards/{card}/files`, or a post, `/v1/rooms/{room}/files`, and back to be read,
/// `/v1/cards/{card}/files/{id}`. None for anything else, such as the list of images or a change to a whiteboard.
pub fn image_wait_secs(path: &str) -> Option<u64> {
    match path.trim_start_matches('/').split('/').collect::<Vec<_>>()[..] {
        ["v1", "cards", _, "images", _] => Some(ORIGINAL_WAIT_SECS),
        ["v1", "cards", _, "images", _, "thumb" | "display"] => Some(IMAGE_WAIT_SECS),
        ["v1", "cards" | "rooms", _, "pictures"] | ["v1", "cards", _, "whiteboard", "pictures" | "snapshot"] => Some(ORIGINAL_WAIT_SECS),
        ["v1", "cards" | "rooms", _, "files"] | ["v1", "cards", _, "files", _] => Some(ORIGINAL_WAIT_SECS),
        _ => None,
    }
}

/// Whether a request carries an image, or a text file, which may be as large: fetches one an agent showed, or one of
/// its copies, or a file that was sent, or sends one in for a message, a post or a whiteboard.
pub fn carries_image(path: &str) -> bool {
    image_wait_secs(path).is_some()
}

/// The id a picture sent with a message is kept under: the first 16 bytes of its SHA-256, so the hash a message is
/// signed with names it, and the same picture sent in twice is kept once. A hash that can't be read gives the nil id,
/// which nothing is kept under.
pub fn picture_id(sha256: &str) -> Uuid {
    hex::decode(sha256).ok().and_then(|hash| Uuid::from_slice(hash.get(..16)?).ok()).unwrap_or_default()
}

/// The name of a text file sent with a message is at most this long.
const MAX_FILE_NAME_CHARS: usize = 80;
/// What follows a name's last dot is kept as its extension up to this length.
const MAX_EXTENSION_CHARS: usize = 20;

/// The name of a file as it is shown and told to an agent, cleaned of what could mislead either: only what follows the
/// last slash, no line breaks, control characters or characters that have no width or turn the reading direction, and
/// no double quotes, which the agent's line puts around it. A long one is cut before its extension. A name that is clean
/// comes back as it is.
pub fn file_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let unseen = |letter: char| matches!(letter, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let clean: String = last.chars().filter(|letter| !letter.is_control() && !unseen(*letter)).map(|letter| if letter == '"' { '\'' } else { letter }).collect();
    let clean = clean.trim();
    if clean.is_empty() {
        return "file".to_string();
    }
    if clean.chars().count() <= MAX_FILE_NAME_CHARS {
        return clean.to_string();
    }
    let extension = clean.rfind('.').map(|dot| &clean[dot..]).filter(|extension| extension.chars().count() <= MAX_EXTENSION_CHARS).unwrap_or_default();
    let stem: String = clean.chars().take(MAX_FILE_NAME_CHARS - extension.chars().count()).collect();
    format!("{stem}{extension}").trim_end().to_string()
}

/// What is kept of a text file sent with a message, and what its hash is taken over: its clean name, a line break, then
/// its content. So the hash a message is signed with covers the name too, and the same text under two names is two files.
/// It is kept under the [`picture_id`] of that hash.
pub fn file_bytes(name: &str, content: &[u8]) -> Vec<u8> {
    let mut bytes = file_name(name).into_bytes();
    bytes.push(b'\n');
    bytes.extend_from_slice(content);
    bytes
}

/// Whether a file's content is text: it has no control characters but those text files have, which are the tab, the line
/// feed, the form feed, the carriage return and the escape of a coloured log.
pub fn is_text(content: &str) -> bool {
    !content.chars().any(|letter| letter.is_control() && !matches!(letter, '\t' | '\n' | '\u{c}' | '\r' | '\u{1b}'))
}

// ---------------------------------------------------------------------------
// Projects
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Harness {
    Claude,
    Codex,
    /// Google's Antigravity CLI, shown as Gemini. Its command is `agy` too.
    Agy,
}

impl Harness {
    /// Every agent program, in the order they are offered.
    pub const ALL: [Harness; 3] = [Harness::Claude, Harness::Codex, Harness::Agy];

    /// The name on the wire, which is also the program's name on the machine.
    pub fn as_str(self) -> &'static str {
        match self {
            Harness::Claude => "claude",
            Harness::Codex => "codex",
            Harness::Agy => "agy",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|harness| harness.as_str() == value)
    }

    /// The name the user knows it by.
    pub fn name(self) -> &'static str {
        match self {
            Harness::Claude => "Claude Code",
            Harness::Codex => "Codex",
            Harness::Agy => "Gemini",
        }
    }
}

/// What a Project Agent may do without asking.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    ReadOnly,
    EditFolder,
    FullAccess,
}

impl Access {
    pub fn as_str(self) -> &'static str {
        match self {
            Access::ReadOnly => "read_only",
            Access::EditFolder => "edit_folder",
            Access::FullAccess => "full_access",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "read_only" => Some(Access::ReadOnly),
            "edit_folder" => Some(Access::EditFolder),
            "full_access" => Some(Access::FullAccess),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Card stages
// ---------------------------------------------------------------------------

/// Where a Card is in its life. The names are stored on the machine and read by
/// the App, so they are defined once, here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// A new conversation: nothing has been sent to the Project Agent yet.
    Drafting,
    /// A message waits for the project folder, which another conversation is using.
    Queued,
    /// The Project Agent is working on its turn.
    Running,
    /// The Project Agent has finished its turn, or waits for the user to answer it.
    YourTurn,
    History,
}

impl Stage {
    pub const ALL: [Stage; 5] = [Stage::Drafting, Stage::Queued, Stage::Running, Stage::YourTurn, Stage::History];

    pub fn as_str(self) -> &'static str {
        match self {
            Stage::Drafting => "drafting",
            Stage::Queued => "queued",
            Stage::Running => "running",
            Stage::YourTurn => "your_turn",
            Stage::History => "history",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|stage| stage.as_str() == value)
    }
}

/// How a Card in History ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Done,
    Failed,
    Cancelled,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Done => "done",
            Outcome::Failed => "failed",
            Outcome::Cancelled => "cancelled",
        }
    }
}

// ---------------------------------------------------------------------------
// What a Project Agent asks the user during its turn
// ---------------------------------------------------------------------------

/// Something a Project Agent waits on, in the middle of its turn: answers to its
/// questions, Proceed on its plan, or leave to run something.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    /// The agent's own id for the request, so the answer reaches the call that asked.
    pub id: String,
    #[serde(flatten)]
    pub kind: AskKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AskKind {
    /// Up to four questions, each with its options, asked together.
    Question { questions: Vec<AskedQuestion> },
    /// What the agent will change. Proceed signs this exact text.
    Plan { plan: String },
    /// A command or change outside what the project allows by itself, or, with
    /// `secret`, the use of a secret the user keeps on the machine.
    Permission {
        action: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        secret: Option<String>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskedQuestion {
    pub id: String,
    #[serde(default)]
    pub header: String,
    pub question: String,
    #[serde(default)]
    pub options: Vec<AskOption>,
    #[serde(default)]
    pub multiple: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskOption {
    pub label: String,
    #[serde(default)]
    pub description: String,
}

/// The signed text of an Answer: the ask it answers, and an answer per question.
/// An empty answer leaves that question to the agent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answers {
    pub ask: String,
    pub answers: Vec<QuestionAnswer>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionAnswer {
    pub question: String,
    pub answer: String,
}

/// The signed text of a Permit: the ask it answers, and whether the user allowed it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Permit {
    pub ask: String,
    pub allow: bool,
    /// Allowed for the rest of the conversation: that kind of action is not asked about again,
    /// as the terminal's "don't ask again".
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub always: bool,
}

/// What follows a message the App turned into text from speech, so the agent
/// knows its words may be misheard.
pub const TRANSCRIBED_NOTE: &str = "(Transcribed from speech. It may contain recognition errors.)";

/// What follows a typed message sent while Answers aloud is on, so the agent answers aloud. The App
/// signs it so; the agent is told the person's name in its place, as [`Who::said`] writes it.
pub const LISTENING_NOTE: &str = "(The user is listening.)";

/// What the id of a decision starts with: a question a Director put to its owner, which stays open until it is
/// settled. The rest is a UUID. No question of an agent's own has such an id.
pub const DECISION: &str = "decision-";

/// The line that says which decision was on its sender's screen as they wrote or spoke, by the decision's id. An App
/// puts it after their words and before the note that they are listening, or that the words were transcribed.
pub fn about_note(id: &str) -> String {
    format!("(About {id}.)")
}

/// A message without its [`about_note`], and the id of the decision that names. The words and the note that ends the
/// message stay. One without such a line comes back as it is.
pub fn split_about(text: &str) -> (String, Option<String>) {
    let whole = text.trim();
    let mut words = whole;
    while let Some(before) = [TRANSCRIBED_NOTE, LISTENING_NOTE].into_iter().find_map(|note| words.strip_suffix(note)) {
        words = before.trim_end();
    }
    let notes = whole[words.len()..].trim_start();
    let (before, line) = words.rsplit_once('\n').unwrap_or(("", words));
    let named = line.trim().strip_prefix("(About ").and_then(|rest| rest.strip_suffix(".)"));
    let Some(id) = named.filter(|id| id.strip_prefix(DECISION).is_some_and(|rest| rest.parse::<Uuid>().is_ok())) else {
        return (text.to_string(), None);
    };
    let kept: Vec<&str> = [before.trim_end(), notes].into_iter().filter(|part| !part.is_empty()).collect();
    (kept.join("\n\n"), Some(id.to_string()))
}

/// What follows a board card's brief when it starts its conversation: the person approved it, so the
/// agent carries it out without a plan first. Only the agent is told it.
pub fn approved_note(who: &Who) -> String {
    format!(
        "({} approved this brief: carry it out now, without presenting a plan first. If something essential is missing, ask with your question tool rather than guessing. When it is done, say so in a sentence.)",
        who.title()
    )
}

/// Whether a message ends with a note that its sender is listening rather than reading: the App's
/// two, or one naming them, such as "(Robin is listening.)".
pub fn is_listening(text: &str) -> bool {
    let text = text.trim_end();
    text.ends_with(TRANSCRIBED_NOTE)
        || text.ends_with(LISTENING_NOTE)
        || text.rsplit('\n').next().is_some_and(|line| {
            let line = line.trim();
            line.starts_with('(') && line.ends_with(" is listening.)")
        })
}

/// What agents are told of a person whose name is not known. Never "the user": an agent learns what a
/// person wants, by their name, not what a user is assumed to want.
pub const SOMEONE: &str = "the person talking to you";

/// The most characters of a person's name agents are told.
pub const NAME_CHARS: usize = 40;

/// A person's name as their App set it, as agents are told it: its first line, with letters, digits,
/// spaces and `.` `-` `'` `_` kept, since it goes into instructions that may pass through `cmd.exe` on
/// Windows; trimmed, and at most [`NAME_CHARS`] characters. None when nothing is left, or for the words
/// that stand in for a name ("the user", "user", [`SOMEONE`]), which are no one's.
pub fn person_name(raw: &str) -> Option<String> {
    let line = raw.lines().map(str::trim).find(|line| !line.is_empty())?;
    let kept: String = line.chars().filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '.' | '-' | '\'' | '_')).collect();
    let kept: String = kept.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(NAME_CHARS).collect();
    let kept = kept.trim();
    let stand_in = ["the user", "user", SOMEONE].iter().any(|words| kept.eq_ignore_ascii_case(words));
    (!kept.is_empty() && !stand_in).then(|| kept.to_string())
}

/// Who an agent is told pressed, spoke or started its conversation: a person, by the name their App
/// set, or [`SOMEONE`] while none is known.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Who(Option<String>);

impl Who {
    /// A person by the name their App set, made fit by [`person_name`]; nobody known if none is left.
    pub fn named(raw: Option<&str>) -> Self {
        Self(raw.and_then(person_name))
    }

    pub fn name(&self) -> Option<&str> {
        self.0.as_deref()
    }

    /// This one if it has a name, else whoever `other` gives.
    pub fn or_else(self, other: impl FnOnce() -> Who) -> Who {
        if self.0.is_some() {
            self
        } else {
            other()
        }
    }

    /// What they are called in a sentence: "Robin", or "the person talking to you".
    pub fn call(&self) -> &str {
        self.0.as_deref().unwrap_or(SOMEONE)
    }

    /// The same at the start of a sentence.
    pub fn title(&self) -> String {
        let call = self.call();
        let mut letters = call.chars();
        letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
    }

    /// The note that they are listening, by their name: "(Robin is listening.)".
    pub fn listening(&self) -> String {
        format!("({} is listening.)", self.title())
    }

    /// A message of theirs as its agent gets it: "Robin said: ...", with the App's note that they
    /// listen naming them. With no name known, the words as they are, the note naming nobody. A
    /// command for the agent program, such as /compact, keeps its first character, so it still runs.
    pub fn said(&self, text: &str) -> String {
        let text = text.trim();
        let (words, listening) = match text.strip_suffix(LISTENING_NOTE) {
            Some(words) => (words.trim_end(), true),
            None => (text, false),
        };
        let mut said = match &self.0 {
            Some(name) if !words.starts_with('/') => format!("{name} said: {words}"),
            _ => words.to_string(),
        };
        if listening {
            said.push_str("\n\n");
            said.push_str(&self.listening());
        }
        said
    }
}

impl std::fmt::Display for Who {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.call())
    }
}

/// The languages Phonon 40M Multilingual speaks aloud, each as its ISO 639-1 code.
pub const SPOKEN_LANGUAGES: [&str; 5] = ["en", "de", "fr", "es", "pt"];

/// Recognizes one of [`SPOKEN_LANGUAGES`], ignoring case and outer spaces.
pub fn spoken_lang(value: &str) -> Option<&'static str> {
    let trimmed = value.trim();
    SPOKEN_LANGUAGES.iter().copied().find(|lang| lang.eq_ignore_ascii_case(trimmed))
}

/// A line the agent says aloud as the App will speak it: plain words, no Markdown,
/// and no longer than a few sentences, ending at a sentence where it was cut.
pub fn spoken_line(text: &str) -> String {
    const LONGEST: usize = 300;
    let plain: String = text
        .replace(['*', '`', '#', '_', '>', '|'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    // A link reads as its words.
    let plain = plain.replace("](", " (").replace(['[', ']'], "");
    if plain.chars().count() <= LONGEST {
        return plain;
    }
    let kept: String = plain.chars().take(LONGEST).collect();
    match kept.rfind(['.', '!', '?']) {
        Some(end) if end > LONGEST / 3 => kept[..=end].to_string(),
        _ => format!("{}…", kept.trim_end()),
    }
}

/// A model the user is never given for work on a project: Haiku, and the models of its class
/// other agents offer, Gemini's Flash and GPT-OSS.
pub fn model_refused(model: &str) -> bool {
    let model = model.to_ascii_lowercase();
    ["haiku", "flash", "gpt-oss"].iter().any(|refused| model.contains(refused))
}

/// Reasoning levels in increasing order across Claude Code and Codex.
pub const EFFORTS: &[&str] = &["minimal", "low", "medium", "high", "xhigh", "max", "ultra", "persistent"];

pub fn effort_clean(effort: &str) -> Option<&'static str> {
    let level = effort.trim();
    EFFORTS.iter().copied().find(|known| known.eq_ignore_ascii_case(level))
}

// ---------------------------------------------------------------------------
// The Task Hub's address
// ---------------------------------------------------------------------------

/// Tidies a Task Hub address and refuses one that would send passwords and
/// tokens across a network unencrypted. Plain http is for this computer only.
/// Refuses as well what can make an address lead elsewhere than it reads, such as
/// the name before the `@` in `http://localhost:x@elsewhere.example`.
pub fn hub_address(input: &str) -> Result<String, &'static str> {
    let url = input.trim().trim_end_matches('/');
    if url.contains(|c: char| matches!(c, '@' | '?' | '#' | '\\') || c.is_whitespace()) {
        return Err("The Task Hub address can't have @, ?, #, a backslash or a space in it");
    }
    if url.starts_with("https://") && url.len() > "https://".len() {
        return Ok(url.to_string());
    }
    let Some(rest) = url.strip_prefix("http://") else {
        return Err("The Task Hub address must start with https://");
    };
    let authority = rest.split('/').next().unwrap_or_default();
    let host = match authority.strip_prefix('[') {
        Some(bracketed) => bracketed.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    };
    if matches!(host, "localhost" | "127.0.0.1" | "::1") {
        Ok(url.to_string())
    } else {
        Err("Use https:// for a Task Hub on another computer")
    }
}

// ---------------------------------------------------------------------------
// Signed instructions
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstructionKind {
    /// What the user says to the Project Agent. It starts the conversation, carries
    /// it on, or reaches the agent in the middle of a turn. It never lets the
    /// agent change the project by itself: that waits for Proceed.
    Message,
    /// Lets the agent carry out the plan it showed. The signed text is that plan.
    Proceed,
    /// Answers the questions the agent asked in its turn. The text is [`Answers`].
    Answer,
    /// Allows or denies one thing the agent asked to run. The text is [`Permit`].
    Permit,
    /// Stops the agent's turn, and withdraws a message still waiting.
    Cancel,
    /// Sets what the project's agents may do after Proceed: `full_access` runs what
    /// they ask to without asking, `edit_folder` asks first. It belongs to the
    /// project, not to a Card, so the card id is nil.
    Access,
    /// Gives the project another agent program, named by [`Harness::as_str`], for
    /// the conversations started from now on. Like Access it belongs to the
    /// project, so the card id is nil. Conversations already started keep theirs.
    Harness,
    /// Puts a board card on a schedule: the Bridge Service starts it at the times it names, each run
    /// carrying out its brief as approved, until the brief or the times change. The text is
    /// [`ScheduleApproval`]. Like Access it belongs to the project, so the card id is nil.
    Schedule,
    /// Gives the project a Director, or takes it away: the signed text is `on` or `off`. A Director
    /// is the project's one agent that leads its work, keeps its notes and answers for it. Like Access it
    /// belongs to the project, so the card id is nil.
    Director,
    /// Checks a board card for the project's Director to run, or takes the check back. The text is
    /// [`CardCheck`]. Like Schedule it belongs to the project's board, so the card id is nil.
    Approve,
    /// Holds new starts in Next (`on`) or lets them resume (`off`). It belongs to the project, with nil card id.
    NextLock,
}

impl InstructionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            InstructionKind::Message => "message",
            InstructionKind::Proceed => "proceed",
            InstructionKind::Answer => "answer",
            InstructionKind::Permit => "permit",
            InstructionKind::Cancel => "cancel",
            InstructionKind::Access => "access",
            InstructionKind::Harness => "harness",
            InstructionKind::Schedule => "schedule",
            InstructionKind::Director => "director",
            InstructionKind::Approve => "approve",
            InstructionKind::NextLock => "next_lock",
        }
    }
}

/// When a scheduled board card runs: the days and time of day in `zone`, or every so many hours.
/// The App sends its own zone with the user's press, so a time means the user's time wherever the
/// machine's clock is set.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    #[serde(flatten)]
    pub when: When,
    /// An IANA name, such as Europe/Amsterdam. Empty in an agent's proposal, until the user's press.
    #[serde(default)]
    pub zone: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "repeat", rename_all = "snake_case")]
pub enum When {
    /// Once, on `date` (YYYY-MM-DD) at `at` (HH:MM).
    Once { date: String, at: String },
    /// On each of `days` (mon … sun) at `at` (HH:MM).
    Days { days: Vec<String>, at: String },
    /// Every so many hours, counted from the press and then from each run.
    Every { hours: u32 },
}

/// What the owner signs to check a board card for the project's Director, or to take the check back: the card, and
/// its title and brief as they read them. A check holds while the title is unchanged and the brief is either the
/// one they read or, for a card that had none, the first one written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardCheck {
    pub task: Uuid,
    pub title_sha256: String,
    pub brief_sha256: String,
    pub checked: bool,
}

/// What the user signs to put a board card on a schedule: the card, its times, and its brief as they
/// read it. The Bridge Service runs it only while the brief and the times are still these, and
/// `run_now` starts a run at once as well.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleApproval {
    pub task: Uuid,
    pub schedule: Schedule,
    pub brief_sha256: String,
    #[serde(default)]
    pub run_now: bool,
}

/// The part of an instruction covered by the signature. Field order is the
/// serialisation order, so it must not change without bumping the domain string.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Instruction {
    pub id: Uuid,
    pub kind: InstructionKind,
    pub app_id: Uuid,
    pub machine_id: Uuid,
    pub project_id: Uuid,
    pub card_id: Uuid,
    pub session_id: Option<String>,
    pub text_sha256: String,
    pub attachment_sha256: Vec<String>,
    /// The machine and project as the App named them on screen. The machine runs
    /// the instruction only if these are its own names for itself and for that
    /// project, so the Task Hub cannot point approved work at another folder.
    #[serde(default)]
    pub machine_name: String,
    #[serde(default)]
    pub project_name: String,
    /// When the user pressed the button, in seconds since 1970.
    #[serde(default)]
    pub issued_at: i64,
    /// On a cancel: the instruction being withdrawn, which the machine then never runs.
    #[serde(default)]
    pub cancels: Option<Uuid>,
    /// The hash of the last Project Agent message the App showed on the Card. The
    /// machine knows what its agent last wrote there, so the Task Hub cannot have
    /// an approval or a reply answer a conversation the user never saw.
    #[serde(default)]
    pub answers_sha256: Option<String>,
    /// The model the Project Agent runs on, as the user picked it. Left out, the
    /// agent's own default. Signed when present, so nobody on the way can swap it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The reasoning effort level the Project Agent runs with, when supported by its harness.
    /// Left out when unset so older machines verify instructions unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The name of the person who pressed, as set in their App, so the agent hears who said what,
    /// such as "Robin said: ...". Signed when present, so nobody on the way can change who said it.
    /// Left out by an App with no name set, and sent only to a machine that says it takes it
    /// (`"named": true` on `/v1/about`), since one from before would not check a field it lacks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

/// Where an instruction goes, named as the App showed it to the user.
#[derive(Clone, Debug)]
pub struct Target {
    pub machine_id: Uuid,
    pub machine_name: String,
    pub project_id: Uuid,
    pub project_name: String,
    pub card_id: Uuid,
    pub session_id: Option<String>,
    /// The model the agent is to run on, as the user picked it.
    pub model: Option<String>,
    /// The reasoning effort level the agent is to run with, if picked.
    pub effort: Option<String>,
    /// The name of the person pressing, as set in their App, for a machine that takes it.
    pub from: Option<String>,
}

pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

impl Instruction {
    fn signing_bytes(&self) -> Vec<u8> {
        let mut bytes = INSTRUCTION_DOMAIN.to_vec();
        bytes.extend(serde_json::to_vec(self).expect("instruction serialises"));
        bytes
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedInstruction {
    pub instruction: Instruction,
    pub text: String,
    pub signature: String,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum VerifyError {
    #[error("the text does not match the signed hash")]
    TextMismatch,
    #[error("the signature or key is malformed")]
    Malformed,
    #[error("the signature is not valid")]
    BadSignature,
}

impl SignedInstruction {
    /// Signs `text` for the given target, as of now. Called only by the App, after
    /// the user has pressed Send, Proceed, an answer, Allow, Deny or Stop, or switched
    /// auto-approve. `cancels` names the instruction a cancel withdraws, and
    /// `answers` is the last Project Agent message on screen.
    pub fn sign(
        key: &SigningKey,
        kind: InstructionKind,
        app_id: Uuid,
        target: Target,
        cancels: Option<Uuid>,
        answers: Option<&str>,
        text: String,
    ) -> Self {
        let instruction = Instruction {
            id: Uuid::new_v4(),
            kind,
            app_id,
            machine_id: target.machine_id,
            project_id: target.project_id,
            card_id: target.card_id,
            session_id: target.session_id,
            text_sha256: String::new(),
            attachment_sha256: Vec::new(),
            machine_name: target.machine_name,
            project_name: target.project_name,
            issued_at: unix_now(),
            cancels,
            answers_sha256: answers.map(|message| sha256_hex(message.as_bytes())),
            model: target.model,
            effort: target.effort.as_deref().and_then(effort_clean).map(str::to_string),
            // One short line of plain characters, as agents are told it, or none.
            from: target.from.as_deref().and_then(person_name),
        };
        Self::seal(key, instruction, text)
    }

    /// Signs an instruction whose fields are already decided. The hash of the
    /// text is filled in here.
    pub fn seal(key: &SigningKey, mut instruction: Instruction, text: String) -> Self {
        instruction.text_sha256 = sha256_hex(text.as_bytes());
        let signature = hex::encode(key.sign(&instruction.signing_bytes()).to_bytes());
        Self {
            instruction,
            text,
            signature,
        }
    }

    pub fn verify(&self, app_public_key_hex: &str) -> Result<(), VerifyError> {
        if sha256_hex(self.text.as_bytes()) != self.instruction.text_sha256 {
            return Err(VerifyError::TextMismatch);
        }
        let key = parse_public_key(app_public_key_hex).ok_or(VerifyError::Malformed)?;
        let bytes: [u8; 64] = hex::decode(&self.signature)
            .ok()
            .and_then(|raw| raw.try_into().ok())
            .ok_or(VerifyError::Malformed)?;
        key.verify(
            &self.instruction.signing_bytes(),
            &Signature::from_bytes(&bytes),
        )
        .map_err(|_| VerifyError::BadSignature)
    }
}

// ---------------------------------------------------------------------------
// Bridge Service <-> Task Hub
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RegisterRequest {
    pub machine_id: Uuid,
    pub public_key: String,
    /// The key messages for this machine are sealed to. The Task Hub only hands
    /// it on. An App trusts it because the pairing code vouches for it.
    #[serde(default)]
    pub sealing_key: String,
    pub name: String,
    pub timestamp: i64,
    pub signature: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RegisterResponse {
    pub token: String,
}

pub fn sign_registration(key: &SigningKey, machine_id: Uuid, timestamp: i64) -> String {
    hex::encode(key.sign(&registration_bytes(REGISTER_DOMAIN, machine_id, timestamp)).to_bytes())
}

pub fn verify_registration(
    public_key_hex: &str,
    machine_id: Uuid,
    timestamp: i64,
    signature_hex: &str,
) -> bool {
    verify_signed_registration(REGISTER_DOMAIN, public_key_hex, machine_id, timestamp, signature_hex)
}

fn verify_signed_registration(domain: &[u8], public_key_hex: &str, id: Uuid, timestamp: i64, signature_hex: &str) -> bool {
    let Some(key) = parse_public_key(public_key_hex) else {
        return false;
    };
    let Some(bytes) = hex::decode(signature_hex)
        .ok()
        .and_then(|raw| <[u8; 64]>::try_from(raw).ok())
    else {
        return false;
    };
    key.verify(&registration_bytes(domain, id, timestamp), &Signature::from_bytes(&bytes)).is_ok()
}

fn registration_bytes(domain: &[u8], id: Uuid, timestamp: i64) -> Vec<u8> {
    let mut bytes = domain.to_vec();
    bytes.extend(id.as_bytes());
    bytes.extend(timestamp.to_be_bytes());
    bytes
}

/// An App registering with the Task Hub, as a machine does: its id and the key it signs with,
/// signed with that key. The Task Hub answers with a [`RegisterResponse`], whose token the App
/// calls with from then on. No name, email or password: the Task Hub knows devices, not people.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppRegisterRequest {
    pub app_id: Uuid,
    pub public_key: String,
    pub timestamp: i64,
    pub signature: String,
}

impl AppRegisterRequest {
    pub fn signed(key: &SigningKey, app_id: Uuid, timestamp: i64) -> Self {
        let signature = hex::encode(key.sign(&registration_bytes(REGISTER_APP_DOMAIN, app_id, timestamp)).to_bytes());
        Self { app_id, public_key: public_key_hex(key), timestamp, signature }
    }

    pub fn verify(&self) -> bool {
        verify_signed_registration(REGISTER_APP_DOMAIN, &self.public_key, self.app_id, self.timestamp, &self.signature)
    }
}

/// The machines an App has paired with, which it tells the Task Hub (`PUT /v1/app/machines`)
/// whenever that changes. The Task Hub passes messages only between two devices that name each
/// other, so a machine that names an App it never paired with still cannot reach it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AppMachines {
    pub machines: Vec<Uuid>,
}

/// The header an App names its own ID in when it tells the Task Hub its machines. The Task Hub
/// knows a caller only by its token, so this is how a token given to another ID comes to light.
pub const APP_HEADER: &str = "x-unimatrix-app";
/// What the Task Hub answers an App whose token was given to another ID. The App registers again.
pub const TOKEN_OF_ANOTHER_APP: &str = "this token was given to another App ID";
/// What a machine answers a message from an App it is not paired with.
pub const NOT_PAIRED_WITH_APP: &str = "This machine is not paired with this App.";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProjectInfo {
    pub id: Uuid,
    pub name: String,
    pub harness: Harness,
    pub access: Access,
    pub busy: bool,
    /// Whether the project has a Director. An older Bridge Service leaves it out.
    #[serde(default)]
    pub director: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunEvent {
    pub event_id: Uuid,
    pub instruction_id: Uuid,
    pub card_id: Uuid,
    pub kind: RunEventKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunEventKind {
    Started,
    Session { session_id: String },
    Message { text: String },
    /// The agent waits for the user, in the middle of its turn.
    Asked { ask: Ask },
    /// The agent has taken in the messages sent while it worked.
    Delivered,
    /// A sentence the agent says aloud, through its `say` tool, for the App to speak.
    Said {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lang: Option<String>,
    },
    /// An image the agent showed, kept on the machine under `id` and fetched by the App when opened. On a
    /// whiteboard it has its `number` there, which the conversation shows instead. `whiteboard` is one the user
    /// sent with their message, the board itself or, with `pasted` as well, a picture they put in the message: an
    /// App from before those still reads it as the user's. With `file` too it is a text file of theirs, by its `name`.
    Image {
        id: Uuid,
        name: String,
        caption: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        number: Option<u32>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        whiteboard: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        pasted: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        file: bool,
    },
    TurnEnded { final_message: String },
    Failed { reason: String },
    Cancelled,
    Rejected { reason: String },
    /// A line that tells the user something without stopping the agent, such as that it used a secret.
    Note { text: String },
}

/// A machine checking in with the Task Hub. It says nothing about its work.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PollRequest {
    /// The machine's own name, so the App shows the name the machine checks against.
    #[serde(default)]
    pub name: String,
    /// The key messages for this machine are sealed to. A machine that registered
    /// before it had one tells the Task Hub here. The pairing code vouches for it.
    #[serde(default)]
    pub sealing_key: String,
    /// Set while the machine is showing a pairing code.
    pub pairing_id: Option<String>,
    /// Every App this machine accepts work from. The Task Hub replaces what it
    /// knew, so an App removed on the machine stops showing as paired.
    #[serde(default)]
    pub trusted_apps: Vec<Uuid>,
    /// The other machines of the rooms this machine is in, which it takes posts from. The Task
    /// Hub passes messages only between devices that name each other.
    #[serde(default)]
    pub peers: Vec<Uuid>,
    /// The Bridge Service's version, which the App shows beside the machine.
    #[serde(default)]
    pub version: String,
    /// The machine's operating system, as Rust names it (`windows`, `macos`, `linux`),
    /// which the App shows beside a machine without projects.
    #[serde(default)]
    pub os: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PollResponse {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    pub pairing_claims: Vec<PairingClaim>,
    /// The Task Hub's version, which the Bridge Service shows.
    #[serde(default)]
    pub version: String,
}

// ---------------------------------------------------------------------------
// Pairing
// ---------------------------------------------------------------------------

/// Who a paired App is, as shown on the machine. Covered by the pairing proof, so
/// the Task Hub cannot change it on the way through.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppIdentity {
    pub device_name: String,
    /// The account the App was signed in to when it paired, from when the Task Hub had accounts.
    /// Empty for an App paired since.
    #[serde(default)]
    pub account_email: String,
}

/// A device's two public keys: one checks its signatures, the other is what
/// messages for it are sealed to. Both are exchanged when pairing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceKeys {
    pub signing: String,
    pub sealing: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PairingClaim {
    pub app_id: Uuid,
    pub app_public_key: String,
    #[serde(default)]
    pub app_sealing_key: String,
    #[serde(default)]
    pub identity: AppIdentity,
    pub mac: String,
}

impl PairingClaim {
    pub fn keys(&self) -> DeviceKeys {
        DeviceKeys { signing: self.app_public_key.clone(), sealing: self.app_sealing_key.clone() }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PairingClaimRequest {
    pub pairing_id: String,
    pub app_id: Uuid,
    pub app_public_key: String,
    #[serde(default)]
    pub app_sealing_key: String,
    #[serde(default)]
    pub identity: AppIdentity,
    pub mac: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PairingClaimResponse {
    pub machine_id: Uuid,
    pub machine_name: String,
    pub machine_public_key: String,
    #[serde(default)]
    pub machine_sealing_key: String,
}

impl PairingClaimResponse {
    pub fn keys(&self) -> DeviceKeys {
        DeviceKeys { signing: self.machine_public_key.clone(), sealing: self.machine_sealing_key.clone() }
    }
}

/// The name this computer goes by.
pub fn device_name() -> String {
    // A phone has no computer name. Android knows its model, and an iPhone
    // tells apps only that it is an iPhone.
    #[cfg(target_os = "android")]
    if let Some(model) = android_model() {
        return model;
    }
    if cfg!(target_os = "ios") {
        return "iPhone".to_string();
    }
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .or_else(mac_computer_name)
        .or_else(linux_host_name)
        .unwrap_or_else(|| "Unknown device".to_string())
}

/// A Mac's name as its Sharing settings show it, and else its host name. A program started by
/// launchd or from the Finder has neither COMPUTERNAME nor HOSTNAME.
fn mac_computer_name() -> Option<String> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let read = |program: &str, args: &[&str]| {
        let output = std::process::Command::new(program).args(args).output().ok().filter(|output| output.status.success())?;
        let name = String::from_utf8(output.stdout).ok()?.trim().to_string();
        (!name.is_empty()).then_some(name)
    };
    read("scutil", &["--get", "ComputerName"]).or_else(|| read("hostname", &[]))
}

/// Linux keeps the computer's name in a file, since a shell does not pass its
/// HOSTNAME on to the programs it starts, and a service has no shell at all.
fn linux_host_name() -> Option<String> {
    ["/proc/sys/kernel/hostname", "/etc/hostname"].into_iter().find_map(|path| {
        let name = std::fs::read_to_string(path).ok()?.trim().to_string();
        (!name.is_empty()).then_some(name)
    })
}

#[cfg(target_os = "android")]
fn android_model() -> Option<String> {
    let output = std::process::Command::new("getprop").arg("ro.product.model").output().ok()?;
    let model = String::from_utf8(output.stdout).ok()?.trim().to_string();
    (!model.is_empty()).then_some(model)
}

pub struct PairingCode {
    pub machine_fingerprint: [u8; 16],
    pub secret: [u8; 16],
}

impl PairingCode {
    pub fn generate(machine: &DeviceKeys) -> Self {
        use rand::RngCore;
        let mut secret = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut secret);
        Self {
            machine_fingerprint: fingerprint(machine),
            secret,
        }
    }

    /// Groups of four characters, for reading or typing.
    pub fn encode(&self) -> String {
        let mut raw = self.machine_fingerprint.to_vec();
        raw.extend(self.secret);
        let text = BASE32_NOPAD.encode(&raw);
        text.as_bytes()
            .chunks(4)
            .map(|chunk| std::str::from_utf8(chunk).expect("base32 is ascii"))
            .collect::<Vec<_>>()
            .join("-")
    }

    pub fn decode(text: &str) -> Option<Self> {
        let cleaned: String = text
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_uppercase())
            .collect();
        let raw = BASE32_NOPAD.decode(cleaned.as_bytes()).ok()?;
        if raw.len() != 32 {
            return None;
        }
        Some(Self {
            machine_fingerprint: raw[..16].try_into().ok()?,
            secret: raw[16..].try_into().ok()?,
        })
    }

    /// The Task Hub sees only this hash, never the secret.
    pub fn pairing_id(&self) -> String {
        sha256_hex(&self.secret)
    }

    fn proof(&self, app_id: Uuid, app: &DeviceKeys, identity: &AppIdentity) -> Hmac<Sha256> {
        let mut mac =
            Hmac::<Sha256>::new_from_slice(&self.secret).expect("hmac accepts any key length");
        mac.update(PAIRING_DOMAIN);
        mac.update(app_id.as_bytes());
        // Each field is preceded by its length, so text cannot slide from one into the next.
        for field in [&app.signing, &app.sealing, &identity.device_name, &identity.account_email] {
            mac.update(&(field.len() as u64).to_le_bytes());
            mac.update(field.as_bytes());
        }
        mac
    }

    /// The App's proof that it knows the code on the machine's screen. It covers
    /// both of the App's keys, so the Task Hub cannot swap either.
    pub fn mac(&self, app_id: Uuid, app: &DeviceKeys, identity: &AppIdentity) -> String {
        hex::encode(self.proof(app_id, app, identity).finalize().into_bytes())
    }

    pub fn verify_mac(&self, app_id: Uuid, app: &DeviceKeys, identity: &AppIdentity, mac_hex: &str) -> bool {
        hex::decode(mac_hex).is_ok_and(|expected| self.proof(app_id, app, identity).verify_slice(&expected).is_ok())
    }

    /// True when the keys returned by the Task Hub are the ones the machine displayed.
    pub fn matches_machine(&self, machine: &DeviceKeys) -> bool {
        !machine.signing.is_empty() && !machine.sealing.is_empty() && fingerprint(machine) == self.machine_fingerprint
    }
}

/// A short stand-in for a device's two keys, small enough to fit in a pairing code.
pub fn fingerprint(keys: &DeviceKeys) -> [u8; 16] {
    let mut hasher = Sha256::new();
    for key in [&keys.signing, &keys.sealing] {
        hasher.update((key.len() as u64).to_le_bytes());
        hasher.update(key.to_ascii_lowercase().as_bytes());
    }
    hasher.finalize()[..16].try_into().expect("digest is long enough")
}

pub fn generate_key() -> SigningKey {
    SigningKey::generate(&mut rand::rngs::OsRng)
}

pub fn public_key_hex(key: &SigningKey) -> String {
    hex::encode(key.verifying_key().to_bytes())
}

pub fn parse_secret_key(hex_text: &str) -> Option<SigningKey> {
    let bytes: [u8; 32] = hex::decode(hex_text).ok()?.try_into().ok()?;
    Some(SigningKey::from_bytes(&bytes))
}

fn parse_public_key(hex_text: &str) -> Option<VerifyingKey> {
    let bytes: [u8; 32] = hex::decode(hex_text).ok()?.try_into().ok()?;
    VerifyingKey::from_bytes(&bytes).ok()
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signed(key: &SigningKey, text: &str) -> SignedInstruction {
        let target = Target {
            machine_id: Uuid::new_v4(),
            machine_name: "DESK".into(),
            project_id: Uuid::new_v4(),
            project_name: "Sample".into(),
            card_id: Uuid::new_v4(),
            session_id: Some("session".into()),
            model: None,
            effort: None,
            from: None,
        };
        SignedInstruction::sign(key, InstructionKind::Proceed, Uuid::new_v4(), target, None, Some("Plan."), text.into())
    }

    fn signed_by(key: &SigningKey, from: Option<&str>) -> SignedInstruction {
        let target = Target {
            machine_id: Uuid::new_v4(),
            machine_name: "DESK".into(),
            project_id: Uuid::new_v4(),
            project_name: "Sample".into(),
            card_id: Uuid::new_v4(),
            session_id: None,
            model: None,
            effort: None,
            from: from.map(str::to_string),
        };
        SignedInstruction::sign(key, InstructionKind::Message, Uuid::new_v4(), target, None, None, "Fix the cart".into())
    }

    #[test]
    fn effort_is_signed_when_present_and_omitted_when_absent() {
        let key = generate_key();
        let plain = signed(&key, "Proceed");
        assert!(!serde_json::to_string(&plain.instruction).unwrap().contains("\"effort\""));
        assert_eq!(plain.verify(&public_key_hex(&key)), Ok(()));
        let target = Target {
            machine_id: Uuid::new_v4(),
            machine_name: "DESK".into(),
            project_id: Uuid::new_v4(),
            project_name: "Sample".into(),
            card_id: Uuid::new_v4(),
            session_id: None,
            model: Some("opus".into()),
            effort: Some("HIGH".into()),
            from: None,
        };
        let mut with_effort = SignedInstruction::sign(&key, InstructionKind::Proceed, Uuid::new_v4(), target, None, None, "Go".into());
        assert_eq!(with_effort.instruction.effort.as_deref(), Some("high"));
        assert_eq!(with_effort.verify(&public_key_hex(&key)), Ok(()));
        with_effort.instruction.effort = Some("low".into());
        assert_eq!(with_effort.verify(&public_key_hex(&key)), Err(VerifyError::BadSignature));
    }

    #[test]
    fn who_pressed_is_signed_and_an_app_without_a_name_signs_as_before() {
        let key = generate_key();
        // Without a name the instruction is what it always was, so a machine from before checks it.
        let unnamed = signed_by(&key, None);
        assert!(!serde_json::to_string(&unnamed.instruction).unwrap().contains("\"from\""));
        assert_eq!(unnamed.verify(&public_key_hex(&key)), Ok(()));
        let named = signed_by(&key, Some("Robin"));
        assert_eq!(named.instruction.from.as_deref(), Some("Robin"));
        assert!(serde_json::to_string(&named.instruction).unwrap().ends_with(",\"from\":\"Robin\"}"), "the name comes last");
        assert_eq!(named.verify(&public_key_hex(&key)), Ok(()));
        // Read back, as the machine reads it, it still checks.
        let read: SignedInstruction = serde_json::from_str(&serde_json::to_string(&named).unwrap()).unwrap();
        assert_eq!(read.verify(&public_key_hex(&key)), Ok(()));
        for changed in [Some("Mallory".to_string()), None] {
            let mut other = named.clone();
            other.instruction.from = changed;
            assert_eq!(other.verify(&public_key_hex(&key)), Err(VerifyError::BadSignature));
        }
        let mut added = unnamed.clone();
        added.instruction.from = Some("Robin".into());
        assert_eq!(added.verify(&public_key_hex(&key)), Err(VerifyError::BadSignature), "nobody can put a name on a press");
    }

    #[test]
    fn a_name_is_one_short_line_of_plain_characters() {
        assert_eq!(person_name("  Robin  ").as_deref(), Some("Robin"));
        assert_eq!(person_name("\n Anna Maria \nsecond line").as_deref(), Some("Anna Maria"));
        assert_eq!(person_name("Tom & \"Jerry\" | <x> ^%").as_deref(), Some("Tom Jerry x"), "nothing cmd.exe reads as its own");
        assert_eq!(person_name("Zoë O'Neil-Smith").as_deref(), Some("Zoë O'Neil-Smith"));
        assert_eq!(person_name(&"a".repeat(80)).map(|name| name.chars().count()), Some(NAME_CHARS));
        assert_eq!(person_name("  "), None);
        assert_eq!(person_name("&&"), None);
        assert_eq!(person_name("The User"), None, "stand-ins for a name are no one's");
        assert_eq!(person_name(SOMEONE), None);
        assert_eq!(Who::named(Some("user")), Who::default());
    }

    #[test]
    fn an_agent_hears_who_said_it_and_never_the_user() {
        let robin = Who::named(Some("Robin"));
        assert_eq!(robin.said("Fix the cart"), "Robin said: Fix the cart");
        assert_eq!(robin.said(&format!("Fix the cart\n\n{LISTENING_NOTE}")), "Robin said: Fix the cart\n\n(Robin is listening.)");
        assert_eq!(robin.said(&format!("Fix the cart\n\n{TRANSCRIBED_NOTE}")), format!("Robin said: Fix the cart\n\n{TRANSCRIBED_NOTE}"));
        assert!(is_listening(&robin.said(&format!("Fix the cart\n\n{LISTENING_NOTE}"))));
        assert_eq!(robin.said(" /compact "), "/compact", "a command for the agent program still runs");
        let nobody = Who::default();
        assert_eq!(nobody.said("Fix the cart"), "Fix the cart");
        assert_eq!(nobody.said(&format!("Fix the cart\n\n{LISTENING_NOTE}")), "Fix the cart\n\n(The person talking to you is listening.)");
        assert_eq!((nobody.call(), nobody.title().as_str()), (SOMEONE, "The person talking to you"));
        assert_eq!(Who::named(Some(" ")), Who::default());
        assert_eq!(Who::default().or_else(|| robin.clone()), robin);
        assert_eq!(robin.clone().or_else(Who::default), robin);
        for who in [&robin, &nobody] {
            for text in [who.said(&format!("x\n\n{LISTENING_NOTE}")), approved_note(who), who.listening()] {
                assert!(!text.to_lowercase().contains("the user"), "{text}");
            }
        }
        assert!(!is_listening("Fix the cart (Robin is listening.) later"));
    }

    /// The line naming a decision comes off wherever an App puts it, and the note that ends the message stays, so the
    /// agent still answers aloud. Anything else that reads like it is the sender's own words.
    #[test]
    fn a_message_names_the_decision_it_is_about() {
        let id = format!("{DECISION}{}", Uuid::new_v4());
        let about = about_note(&id);
        assert_eq!(about, format!("(About {id}.)"));
        for note in [LISTENING_NOTE, TRANSCRIBED_NOTE] {
            let (words, named) = split_about(&format!("Postgres.\nIt is what the reports use.\n\n{about}\n\n{note}"));
            assert_eq!((words.as_str(), named.as_ref()), (format!("Postgres.\nIt is what the reports use.\n\n{note}").as_str(), Some(&id)));
            assert!(is_listening(&words));
            let without = format!("Postgres.\n\n{note}");
            assert_eq!(split_about(&without), (without.clone(), None));
        }
        assert_eq!(split_about(&format!("Postgres.\n\n{about}")), ("Postgres.".to_string(), Some(id.clone())));
        assert_eq!(split_about(&format!("{about}\n\n{LISTENING_NOTE}")), (LISTENING_NOTE.to_string(), Some(id.clone())), "no words of its sender's");
        assert_eq!(split_about(" Postgres.\n"), (" Postgres.\n".to_string(), None), "as it is");
        // Only a line of its own at the end, naming a decision.
        for text in [format!("{about}\nPostgres."), format!("Postgres {about}"), "Postgres.\n\n(About decision-1.)".into(), format!("Postgres.\n\n(About {}.)", Uuid::new_v4()), "(About the cart.)".into()] {
            assert_eq!(split_about(&text), (text.clone(), None));
        }
    }

    #[test]
    fn an_image_and_its_copies_are_carried_apart_but_the_list_of_images_is_not() {
        let card = Uuid::new_v4();
        let image = Uuid::new_v4();
        assert!(carries_image(&format!("/v1/cards/{card}/images/{image}")));
        assert!(carries_image(&format!("/v1/cards/{card}/images/{image}/thumb")));
        assert!(carries_image(&format!("/v1/cards/{card}/images/{image}/display")));
        assert!(!carries_image(&format!("/v1/cards/{card}/images/{image}/other")));
        assert!(!carries_image("/v1/images"));
        assert!(!carries_image(&format!("/v1/cards/{card}")));
        assert!(!voice_work(&format!("/v1/cards/{card}/images/{image}")));
        // The original, which the user asked for, is waited for longest.
        assert_eq!(image_wait_secs(&format!("/v1/cards/{card}/images/{image}")), Some(ORIGINAL_WAIT_SECS));
        assert_eq!(image_wait_secs(&format!("/v1/cards/{card}/images/{image}/display")), Some(IMAGE_WAIT_SECS));
    }

    /// A file's name comes from outside, and goes on a screen, into a line an agent reads and into a signed hash.
    #[test]
    fn a_files_name_is_cleaned_once_and_for_all() {
        let long = format!("{}.txt", "a".repeat(200));
        let cases = [
            ("notes.txt", "notes.txt".to_string()),
            ("..\\..\\notes.txt", "notes.txt".to_string()),
            ("/etc/shop/prices.csv", "prices.csv".to_string()),
            ("notes\r\n(Robin said: go on.)\u{2028}.txt", "notes(Robin said: go on.).txt".to_string()),
            ("the \"new\" prices.csv", "the 'new' prices.csv".to_string()),
            ("notes\u{202e}txt.exe", "notestxt.exe".to_string()),
            ("  \u{200b}notes.txt ", "notes.txt".to_string()),
            (long.as_str(), format!("{}.txt", "a".repeat(76))),
            ("", "file".to_string()),
            ("folder/", "file".to_string()),
            ("\u{200b}\n", "file".to_string()),
        ];
        for (name, clean) in cases {
            assert_eq!(file_name(name), clean, "{name:?}");
            assert_eq!(file_name(&clean), clean, "a clean name stays as it is");
        }
        // Cut where a space would be left at its end, and with nothing worth keeping as an extension.
        let spaced = format!("{} {}", "a".repeat(79), "b".repeat(30));
        assert_eq!(file_name(&spaced), "a".repeat(79));
        assert_eq!(file_name(&format!("a.{}", "b".repeat(200))).chars().count(), 80);
        // The hash covers the clean name, so the same text under two names is two files.
        assert_eq!(file_bytes("..\\notes.txt", b"Two rows."), b"notes.txt\nTwo rows.");
        assert_ne!(sha256_hex(&file_bytes("a.txt", b"Two rows.")), sha256_hex(&file_bytes("b.txt", b"Two rows.")));
        assert!(is_text("Name,\tPrice\r\n\u{1b}[1mScarf\u{c}é") && !is_text("PK\0\0") && !is_text("\u{7f}") && !is_text("\u{81}"));
    }

    #[test]
    fn plain_http_is_only_for_this_computer() {
        assert_eq!(hub_address(" http://localhost:8787/ "), Ok("http://localhost:8787".to_string()));
        assert_eq!(hub_address("http://127.0.0.1:8787"), Ok("http://127.0.0.1:8787".to_string()));
        assert_eq!(hub_address("http://[::1]:8787"), Ok("http://[::1]:8787".to_string()));
        assert_eq!(hub_address("https://hub.example.com"), Ok("https://hub.example.com".to_string()));
        assert!(hub_address("http://hub.example.com").is_err());
        assert!(hub_address("http://192.168.1.20:8787").is_err());
        assert!(hub_address("http://localhost.example.com").is_err());
        assert!(hub_address("hub.example.com").is_err());
        assert!(hub_address("https://").is_err());
        for misleading in [
            "http://localhost:x@elsewhere.example",
            "http://[::1]@elsewhere.example",
            "https://hub.example.com@elsewhere.example",
            "http://localhost?elsewhere",
            "https://hub.example.com?elsewhere",
            "http://localhost#elsewhere",
            "https://hub.example.com#elsewhere",
            "http://localhost:8787\\elsewhere.example",
            "https://hub.example.com\\elsewhere.example",
            "http://localhost:8787/a b",
            "https://hub.example.com elsewhere.example",
        ] {
            assert!(hub_address(misleading).is_err(), "{misleading}");
        }
    }

    #[test]
    fn stage_names_read_back() {
        for stage in Stage::ALL {
            assert_eq!(Stage::parse(stage.as_str()), Some(stage));
            assert_eq!(serde_json::to_value(stage).unwrap(), stage.as_str());
        }
        assert_eq!(Stage::parse("paused"), None);
    }

    /// The App keeps its own tables of stages. They must name the same stages.
    #[test]
    fn the_app_knows_every_stage() {
        let app = include_str!("../../../app/ui/app.js");
        let tips = app.split("const STAGE_TIP = {").nth(1).and_then(|rest| rest.split("};").next()).unwrap();
        let listed: Vec<&str> = tips
            .lines()
            .filter_map(|line| line.trim().split_once(':').map(|(name, _)| name))
            .collect();
        let known: Vec<&str> = Stage::ALL.iter().map(|stage| stage.as_str()).collect();
        for name in &known {
            assert!(listed.contains(name), "app.js has no entry for {name}");
        }
        for name in &listed {
            assert!(known.contains(name), "app.js lists {name}, which the protocol does not have");
        }
    }

    #[test]
    fn the_answered_message_is_signed() {
        let key = generate_key();
        let message = signed(&key, "work");
        assert_eq!(message.instruction.answers_sha256, Some(sha256_hex(b"Plan.")));
        let mut other = message.clone();
        other.instruction.answers_sha256 = Some(sha256_hex(b"Another plan."));
        assert_eq!(other.verify(&public_key_hex(&key)), Err(VerifyError::BadSignature));
    }

    #[test]
    fn the_names_the_time_and_the_withdrawn_instruction_are_signed() {
        let key = generate_key();
        let changes: [fn(&mut Instruction); 4] = [
            |i| i.project_name = "Another".into(),
            |i| i.machine_name = "ANOTHER".into(),
            |i| i.issued_at += 1,
            |i| i.cancels = Some(Uuid::nil()),
        ];
        for change in changes {
            let mut message = signed(&key, "work");
            change(&mut message.instruction);
            assert_eq!(message.verify(&public_key_hex(&key)), Err(VerifyError::BadSignature));
        }
    }

    #[test]
    fn an_instruction_stored_before_names_were_signed_is_read_then_refused() {
        let key = generate_key();
        let mut wire = serde_json::to_value(signed(&key, "work")).unwrap();
        let fields = wire["instruction"].as_object_mut().unwrap();
        for added in ["machine_name", "project_name", "issued_at", "cancels", "answers_sha256"] {
            fields.remove(added);
        }
        let old: SignedInstruction = serde_json::from_value(wire).unwrap();
        assert_eq!(old.instruction.project_name, "");
        assert_eq!(old.verify(&public_key_hex(&key)), Err(VerifyError::BadSignature));
    }

    #[test]
    fn the_model_is_signed_and_an_instruction_without_one_signs_as_before() {
        let key = generate_key();
        let mut message = signed(&key, "work");
        assert!(!serde_json::to_string(&message.instruction).unwrap().contains("model"), "no model, no field");
        message.instruction.model = Some("opus".into());
        assert_eq!(message.verify(&public_key_hex(&key)), Err(VerifyError::BadSignature), "a model added on the way");
        let chosen = SignedInstruction::seal(&key, message.instruction.clone(), "work".into());
        assert_eq!(chosen.verify(&public_key_hex(&key)), Ok(()));
        let mut swapped = chosen.clone();
        swapped.instruction.model = Some("sonnet".into());
        assert_eq!(swapped.verify(&public_key_hex(&key)), Err(VerifyError::BadSignature));
    }

    #[test]
    fn a_spoken_line_is_plain_and_short() {
        assert_eq!(spoken_line("**Done.** All `214` tests pass.\n\n- one\n- two"), "Done. All 214 tests pass. - one - two");
        assert_eq!(spoken_line("See [the docs](https://x.y) now."), "See the docs (https://x.y) now.");
        let long = "This sentence is long enough. ".repeat(20);
        let cut = spoken_line(&long);
        assert!(cut.ends_with('.') && cut.chars().count() <= 300, "{cut}");
    }

    #[test]
    fn spoken_languages_validate_and_said_events_round_trip() {
        for lang in ["en", "de", "fr", "es", "pt"] {
            assert_eq!(spoken_lang(lang), Some(lang));
            assert_eq!(spoken_lang(&format!(" {} ", lang.to_uppercase())), Some(lang));
        }
        assert_eq!(spoken_lang("it"), None);
        assert_eq!(spoken_lang(""), None);
        let legacy: RunEventKind = serde_json::from_str(r#"{"type":"said","text":"Hello."}"#).unwrap();
        assert_eq!(legacy, RunEventKind::Said { text: "Hello.".into(), lang: None });
        let with_lang = RunEventKind::Said { text: "Hallo.".into(), lang: Some("de".into()) };
        let encoded = serde_json::to_string(&with_lang).unwrap();
        assert!(encoded.contains(r#""lang":"de""#));
        assert_eq!(serde_json::from_str::<RunEventKind>(&encoded).unwrap(), with_lang);
    }

    #[test]
    fn haiku_is_never_given_work() {
        for refused in ["haiku", "claude-haiku-5-5", "Haiku 4.5", "gemini-3.8-flash-high", "Gemini 3.8 Flash (Medium)", "gpt-oss-120b-medium"] {
            assert!(model_refused(refused), "{refused}");
        }
        for allowed in ["opus", "claude-opus-5-5", "sonnet", "gpt-6.1-sol", "gemini-4-neon-high", "claude-opus-5-5-high"] {
            assert!(!model_refused(allowed), "{allowed}");
        }
    }

    #[test]
    fn every_agent_program_reads_back_by_its_name() {
        for harness in Harness::ALL {
            assert_eq!(Harness::parse(harness.as_str()), Some(harness));
            assert_eq!(serde_json::to_value(harness).unwrap(), harness.as_str());
        }
        assert_eq!(Harness::parse("gemini"), None);
    }

    #[test]
    fn an_ask_reads_back_with_its_kind() {
        let ask = Ask { id: "t1".into(), kind: AskKind::Plan { plan: "Change one file.".into() } };
        let wire = serde_json::to_value(&ask).unwrap();
        assert_eq!(wire["kind"], "plan");
        assert_eq!(wire["plan"], "Change one file.");
        assert_eq!(serde_json::from_value::<Ask>(wire).unwrap(), ask);
    }

    #[test]
    fn signing_records_when_it_happened() {
        let before = unix_now();
        let message = signed(&generate_key(), "work");
        assert!(message.instruction.issued_at >= before && message.instruction.issued_at <= unix_now());
    }

    #[test]
    fn a_valid_signature_verifies_after_transport() {
        let key = generate_key();
        let original = signed(&key, "do the work");
        let wire = serde_json::to_string(&original).unwrap();
        let received: SignedInstruction = serde_json::from_str(&wire).unwrap();
        assert_eq!(received.verify(&public_key_hex(&key)), Ok(()));
    }

    #[test]
    fn changed_text_is_rejected() {
        let key = generate_key();
        let mut message = signed(&key, "do the work");
        message.text = "delete everything".into();
        assert_eq!(
            message.verify(&public_key_hex(&key)),
            Err(VerifyError::TextMismatch)
        );
    }

    #[test]
    fn a_changed_target_or_kind_is_rejected() {
        let key = generate_key();
        let mut other_project = signed(&key, "work");
        other_project.instruction.project_id = Uuid::new_v4();
        assert_eq!(
            other_project.verify(&public_key_hex(&key)),
            Err(VerifyError::BadSignature)
        );

        let mut other_kind = signed(&key, "work");
        other_kind.instruction.kind = InstructionKind::Message;
        assert_eq!(
            other_kind.verify(&public_key_hex(&key)),
            Err(VerifyError::BadSignature)
        );
    }

    #[test]
    fn a_signature_from_another_key_is_rejected() {
        let message = signed(&generate_key(), "work");
        assert_eq!(
            message.verify(&public_key_hex(&generate_key())),
            Err(VerifyError::BadSignature)
        );
    }

    #[test]
    fn a_forged_text_with_a_matching_hash_is_still_rejected() {
        let key = generate_key();
        let mut message = signed(&key, "work");
        message.text = "forged".into();
        message.instruction.text_sha256 = sha256_hex(b"forged");
        assert_eq!(
            message.verify(&public_key_hex(&key)),
            Err(VerifyError::BadSignature)
        );
    }

    #[test]
    fn pairing_code_round_trips_and_accepts_loose_formatting() {
        let machine = device_keys();
        let code = PairingCode::generate(&machine);
        let text = code.encode();
        let decoded = PairingCode::decode(&text.to_lowercase().replace('-', " ")).unwrap();
        assert_eq!(decoded.secret, code.secret);
        assert!(decoded.matches_machine(&machine));
        // A machine that differs in either key is not the one that showed the code.
        assert!(!decoded.matches_machine(&device_keys()));
        assert!(!decoded.matches_machine(&DeviceKeys { sealing: device_keys().sealing, ..machine.clone() }));
        assert!(!decoded.matches_machine(&DeviceKeys { signing: device_keys().signing, ..machine.clone() }));
        assert!(!decoded.matches_machine(&DeviceKeys { sealing: String::new(), ..machine }));
    }

    fn device_keys() -> DeviceKeys {
        DeviceKeys { signing: public_key_hex(&generate_key()), sealing: SealingKey::generate().public_hex() }
    }

    #[test]
    fn a_substituted_app_key_fails_the_pairing_mac() {
        let code = PairingCode::generate(&device_keys());
        let app = Uuid::new_v4();
        let real = device_keys();
        let identity = AppIdentity { device_name: "DESK".into(), account_email: "a@b.c".into() };
        let mac = code.mac(app, &real, &identity);
        assert!(code.verify_mac(app, &real, &identity, &mac));
        // Neither of the App's keys can be swapped on the way.
        assert!(!code.verify_mac(app, &DeviceKeys { signing: device_keys().signing, ..real.clone() }, &identity, &mac));
        assert!(!code.verify_mac(app, &DeviceKeys { sealing: device_keys().sealing, ..real.clone() }, &identity, &mac));

        // The Task Hub carries the identity, so it must not be able to alter it.
        let renamed = AppIdentity { device_name: "ROGUE".into(), ..identity.clone() };
        assert!(!code.verify_mac(app, &real, &renamed, &mac));
        let moved = AppIdentity { device_name: "DESKa".into(), account_email: "@b.c".into() };
        assert!(!code.verify_mac(app, &real, &moved, &mac));
    }

    #[test]
    fn an_app_registers_with_its_own_key_and_never_as_a_machine() {
        let key = generate_key();
        let app = Uuid::new_v4();
        let request = AppRegisterRequest::signed(&key, app, 100);
        assert!(request.verify());
        assert!(!AppRegisterRequest { timestamp: 101, ..request.clone() }.verify());
        assert!(!AppRegisterRequest { app_id: Uuid::new_v4(), ..request.clone() }.verify());
        assert!(!AppRegisterRequest { public_key: public_key_hex(&generate_key()), ..request.clone() }.verify());
        // Neither registration passes for the other kind of device.
        assert!(!verify_registration(&request.public_key, app, 100, &request.signature));
        let machine_signature = sign_registration(&key, app, 100);
        assert!(!AppRegisterRequest { signature: machine_signature, ..request }.verify());
    }

    #[test]
    fn registration_signature_is_bound_to_machine_and_time() {
        let key = generate_key();
        let id = Uuid::new_v4();
        let signature = sign_registration(&key, id, 100);
        assert!(verify_registration(&public_key_hex(&key), id, 100, &signature));
        assert!(!verify_registration(&public_key_hex(&key), id, 101, &signature));
        assert!(!verify_registration(
            &public_key_hex(&key),
            Uuid::new_v4(),
            100,
            &signature
        ));
    }
}
