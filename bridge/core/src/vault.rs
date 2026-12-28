//! Secrets the user keeps on this machine for the Project Agents, and how an
//! agent gets one.
//!
//! The user adds secrets in the Bridge Service's window, each marked Ask me or
//! Tell me, and perhaps Proxy only. An agent asks for one with its `secret`
//! tool: a conversation the Bridge Service runs finds it on its own MCP server,
//! and an agent in a terminal on the `unimatrix` MCP server served here. Ask me
//! waits for the user's Allow, as a run request does, and Tell me tells them.
//!
//! The tool's answer never holds the value. It says how to fetch it from this
//! machine's own address, which answers only a conversation it was granted to,
//! or, for Proxy only, where to send requests so that the Bridge Service adds
//! the value on the way to the one address the user set.
//!
//! The list of secrets never holds a value either. A value comes back to the
//! user only in their own Bridge window, one secret at a time, when they press
//! Show in its sheet; Proxy only keeps a value from agents, not from them.
//!
//! Values are kept protected for the user (DPAPI on Windows). An agent that may
//! run anything as the same user could still dig one out: this keeps secrets out
//! of projects, prompts and what the Apps show, and decides who gets them the
//! ordinary way.

use crate::{
    engine::Engine,
    run_folder::RunFolder,
    sessions,
    store::{Secret, SecretOutcome, SecretProxy, SecretUse, Store},
};
use anyhow::{anyhow, Result};
use axum::{
    body::{Body, Bytes},
    extract::{Path, Request, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{any, post},
    Router,
};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::watch;
use unimatrix_protocol::{Harness, Permit, Who};
use uuid::Uuid;

/// The variable that holds a conversation's own address on this machine. Codex
/// leaves any variable named with KEY, SECRET or TOKEN out of its shells.
pub const VARIABLE: &str = "UNIMATRIX_VAULT";
/// The variable that holds a conversation's token alone, which Codex sends to the conversation's
/// own server and, by its name, leaves out of its shells.
pub const TOKEN_VARIABLE: &str = "UNIMATRIX_CONVERSATION_TOKEN";
/// The name of the tool, and of the MCP server terminal agents add.
pub const TOOL: &str = "secret";
pub const SERVER: &str = "unimatrix";
/// The MCP server a conversation the Bridge Service runs reaches its tools on, named apart from the `unimatrix` server
/// terminals add. Claude Code and Codex use the name as it is, and Gemini adds a suffix per process
/// (`agent::agy_server_for`), since every Gemini on the machine shares the tool descriptions it keeps by server name.
pub const CONVERSATION_SERVER: &str = "unimatrix-bridge";

/// Whether an MCP server's name is a conversation's own: exactly `unimatrix-bridge`, or a Gemini process's
/// `unimatrix-bridge-` and 8 lowercase hex digits.
pub fn is_conversation_server(name: &str) -> bool {
    name == CONVERSATION_SERVER
        || name
            .strip_prefix(CONVERSATION_SERVER)
            .and_then(|rest| rest.strip_prefix('-'))
            .is_some_and(|suffix| suffix.len() == 8 && suffix.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')))
}

/// How long a conversation's tool call waits for its agent's answer. Gemini gives up after three minutes.
const TOOL_CALL_LIMIT: Duration = Duration::from_secs(170);

/// A call a conversation's agent made to one of the Bridge Service's tools over MCP, and where its
/// answer goes: whether it worked, and what the agent is told.
#[derive(Debug)]
pub struct ToolCall {
    pub name: String,
    pub arguments: Value,
    pub answer: tokio::sync::oneshot::Sender<(bool, String)>,
}

/// The tools a conversation's own MCP server offers, and where their calls go.
#[derive(Clone)]
struct ConversationTools {
    listed: Vec<Value>,
    calls: tokio::sync::mpsc::UnboundedSender<ToolCall>,
}
const PORT_SETTING: &str = "vault_port";
const TOKEN_SETTING: &str = "vault_token";
/// A request body the proxy takes in whole before sending it on.
const BODY_LIMIT: usize = 32 * 1024 * 1024;
/// A value shorter than this is not looked for in what the agent writes, since it would match ordinary words.
const SHORTEST_HIDDEN: usize = 8;
/// How many hex digits a token has, which [`new_token`] makes.
const TOKEN_CHARS: usize = 64;
/// What stands in a text for one of this machine's own tokens.
const HIDDEN_TOKEN: &str = "[token]";
/// How often a terminal's call that waits for the user is told it still does. Claude Code gives up
/// on a call after 60 seconds without word, and a progress notification starts that again.
const STILL_WAITING: Duration = Duration::from_secs(20);
/// How long a call for a secret waits for the user's answer before the agent has its turn back.
const WAIT_FOR_ANSWER: Duration = Duration::from_secs(300);

/// How long a call waits for the user's answer: five minutes, or `UNIMATRIX_SECRET_WAIT_SECS` when
/// the Bridge Service starts, for a test.
fn wait_for_answer() -> Duration {
    std::env::var("UNIMATRIX_SECRET_WAIT_SECS").ok().and_then(|secs| secs.parse().ok()).map_or(WAIT_FOR_ANSWER, Duration::from_secs)
}

/// Where a request for a secret stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Waiting,
    Allowed,
    Denied,
    /// Taken back: the agent's turn ended, the user stopped it or wrote instead, or it asked something else.
    Withdrawn,
}

/// A request for a secret, open while its Card shows it. Calls for the same secret in the same
/// conversation join it, so the user is asked once however often the agent comes back.
struct Open {
    // End of the current tool wait. The permission itself stays open.
    wait_until: i64,
    card: Uuid,
    name: String,
    holder: Holder,
    /// For a terminal's session: where its file stood when it asked, which its leave is measured from.
    from: Option<u64>,
    answer: watch::Sender<Answer>,
}

/// An answer that reached an open request.
#[derive(Debug)]
pub struct Answered {
    pub card: Uuid,
    pub project: Uuid,
    pub name: String,
    /// The request was a terminal's, whose call the Bridge Service holds itself.
    pub terminal: bool,
}

/// Where Add to Claude Code and Add to Codex last put the server, so the window
/// can tell whether that still holds.
pub fn added_setting(harness: Harness) -> &'static str {
    match harness {
        Harness::Claude => "vault_added_claude",
        Harness::Codex => "vault_added_codex",
        Harness::Agy => "vault_added_agy",
    }
}

/// An agent in the log's words, such as "Claude Code in a terminal".
pub fn actor(harness: Harness, terminal: bool) -> String {
    let name = harness.name();
    if terminal {
        format!("{name} in a terminal")
    } else {
        name.to_string()
    }
}

/// Who an address on this machine belongs to: a conversation, and the project it works in.
#[derive(Clone, Debug)]
pub struct Holder {
    pub card: Uuid,
    pub project: Uuid,
    /// A session in a terminal, whose turns are read from its file.
    pub terminal: Option<Terminal>,
}

#[derive(Clone, Debug)]
pub struct Terminal {
    pub harness: Harness,
    pub path: PathBuf,
    pub folder: String,
}

/// How long the user's leave lasts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lasts {
    /// Allow: until the agent's turn ends.
    Turn,
    /// Always, and Tell me: for the rest of the conversation.
    Conversation,
}

impl Lasts {
    fn words(self) -> &'static str {
        match self {
            Lasts::Turn => "until this turn ends",
            Lasts::Conversation => "for the rest of this conversation",
        }
    }
}

#[derive(Clone)]
struct Grant {
    lasts: Lasts,
    /// For a terminal's session given leave for one turn: how far its file has been read since, which
    /// begins where it stood when the leave was given. Anything after that which ends the turn ends it.
    read_to: Option<u64>,
    /// The user's answer that gave it. A Tell me secret's leave has none, and is not listed as allowed.
    given: Option<Given>,
}

#[derive(Clone)]
struct Given {
    at: i64,
    /// Who answered, such as "in the App on Pixel 9".
    by: String,
    holder: Holder,
}

/// A permission the user gave that still holds, as Allowed now lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Allowed {
    pub card: Uuid,
    pub project: Uuid,
    pub name: String,
    pub lasts: Lasts,
    pub at: i64,
    pub by: String,
    pub terminal: bool,
}

/// What came of an agent asking for a secret.
#[derive(Debug)]
pub enum Taken {
    /// No such secret for this project. The names it does have.
    Unknown(Vec<String>),
    /// Ask me, and the user has not allowed it.
    NotAllowed(Secret),
    /// `first` when a Tell me secret was used for the first time in this conversation, so the user is told.
    Granted { secret: Secret, lasts: Lasts, first: bool },
}

/// The shell an agent's commands run in, which the example in an answer is written for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shell {
    Bash,
    PowerShell,
}

impl Shell {
    /// Claude Code runs commands in bash everywhere, Git Bash on Windows. Codex and Gemini on Windows use PowerShell.
    pub fn of(harness: Harness) -> Self {
        match harness {
            Harness::Codex | Harness::Agy if cfg!(windows) => Shell::PowerShell,
            _ => Shell::Bash,
        }
    }
}

#[derive(Default)]
struct Held {
    holders: HashMap<String, Holder>,
    grants: HashMap<Uuid, HashMap<String, Grant>>,
    told: HashSet<(Uuid, String)>,
    /// The values, read once, to hide them in what the agents write. Read again after a change.
    values: Option<Vec<(String, String)>>,
    /// The requests for secrets that wait for the user, by the ask the App answers.
    open: HashMap<String, Open>,
    /// The conversations whose agent reaches its tools over MCP at its own address, by that address's token.
    tools: HashMap<String, ConversationTools>,
}

pub struct Vault {
    store: Arc<Store>,
    port: u16,
    machine_token: String,
    listener: Mutex<Option<std::net::TcpListener>>,
    held: Mutex<Held>,
    client: reqwest::Client,
    /// How long a call for a secret waits for the user, in milliseconds.
    wait: std::sync::atomic::AtomicU64,
    /// Where the files that name a conversation's own address go.
    run_folder: RunFolder,
}

impl Vault {
    /// Opens the listener on this computer only, on the port it had before, so
    /// an MCP server added to Claude Code or Codex keeps working across restarts.
    pub(crate) fn open(store: Arc<Store>, run_folder: RunFolder) -> Result<Self> {
        let machine_token = match store.get_setting(TOKEN_SETTING)? {
            Some(token) => token,
            None => {
                let token = new_token();
                store.set_setting(TOKEN_SETTING, &token)?;
                token
            }
        };
        let kept: Option<u16> = store.get_setting(PORT_SETTING)?.and_then(|port| port.parse().ok());
        let listener = kept
            .and_then(|port| std::net::TcpListener::bind(("127.0.0.1", port)).ok())
            .map_or_else(|| std::net::TcpListener::bind(("127.0.0.1", 0)), Ok)?;
        let port = listener.local_addr()?.port();
        if kept != Some(port) {
            store.set_setting(PORT_SETTING, &port.to_string())?;
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .build()?;
        let wait = std::sync::atomic::AtomicU64::new(wait_for_answer().as_millis() as u64);
        Ok(Self { store, port, machine_token, listener: Mutex::new(Some(listener)), held: Mutex::default(), client, wait, run_folder })
    }

    fn held(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().expect("vault lock")
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// How long a call for a secret waits for the user's answer before the agent has its turn back.
    pub fn wait(&self) -> Duration {
        Duration::from_millis(self.wait.load(std::sync::atomic::Ordering::Relaxed))
    }

    #[cfg(test)]
    pub fn set_wait(&self, wait: Duration) {
        self.wait.store(wait.as_millis() as u64, std::sync::atomic::Ordering::Relaxed);
    }

    /// The address terminal agents add as the `unimatrix` MCP server.
    pub fn mcp_url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp/{}", self.port, self.machine_token)
    }

    /// A conversation's own address, under which its secrets are fetched.
    pub fn base(&self, token: &str) -> String {
        format!("http://127.0.0.1:{}/{token}", self.port)
    }

    /// The path of the file that tells Claude Code a conversation's own server, whose address is as good as its token.
    pub(crate) fn config_file(&self, card: Uuid) -> std::io::Result<PathBuf> {
        self.run_folder.file(&format!("mcp-{card}.json"))
    }

    /// The conversation's own server for a client that sends its token as `Authorization: Bearer`,
    /// so the token is on no command line.
    pub fn tools_address(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.port)
    }

    /// Gives a conversation's process its own address. It works until the process ends.
    pub fn open_conversation(&self, card: Uuid, project: Uuid) -> String {
        let token = new_token();
        self.held().holders.insert(token.clone(), Holder { card, project, terminal: None });
        token
    }

    pub fn close_conversation(&self, token: &str) {
        let mut held = self.held();
        held.holders.remove(token);
        held.tools.remove(token);
    }

    /// Serves a conversation's tools over MCP at its own address, for an agent that takes them from a
    /// server (Gemini): `listed` is what it is offered, and each call goes to `calls`. Its address
    /// is [`Vault::tools_url`], until the conversation closes.
    pub fn serve_tools(&self, token: &str, listed: Vec<Value>, calls: tokio::sync::mpsc::UnboundedSender<ToolCall>) {
        self.held().tools.insert(token.to_string(), ConversationTools { listed, calls });
    }

    /// The address of a conversation's own MCP server.
    pub fn tools_url(&self, token: &str) -> String {
        format!("http://127.0.0.1:{}/mcp/{token}", self.port)
    }

    fn tools_of(&self, token: &str) -> Option<ConversationTools> {
        self.held().tools.get(token).cloned()
    }

    /// The conversation an address was given to, while it holds it.
    pub(crate) fn holder_of(&self, token: &str) -> Option<Holder> {
        self.held().holders.get(token).cloned()
    }

    /// The address of a conversation held in a terminal, the same each time it asks. It is never
    /// the address of a process the Bridge Service runs for the same Card, whose turns are its own.
    pub fn terminal_token(&self, card: Uuid, project: Uuid, terminal: Terminal) -> String {
        let mut held = self.held();
        let found = held.holders.iter().find(|(_, holder)| holder.card == card && holder.terminal.is_some()).map(|(token, _)| token.clone());
        if let Some(token) = found {
            if let Some(holder) = held.holders.get_mut(&token) {
                holder.terminal = Some(terminal);
            }
            return token;
        }
        let token = new_token();
        held.holders.insert(token.clone(), Holder { card, project, terminal: Some(terminal) });
        token
    }

    /// Writes what became of a request for a secret. True when it is a new row rather than a repeat.
    pub fn log(&self, name: &str, project: Option<Uuid>, card: Option<Uuid>, what: SecretOutcome, why: &str, by: &str) -> bool {
        let entry = SecretUse {
            at: crate::engine::now(),
            name: name.chars().take(64).collect(),
            project,
            card,
            what,
            why: why.chars().take(300).collect(),
            by: by.to_string(),
            count: 1,
        };
        match self.store.log_secret(&entry) {
            Ok(added) => added,
            Err(error) => {
                tracing::error!("could not write to the secrets' log: {error:#}");
                false
            }
        }
    }

    pub fn holder(&self, token: &str) -> Option<Holder> {
        self.held().holders.get(token).cloned()
    }

    /// The addresses a Card's conversations hold, for a test to try after the fact.
    #[cfg(test)]
    pub fn tokens_of(&self, card: Uuid) -> Vec<String> {
        self.held().holders.iter().filter(|(_, holder)| holder.card == card).map(|(token, _)| token.clone()).collect()
    }

    /// The secrets a project's agents may see.
    pub fn visible(&self, project: Uuid) -> Vec<Secret> {
        self.store.secrets().unwrap_or_default().into_iter().filter(|secret| secret.visible_to(project)).collect()
    }

    fn lookup(&self, project: Uuid, name: &str) -> Option<Secret> {
        self.visible(project).into_iter().find(|secret| secret.name == name)
    }

    fn granted(&self, holder: &Holder, name: &str) -> Option<Lasts> {
        let (lasts, read_to) = {
            let held = self.held();
            let grant = held.grants.get(&holder.card)?.get(name)?;
            (grant.lasts, grant.read_to)
        };
        if lasts == Lasts::Conversation {
            return Some(lasts);
        }
        // Leave for a turn is the turn's of whoever was given it: a terminal's ends with what its session
        // file says, and a conversation the Bridge Service runs ends it itself (`turn_over`).
        match (&holder.terminal, read_to) {
            (None, None) => Some(lasts),
            (Some(terminal), Some(from)) => {
                let (ended, read) = sessions::turn_ended_since(terminal.harness, &terminal.path, from);
                let mut held = self.held();
                let grants = held.grants.get_mut(&holder.card)?;
                if ended {
                    // Gone for good, so nothing later can make it look current again.
                    grants.remove(name);
                    return None;
                }
                if let Some(grant) = grants.get_mut(name) {
                    grant.read_to = Some(read);
                }
                Some(lasts)
            }
            _ => None,
        }
    }

    /// Whether a project is shared with people other than the machine's owners. Unknown counts as shared.
    pub fn project_shared(&self, project: Uuid) -> bool {
        self.store.project_shared(project).unwrap_or(true)
    }

    /// Whether every use of a secret waits for the owner: one marked Ask me, and on a shared project any,
    /// since what an agent there is given may be asked of it by someone else.
    fn asks_first(&self, secret: &Secret, project: Uuid) -> bool {
        secret.ask || self.project_shared(project)
    }

    /// Whether asking for this secret has to wait for the user.
    pub fn needs_leave(&self, holder: &Holder, name: &str) -> bool {
        self.lookup(holder.project, name).is_some_and(|secret| self.asks_first(&secret, holder.project) && self.granted(holder, name).is_none())
    }

    /// Forgets what these conversations were given, as when their project is shared from now on: a Tell me
    /// secret is asked for again, and Allows given before no longer hold.
    pub fn forget_cards(&self, cards: &[Uuid]) {
        let mut held = self.held();
        for card in cards {
            held.grants.remove(card);
        }
        held.told.retain(|(card, _)| !cards.contains(card));
    }

    /// An agent takes a secret: one it was given, or one marked Tell me.
    pub fn take(&self, holder: &Holder, name: &str) -> Taken {
        let Some(secret) = self.lookup(holder.project, name) else {
            return Taken::Unknown(self.visible(holder.project).into_iter().map(|secret| secret.name).collect());
        };
        if let Some(lasts) = self.granted(holder, name) {
            return Taken::Granted { secret, lasts, first: false };
        }
        if self.asks_first(&secret, holder.project) {
            return Taken::NotAllowed(secret);
        }
        self.grant(holder, name, Lasts::Conversation);
        let first = self.held().told.insert((holder.card, name.to_string()));
        Taken::Granted { secret, lasts: Lasts::Conversation, first }
    }

    /// The user's leave for a conversation to use a secret.
    pub fn grant(&self, holder: &Holder, name: &str, lasts: Lasts) {
        let read_to = match (&holder.terminal, lasts) {
            // Where its session file stands now. The call that asked is written by then, and waits for this.
            (Some(terminal), Lasts::Turn) => Some(std::fs::metadata(&terminal.path).map(|meta| meta.len()).unwrap_or(0)),
            _ => None,
        };
        self.held().grants.entry(holder.card).or_default().insert(name.to_string(), Grant { lasts, read_to, given: None });
    }

    /// The permissions the user gave that still hold, for secrets that are still Ask me, oldest first.
    pub fn allowed_now(&self) -> Vec<Allowed> {
        let given: Vec<(String, Grant)> = {
            let held = self.held();
            held.grants.values().flat_map(|grants| grants.iter().filter(|(_, grant)| grant.given.is_some()).map(|(name, grant)| (name.clone(), grant.clone()))).collect()
        };
        let mut allowed: Vec<Allowed> = given
            .into_iter()
            .filter_map(|(name, grant)| {
                let given = grant.given?;
                let holder = given.holder;
                // A terminal's leave for a turn ends with what its session file says, which `granted` reads.
                self.lookup(holder.project, &name).filter(|secret| secret.ask)?;
                self.granted(&holder, &name)?;
                Some(Allowed { card: holder.card, project: holder.project, name, lasts: grant.lasts, at: given.at, by: given.by, terminal: holder.terminal.is_some() })
            })
            .collect();
        allowed.sort_by(|a, b| (a.at, &a.name).cmp(&(b.at, &b.name)));
        allowed
    }

    /// Ends a permission before it runs out. `false` when it had ended already.
    pub fn take_back(&self, card: Uuid, name: &str) -> bool {
        self.held().grants.get_mut(&card).and_then(|grants| grants.remove(name)).is_some()
    }

    /// The agent's turn has ended, and with it what was allowed for the turn.
    pub fn turn_over(&self, card: Uuid) {
        if let Some(grants) = self.held().grants.get_mut(&card) {
            grants.retain(|_, grant| grant.lasts == Lasts::Conversation);
        }
    }

    /// A secret's value, for the address that hands it out or adds it.
    fn value(&self, name: &str) -> Result<Option<String>> {
        let Some(stored) = self.store.secret_value(name)? else { return Ok(None) };
        let bytes = unprotect(&stored)?;
        Ok(Some(String::from_utf8(bytes).map_err(|_| anyhow!("the stored value is damaged"))?))
    }

    /// A secret's value for the user's own Bridge window, when they press Show. Nothing an agent
    /// or an App reaches comes here, and asking leaves no trace: no leave, no use, no log line.
    pub fn reveal(&self, name: &str) -> Result<String> {
        self.value(name)?.ok_or_else(|| anyhow!("there is no secret called {name}"))
    }

    /// Adds or changes a secret. Leave given for it before no longer holds.
    pub fn save(&self, was: Option<&str>, secret: &Secret, value: Option<&str>) -> Result<()> {
        check_secret(secret)?;
        if was.is_none() && value.is_none_or(|value| value.trim().is_empty()) {
            return Err(anyhow!("a new secret needs its value"));
        }
        let protected = value.filter(|value| !value.is_empty()).map(|value| protect(value.as_bytes())).transpose()?;
        self.store.save_secret(was, secret, protected.as_deref())?;
        self.forget(was.unwrap_or(&secret.name));
        self.forget(&secret.name);
        Ok(())
    }

    pub fn remove(&self, name: &str) -> Result<()> {
        self.store.remove_secret(name)?;
        self.forget(name);
        Ok(())
    }

    fn forget(&self, name: &str) {
        let mut held = self.held();
        for grants in held.grants.values_mut() {
            grants.remove(name);
        }
        held.told.retain(|(_, told)| told != name);
        held.values = None;
    }

    /// `text` with every secret's value replaced by its name, before it is kept or shown.
    pub fn hide(&self, text: &str) -> String {
        let values = {
            let mut held = self.held();
            if held.values.is_none() {
                let mut read = Vec::new();
                for secret in self.store.secrets().unwrap_or_default() {
                    if let Ok(Some(value)) = self.value(&secret.name) {
                        if value.len() >= SHORTEST_HIDDEN {
                            read.push((secret.name, value));
                        }
                    }
                }
                // The longest first, so a value that holds another is hidden whole.
                read.sort_by_key(|(_, value)| std::cmp::Reverse(value.len()));
                held.values = Some(read);
            }
            held.values.clone().unwrap_or_default()
        };
        let mut text = text.to_string();
        for (name, value) in values {
            if text.contains(&value) {
                text = text.replace(&value, &format!("[{name}]"));
            }
        }
        text
    }

    /// `text` without this machine's own addresses, which let whoever has one act as the agent it was made for: the
    /// token terminals use, wherever it stands, and a conversation's token where it stands in an address. Any other
    /// hash stays.
    pub(crate) fn hide_addresses(&self, text: &str) -> String {
        let mut text = text.replace(&self.machine_token, HIDDEN_TOKEN);
        for place in ["/mcp/".to_string(), format!("127.0.0.1:{}/", self.port)] {
            let mut from = 0;
            while let Some(found) = text[from..].find(&place) {
                from += found + place.len();
                // The token is plain ASCII, so where it ends is never inside a character.
                if text.as_bytes()[from..].iter().take_while(|byte| byte.is_ascii_hexdigit()).count() >= TOKEN_CHARS {
                    text.replace_range(from..from + TOKEN_CHARS, HIDDEN_TOKEN);
                }
            }
        }
        text
    }

    /// The request open for this conversation and secret, or a new one: its ask, whether it is new,
    /// and its answer as it comes. Only a new one is put before the user.
    pub fn open_request(&self, holder: &Holder, name: &str) -> (String, bool, watch::Receiver<Answer>) {
        let mut held = self.held();
        let wait_until = crate::engine::now().saturating_add(self.wait().as_secs() as i64);
        if let Some((ask, open)) = held.open.iter_mut().find(|(_, open)| open.card == holder.card && open.name == name) {
            open.wait_until = wait_until;
            return (ask.clone(), false, open.answer.subscribe());
        }
        let ask = format!("secret-{}", Uuid::new_v4().simple());
        let from = holder.terminal.as_ref().map(|terminal| std::fs::metadata(&terminal.path).map(|meta| meta.len()).unwrap_or(0));
        let (answer, receiver) = watch::channel(Answer::Waiting);
        held.open.insert(ask.clone(), Open { wait_until, card: holder.card, name: name.to_string(), holder: holder.clone(), from, answer });
        (ask, true, receiver)
    }

    pub(crate) fn wait_until(&self, card: Uuid, ask: &str) -> Option<i64> {
        let held = self.held();
        let open = held.open.get(ask)?;
        (open.card == card && *open.answer.borrow() == Answer::Waiting).then_some(open.wait_until)
    }

    /// Whether a request for this secret waits for the user in this conversation.
    pub fn is_open(&self, card: Uuid, name: &str) -> bool {
        self.held().open.values().any(|open| open.card == card && open.name == name && *open.answer.borrow() == Answer::Waiting)
    }

    /// The user's answer to an open request, whether or not a call waits for it now. Allow is given at
    /// once; a terminal's leave for the turn is measured from where its file stood when it asked, so an
    /// answer that comes after the turn has already ended gives nothing. Deny waits for the agent's next
    /// call to read it. `None` when no such request is open.
    pub fn answer(&self, permit: &Permit, by: &str) -> Option<Answered> {
        let mut held = self.held();
        let open = held.open.get(&permit.ask).filter(|open| *open.answer.borrow() == Answer::Waiting)?;
        let answered = Answered { card: open.card, project: open.holder.project, name: open.name.clone(), terminal: open.holder.terminal.is_some() };
        if !permit.allow {
            let _ = open.answer.send_replace(Answer::Denied);
            return Some(answered);
        }
        let lasts = if permit.always { Lasts::Conversation } else { Lasts::Turn };
        // A call still waits for this answer, perhaps after the agent's turn moved on, as when Claude Code
        // keeps it in the background: the leave is the call's, from now. With none waiting, it is the turn's
        // that asked, so an answer that comes after that turn ended gives nothing.
        let waited_on = open.answer.receiver_count() > 0;
        let read_to = match (&open.holder.terminal, lasts) {
            (Some(terminal), Lasts::Turn) if waited_on => Some(std::fs::metadata(&terminal.path).map(|meta| meta.len()).unwrap_or(0)),
            (Some(_), Lasts::Turn) => open.from,
            _ => None,
        };
        let open = held.open.remove(&permit.ask)?;
        let _ = open.answer.send_replace(Answer::Allowed);
        let given = Some(Given { at: crate::engine::now(), by: by.to_string(), holder: open.holder.clone() });
        held.grants.entry(open.card).or_default().insert(open.name, Grant { lasts, read_to, given });
        Some(answered)
    }

    /// Done with a request whose answer the agent has read.
    pub fn close_request(&self, ask: &str) {
        self.held().open.remove(ask);
    }

    /// Takes back a conversation's open requests, all but `except`: the ask and secret of each that
    /// still waited for the user. A waiting call is told.
    pub fn withdraw_open(&self, card: Uuid, except: Option<&str>) -> Vec<(String, String)> {
        let mut held = self.held();
        let asks: Vec<String> = held.open.iter().filter(|(ask, open)| open.card == card && except != Some(ask.as_str())).map(|(ask, _)| ask.clone()).collect();
        let mut withdrawn = Vec::new();
        for ask in asks {
            let Some(open) = held.open.remove(&ask) else { continue };
            if *open.answer.borrow() == Answer::Waiting {
                let _ = open.answer.send_replace(Answer::Withdrawn);
                withdrawn.push((ask, open.name));
            }
        }
        withdrawn
    }

    /// The terminals' requests whose turn is over by what their session files say since they asked, and
    /// that no call waits for any more. A call kept in the background after the agent's turn moved on
    /// still gets its answer, so its request stays until that call has had its wait.
    pub fn ended_requests(&self) -> Vec<Uuid> {
        let watched: Vec<(Uuid, Terminal, u64)> = self
            .held()
            .open
            .values()
            .filter(|open| open.answer.receiver_count() == 0)
            .filter_map(|open| Some((open.card, open.holder.terminal.clone()?, open.from?)))
            .collect();
        let mut ended: Vec<Uuid> = watched
            .into_iter()
            .filter(|(_, terminal, from)| sessions::turn_ended_since(terminal.harness, &terminal.path, *from).0)
            .map(|(card, _, _)| card)
            .collect();
        ended.dedup();
        ended
    }
}

/// Waits up to `wait` for an answer that has not come yet, and says where the request stands then.
pub async fn wait_for(answer: &mut watch::Receiver<Answer>, wait: Duration) -> Answer {
    let now = *answer.borrow();
    if now != Answer::Waiting {
        return now;
    }
    let _ = tokio::time::timeout(wait, answer.wait_for(|answer| *answer != Answer::Waiting)).await;
    let then = *answer.borrow();
    then
}

fn new_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// A proxy's address goes out over HTTPS, or stays on this computer.
fn check_secret(secret: &Secret) -> Result<()> {
    let Some(proxy) = &secret.proxy else { return Ok(()) };
    let address = reqwest::Url::parse(proxy.address.trim()).map_err(|_| anyhow!("the address is not a web address, such as https://openrouter.ai/api/v1"))?;
    let local = matches!(address.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    if address.scheme() != "https" && !(address.scheme() == "http" && local) {
        return Err(anyhow!("the address has to start with https://"));
    }
    header_of(proxy).map(|_| ())
}

/// The header a proxied secret goes in, and what comes before the value: `Authorization: Bearer`.
fn header_of(proxy: &SecretProxy) -> Result<(HeaderName, String)> {
    let (name, before) = proxy.header.split_once(':').unwrap_or((proxy.header.as_str(), ""));
    let name = HeaderName::from_bytes(name.trim().as_bytes()).map_err(|_| anyhow!("the header needs a name, such as Authorization: Bearer"))?;
    Ok((name, before.trim().to_string()))
}

/// Where a request through a proxied secret goes: `rest` and the query under the secret's own address, or nothing when that
/// is another place. Compared as it is sent, since reading an address takes out more than a plain `..`, such as `%2e%2e`.
fn target_of(address: &str, rest: &str, query: Option<&str>) -> Option<reqwest::Url> {
    let address = address.trim();
    let mut target = format!("{}/{rest}", address.trim_end_matches('/'));
    if let Some(query) = query {
        target.push('?');
        target.push_str(query);
    }
    let (address, target) = (reqwest::Url::parse(address).ok()?, reqwest::Url::parse(&target).ok()?);
    // An address's origin is its scheme, host and port.
    let same_place = target.origin() == address.origin() && target.username().is_empty() && target.password().is_none();
    // With the slash, `/v1/reports-old` is not below `/v1/reports`.
    let below = format!("{}/", target.path()).starts_with(&format!("{}/", address.path().trim_end_matches('/')));
    (same_place && below).then_some(target)
}

/// Protects a value for this user, so the database holds nothing readable.
#[cfg(windows)]
fn protect(data: &[u8]) -> Result<Vec<u8>> {
    dpapi::run(data, true)
}

#[cfg(windows)]
fn unprotect(data: &[u8]) -> Result<Vec<u8>> {
    dpapi::run(data, false)
}

/// Kept the way the machine's own key is: in the user's own data folder.
#[cfg(not(windows))]
fn protect(data: &[u8]) -> Result<Vec<u8>> {
    Ok(data.to_vec())
}

#[cfg(not(windows))]
fn unprotect(data: &[u8]) -> Result<Vec<u8>> {
    Ok(data.to_vec())
}

#[cfg(windows)]
mod dpapi {
    use anyhow::{anyhow, Result};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB},
    };

    const ENTROPY: &[u8] = b"UniMatrix secrets";

    pub fn run(data: &[u8], protect: bool) -> Result<Vec<u8>> {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let entropy = CRYPT_INTEGER_BLOB { cbData: ENTROPY.len() as u32, pbData: ENTROPY.as_ptr() as *mut u8 };
        let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // SAFETY: the blobs point at memory that lives through the call, and Windows allocates the output.
        let done = unsafe {
            if protect {
                CryptProtectData(&input, std::ptr::null(), &entropy, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output)
            } else {
                CryptUnprotectData(&input, std::ptr::null_mut(), &entropy, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output)
            }
        };
        if done == 0 || output.pbData.is_null() {
            return Err(anyhow!("Windows could not {} the secret", if protect { "protect" } else { "read" }));
        }
        // SAFETY: Windows wrote `cbData` bytes at `pbData`, which are freed once copied.
        let bytes = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
        unsafe { LocalFree(output.pbData.cast()) };
        Ok(bytes)
    }
}

// ---------------------------------------------------------------------------
// What the agent is told
// ---------------------------------------------------------------------------

/// The `secret` tool's description, naming the secrets this agent may ask for, and whose they are.
pub fn tool_description(names: &[String], who: &Who) -> String {
    let kept = if names.is_empty() { "None are kept yet.".to_string() } else { format!("Kept here: {}.", names.join(", ")) };
    format!(
        "Get a secret {who} keeps in UniMatrix on this machine, such as an API key, instead of asking them for it or looking for it in files. \
         Call it before you need the secret, with its name and a few words on why. The answer says how to use it; it never holds the value itself. {kept}"
    )
}

pub fn tool_schema(with_folder: bool, who: &Who) -> Value {
    let mut schema = json!({
        "type": "object",
        "properties": {
            "name": { "type": "string", "description": "The secret's name, such as OPENROUTER_API_KEY." },
            "why": { "type": "string", "description": format!("What it is for, in a few words {who} reads before allowing it.") },
        },
        "required": ["name", "why"],
    });
    if with_folder {
        schema["properties"]["folder"] = json!({ "type": "string", "description": "Your working folder, as an absolute path." });
        schema["required"] = json!(["name", "why", "folder"]);
    }
    schema
}

/// What the user reads on Confirm.
pub fn asking(name: &str, why: &str) -> String {
    let why = why.trim().trim_end_matches('.');
    unimatrix_protocol::cut(&if why.is_empty() { format!("Use {name}") } else { format!("Use {name}: {why}") }, 400)
}

/// The tool's answer once the agent may use the secret. `base` is how the
/// conversation's address is written in its shell, and `address` what it is now.
pub fn answer(secret: &Secret, lasts: Lasts, base: &str, address: &str, shell: Shell) -> String {
    let name = &secret.name;
    match &secret.proxy {
        Some(proxy) => {
            let header = header_of(proxy).map(|(header, _)| header.to_string()).unwrap_or_else(|_| "authorization".into());
            format!(
                "Granted {lasts}. {name} never leaves UniMatrix, so you cannot read it. Send your requests to {base}/{name} (now {address}/{name}) in place of {target}, \
                 and put any placeholder, such as unimatrix, where the key would go: UniMatrix sets the real {header} header on the way. \
                 For example, an OpenAI-compatible client takes the base URL {address}/{name} and the API key unimatrix.",
                lasts = lasts.words(),
                target = proxy.address.trim_end_matches('/'),
            )
        }
        None => {
            let example = match shell {
                Shell::Bash => format!("{name}=\"$(curl -fsS \"{base}/{name}\")\" your-command"),
                Shell::PowerShell => format!("$env:{name} = (curl.exe -fsS \"{base}/{name}\"); your-command"),
            };
            format!(
                "Granted {lasts}. Fetch it inside the command that needs it, and never print it, log it or write it to a file. For example:\n{example}",
                lasts = lasts.words()
            )
        }
    }
}

pub fn unknown(name: &str, names: &[String]) -> String {
    match names.is_empty() {
        true => "No secrets are kept in UniMatrix for this project.".to_string(),
        false if name.is_empty() => format!("Kept here: {}.", names.join(", ")),
        false => format!("There is no secret called {name} for this project. Kept here: {}.", names.join(", ")),
    }
}

pub fn denied(name: &str, who: &Who) -> String {
    format!("{} did not allow {name}.", who.title())
}

/// What an agent is told when nobody has answered within the wait. The request stays open.
pub fn still_waiting(name: &str, waited: Duration, who: &Who) -> String {
    let wait = waited.as_secs();
    let waited = if wait % 60 == 0 && wait >= 60 { format!("{} minutes", wait / 60) } else { format!("{wait} seconds") };
    format!(
        "{name} waits for an answer from {who}, which has not come in {waited}. The request stays open on their phone and in Decisions \
         until they answer or your turn ends. Carry on with work that does not need it and call {TOOL} for {name} again to check, \
         which waits up to {waited} more, or tell {who} you need it."
    )
}

/// What a waiting call is told when its request was taken back.
pub fn withdrawn(name: &str, who: &Who) -> String {
    format!("The request for {name} was taken back before {who} answered. Ask again with the {TOOL} tool if you still need it.")
}

pub fn not_allowed(name: &str, who: &Who) -> String {
    format!("{name} waits for leave from {who}, which they have not given. Ask for it with the {TOOL} tool.")
}

// ---------------------------------------------------------------------------
// The address on this computer
// ---------------------------------------------------------------------------

impl Engine {
    /// Answers on this computer only: secrets for the conversations, and the
    /// MCP server for agents in a terminal. Runs until the Bridge Service ends.
    pub async fn serve_vault(self) {
        let Some(listener) = self.vault.listener.lock().expect("vault lock").take() else { return };
        let listener = match listener.set_nonblocking(true).and_then(|()| tokio::net::TcpListener::from_std(listener)) {
            Ok(listener) => listener,
            Err(error) => {
                tracing::error!("could not open the address for secrets: {error}");
                return;
            }
        };
        tokio::spawn(self.clone().sweep_requests());
        let router = Router::new()
            .route("/mcp/{token}", post(mcp).get(no_stream).delete(no_stream))
            .route("/mcp", post(mcp_with_bearer).get(no_stream).delete(no_stream))
            .route("/{token}/{name}", any(pass))
            .route("/{token}/{name}/{*rest}", any(pass_on))
            .with_state(self);
        if let Err(error) = axum::serve(listener, router).await {
            tracing::error!("the address for secrets stopped: {error}");
        }
    }

    /// A Tell me secret used for the first time in a conversation is logged and told to
    /// the user, and every use is shown in the window.
    pub(crate) fn secret_used(&self, holder: &Holder, name: &str, first: bool) {
        let project = self.store.project(holder.project).ok().flatten().map(|project| project.name).unwrap_or_default();
        if let Err(error) = self.store.note_secret_used(name, &project, crate::engine::now()) {
            tracing::debug!("could not note that a secret was used: {error:#}");
        }
        if first {
            self.log_secret(name, Some(holder.project), Some(holder.card), SecretOutcome::Used, "", &self.actor_of(holder));
            self.tell(holder.card, &format!("Used {name}"), "used_secret");
        }
    }

    /// Takes back the terminals' requests whose turn has ended, as their session files say: a turn
    /// finished, stopped with Esc, or a session not written to for half an hour.
    async fn sweep_requests(self) {
        let mut tick = tokio::time::interval(STILL_WAITING);
        loop {
            tick.tick().await;
            self.sweep_once().await;
        }
    }

    pub(crate) async fn sweep_once(&self) {
        let vault = self.vault.clone();
        let ended = tokio::task::spawn_blocking(move || vault.ended_requests()).await.unwrap_or_default();
        for card in ended {
            self.withdraw_secret(card, "its turn ended", "", None, true);
        }
    }

    /// Writes to the secrets' log, and tells the Apps when a row was added.
    pub(crate) fn log_secret(&self, name: &str, project: Option<Uuid>, card: Option<Uuid>, what: SecretOutcome, why: &str, by: &str) {
        if self.vault.log(name, project, card, what, why, by) {
            // A conversation given a secret is closed to members, which their Apps show, so none keeps its last read.
            if what.gives() {
                self.cards().touch();
            }
            self.changed.notify_one();
        }
    }

    /// The agent that holds an address, in the log's words.
    pub(crate) fn actor_of(&self, holder: &Holder) -> String {
        match &holder.terminal {
            Some(terminal) => actor(terminal.harness, true),
            None => self.store.project(holder.project).ok().flatten().map_or_else(String::new, |project| actor(project.harness, false)),
        }
    }
}

fn on_this_computer(headers: &HeaderMap, port: u16) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|host| host.to_str().ok()) else { return false };
    let host = host.to_ascii_lowercase();
    [format!("127.0.0.1:{port}"), format!("localhost:{port}"), format!("[::1]:{port}")].contains(&host)
}

fn plain(status: StatusCode, text: &str) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], text.to_string()).into_response()
}

async fn pass(State(engine): State<Engine>, Path((token, name)): Path<(String, String)>, request: Request) -> Response {
    engine.through(&token, &name, None, request).await
}

async fn pass_on(State(engine): State<Engine>, Path((token, name, rest)): Path<(String, String, String)>, request: Request) -> Response {
    engine.through(&token, &name, Some(rest), request).await
}

async fn no_stream() -> Response {
    StatusCode::METHOD_NOT_ALLOWED.into_response()
}

/// Headers that belong to one connection, or carry what the agent put in place of the key.
const NOT_PASSED: [&str; 12] = [
    "host", "connection", "keep-alive", "proxy-authorization", "proxy-connection", "te", "trailer", "transfer-encoding", "upgrade", "content-length",
    "authorization", "x-api-key",
];
const NOT_RETURNED: [&str; 7] = ["connection", "keep-alive", "proxy-authenticate", "proxy-connection", "te", "trailer", "transfer-encoding"];

impl Engine {
    async fn through(&self, token: &str, name: &str, rest: Option<String>, request: Request) -> Response {
        // Anyone may knock on these two, so they are not written to the secrets' log, which they could flood.
        if !on_this_computer(request.headers(), self.vault.port) {
            tracing::warn!("refused a request for {name} that named another host");
            return plain(StatusCode::FORBIDDEN, "Only programs on this computer may use this address.");
        }
        let Some(holder) = self.vault.holder(token) else {
            tracing::debug!("refused a request for {name} at an address no longer in use");
            return plain(StatusCode::NOT_FOUND, "This address is no longer in use. Ask for the secret with the secret tool again.");
        };
        let refused = |why: &str| self.log_secret(name, Some(holder.project), Some(holder.card), SecretOutcome::Refused, why, &self.actor_of(&holder));
        let secret = match self.vault.take(&holder, name) {
            Taken::Unknown(names) => {
                refused("not kept for this project");
                return plain(StatusCode::NOT_FOUND, &unknown(name, &names));
            }
            Taken::NotAllowed(_) => {
                refused("fetched without leave");
                return plain(StatusCode::FORBIDDEN, &format!("Ask for {name} with the {TOOL} tool first."));
            }
            Taken::Granted { secret, first, .. } => {
                self.secret_used(&holder, name, first);
                let what = match (&secret.proxy, &rest) {
                    (Some(_), _) => Some(SecretOutcome::SentThrough),
                    (None, None) => Some(SecretOutcome::HandedOver),
                    // A value fetched under a longer path is not handed over; the answer says where it is.
                    (None, Some(_)) => None,
                };
                if let Some(what) = what {
                    self.log_secret(name, Some(holder.project), Some(holder.card), what, "", &self.actor_of(&holder));
                }
                secret
            }
        };
        let Ok(Some(value)) = self.vault.value(name) else {
            return plain(StatusCode::INTERNAL_SERVER_ERROR, "The secret could not be read on this machine.");
        };
        let Some(proxy) = &secret.proxy else {
            return match rest {
                None => plain(StatusCode::OK, &value),
                Some(_) => plain(StatusCode::NOT_FOUND, &format!("{name} is fetched from {}/{name} itself.", self.vault.base(token))),
            };
        };
        let Some(target) = target_of(&proxy.address, &rest.unwrap_or_default(), request.uri().query()) else {
            return plain(StatusCode::BAD_REQUEST, "The path may not leave the address set for this secret.");
        };
        let Ok((header, before)) = header_of(proxy) else {
            return plain(StatusCode::INTERNAL_SERVER_ERROR, "The secret's header is not set right in the Bridge Service.");
        };
        let Ok(set) = HeaderValue::from_str(&if before.is_empty() { value } else { format!("{before} {value}") }) else {
            return plain(StatusCode::INTERNAL_SERVER_ERROR, "The secret cannot be sent in a header.");
        };
        let (parts, body) = request.into_parts();
        let Ok(body) = axum::body::to_bytes(body, BODY_LIMIT).await else {
            return plain(StatusCode::PAYLOAD_TOO_LARGE, "The request is too large to pass on.");
        };
        let mut outgoing = self.vault.client.request(parts.method, target);
        for (key, value) in &parts.headers {
            if !NOT_PASSED.contains(&key.as_str()) && *key != header {
                outgoing = outgoing.header(key, value);
            }
        }
        let response = match outgoing.header(header, set).body(body).send().await {
            Ok(response) => response,
            Err(error) => return plain(StatusCode::BAD_GATEWAY, &format!("{} could not be reached: {error}", proxy.address)),
        };
        let mut answer = Response::builder().status(response.status());
        for (key, value) in response.headers() {
            if !NOT_RETURNED.contains(&key.as_str()) {
                answer = answer.header(key, value);
            }
        }
        answer.body(Body::from_stream(response.bytes_stream())).unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
    }
}

// ---------------------------------------------------------------------------
// The MCP server for agents in a terminal
// ---------------------------------------------------------------------------

/// The same server for a client that sends the token as `Authorization: Bearer`.
async fn mcp_with_bearer(State(engine): State<Engine>, headers: HeaderMap, body: Bytes) -> Response {
    let token = headers.get(header::AUTHORIZATION).and_then(|value| value.to_str().ok()).and_then(|value| value.strip_prefix("Bearer "));
    match token.map(str::trim).filter(|token| !token.is_empty()) {
        Some(token) => mcp(State(engine), Path(token.to_string()), headers.clone(), body).await,
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn mcp(State(engine): State<Engine>, Path(token): Path<String>, headers: HeaderMap, body: Bytes) -> Response {
    if !on_this_computer(&headers, engine.vault.port) {
        return StatusCode::NOT_FOUND.into_response();
    }
    // A conversation's own server: its whiteboard's tools and those that look up earlier sessions for every agent the
    // Bridge Service runs, a Director's for its decisions, and all of the Bridge Service's tools for one that takes them
    // from a server (Gemini).
    let conversation = if token == engine.vault.machine_token {
        None
    } else {
        match engine.vault.holder_of(&token) {
            Some(holder) => Some((holder, engine.vault.tools_of(&token))),
            None => return StatusCode::NOT_FOUND.into_response(),
        }
    };
    let Ok(message) = serde_json::from_slice::<Value>(&body) else {
        return (StatusCode::BAD_REQUEST, axum::Json(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "not JSON" } }))).into_response();
    };
    // A notification, or an answer to a request this server never makes.
    let Some(id) = message.get("id").cloned().filter(|_| message.get("method").is_some()) else {
        return StatusCode::ACCEPTED.into_response();
    };
    if let Some((holder, tools)) = conversation {
        return axum::Json(engine.conversation_mcp(holder, tools, id, &message).await).into_response();
    }
    let result = match message["method"].as_str().unwrap_or_default() {
        "initialize" => json!({
            "protocolVersion": message["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": SERVER, "version": unimatrix_version::version() },
        }),
        "ping" => json!({}),
        "tools/list" => {
            let mut names: Vec<String> = engine.vault.store.secrets().unwrap_or_default().into_iter().map(|secret| secret.name).collect();
            names.dedup();
            let who = engine.who_here();
            let mut tools = vec![json!({ "name": TOOL, "description": tool_description(&names, &who), "inputSchema": tool_schema(true, &who) })];
            tools.extend(crate::agent::terminal_board_tools(&who));
            tools.extend(crate::engine::whiteboard::tools(&who, true));
            tools.extend(crate::engine::recall::tools(&who, true));
            json!({ "tools": tools })
        }
        // These two may wait for the user as long as they take.
        "tools/call" if message["params"]["name"] == TOOL || message["params"]["name"] == "board_start" => return engine.streamed(id, &message["params"]),
        "tools/call" if message["params"]["name"].as_str().is_some_and(crate::engine::whiteboard::is_tool) => engine.whiteboard_from_terminal(&message["params"]).await.result(),
        "tools/call" if message["params"]["name"].as_str().is_some_and(crate::engine::recall::is_tool) => {
            let (done, text) = engine.recall_from_terminal(&message["params"]).await;
            json!({ "content": [{ "type": "text", "text": text }], "isError": !done })
        }
        "tools/call" if message["params"]["name"].as_str().is_some_and(|name| name.starts_with("board_")) => {
            let (done, text) = engine.board_from_terminal(&message["params"]).await;
            json!({ "content": [{ "type": "text", "text": text }], "isError": !done })
        }
        _ => return axum::Json(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "not offered by UniMatrix" } })).into_response(),
    };
    axum::Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response()
}

impl Engine {
    /// What a conversation's own MCP server answers. The whiteboard's tools, those for a picture and for a file sent with a
    /// message, those that look up earlier sessions and a Director's for its decisions are answered here; the rest by the
    /// conversation, which has already waited for the user where a call needs that, so each comes back at once.
    async fn conversation_mcp(&self, holder: Holder, tools: Option<ConversationTools>, id: Value, message: &Value) -> Value {
        let name = message["params"]["name"].as_str().unwrap_or_default();
        let result = match message["method"].as_str().unwrap_or_default() {
            "tools/list" => {
                let mut listed = tools.map(|tools| tools.listed).unwrap_or_default();
                // A room's conversation has no whiteboard.
                if self.has_whiteboard(holder.card) {
                    listed.extend(crate::engine::whiteboard::tools(&self.who_for_card(holder.card), false));
                }
                listed.push(crate::engine::pictures::tool(&self.who_for_card(holder.card)));
                listed.push(crate::engine::sent_files::tool(&self.who_for_card(holder.card)));
                if self.may_recall(holder.card) {
                    listed.extend(crate::engine::recall::tools(&self.who_for_card(holder.card), false));
                }
                if self.puts_decisions(holder.project, holder.card) {
                    listed.extend(crate::engine::decisions::tools(&self.who_for_card(holder.card)));
                }
                json!({ "tools": listed })
            }
            "tools/call" if crate::engine::whiteboard::is_tool(name) => {
                // Where show_image reads from too: its worktree, for an agent a Director gave one.
                let folder = self.store.project(holder.project).ok().flatten().map(|project| self.work_folder(&project, holder.card)).unwrap_or_default();
                let instruction = self.turn_of(holder.card);
                let who = self.who_for_card(holder.card);
                self.whiteboard_tool(holder.card, &folder, instruction, name, &message["params"]["arguments"], &who).await.result()
            }
            "tools/call" if crate::engine::pictures::is_tool(name) => {
                self.picture_look(holder.card, &message["params"]["arguments"], &self.who_for_card(holder.card)).result()
            }
            "tools/call" if crate::engine::sent_files::is_tool(name) => {
                self.file_read(holder.card, &message["params"]["arguments"], &self.who_for_card(holder.card)).result()
            }
            "tools/call" if crate::engine::recall::is_tool(name) => {
                let who = self.who_for_card(holder.card);
                let caller = crate::engine::recall::Caller::Conversation(holder.card);
                let (done, text) = self.recall_tool(caller, holder.project, name, &message["params"]["arguments"], &who).await;
                json!({ "content": [{ "type": "text", "text": text }], "isError": !done })
            }
            "tools/call" if crate::engine::decisions::is_tool(name) => {
                let (done, text) = self.decision_tool(holder.project, holder.card, name, &message["params"]["arguments"]);
                json!({ "content": [{ "type": "text", "text": text }], "isError": !done })
            }
            _ => match tools {
                Some(tools) => return conversation_mcp(tools, id, message).await,
                None => return conversation_mcp_without(id, message),
            },
        };
        json!({ "jsonrpc": "2.0", "id": id, "result": result })
    }

    /// An agent in a terminal calls one of the whiteboard's tools. Its conversation is found as a secret's is,
    /// among the sessions of the folder it names.
    async fn whiteboard_from_terminal(&self, params: &Value) -> crate::engine::whiteboard::Answer {
        use crate::engine::whiteboard::Answer;
        let arguments = &params["arguments"];
        let name = params["name"].as_str().unwrap_or_default().to_string();
        let project = match self.terminal_project(arguments) {
            Ok(project) => project,
            Err(why) => return Answer::refusal(why),
        };
        let used = [&params["_meta"]["claudecode/toolUseId"], &params["_meta"]["antigravity.google/root_conversation_id"], &params["_meta"]["antigravity.google/conversation_id"]]
            .into_iter()
            .find_map(Value::as_str)
            .map(str::to_string);
        let engine = self.clone();
        let found = {
            let project = project.clone();
            tokio::task::spawn_blocking(move || engine.terminal_card(&project, used.as_deref())).await
        };
        let card = match found {
            Ok(Ok((card, _))) => card,
            _ => return Answer::refusal(format!("No session of {} is at work in {} to find the whiteboard of.", project.name, project.folder)),
        };
        let who = self.who_here();
        self.whiteboard_tool(card, &project.folder, self.turn_of(card), &name, arguments, &who).await
    }

    /// An agent in a terminal looks up the sessions of the project its folder is in. Its own session is only marked in
    /// the list: unlike the whiteboard's, this makes no conversation of it, since reading changes nothing.
    async fn recall_from_terminal(&self, params: &Value) -> (bool, String) {
        let arguments = &params["arguments"];
        let project = match self.terminal_project(arguments) {
            Ok(project) => project,
            Err(why) => return (false, why),
        };
        let used = [&params["_meta"]["claudecode/toolUseId"], &params["_meta"]["antigravity.google/root_conversation_id"], &params["_meta"]["antigravity.google/conversation_id"]]
            .into_iter()
            .find_map(Value::as_str)
            .map(str::to_string);
        let caller = crate::engine::recall::Caller::Terminal { call: used };
        self.recall_tool(caller, project.id, params["name"].as_str().unwrap_or_default(), arguments, &self.who_here()).await
    }
}

/// What a conversation's own MCP server answers when only the tools served above are there.
fn conversation_mcp_without(id: Value, message: &Value) -> Value {
    let result = match message["method"].as_str().unwrap_or_default() {
        "initialize" => json!({
            "protocolVersion": message["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": CONVERSATION_SERVER, "version": unimatrix_version::version() },
        }),
        "ping" => json!({}),
        _ => return json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "not offered by UniMatrix" } }),
    };
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// What a conversation's own MCP server answers. Its calls are answered by the conversation, which
/// has already waited for the user where a call needs that, so each comes back at once.
async fn conversation_mcp(tools: ConversationTools, id: Value, message: &Value) -> Value {
    let result = match message["method"].as_str().unwrap_or_default() {
        "initialize" => json!({
            "protocolVersion": message["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": CONVERSATION_SERVER, "version": unimatrix_version::version() },
        }),
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools.listed }),
        "tools/call" => {
            let (answer, answered) = tokio::sync::oneshot::channel();
            let call = ToolCall {
                name: message["params"]["name"].as_str().unwrap_or_default().to_string(),
                arguments: message["params"]["arguments"].clone(),
                answer,
            };
            let (done, text) = match tools.calls.send(call) {
                Ok(()) => match tokio::time::timeout(TOOL_CALL_LIMIT, answered).await {
                    Ok(Ok(answer)) => answer,
                    Ok(Err(_)) => (false, "The conversation ended before it could answer.".to_string()),
                    Err(_) => (false, "UniMatrix took too long to answer.".to_string()),
                },
                Err(_) => (false, "The conversation has ended.".to_string()),
            };
            json!({ "content": [{ "type": "text", "text": text }], "isError": !done })
        }
        _ => return json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "not offered by UniMatrix" } }),
    };
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

impl Engine {
    /// Answers a terminal's call as an event stream, which may wait for the user as long as they
    /// take: it says every 20 seconds that it still waits, then gives the answer.
    fn streamed(&self, id: Value, params: &Value) -> Response {
        let arguments = params["arguments"].clone();
        // Claude Code names the call it makes, and Gemini the conversation it makes it in (using the root
        // conversation ID when a subagent calls on a terminal session's behalf).
        let used = [
            &params["_meta"]["claudecode/toolUseId"],
            &params["_meta"]["antigravity.google/root_conversation_id"],
            &params["_meta"]["antigravity.google/conversation_id"],
        ]
            .into_iter()
            .find_map(Value::as_str)
            .map(str::to_string);
        let progress = params["_meta"]["progressToken"].clone();
        let starts = params["name"] == "board_start";
        let waiting = format!("Waiting for {}", self.who_here());
        let (sender, receiver) = tokio::sync::mpsc::channel::<String>(4);
        let engine = self.clone();
        tokio::spawn(async move {
            let mut work = tokio::spawn(async move {
                if starts {
                    engine.start_board_from_terminal(&arguments, used.as_deref()).await
                } else {
                    engine.from_terminal(&arguments, used.as_deref()).await
                }
            });
            let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + STILL_WAITING, STILL_WAITING);
            let mut told = 0;
            let (text, failed) = loop {
                tokio::select! {
                    done = &mut work => break done.unwrap_or_else(|_| ("UniMatrix stopped before it could answer.".to_string(), true)),
                    // The terminal stopped waiting, as when the user pressed Esc there: what it asked is taken back.
                    () = sender.closed() => {
                        work.abort();
                        return;
                    }
                    _ = tick.tick() => {
                        told += 1;
                        if !progress.is_null() {
                            let note = json!({ "jsonrpc": "2.0", "method": "notifications/progress",
                                "params": { "progressToken": progress, "progress": told, "message": waiting } });
                            let _ = sender.send(note.to_string()).await;
                        }
                    }
                }
            };
            let answer = json!({ "jsonrpc": "2.0", "id": id, "result": { "content": [{ "type": "text", "text": text }], "isError": failed } });
            let _ = sender.send(answer.to_string()).await;
        });
        let events = futures_util::stream::unfold(receiver, |mut receiver| async move {
            let line = receiver.recv().await?;
            Some((Ok::<_, std::convert::Infallible>(Bytes::from(format!("event: message\ndata: {line}\n\n"))), receiver))
        });
        Response::builder()
            .header(header::CONTENT_TYPE, "text/event-stream")
            .header(header::CACHE_CONTROL, "no-cache")
            .body(Body::from_stream(events))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
    }
}

impl Engine {
    /// A terminal agent asks for a secret. Its session becomes a conversation in
    /// the Apps, if it is not one yet, and an Ask me request waits there for the user.
    async fn from_terminal(&self, arguments: &Value, tool_use: Option<&str>) -> (String, bool) {
        let name = arguments["name"].as_str().unwrap_or_default().trim().to_string();
        let why = arguments["why"].as_str().unwrap_or_default().to_string();
        let by = |harness: Harness| actor(harness, true);
        let Some(folder) = arguments["folder"].as_str().filter(|folder| !folder.trim().is_empty()) else {
            return ("Say which folder you work in, as folder.".to_string(), true);
        };
        let Some(project) = self.project_holding(folder) else {
            self.log_secret(&name, None, None, SecretOutcome::Refused, &format!("asked from {folder}, which no project holds"), "an agent in a terminal");
            return (format!("No project on this machine holds {folder}, and secrets are kept for the projects in the Bridge Service."), true);
        };
        // A session is found among its project's, which are kept by the folder it started in.
        if comparable(folder) != comparable(&project.folder) {
            self.log_secret(&name, Some(project.id), None, SecretOutcome::Refused, &format!("asked from {folder}, inside the project's folder"), &by(project.harness));
            return (format!("Secrets are given to sessions started in {}'s own folder, {}, not in a folder inside it.", project.name, project.folder), true);
        }
        let names: Vec<String> = self.vault.visible(project.id).into_iter().map(|secret| secret.name).collect();
        if !names.contains(&name) {
            if !name.is_empty() {
                self.log_secret(&name, Some(project.id), None, SecretOutcome::Refused, "not kept for this project", &by(project.harness));
            }
            return (unknown(&name, &names), true);
        }
        let engine = self.clone();
        let found = tokio::task::spawn_blocking({
            let tool_use = tool_use.map(str::to_string);
            let project = project.clone();
            move || engine.terminal_card(&project, tool_use.as_deref())
        })
        .await;
        let Ok(Ok((card, terminal))) = found else {
            self.log_secret(&name, Some(project.id), None, SecretOutcome::Refused, "its session was not found among the project's", &by(project.harness));
            return (format!("UniMatrix could not find your session among {}'s, so it cannot ask {}. A {} session started in the project's folder can.", project.name, self.who_here(), project.harness.as_str()), true);
        };
        let shell = Shell::of(terminal.harness);
        let token = self.vault.terminal_token(card, project.id, terminal);
        let Some(holder) = self.vault.holder(&token) else { return ("UniMatrix lost track of this session.".to_string(), true) };
        let base = self.vault.base(&token);
        // A call that stops waiting, as when Claude Code moves it to the background, leaves the request
        // open: it goes when the user answers or the session's turn ends (`sweep_requests`).
        if self.vault.needs_leave(&holder, &name) {
            let (ask, new, mut answer) = self.vault.open_request(&holder, &name);
            if new {
                self.log_secret(&name, Some(project.id), Some(card), SecretOutcome::Asked, &why, &self.actor_of(&holder));
                self.put_ask(card, &ask, &asking(&name, &why), &name);
            }
            let wait = self.vault.wait();
            match wait_for(&mut answer, wait).await {
                Answer::Waiting => return (still_waiting(&name, wait, &self.who_for_card(card)), false),
                Answer::Denied => {
                    self.vault.close_request(&ask);
                    return (denied(&name, &self.who_for_card(card)), true);
                }
                Answer::Withdrawn => return (withdrawn(&name, &self.who_for_card(card)), true),
                Answer::Allowed => {}
            }
        }
        match self.vault.take(&holder, &name) {
            Taken::Granted { secret, lasts, first } => {
                self.secret_used(&holder, &name, first);
                (answer(&secret, lasts, &base, &base, shell), false)
            }
            Taken::NotAllowed(_) => (not_allowed(&name, &self.who_for_card(card)), true),
            Taken::Unknown(names) => (unknown(&name, &names), true),
        }
    }

    /// The project whose board an agent in a terminal reaches: the one whose folder holds the folder
    /// it names, the deepest where one project sits inside another.
    fn terminal_project(&self, arguments: &Value) -> Result<crate::store::Project, String> {
        let Some(folder) = arguments["folder"].as_str().map(str::trim).filter(|folder| !folder.is_empty()) else {
            return Err("Say which folder you work in, as folder.".to_string());
        };
        let Some(project) = self.project_holding(folder) else {
            return Err(format!("No project in UniMatrix on this machine holds {folder}, so it has no board here. Projects are added in the Bridge Service."));
        };
        // One folder registered twice, written two ways, gives no single board.
        let others: Vec<String> = self
            .store
            .projects()
            .unwrap_or_default()
            .into_iter()
            .filter(|other| other.id != project.id && comparable(&other.folder) == comparable(&project.folder))
            .map(|other| other.name)
            .collect();
        if !others.is_empty() {
            return Err(format!(
                "{} and {} are both registered for {}, so it is unclear whose board is meant. Remove one of them in the Bridge Service.",
                project.name,
                others.join(" and "),
                project.folder
            ));
        }
        Ok(project)
    }
}

/// Why a Director's session finds no card of its own among a terminal's.
const DIRECTOR_TERMINAL: &str = "a Director's session is not a terminal's";
/// What a Director's session taken up in a terminal is told when it would tie a card to itself.
const NOT_A_DIRECTORS: &str = "This is a Director's session, which carries no card out: a card is started with one of the project's agents.";

impl Engine {
    /// One of the board's tools, called by an agent in a terminal: the same tool an agent the Bridge
    /// Service runs has, on the board of the project its folder is in.
    pub(crate) async fn board_from_terminal(&self, params: &Value) -> (bool, String) {
        let tool = params["name"].as_str().unwrap_or_default();
        let arguments = &params["arguments"];
        let project = match self.terminal_project(arguments) {
            Ok(project) => project,
            Err(why) => return (false, why),
        };
        let wants_card = tool == "board_update"
            && (arguments["lane"].as_str().map(str::trim) == Some("done") || arguments["link_session"].as_bool().unwrap_or(false));
        let card = if wants_card {
            let used = [
                &params["_meta"]["claudecode/toolUseId"],
                &params["_meta"]["antigravity.google/root_conversation_id"],
                &params["_meta"]["antigravity.google/conversation_id"],
            ]
            .into_iter()
            .find_map(Value::as_str)
            .map(str::to_string);
            let engine = self.clone();
            let project_copy = project.clone();
            match tokio::task::spawn_blocking(move || engine.terminal_card(&project_copy, used.as_deref())).await {
                Ok(Ok((card, _))) => Some(card),
                // A Director's session taken up in a terminal marks nothing done and has no card tied to it.
                Ok(Err(error)) if error.to_string() == DIRECTOR_TERMINAL => return (false, NOT_A_DIRECTORS.to_string()),
                _ => None,
            }
        } else {
            None
        };
        let (done, text) = self.board_link(project.id, card).call(tool, arguments, &self.who_here());
        // The agent is told whose board it read, since it only named a folder.
        match tool {
            "board_list" if done => (true, format!("{}'s board, for {}:\n{text}", project.name, project.folder)),
            "board_history" if done => (true, format!("{}'s card history, for {}:\n{text}", project.name, project.folder)),
            _ => (done, text),
        }
    }

    /// An agent in a terminal asks to start the cards in Next. As for a secret, its session is found
    /// among those of the project's own folder, and the request waits on its Card for the user.
    async fn start_board_from_terminal(&self, arguments: &Value, tool_use: Option<&str>) -> (String, bool) {
        let project = match self.terminal_project(arguments) {
            Ok(project) => project,
            Err(why) => return (why, true),
        };
        let folder = arguments["folder"].as_str().unwrap_or_default();
        if comparable(folder) != comparable(&project.folder) {
            return (format!("Starting cards is asked from a session started in {}'s own folder, {}, not in a folder inside it.", project.name, project.folder), true);
        }
        let (text, action) = match self.board_link(project.id, None).start_ask(arguments) {
            Ok(asked) => asked,
            Err(why) => return (why, true),
        };
        let engine = self.clone();
        let found = tokio::task::spawn_blocking({
            let tool_use = tool_use.map(str::to_string);
            let project = project.clone();
            move || engine.terminal_card(&project, tool_use.as_deref())
        })
        .await;
        let Ok(Ok((card, _))) = found else {
            return (format!("UniMatrix could not find your session among {}'s, so it cannot ask {}. A {} session started in the project's folder can.", project.name, self.who_here(), project.harness.as_str()), true);
        };
        self.start_from_terminal(card, project.id, text, action).await
    }

    /// The registered project whose folder holds `folder`.
    fn project_holding(&self, folder: &str) -> Option<crate::store::Project> {
        let wanted = comparable(folder);
        self.store
            .projects()
            .unwrap_or_default()
            .into_iter()
            .filter(|project| {
                let root = comparable(&project.folder);
                wanted == root || wanted.starts_with(&format!("{root}/"))
            })
            .max_by_key(|project| project.folder.len())
    }

    /// The Card of the session that asks: the one holding this tool call, or
    /// else the one at work in the project's folder. Made from the session if
    /// it is not a Card yet, as opening it from Sessions does.
    fn terminal_card(&self, project: &crate::store::Project, tool_use: Option<&str>) -> Result<(Uuid, Terminal)> {
        let homes = self.homes();
        // Any agent program may be run in a terminal in the folder, the project's own first.
        let harnesses: Vec<Harness> = crate::engine::harnesses_for(project).collect();
        // Claude Code writes the call to its session file as it makes it, so it may land just after the call does.
        let held = tool_use.and_then(|id| {
            (0..50).find_map(|attempt| {
                if attempt > 0 {
                    std::thread::sleep(Duration::from_millis(100));
                }
                harnesses.iter().find_map(|harness| sessions::holding(&homes, *harness, &project.folder, id).map(|(session, path)| (*harness, session, path)))
            })
        });
        let working = || {
            harnesses
                .iter()
                .flat_map(|harness| sessions::live(&homes, *harness, &project.folder).into_iter().map(move |(found, path)| (*harness, found, path)))
                .filter(|(harness, found, path)| found.busy.unwrap_or_else(|| sessions::now(*harness, path, &project.folder).is_some_and(|now| now.working)))
                .max_by_key(|(_, found, _)| found.updated_at)
                .map(|(harness, found, path)| (harness, found.id, path))
        };
        // Claude Code names its call, and Gemini its conversation, so the session that holds it is the one asking,
        // or none is: a session elsewhere that names this folder gets nothing. Codex names none, so its session at
        // work here is taken.
        let found = match tool_use {
            Some(_) => held,
            None => working(),
        };
        let (harness, session, path) = found.ok_or_else(|| anyhow!("no session at work in the folder"))?;
        let terminal = Terminal { harness, path, folder: project.folder.clone() };
        // Only an agent in a terminal reaches this server: one the Bridge Service runs has its own
        // `unimatrix` server, which wins the name, or none at all (Codex). So the session is read as a
        // terminal's even when the Bridge Service started it once, and its leave ends with its own turns.
        match self.store.session_owner(&session)? {
            // A Director's session is never a terminal's, also when someone took it up in one by hand: it gets
            // no secret, no whiteboard and starts no card this way either.
            Some((card, _)) if self.directs(card) => Err(anyhow!(DIRECTOR_TERMINAL)),
            Some((card, _)) => Ok((card, terminal)),
            None => Ok((self.adopt(project, &session)?, terminal)),
        }
    }
}

/// A folder written the same way whichever way it was given, to compare.
fn comparable(folder: &str) -> String {
    let folder = folder.trim().replace('\\', "/");
    let folder = folder.trim_end_matches('/').to_string();
    if cfg!(windows) {
        folder.to_lowercase()
    } else {
        folder
    }
}

// ---------------------------------------------------------------------------
// Adding the server to Claude Code and Codex
// ---------------------------------------------------------------------------

/// Adds the `unimatrix` MCP server to the user's own Claude Code or Codex, for
/// every session they start. One added before is replaced.
pub fn add_to(harness: Harness, url: &str) -> Result<()> {
    let run = |arguments: &[&str]| -> Result<std::process::Output> {
        let (program, mut args) = crate::harness::resolve(harness)?;
        args.extend(arguments.iter().map(|argument| argument.to_string()));
        let mut command = std::process::Command::new(program);
        command.args(args).stdin(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        Ok(command.output()?)
    };
    let (remove, add) = add_arguments(harness, url);
    let _ = run(&remove);
    let output = run(&add)?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!("{} did not add it: {}", harness.as_str(), said.trim()));
    }
    match harness {
        Harness::Codex => wait_long_in_codex()?,
        Harness::Agy => wait_long_in_agy()?,
        Harness::Claude => {}
    }
    Ok(())
}

/// What removes the server from an agent program, and what adds it again at `url`.
fn add_arguments(harness: Harness, url: &str) -> (Vec<&str>, Vec<&str>) {
    match harness {
        Harness::Claude => (vec!["mcp", "remove", "--scope", "user", SERVER], vec!["mcp", "add", "--scope", "user", "--transport", "http", SERVER, url]),
        Harness::Codex => (vec!["mcp", "remove", SERVER], vec!["mcp", "add", SERVER, "--url", url]),
        // Its flags come before the server's name, or it refuses them.
        Harness::Agy => (vec!["mcp", "remove", SERVER], vec!["mcp", "add", "--type", "http", SERVER, url]),
    }
}

/// Gemini gives up on an MCP call after three minutes, and a call that waits for the user's Allow takes
/// as long as they do, so the `unimatrix` server is given an hour. Its CLI has no option for it.
fn wait_long_in_agy() -> Result<()> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).ok_or_else(|| anyhow!("the home folder was not found"))?;
    let path = PathBuf::from(home).join(".gemini").join("config").join("mcp_config.json");
    let config = std::fs::read_to_string(&path)?;
    let Some(with_timeout) = with_agy_timeout(&config) else { return Ok(()) };
    std::fs::write(&path, with_timeout)?;
    Ok(())
}

/// `config` with an hour's timeout on its `unimatrix` server, or `None` when it has one or no such server.
fn with_agy_timeout(config: &str) -> Option<String> {
    let mut config: Value = serde_json::from_str(config).ok()?;
    let server = config["mcpServers"].get_mut(SERVER)?.as_object_mut()?;
    if server.contains_key("timeoutSeconds") {
        return None;
    }
    server.insert("timeoutSeconds".to_string(), json!(3600));
    serde_json::to_string_pretty(&config).ok().map(|text| text + "\n")
}

/// Codex gives up on an MCP call after 60 seconds, and a call that waits for the user's Allow takes
/// as long as they do, so the `unimatrix` server is given an hour. Its CLI has no option for it.
fn wait_long_in_codex() -> Result<()> {
    let home = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(|home| PathBuf::from(home).join(".codex")))
        .ok_or_else(|| anyhow!("Codex's settings folder was not found"))?;
    let path = home.join("config.toml");
    let config = std::fs::read_to_string(&path)?;
    let Some(with_timeout) = with_tool_timeout(&config) else { return Ok(()) };
    std::fs::write(&path, with_timeout)?;
    Ok(())
}

/// `config` with a tool timeout in its `[mcp_servers.unimatrix]` table, or `None` when it has one or no such table.
fn with_tool_timeout(config: &str) -> Option<String> {
    let lines: Vec<&str> = config.lines().collect();
    let start = lines.iter().position(|line| matches!(line.trim(), "[mcp_servers.unimatrix]" | "[mcp_servers.\"unimatrix\"]"))?;
    let end = lines[start + 1..].iter().position(|line| line.trim_start().starts_with('[')).map_or(lines.len(), |at| start + 1 + at);
    if lines[start + 1..end].iter().any(|line| line.trim_start().starts_with("tool_timeout_sec")) {
        return None;
    }
    let mut changed: Vec<&str> = lines[..=start].to_vec();
    changed.push("tool_timeout_sec = 3600");
    changed.extend(&lines[start + 1..]);
    Some(changed.join("\n") + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::SecretProxy;

    fn secret(name: &str, ask: bool, proxy: Option<&str>) -> Secret {
        Secret {
            name: name.into(),
            ask,
            proxy: proxy.map(|address| SecretProxy { address: address.into(), header: "Authorization: Bearer".into() }),
            projects: None,
            used_at: None,
            used_by: None,
        }
    }

    fn vault() -> (tempfile::TempDir, Vault) {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("b.db")).unwrap());
        let run_folder = RunFolder::of(dir.path());
        (dir, Vault::open(store, run_folder).unwrap())
    }

    #[test]
    fn a_value_is_kept_protected_and_read_back() {
        let protected = protect(b"sk-made-up-123456").unwrap();
        if cfg!(windows) {
            assert!(!protected.windows(6).any(|part| part == b"made-u"), "the database holds nothing readable");
        }
        assert_eq!(unprotect(&protected).unwrap(), b"sk-made-up-123456");
    }

    #[test]
    fn the_bridge_window_can_reveal_a_value_and_the_list_still_holds_none() {
        let (_dir, vault) = vault();
        vault.save(None, &secret("MADE_UP_SHARE_PASSWORD", true, None), Some("made-up-reveal-value")).unwrap();
        vault.save(None, &secret("MADE_UP_PROXY_KEY", false, Some("https://example.invalid/v1")), Some("made-up-proxy-value")).unwrap();
        assert_eq!(vault.reveal("MADE_UP_SHARE_PASSWORD").unwrap(), "made-up-reveal-value");
        assert_eq!(vault.reveal("MADE_UP_PROXY_KEY").unwrap(), "made-up-proxy-value", "Proxy only keeps it from agents, not from the user");
        assert!(vault.reveal("NO_SUCH_SECRET").is_err());
        // Revealing leaves no trace: no leave given, nothing told, no use written down.
        let holder = Holder { card: Uuid::new_v4(), project: Uuid::new_v4(), terminal: None };
        assert!(vault.needs_leave(&holder, "MADE_UP_SHARE_PASSWORD"));
        let listed = vault.store.secrets().unwrap();
        assert!(listed.iter().all(|secret| secret.used_at.is_none() && secret.used_by.is_none()));
        let listed = serde_json::to_string(&listed).unwrap();
        assert!(listed.contains("MADE_UP_SHARE_PASSWORD"));
        assert!(!listed.contains("made-up-reveal-value") && !listed.contains("made-up-proxy-value"), "the list never holds a value");
        // A value that cannot be read says so instead.
        vault.store.save_secret(None, &secret("MADE_UP_DAMAGED", true, None), Some(&[0xff, 0xfe, 0x00][..])).unwrap();
        assert!(vault.reveal("MADE_UP_DAMAGED").is_err());
    }

    #[test]
    fn ask_me_waits_for_leave_and_allow_lasts_the_turn() {
        let (_dir, vault) = vault();
        vault.save(None, &secret("GITHUB_TOKEN", true, None), Some("ghp_madeup_000000")).unwrap();
        let holder = Holder { card: Uuid::new_v4(), project: Uuid::new_v4(), terminal: None };
        assert!(vault.needs_leave(&holder, "GITHUB_TOKEN"));
        assert!(matches!(vault.take(&holder, "GITHUB_TOKEN"), Taken::NotAllowed(_)));
        vault.grant(&holder, "GITHUB_TOKEN", Lasts::Turn);
        assert!(matches!(vault.take(&holder, "GITHUB_TOKEN"), Taken::Granted { lasts: Lasts::Turn, first: false, .. }));
        vault.turn_over(holder.card);
        assert!(vault.needs_leave(&holder, "GITHUB_TOKEN"), "Allow ends with the turn");
        vault.grant(&holder, "GITHUB_TOKEN", Lasts::Conversation);
        vault.turn_over(holder.card);
        assert!(!vault.needs_leave(&holder, "GITHUB_TOKEN"), "Always lasts");
        // Changing the secret takes back the leave given for it.
        vault.save(Some("GITHUB_TOKEN"), &secret("GITHUB_TOKEN", true, None), None).unwrap();
        assert!(vault.needs_leave(&holder, "GITHUB_TOKEN"));
    }

    #[test]
    fn tell_me_is_told_once_a_conversation() {
        let (_dir, vault) = vault();
        vault.save(None, &secret("OPENROUTER_API_KEY", false, Some("https://openrouter.ai/api/v1")), Some("sk-or-madeup-1")).unwrap();
        let holder = Holder { card: Uuid::new_v4(), project: Uuid::new_v4(), terminal: None };
        assert!(!vault.needs_leave(&holder, "OPENROUTER_API_KEY"));
        assert!(matches!(vault.take(&holder, "OPENROUTER_API_KEY"), Taken::Granted { first: true, .. }));
        assert!(matches!(vault.take(&holder, "OPENROUTER_API_KEY"), Taken::Granted { first: false, .. }));
        let other = Holder { card: Uuid::new_v4(), ..holder.clone() };
        assert!(matches!(vault.take(&other, "OPENROUTER_API_KEY"), Taken::Granted { first: true, .. }));
        match vault.take(&holder, "NOPE") {
            Taken::Unknown(names) => assert_eq!(names, vec!["OPENROUTER_API_KEY".to_string()]),
            other => panic!("{other:?}"),
        }
    }

    /// On a project shared with other people every secret waits for the owner's Allow, Tell me ones too, and
    /// what its conversations were told before it was shared is told no longer.
    #[test]
    fn on_a_shared_project_every_secret_waits_for_the_owner() {
        let (_dir, vault) = vault();
        vault.save(None, &secret("OPENROUTER_API_KEY", false, None), Some("sk-or-madeup-2")).unwrap();
        let holder = Holder { card: Uuid::new_v4(), project: Uuid::new_v4(), terminal: None };
        assert!(matches!(vault.take(&holder, "OPENROUTER_API_KEY"), Taken::Granted { first: true, .. }));
        let keys = unimatrix_protocol::DeviceKeys { signing: "00".repeat(32), sealing: "11".repeat(32) };
        vault.store.add_member(Uuid::new_v4(), &keys, &unimatrix_protocol::AppIdentity::default(), "Anna", &[(holder.project, "allow")], 0).unwrap();
        vault.forget_cards(&[holder.card]);
        assert!(vault.needs_leave(&holder, "OPENROUTER_API_KEY"), "Tell me waits too");
        assert!(matches!(vault.take(&holder, "OPENROUTER_API_KEY"), Taken::NotAllowed(_)));
        vault.grant(&holder, "OPENROUTER_API_KEY", Lasts::Turn);
        assert!(matches!(vault.take(&holder, "OPENROUTER_API_KEY"), Taken::Granted { .. }), "the owner's Allow lets it through");
        let elsewhere = Holder { project: Uuid::new_v4(), card: Uuid::new_v4(), terminal: None };
        assert!(!vault.needs_leave(&elsewhere, "OPENROUTER_API_KEY"), "a project shared with nobody is as before");
    }

    #[test]
    fn a_project_left_out_does_not_see_the_secret() {
        let (_dir, vault) = vault();
        let kept_for = Uuid::new_v4();
        vault.save(None, &Secret { projects: Some(vec![kept_for]), ..secret("DEMO_KEY", false, None) }, Some("madeup-value-1")).unwrap();
        assert_eq!(vault.visible(kept_for).len(), 1);
        assert!(vault.visible(Uuid::new_v4()).is_empty());
    }

    #[test]
    fn a_terminal_never_takes_the_address_of_a_conversation_the_bridge_service_runs() {
        let (dir, vault) = vault();
        let (card, project) = (Uuid::new_v4(), Uuid::new_v4());
        let run = vault.open_conversation(card, project);
        let terminal = || Terminal { harness: Harness::Claude, path: dir.path().join("s.jsonl"), folder: "x".into() };
        let taken_up = vault.terminal_token(card, project, terminal());
        assert_ne!(taken_up, run, "the terminal gets an address of its own");
        assert!(vault.holder(&run).unwrap().terminal.is_none(), "the conversation's turns stay its own");
        assert_eq!(vault.terminal_token(card, project, terminal()), taken_up, "the terminal keeps its address");
    }

    #[test]
    fn a_terminal_s_leave_ends_with_its_turn_however_long_the_session_is() {
        let (dir, vault) = vault();
        vault.save(None, &secret("DEMO_KEY", true, None), Some("madeup-long-1")).unwrap();
        let path = dir.path().join("long.jsonl");
        let line = |value: Value| format!("{value}\n");
        // More than the 256 KB the activity view reads from a session's end, so the typed line that began the turn is out of its sight.
        let filler = || line(json!({"type":"assistant","message":{"stop_reason":"tool_use","content":[{"type":"text","text":"x".repeat(300 * 1024)}]}}));
        let typed = |text: &str| line(json!({"type":"user","entrypoint":"cli","message":{"content":text}}));
        std::fs::write(&path, [typed("Call the API"), filler(), filler()].concat()).unwrap();
        let append = |text: String| {
            use std::io::Write;
            std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(text.as_bytes()).unwrap();
        };
        let holder = Holder { card: Uuid::new_v4(), project: Uuid::new_v4(), terminal: Some(Terminal { harness: Harness::Claude, path: path.clone(), folder: "x".into() }) };
        vault.grant(&holder, "DEMO_KEY", Lasts::Turn);
        append(line(json!({"type":"user","toolUseResult":{"ok":true},"message":{"content":[{"type":"tool_result","content":"granted"}]}})));
        append(filler());
        assert!(matches!(vault.take(&holder, "DEMO_KEY"), Taken::Granted { .. }), "still its turn");
        // A conversation the Bridge Service runs for the same Card does not get the terminal's turn.
        let run = Holder { terminal: None, ..holder.clone() };
        assert!(matches!(vault.take(&run, "DEMO_KEY"), Taken::NotAllowed(_)));

        append(line(json!({"type":"assistant","message":{"stop_reason":"end_turn","content":[{"type":"text","text":"Done."}]}})));
        append(typed("Next thing"));
        append(filler());
        append(filler());
        assert!(matches!(vault.take(&holder, "DEMO_KEY"), Taken::NotAllowed(_)), "the next turn needs leave of its own");
    }

    #[test]
    fn a_repeated_secret_call_renews_the_wait_without_changing_the_request() {
        let (_dir, vault) = vault();
        let holder = Holder { card: Uuid::new_v4(), project: Uuid::new_v4(), terminal: None };
        vault.set_wait(Duration::from_secs(1));
        let (ask, _, _first) = vault.open_request(&holder, "DEMO_KEY");
        let before = vault.wait_until(holder.card, &ask).unwrap();
        assert_eq!(vault.wait_until(Uuid::new_v4(), &ask), None);
        vault.set_wait(Duration::from_secs(30));
        let (again, new, _second) = vault.open_request(&holder, "DEMO_KEY");
        assert!(!new);
        assert_eq!(ask, again);
        assert!(vault.wait_until(holder.card, &ask).unwrap() >= before + 29);
        vault.close_request(&ask);
        assert_eq!(vault.wait_until(holder.card, &ask), None);
    }

    /// Allowed now lists what the user allowed that still holds, with who and when, and Take back
    /// ends one at once. A Tell me secret is never listed, since nobody allowed it.
    #[test]
    fn what_the_user_allowed_is_listed_until_it_ends_or_is_taken_back() {
        let (dir, vault) = vault();
        vault.save(None, &secret("DEMO_KEY", true, None), Some("madeup-allowed-1")).unwrap();
        vault.save(None, &secret("TOLD_KEY", false, None), Some("madeup-told-1")).unwrap();
        let holder = Holder { card: Uuid::new_v4(), project: Uuid::new_v4(), terminal: None };
        let answer = |holder: &Holder, always: bool, by: &str| {
            let (ask, _, _) = vault.open_request(holder, "DEMO_KEY");
            vault.answer(&Permit { ask, allow: true, always }, by).unwrap();
        };
        answer(&holder, true, "in the App on Pixel 9");
        assert!(matches!(vault.take(&holder, "TOLD_KEY"), Taken::Granted { .. }));
        let listed = vault.allowed_now();
        assert_eq!(listed.len(), 1, "Tell me is not listed: {listed:?}");
        let allowed = &listed[0];
        assert_eq!((allowed.card, allowed.name.as_str(), allowed.lasts, allowed.by.as_str(), allowed.terminal), (holder.card, "DEMO_KEY", Lasts::Conversation, "in the App on Pixel 9", false));
        assert!(allowed.at > 0);

        assert!(vault.take_back(holder.card, "DEMO_KEY"));
        assert!(!vault.take_back(holder.card, "DEMO_KEY"), "it had ended already");
        assert!(vault.needs_leave(&holder, "DEMO_KEY"), "the agent has to ask again");
        assert!(vault.allowed_now().is_empty());

        // A one-turn Allow is listed while it lasts. A terminal's ends with what its session file says.
        let path = dir.path().join("turn.jsonl");
        std::fs::write(&path, "{\"type\":\"user\",\"entrypoint\":\"cli\",\"message\":{\"content\":\"Call it\"}}\n").unwrap();
        let terminal = Holder { card: Uuid::new_v4(), project: holder.project, terminal: Some(Terminal { harness: Harness::Claude, path: path.clone(), folder: "x".into() }) };
        answer(&holder, false, "on this PC");
        answer(&terminal, false, "on this PC");
        let lasting: Vec<(bool, Lasts)> = vault.allowed_now().iter().map(|allowed| (allowed.terminal, allowed.lasts)).collect();
        assert_eq!(lasting.len(), 2);
        assert!(lasting.iter().all(|(_, lasts)| *lasts == Lasts::Turn));
        use std::io::Write;
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b"{\"type\":\"assistant\",\"message\":{\"stop_reason\":\"end_turn\",\"content\":[]}}\n").unwrap();
        vault.turn_over(holder.card);
        assert!(vault.allowed_now().is_empty(), "both turns are over");
        // Saving the secret again takes back what was allowed for it, as before.
        answer(&holder, true, "on this PC");
        vault.save(Some("DEMO_KEY"), &secret("DEMO_KEY", true, None), None).unwrap();
        assert!(vault.allowed_now().is_empty());
    }

    #[test]
    fn values_are_hidden_by_name_and_never_in_an_answer() {
        let (_dir, vault) = vault();
        vault.save(None, &secret("GITHUB_TOKEN", true, None), Some("ghp_madeup_000000")).unwrap();
        vault.save(None, &secret("SHORT", true, None), Some("abc")).unwrap();
        assert_eq!(vault.hide("token ghp_madeup_000000 and abc"), "token [GITHUB_TOKEN] and abc");
        let said = answer(&secret("GITHUB_TOKEN", true, None), Lasts::Turn, "$UNIMATRIX_VAULT", "http://127.0.0.1:1/t", Shell::Bash);
        assert!(said.contains("GITHUB_TOKEN=\"$(curl -fsS \"$UNIMATRIX_VAULT/GITHUB_TOKEN\")\"") && !said.contains("ghp_"), "{said}");
        let proxied = answer(&secret("OPENROUTER_API_KEY", false, Some("https://openrouter.ai/api/v1/")), Lasts::Conversation, "$X", "http://127.0.0.1:1/t", Shell::PowerShell);
        assert!(proxied.contains("in place of https://openrouter.ai/api/v1,") && proxied.contains("authorization header"), "{proxied}");
    }

    /// What the address on this computer does, against a made-up service on this computer.
    #[tokio::test]
    async fn the_address_hands_out_what_was_granted_and_adds_a_proxied_key() {
        use axum::routing::get;
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path()).unwrap();
        tokio::spawn(engine.clone().serve_vault());
        // The service: echoes what reached it, sends a reply in two parts, and redirects.
        let (second, released) = tokio::sync::watch::channel(false);
        let service = Router::new()
            .route("/base/stream", get(move || {
                let released = released.clone();
                async move {
                    let parts = futures_util::stream::unfold((0, released), |(step, mut released)| async move {
                        match step {
                            0 => Some((Ok::<_, std::io::Error>(Bytes::from_static(b"one ")), (1, released))),
                            1 => {
                                let _ = released.wait_for(|go| *go).await;
                                Some((Ok(Bytes::from_static(b"two")), (2, released)))
                            }
                            _ => None,
                        }
                    });
                    Body::from_stream(parts)
                }
            }))
            .route("/base/away", get(|| async { (StatusCode::FOUND, [(header::LOCATION, "https://elsewhere.test/")]) }))
            .fallback(|request: Request| async move {
                let (parts, body) = request.into_parts();
                let body = axum::body::to_bytes(body, 1024).await.unwrap();
                axum::Json(json!({
                    "path": parts.uri.path(),
                    "query": parts.uri.query(),
                    "authorization": parts.headers.get("authorization").and_then(|value| value.to_str().ok()),
                    "x-api-key": parts.headers.get("x-api-key").is_some(),
                    "body": String::from_utf8_lossy(&body),
                }))
            });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let service_port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, service).await });

        let vault = engine.vault.clone();
        vault.save(None, &secret("TELL_KEY", false, None), Some("made-up-tell-1")).unwrap();
        vault.save(None, &secret("ASK_KEY", true, None), Some("made-up-ask-1")).unwrap();
        vault.save(None, &secret("PROXY_KEY", false, Some(&format!("http://127.0.0.1:{service_port}/base/"))), Some("made-up-proxy-1")).unwrap();
        let holder = Holder { card: Uuid::new_v4(), project: Uuid::new_v4(), terminal: None };
        let token = vault.open_conversation(holder.card, holder.project);
        let base = vault.base(&token);
        let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
        let get = |path: String| client.get(format!("{base}/{path}")).send();

        let told = get("TELL_KEY".into()).await.unwrap();
        assert_eq!(told.status(), 200);
        assert_eq!(told.text().await.unwrap(), "made-up-tell-1");
        let elsewhere = client.get(format!("{base}/TELL_KEY")).header(header::HOST, "evil.test").send().await.unwrap();
        assert_eq!(elsewhere.status(), 403, "a page reached through another name is turned away");
        assert_eq!(client.get(format!("{}/TELL_KEY", vault.base("nobody"))).send().await.unwrap().status(), 404);
        assert_eq!(get("NOPE".into()).await.unwrap().status(), 404);
        assert_eq!(get("TELL_KEY/more".into()).await.unwrap().status(), 404);

        assert_eq!(get("ASK_KEY".into()).await.unwrap().status(), 403, "Ask me waits for the user's leave");
        vault.grant(&holder, "ASK_KEY", Lasts::Turn);
        assert_eq!(get("ASK_KEY".into()).await.unwrap().text().await.unwrap(), "made-up-ask-1");
        vault.turn_over(holder.card);
        assert_eq!(get("ASK_KEY".into()).await.unwrap().status(), 403, "Allow ended with the turn");

        let echoed: Value = client
            .post(format!("{base}/PROXY_KEY/chat/completions?model=x"))
            .header("authorization", "Bearer unimatrix")
            .header("x-api-key", "unimatrix")
            .body("hello")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(echoed["path"], "/base/chat/completions");
        assert_eq!(echoed["query"], "model=x");
        assert_eq!(echoed["authorization"], "Bearer made-up-proxy-1", "the agent's placeholder is replaced");
        assert_eq!(echoed["x-api-key"], false);
        assert_eq!(echoed["body"], "hello");
        let away = get("PROXY_KEY/away".into()).await.unwrap();
        assert_eq!(away.status(), 302, "a redirect goes back to the agent, not on with the key");
        // Sent as written: an HTTP client would take the dots out itself. `%25` is a `%` once the address has read it, and
        // `/base-old` only starts like `/base`.
        for path in ["%2E%2E/escape", "%2e%2e/admin", ".%2e/admin", "%252e%252e/admin", ".%252e/admin", "../base-old"] {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", vault.port())).await.unwrap();
            let request = [&format!("GET /{token}/PROXY_KEY/{path} HTTP/1.1"), &format!("Host: 127.0.0.1:{}", vault.port()), "Connection: close", "", ""].join("\r\n");
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut answer = String::new();
            stream.read_to_string(&mut answer).await.unwrap();
            assert!(answer.starts_with("HTTP/1.1 400"), "{path} may not leave the address: {answer}");
        }

        // The first part arrives while the service still holds the second.
        let mut streamed = get("PROXY_KEY/stream".into()).await.unwrap();
        let first = tokio::time::timeout(Duration::from_secs(5), streamed.chunk()).await.expect("the first part came on its own").unwrap().unwrap();
        assert_eq!(&first[..], b"one ");
        second.send(true).unwrap();
        assert_eq!(&streamed.chunk().await.unwrap().unwrap()[..], b"two");
        let used = engine.secrets().unwrap();
        assert!(used.iter().all(|secret| secret.name == "ASK_KEY" || secret.used_at.is_some()), "each use is noted for the window");
    }

    /// Add to Claude Code and Add to Codex, pressed twice each, with the real CLIs writing into
    /// settings folders made for the test, never the user's own.
    #[test]
    #[ignore = "runs the real claude and codex programs"]
    fn live_add_to_claude_code_and_codex() {
        let (claude_home, codex_home, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::env::set_var("CLAUDE_CONFIG_DIR", claude_home.path());
        std::env::set_var("CODEX_HOME", codex_home.path());
        let engine = Engine::open(data.path()).unwrap();
        assert!(!engine.vault_added(Harness::Claude) && !engine.vault_added(Harness::Codex));
        for _ in 0..2 {
            engine.add_vault_to(Harness::Claude).unwrap();
            engine.add_vault_to(Harness::Codex).unwrap();
        }
        assert!(engine.vault_added(Harness::Claude) && engine.vault_added(Harness::Codex));
        let claude: Value = serde_json::from_str(&std::fs::read_to_string(claude_home.path().join(".claude.json")).unwrap()).unwrap();
        println!("Claude Code has {}", claude["mcpServers"]);
        assert_eq!(claude["mcpServers"][SERVER]["url"], engine.vault.mcp_url());
        assert_eq!(claude["mcpServers"][SERVER]["type"], "http");
        let codex = std::fs::read_to_string(codex_home.path().join("config.toml")).unwrap();
        println!("Codex has:\n{codex}");
        assert!(codex.contains("[mcp_servers.unimatrix]") && codex.contains(&engine.vault.mcp_url()), "{codex}");
        assert_eq!(codex.matches("tool_timeout_sec = 3600").count(), 1, "{codex}");
    }

    /// Add to Gemini, pressed twice, with the real `agy` writing into a home folder made for the test.
    #[test]
    #[ignore = "runs the real agy program"]
    fn live_add_to_gemini() {
        let (home, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::env::set_var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }, home.path());
        let engine = Engine::open(data.path()).unwrap();
        for _ in 0..2 {
            engine.add_vault_to(Harness::Agy).unwrap();
        }
        assert!(engine.vault_added(Harness::Agy));
        let config: Value = serde_json::from_str(&std::fs::read_to_string(home.path().join(".gemini/config/mcp_config.json")).unwrap()).unwrap();
        println!("Gemini has {config}");
        assert_eq!(config["mcpServers"][SERVER]["serverUrl"], engine.vault.mcp_url());
        assert_eq!(config["mcpServers"][SERVER]["timeoutSeconds"], 3600);
    }

    #[test]
    fn gemini_takes_its_flags_before_the_name_and_gives_the_server_an_hour_once() {
        let (remove, add) = add_arguments(Harness::Agy, "http://127.0.0.1:1/mcp/t");
        assert_eq!(remove, ["mcp", "remove", "unimatrix"]);
        assert_eq!(add, ["mcp", "add", "--type", "http", "unimatrix", "http://127.0.0.1:1/mcp/t"]);
        let config = r#"{"mcpServers":{"other":{"serverUrl":"y"},"unimatrix":{"disabled":false,"serverUrl":"http://127.0.0.1:1/mcp/t"}}}"#;
        let changed = with_agy_timeout(config).unwrap();
        let read: Value = serde_json::from_str(&changed).unwrap();
        assert_eq!(read["mcpServers"]["unimatrix"]["timeoutSeconds"], 3600);
        assert_eq!(read["mcpServers"]["other"]["serverUrl"], "y", "the user's other servers are kept");
        assert_eq!(with_agy_timeout(&changed), None, "once");
        assert_eq!(with_agy_timeout(r#"{"mcpServers":{}}"#), None);
        assert_eq!(with_agy_timeout("not json"), None);
    }

    /// A Gemini conversation's own server: what it lists, and its calls answered by the conversation.
    #[tokio::test]
    async fn a_conversation_s_own_server_hands_its_calls_to_the_conversation() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path()).unwrap();
        tokio::spawn(engine.clone().serve_vault());
        let vault = engine.vault.clone();
        let token = vault.open_conversation(Uuid::new_v4(), Uuid::new_v4());
        let (calls, mut called) = tokio::sync::mpsc::unbounded_channel::<ToolCall>();
        vault.serve_tools(&token, vec![json!({ "name": "say", "description": "Say it.", "inputSchema": {} })], calls);
        tokio::spawn(async move {
            while let Some(call) = called.recv().await {
                let _ = call.answer.send((call.name == "say", format!("{} {}", call.name, call.arguments["text"].as_str().unwrap_or_default())));
            }
        });
        let client = reqwest::Client::new();
        let post = |token: String, body: Value| client.post(format!("http://127.0.0.1:{}/mcp/{token}", vault.port())).json(&body).send();
        let listed: Value = post(token.clone(), json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).await.unwrap().json().await.unwrap();
        assert_eq!(listed["result"]["tools"][0]["name"], "say");
        let said: Value = post(token.clone(), json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "say", "arguments": { "text": "hi" } } })).await.unwrap().json().await.unwrap();
        assert_eq!(said["result"]["content"][0]["text"], "say hi");
        assert_eq!(said["result"]["isError"], false);
        let other: Value = post(token.clone(), json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "nope", "arguments": {} } })).await.unwrap().json().await.unwrap();
        assert_eq!(other["result"]["isError"], true);
        let discover: Value = post(token.clone(), json!({ "jsonrpc": "2.0", "id": 4, "method": "server/discover" })).await.unwrap().json().await.unwrap();
        assert_eq!(discover["error"]["code"], -32601, "a newer handshake is turned down, so the client falls back to initialize");
        assert_eq!(post("nobody".into(), json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/list" })).await.unwrap().status(), 404);
        vault.close_conversation(&token);
        assert_eq!(post(token, json!({ "jsonrpc": "2.0", "id": 6, "method": "tools/list" })).await.unwrap().status(), 404, "gone with its conversation");
    }

    #[test]
    fn codex_gives_the_server_an_hour_once() {
        let config = "model = \"x\"\n\n[mcp_servers.unimatrix]\nurl = \"http://127.0.0.1:1/mcp/t\"\n\n[mcp_servers.other]\nurl = \"y\"\n";
        let changed = with_tool_timeout(config).unwrap();
        assert!(changed.contains("[mcp_servers.unimatrix]\ntool_timeout_sec = 3600\nurl = "), "{changed}");
        assert_eq!(with_tool_timeout(&changed), None, "once");
        assert_eq!(with_tool_timeout("model = \"x\"\n"), None);
    }

    #[test]
    fn a_proxy_goes_out_over_https_or_stays_on_this_computer() {
        let (_dir, vault) = vault();
        assert!(vault.save(None, &secret("A_KEY", true, Some("http://example.com")), Some("v")).is_err());
        assert!(vault.save(None, &secret("A_KEY", true, Some("http://127.0.0.1:9/x")), Some("v")).is_ok());
        let bad_header = Secret { proxy: Some(SecretProxy { address: "https://x.test".into(), header: "Bad Header: x".into() }), ..secret("B_KEY", true, None) };
        assert!(vault.save(None, &bad_header, Some("v")).is_err());
        #[cfg(windows)]
        assert_eq!(comparable("D:\\Work\\Shop\\"), "d:/work/shop");
        assert_eq!(comparable("/home/me/shop/"), "/home/me/shop");
    }
}
