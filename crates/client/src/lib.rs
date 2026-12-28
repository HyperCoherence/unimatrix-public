//! UI-agnostic UniMatrix client core shared by the classic UniMatrix App and
//! sibling clients such as Playful.
//!
//! Owns the client's signing & sealing keys, Task Hub registration, mDNS LAN
//! discovery, sealed transport (`link`), short-code & QR pairing (`pairing`),
//! Rooms signing (`rooms`), image caching (`files`), recordings handed over while
//! the user talks and turned into text after the stop (`recording`), voice Opus
//! codecs, and live coworker presence helpers.

use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use unimatrix_protocol::{
    device_name, hub_address, model_refused, Answers, AppIdentity, AppMachines, AppRegisterRequest, InstructionKind, PairingClaimRequest,
    PairingClaimResponse, PairingCode, Permit, Schedule, ScheduleApproval, SealingKey, SignedInstruction, Target,
};
use uuid::Uuid;

pub mod alerts;
pub mod files;
pub mod link;
pub mod pairing;
mod recording;
pub mod rooms;
pub mod secrets;

/// A machine's whole activity, or None when the page should resume polling it.
#[derive(Clone, Debug, Serialize)]
pub struct MachineActivity {
    pub machine_id: Uuid,
    pub items: Option<Vec<Value>>,
}

use link::{Access, Hub, Link, PairedMachine, HUB_OFF, UNKNOWN_DEVICE};
use secrets::{SecretStore, FORMER_KEYS, HUB_TOKEN, SEALING_KEY};

pub type CommandResult<T> = Result<T, String>;

/// Claude Code's model when the user has picked none. Codex then uses its own default.
pub const DEFAULT_CLAUDE_MODEL: &str = "opus";
/// The Task Hub a client uses until another is entered.
pub const DEFAULT_HUB: &str = "https://unimatrix-eu.identivero.com";
/// How long registering with the Task Hub may take, and how long after it failed it is tried again.
const REGISTER_WAIT: Duration = Duration::from_secs(15);
const REGISTER_AGAIN_AFTER: Duration = Duration::from_secs(30);
/// What a client says of a Task Hub from before, which has accounts and does not take an App's key.
pub const OLD_HUB: &str = "This Task Hub needs updating before this App can use it. Machines on this computer or Wi-Fi still work.";
/// The longest name kept, so it fits before a message and in a room's list of members.
pub const NAME_CHARS: usize = 40;
/// The rate voice recordings use.
pub const RECORDING_RATE: u32 = 16_000;
/// What a machine from before answers a packed recording: it reads only `audio`, and finds nothing there.
const PACKED_UNREAD: &str = "That recording is too short.";

pub fn now() -> i64 {
    unimatrix_protocol::unix_now()
}

/// Configuration identifying a client application (classic UniMatrix App, Playful, etc.).
#[derive(Clone, Debug)]
pub struct ClientConfig {
    /// OS keyring service name (e.g. `"UniMatrix App"` or `"Playful"`).
    pub keyring_service: String,
    /// Optional environment variable name that overrides the data folder and namespaces secrets.
    pub env_data_dir: Option<String>,
    /// Default Task Hub URL when none is configured.
    pub default_hub: String,
}

impl ClientConfig {
    pub fn unimatrix_app() -> Self {
        Self {
            keyring_service: "UniMatrix App".to_string(),
            env_data_dir: Some("UNIMATRIX_APP_DATA".to_string()),
            default_hub: DEFAULT_HUB.to_string(),
        }
    }

    pub fn new(keyring_service: impl Into<String>) -> Self {
        Self {
            keyring_service: keyring_service.into(),
            env_data_dir: None,
            default_hub: DEFAULT_HUB.to_string(),
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Session {
    /// The Task Hub this client uses. None for the default hosted one.
    pub hub_url: Option<String>,
    /// The token this client calls the Task Hub with, kept in the secret store.
    #[serde(default, skip_serializing)]
    pub token: Option<String>,
    #[serde(default)]
    pub registered: bool,
    /// The ID the Task Hub gave `token` to. A token given to another ID is no good to this client, whose
    /// machines know it by `app_id`, so it registers again.
    #[serde(default)]
    pub registered_as: Option<Uuid>,
    /// What agents call the user.
    pub name: Option<String>,
    pub app_id: Option<Uuid>,
    /// Switched off by the user: reach only machines on this computer or network.
    #[serde(default)]
    pub hub_off: bool,
    /// The model the user picked for each agent program, by its name ("claude", "codex", "agy").
    #[serde(default)]
    pub models: HashMap<String, String>,
    /// The reasoning effort level picked for each agent program ("claude", "codex", "agy").
    #[serde(default)]
    pub efforts: HashMap<String, String>,
}

impl Session {
    /// The token this client calls the Task Hub with, when the Task Hub gave it to this client's ID.
    pub fn hub_token(&self) -> Option<&str> {
        self.token.as_deref().filter(|_| self.registered && self.registered_as.is_some() && self.registered_as == self.app_id)
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct SessionInfo {
    pub hub_url: String,
    pub task_hub: bool,
    pub direct: bool,
    pub app_id: Option<Uuid>,
    pub paired: Vec<Uuid>,
    pub mobile: bool,
    pub version: String,
    pub models: HashMap<String, String>,
    pub efforts: HashMap<String, String>,
    pub name: String,
}

/// Prompt details handed to a platform confirmation hook (such as mobile biometrics)
/// right before signing an action that can modify files or widen access.
#[derive(Clone, Debug)]
pub struct ConfirmPrompt {
    pub action: String,
    pub place: String,
}

pub struct ClientCore {
    pub session: Mutex<Session>,
    pub key: SigningKey,
    pub path: PathBuf,
    pub http: reqwest::Client,
    pub link: Link,
    pub named: AtomicBool,
    pub registering: tokio::sync::Mutex<()>,
    pub unregistered: Mutex<Option<(std::time::Instant, String)>>,
    register_wait_until: Mutex<Option<std::time::Instant>>,
    pub code: Mutex<Option<pairing::Shown>>,
    /// The recording under way, with the number its page gave it.
    recording: Mutex<Option<(u32, recording::Recording)>>,
    pub files: files::Files,
    pub secrets: SecretStore,
    pub default_hub: String,
}

impl ClientCore {
    /// Renew the page's interest, or end its Direct watches and Task Hub leases.
    pub fn watch_activity(&self, on: bool) {
        self.link.watch_activity(on);
    }

    pub async fn listen_activity<F>(self: Arc<Self>, on_activity: F)
    where
        F: Fn(MachineActivity) + Send + Sync + 'static,
    {
        self.link.listen_activity(|| self.local_access(), on_activity).await;
    }

    /// Opens a client data directory, creating or loading keys, session, paired machines and cache.
    pub fn open(dir: &Path, config: ClientConfig) -> CommandResult<Self> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        // The keys are in it. On Android the system keeps an App's folder private itself.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        secrets::keep_private(dir, secrets::OWN_FOLDER);
        let secrets = SecretStore::new(config.keyring_service, config.env_data_dir);
        let path = dir.join("session.json");
        let mut session: Session = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let token_was_in_file = session.token.is_some();
        if !token_was_in_file {
            session.token = secrets.read(dir, HUB_TOKEN)?;
        }
        let key = secrets.load_or_create_signing_key(dir)?;
        for former in FORMER_KEYS {
            let _ = secrets.delete(dir, former);
        }
        let sealing = match secrets.read(dir, SEALING_KEY)? {
            Some(text) => SealingKey::from_hex(&text).ok_or("the sealing key is damaged")?,
            None => {
                let sealing = SealingKey::generate();
                secrets.write(dir, SEALING_KEY, &sealing.to_hex())?;
                sealing
            }
        };
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(200))
            .build()
            .map_err(|e| e.to_string())?;
        let core = Self {
            session: Mutex::new(session),
            link: Link::open(dir, http.clone(), key.clone(), sealing),
            key,
            path,
            http,
            named: AtomicBool::new(false),
            registering: tokio::sync::Mutex::default(),
            unregistered: Mutex::default(),
            register_wait_until: Mutex::default(),
            code: Mutex::default(),
            recording: Mutex::default(),
            files: files::Files::open(dir),
            secrets,
            default_hub: config.default_hub,
        };
        let signed_in = drop_sign_in(&mut core.session.lock().expect("session lock"));
        if token_was_in_file || signed_in {
            core.save(core.snapshot())?;
        }
        Ok(core)
    }

    pub fn data_dir(&self) -> PathBuf {
        self.path.parent().map(PathBuf::from).unwrap_or_default()
    }

    pub fn snapshot(&self) -> Session {
        self.session.lock().expect("session lock").clone()
    }

    /// Puts `session` in place of the one held, and writes it with its token.
    pub fn save(&self, session: Session) -> CommandResult<()> {
        let mut held = self.session.lock().expect("session lock");
        self.write(&session, true)?;
        *held = session;
        Ok(())
    }

    /// Changes the session and writes it, holding it all the while, so tasks that change it at the
    /// same moment each build on the other's change instead of writing over it.
    pub fn update<T>(&self, change: impl FnOnce(&mut Session) -> T) -> CommandResult<T> {
        let mut held = self.session.lock().expect("session lock");
        let mut session = held.clone();
        let changed = change(&mut session);
        self.write(&session, session.token != held.token)?;
        *held = session;
        Ok(changed)
    }

    fn write(&self, session: &Session, with_token: bool) -> CommandResult<()> {
        let dir = self.data_dir();
        if with_token {
            match &session.token {
                Some(token) => self.secrets.write(&dir, HUB_TOKEN, token)?,
                None => self.secrets.delete(&dir, HUB_TOKEN)?,
            }
        }
        let text = serde_json::to_string_pretty(session).map_err(|e| e.to_string())?;
        std::fs::write(&self.path, text).map_err(|e| e.to_string())
    }

    /// This client's ID, made on its first run. The tasks it starts with all ask at once, and get one.
    pub fn app_id(&self) -> CommandResult<Uuid> {
        if let Some(id) = self.snapshot().app_id {
            return Ok(id);
        }
        self.update(|session| *session.app_id.get_or_insert_with(Uuid::new_v4))
    }

    pub fn local_access(&self) -> Option<Access> {
        let session = self.snapshot();
        let app_id = session.app_id?;
        let hub = match (session.hub_off, session.hub_token().map(str::to_string)) {
            (false, Some(token)) => Some(Hub { url: session.hub_url.unwrap_or_else(|| self.default_hub.clone()), token }),
            _ => None,
        };
        Some(Access { app_id, hub })
    }

    pub async fn reach(&self) -> CommandResult<Access> {
        let app_id = self.app_id()?;
        Ok(Access { app_id, hub: self.hub().await.unwrap_or(None) })
    }

    pub async fn hub(&self) -> CommandResult<Option<Hub>> {
        let app_id = self.app_id()?;
        let session = self.snapshot();
        if session.hub_off {
            return Ok(None);
        }
        let token = session.hub_token().map(str::to_string);
        let url = session.hub_url.unwrap_or_else(|| self.default_hub.clone());
        let token = match token {
            Some(token) => token,
            None => {
                let wait_until = *self.register_wait_until.lock().expect("register_wait_until lock");
                let unregistered = self.unregistered.lock().expect("unregistered lock").clone();
                let waiting = unregistered.as_ref().is_some_and(|(at, _)| at.elapsed() < REGISTER_AGAIN_AFTER)
                    || wait_until.is_some_and(|until| std::time::Instant::now() < until);
                if waiting {
                    let reason = unregistered
                        .map(|(_, reason)| reason)
                        .unwrap_or_else(|| "Too many requests. Try again in a moment.".to_string());
                    return Err(reason);
                }
                match self.register(&url, app_id).await {
                    Ok(token) => token,
                    Err(reason) => {
                        *self.unregistered.lock().expect("unregistered lock") = Some((std::time::Instant::now(), reason.clone()));
                        return Err(reason);
                    }
                }
            }
        };
        let mut hub = Hub { url, token };
        if !self.named.swap(true, Ordering::SeqCst) {
            match self.tell_machines(&hub, app_id).await {
                Ok(()) => {}
                // The token was given to another ID, which the machines do not know, or the Task
                // Hub no longer knows this token (for instance after pruning): register again
                // right away so the caller gets a working token on its first try.
                Err(reason) if reason == unimatrix_protocol::TOKEN_OF_ANOTHER_APP || reason == UNKNOWN_DEVICE => {
                    self.forget_token();
                    hub.token = match self.register(&hub.url, app_id).await {
                        Ok(token) => token,
                        Err(reason) => {
                            self.named.store(false, Ordering::SeqCst);
                            *self.unregistered.lock().expect("unregistered lock") = Some((std::time::Instant::now(), reason.clone()));
                            return Err(reason);
                        }
                    };
                    let told = self.tell_machines(&hub, app_id).await.is_ok();
                    self.named.store(told, Ordering::SeqCst);
                }
                Err(_) => {
                    self.named.store(false, Ordering::SeqCst);
                }
            }
        }
        Ok(Some(hub))
    }

    /// Tells the Task Hub which machines this client paired with, naming the ID it is known by to them.
    async fn tell_machines(&self, hub: &Hub, app_id: Uuid) -> CommandResult<()> {
        let machines = AppMachines { machines: self.link.machines().into_iter().map(|machine| machine.id).collect() };
        let body = serde_json::to_value(machines).map_err(|e| e.to_string())?;
        self.request_at(&hub.url, Some(&hub.token), Some(app_id), "PUT", "/v1/app/machines", Some(body)).await.map(|_| ())
    }

    async fn register(&self, url: &str, app_id: Uuid) -> CommandResult<String> {
        let _one_at_a_time = self.registering.lock().await;
        let session = self.snapshot();
        let here = session.hub_url.as_deref().unwrap_or(&self.default_hub) == url;
        if let Some(token) = session.hub_token().filter(|_| here && session.app_id == Some(app_id)) {
            return Ok(token.to_string());
        }
        let request = serde_json::to_value(AppRegisterRequest::signed(&self.key, app_id, now())).map_err(|e| e.to_string())?;
        let asked = tokio::time::timeout(
            REGISTER_WAIT,
            self.request_with_status(url, None, None, "POST", "/v1/app/register", Some(request)),
        )
        .await;
        let reply = match asked {
            Ok((Ok(reply), _, _)) => reply,
            Ok((Err(reason), status, retry)) => {
                if matches!(
                    status,
                    Some(reqwest::StatusCode::TOO_MANY_REQUESTS | reqwest::StatusCode::SERVICE_UNAVAILABLE)
                ) {
                    let wait = retry
                        .unwrap_or(REGISTER_AGAIN_AFTER)
                        .max(REGISTER_AGAIN_AFTER)
                        .min(Duration::from_secs(300));
                    *self.register_wait_until.lock().expect("register_wait_until lock") = Some(std::time::Instant::now() + wait);
                }
                if status == Some(reqwest::StatusCode::NOT_FOUND) || reason.contains("404") {
                    return Err(OLD_HUB.to_string());
                }
                return Err(reason);
            }
            Err(_) => return Err(link::HUB_UNREACHABLE.to_string()),
        };
        let token = reply["token"].as_str().ok_or("The Task Hub sent an unreadable reply.")?.to_string();
        // Kept only beside the ID it was given to.
        let kept = self.update(|session| {
            let ours = session.app_id == Some(app_id);
            if ours {
                session.token = Some(token.clone());
                session.registered = true;
                session.registered_as = Some(app_id);
            }
            ours
        })?;
        if !kept {
            return Err("This App's ID changed while it registered with the Task Hub.".to_string());
        }
        self.named.store(false, Ordering::SeqCst);
        *self.unregistered.lock().expect("unregistered lock") = None;
        *self.register_wait_until.lock().expect("register_wait_until lock") = None;
        Ok(token)
    }

    pub fn forget_token(&self) {
        let _ = self.update(|session| {
            session.token = None;
            session.registered = false;
            session.registered_as = None;
        });
        *self.unregistered.lock().expect("unregistered lock") = None;
        *self.register_wait_until.lock().expect("register_wait_until lock") = None;
    }

    pub async fn name_machines(&self) {
        self.named.store(false, Ordering::SeqCst);
        let _ = self.reach().await;
    }

    pub async fn call(&self, method: &str, path: &str, body: Option<Value>) -> CommandResult<Value> {
        for _ in 0..2 {
            let hub = self.hub().await?.ok_or(HUB_OFF)?;
            match self.call_at(&hub.url, Some(&hub.token), method, path, body.clone()).await {
                Err(reason) if reason == UNKNOWN_DEVICE => self.forget_token(),
                answer => return answer,
            }
        }
        Err(UNKNOWN_DEVICE.to_string())
    }

    pub async fn cards(&self, method: &str, path: &str, body: Option<Value>) -> CommandResult<Value> {
        match self.link.call(&self.reach().await?, method, path, body.clone()).await {
            Err(reason) if reason == UNKNOWN_DEVICE => {
                self.forget_token();
                self.link.call(&self.reach().await?, method, path, body).await
            }
            answer => answer,
        }
    }

    pub async fn call_at(
        &self,
        hub: &str,
        token: Option<&str>,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> CommandResult<Value> {
        self.request_at(hub, token, None, method, path, body).await
    }

    async fn request_at(
        &self,
        hub: &str,
        token: Option<&str>,
        app_id: Option<Uuid>,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> CommandResult<Value> {
        self.request_with_status(hub, token, app_id, method, path, body).await.0
    }

    async fn request_with_status(
        &self,
        hub: &str,
        token: Option<&str>,
        app_id: Option<Uuid>,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (CommandResult<Value>, Option<reqwest::StatusCode>, Option<Duration>) {
        let method = match reqwest::Method::from_bytes(method.as_bytes()) {
            Ok(method) => method,
            Err(e) => return (Err(e.to_string()), None, None),
        };
        let mut request = self.http.request(method, format!("{hub}{path}"));
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        if let Some(app_id) = app_id {
            request = request.header(unimatrix_protocol::APP_HEADER, app_id.to_string());
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = match request.send().await {
            Ok(response) => response,
            Err(_) => return (Err(link::HUB_UNREACHABLE.to_string()), None, None),
        };
        let status = response.status();
        let retry = link::retry_after(response.headers());
        if status == reqwest::StatusCode::UNAUTHORIZED && token.is_some() {
            return (Err(UNKNOWN_DEVICE.to_string()), Some(status), retry);
        }
        let value: Value = response.json().await.unwrap_or(Value::Null);
        let result = if status.is_success() {
            Ok(value)
        } else {
            Err(value["error"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| format!("The Task Hub returned {status}.")))
        };
        (result, Some(status), retry)
    }

    pub fn session_info(&self, mobile: bool) -> SessionInfo {
        let session = self.snapshot();
        let name = person(&session).unwrap_or_default();
        SessionInfo {
            name,
            task_hub: !session.hub_off,
            direct: !cfg!(target_os = "ios"),
            hub_url: session.hub_url.unwrap_or_else(|| self.default_hub.clone()),
            app_id: session.app_id,
            paired: self.link.machines().into_iter().map(|machine| machine.id).collect(),
            mobile,
            version: unimatrix_version::version(),
            models: session.models,
            efforts: session.efforts,
        }
    }

    pub fn set_name(&self, name: String) -> CommandResult<String> {
        let name = tidy_name(&name);
        if name.is_empty() {
            return Err("Type your name first.".to_string());
        }
        self.update(|session| session.name = Some(name.clone()))?;
        Ok(name)
    }

    pub fn set_model(&self, harness: String, model: String) -> CommandResult<()> {
        if unimatrix_protocol::Harness::parse(&harness).is_none() {
            return Err("unknown agent".to_string());
        }
        if model_refused(&model) {
            return Err("Haiku and models like it do not work on projects.".to_string());
        }
        self.update(|session| {
            if model.is_empty() {
                session.models.remove(&harness);
            } else {
                session.models.insert(harness, model);
            }
        })
    }

    pub fn set_effort(&self, harness: String, effort: String) -> CommandResult<()> {
        if unimatrix_protocol::Harness::parse(&harness).is_none() {
            return Err("unknown agent".to_string());
        }
        let clean = if effort.trim().is_empty() {
            None
        } else {
            Some(unimatrix_protocol::effort_clean(&effort).ok_or_else(|| "unknown reasoning effort".to_string())?.to_string())
        };
        self.update(|session| match clean {
            Some(level) => {
                session.efforts.insert(harness, level);
            }
            None => {
                session.efforts.remove(&harness);
            }
        })
    }

    pub async fn set_task_hub(&self, on: bool) -> CommandResult<()> {
        if !on && !self.snapshot().hub_off && self.local_access().is_some_and(|access| access.hub.is_some()) {
            let _ = self.call("DELETE", "/v1/push", None).await;
        }
        self.update(|session| {
            session.hub_off = !on;
            session.app_id.get_or_insert_with(Uuid::new_v4);
        })?;
        self.named.store(false, Ordering::SeqCst);
        Ok(())
    }

    pub async fn set_hub_url(&self, url: String) -> CommandResult<()> {
        let url = hub_address(&url).map_err(|reason| format!("{reason}."))?;
        if self.snapshot().hub_url.as_deref().unwrap_or(&self.default_hub) == url {
            return Ok(());
        }
        if self.local_access().is_some_and(|access| access.hub.is_some()) {
            let _ = self.call("DELETE", "/v1/push", None).await;
        }
        self.update(|session| {
            session.hub_url = Some(url);
            session.token = None;
            session.registered = false;
            session.registered_as = None;
        })?;
        self.link.clear();
        self.named.store(false, Ordering::SeqCst);
        *self.unregistered.lock().expect("unregistered lock") = None;
        *self.register_wait_until.lock().expect("register_wait_until lock") = None;
        Ok(())
    }

    pub async fn api(&self, method: String, path: String, body: Option<Value>) -> CommandResult<Value> {
        if !path.starts_with("/v1/")
            || ["/instructions", "/voice/", "/access", "/harness", "/director", "/next-lock"].iter().any(|kept| path.contains(kept))
            || path.ends_with("/schedule")
            || path.ends_with("/approve")
        {
            return Err("that request is not allowed from the page".to_string());
        }
        if path.starts_with("/v1/rooms") && method != "GET" {
            return Err("that request is not allowed from the page".to_string());
        }
        if path.starts_with("/v1/people") && method != "GET" {
            return Err("that request is not allowed from the page".to_string());
        }
        if path == "/v1/machines" && method == "GET" {
            return self.machines().await;
        }
        if let Some(removed) = path.strip_prefix("/v1/machines/").filter(|_| method == "DELETE") {
            let id: Uuid = removed.parse().map_err(|_| "no such machine".to_string())?;
            self.link.forget(id)?;
            self.name_machines().await;
            return Ok(Value::Null);
        }
        if path == "/v1/version" {
            let session = self.snapshot();
            if session.hub_off {
                return Err(HUB_OFF.to_string());
            }
            return self.call_at(session.hub_url.as_deref().unwrap_or(&self.default_hub), None, "GET", &path, None).await;
        }
        self.cards(&method, &path, body).await
    }

    /// The machines this client paired with: the Task Hub's list, with this client's own word on which of them
    /// answer it. One the Task Hub does not list, or counts off while nothing was heard from it lately, is asked
    /// directly first.
    pub async fn machines(&self) -> CommandResult<Value> {
        let mut listed = match self.call("GET", "/v1/machines", None).await {
            Ok(Value::Array(listed)) => {
                self.link.hub_listed(&listed);
                listed
            }
            _ => Vec::new(),
        };
        let app_id = self.snapshot().app_id;
        let before = now();
        // Each machine to ask, and whether the Task Hub lists it.
        let mut asked: Vec<(PairedMachine, bool)> = Vec::new();
        for machine in self.link.machines() {
            let id = machine.id.to_string();
            match listed.iter().find(|known| known["id"].as_str() == Some(id.as_str())) {
                None => asked.push((machine, false)),
                Some(known) if known["online"] != true && !self.link.heard_lately(machine.id, before) => asked.push((machine, true)),
                Some(_) => {}
            }
        }
        let abouts = match &self.local_access() {
            Some(access) => futures_util::future::join_all(asked.iter().map(|(machine, _)| self.link.about_directly(access, machine))).await,
            None => vec![None; asked.len()],
        };
        for ((machine, on_hub), about) in asked.into_iter().zip(abouts) {
            if on_hub {
                continue;
            }
            let said = |key: &str| about.as_ref().and_then(|about| about[key].as_str()).unwrap_or_default().to_string();
            listed.push(serde_json::json!({
                "id": machine.id,
                "name": machine.name,
                // Until this client's own word is added below.
                "online": false,
                "last_seen": self.link.last_heard(machine.id),
                // As the Task Hub lists a machine that does not name this App.
                "linked_apps": app_id.filter(|_| !self.link.refuses_this_app(machine.id)).into_iter().collect::<Vec<_>>(),
                "version": said("version"),
                "os": said("os"),
            }));
        }
        self.link.add_own_word(&mut listed, app_id, now());
        let listed = Value::Array(listed);
        self.link.keep_listed(&listed);
        Ok(listed)
    }

    pub fn kept(&self) -> Option<Value> {
        self.link.kept()
    }

    pub async fn file_get(
        &self,
        card: String,
        id: String,
        which: String,
        about: Option<files::About>,
        off: Option<String>,
    ) -> CommandResult<files::Shown> {
        let (Ok(card), Ok(id)) = (card.parse::<Uuid>(), id.parse::<Uuid>()) else {
            return Err("no such image".to_string());
        };
        let which = files::Which::parse(&which).ok_or("no such copy of an image")?;
        if let Some(name) = off.filter(|name| !self.link.answered_lately(name)) {
            return self.files.get(&files::Off(name), card, id, which, about).await;
        }
        let access = self.reach().await?;
        self.files.get(&files::Machines { link: &self.link, access }, card, id, which, about).await
    }

    /// A text file sent with a message or a post, as `{name, data}` with its text in base64: from the conversation's
    /// machine, or by a room's id from the first of the room's machines that has it. This device keeps no copy of it.
    pub async fn sent_file(&self, card: Uuid, id: Uuid) -> CommandResult<Value> {
        let machines = files::Machines { link: &self.link, access: self.reach().await? };
        match files::Source::fetch(&machines, card, format!("/v1/cards/{card}/files/{id}")).await {
            files::Fetched::Found(file) => Ok(file),
            files::Fetched::Missing => Err("That file is no longer on its machine.".to_string()),
            files::Fetched::Silent(why) => Err(why),
        }
    }

    pub async fn voice_note(&self, project_id: Uuid, audio: String) -> CommandResult<String> {
        let path = format!("/v1/projects/{project_id}/voice/transcribe");
        let heard = self.heard(&project_id.to_string(), &path, audio).await?;
        heard["text"].as_str().map(str::to_string).ok_or_else(|| "Nothing was heard in that recording.".to_string())
    }

    pub async fn voice_transcribe(&self, card_id: Uuid, audio: String) -> CommandResult<String> {
        let path = format!("/v1/cards/{card_id}/voice/transcribe");
        let heard = self.heard(&card_id.to_string(), &path, audio).await?;
        Ok(heard["text"].as_str().unwrap_or_default().to_string())
    }

    async fn heard(&self, named: &str, path: &str, audio: String) -> CommandResult<Value> {
        let packed = if self.link.takes_packed(named) {
            let samples = audio.clone();
            tokio::task::spawn_blocking(move || packed_recording(&samples)).await.ok().flatten()
        } else {
            None
        };
        let (answer, samples_only) = send_recording(packed, audio, |body| self.cards("POST", path, Some(body))).await;
        if samples_only {
            self.link.sends_samples_to(named);
        }
        answer
    }

    /// The built-in and custom voices offered by each paired machine (each row carries its
    /// `machine_id`). Older Bridge Services that do not serve `/v1/voices` are ignored cleanly.
    pub async fn voices(&self) -> CommandResult<Value> {
        self.cards("GET", "/v1/voices", None).await
    }

    pub async fn voice_speak(&self, project_id: Uuid, text: String, voice: Option<String>) -> CommandResult<Value> {
        self.voice_speak_in(project_id, text, voice, None).await
    }

    pub async fn voice_speak_in(&self, project_id: Uuid, text: String, voice: Option<String>, lang: Option<String>) -> CommandResult<Value> {
        let mut body = serde_json::json!({ "text": text, "voice": voice, "codec": "opus" });
        if let Some(lang) = lang.filter(|code| !code.trim().is_empty()) {
            body["lang"] = serde_json::json!(lang);
        }
        let answer = self.cards("POST", &format!("/v1/projects/{project_id}/voice/speak"), Some(body)).await?;
        tokio::task::spawn_blocking(move || playable(answer)).await.map_err(|e| e.to_string())?
    }

    pub fn voice_moved(&self) -> bool {
        let Some(dir) = self.path.parent().map(|dir| dir.join("voice")) else { return false };
        if !dir.is_dir() {
            return false;
        }
        if let Err(error) = std::fs::remove_dir_all(&dir) {
            eprintln!("the App's old voice could not be deleted: {error}");
        }
        true
    }

    pub async fn pair_machine_with_nearby<F, Fut>(&self, code: String, allow_nearby: F) -> CommandResult<String>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = ()>,
    {
        let code = PairingCode::decode(&code).ok_or("That isn't a UniMatrix pairing code.")?;
        let session = self.snapshot();
        let app_id = self.app_id()?;
        let keys = self.link.keys();
        let identity = AppIdentity { device_name: device_name(), account_email: String::new() };
        let request = PairingClaimRequest {
            pairing_id: code.pairing_id(),
            app_id,
            mac: code.mac(app_id, &keys, &identity),
            identity,
            app_public_key: keys.signing,
            app_sealing_key: keys.sealing,
        };
        let reply: PairingClaimResponse = if session.hub_off {
            allow_nearby().await;
            self.link.pair_directly(&code, &request).await?
        } else {
            match self.call("POST", "/v1/pairing/claim", Some(serde_json::to_value(&request).map_err(|e| e.to_string())?)).await {
                Ok(reply) => serde_json::from_value(reply).map_err(|e| e.to_string())?,
                Err(reason) => {
                    allow_nearby().await;
                    self.link.pair_directly(&code, &request).await.map_err(|why| if why.contains(link::OTHER_KEYS) { why } else { reason })?
                }
            }
        };
        let machine = reply.keys();
        if !code.matches_machine(&machine) {
            return Err("The Task Hub returned a different machine than the one showing this code. Pairing stopped.".to_string());
        }
        self.link.remember(PairedMachine {
            id: reply.machine_id,
            name: reply.machine_name.clone(),
            signing: machine.signing,
            sealing: machine.sealing,
        })?;
        self.name_machines().await;
        Ok(reply.machine_name)
    }

    pub async fn send_instruction_with_confirm<F, Fut>(
        &self,
        card_id: Uuid,
        action: String,
        text: String,
        project_name: String,
        machine_name: String,
        confirm: F,
    ) -> CommandResult<Value>
    where
        F: FnOnce(ConfirmPrompt) -> Fut,
        Fut: Future<Output = CommandResult<()>>,
    {
        self.send_instruction_with_whiteboards(card_id, action, text, project_name, machine_name, Vec::new(), confirm).await
    }

    /// Sends an instruction as `send_instruction_with_confirm` does, a message also with the pictures and whiteboards
    /// kept on its machine that went with it, named by their SHA-256.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_instruction_with_whiteboards<F, Fut>(
        &self,
        card_id: Uuid,
        action: String,
        text: String,
        project_name: String,
        machine_name: String,
        attachments: Vec<String>,
        confirm: F,
    ) -> CommandResult<Value>
    where
        F: FnOnce(ConfirmPrompt) -> Fut,
        Fut: Future<Output = CommandResult<()>>,
    {
        self.send_instruction_for_part(card_id, action, text, project_name, machine_name, attachments, None, confirm).await
    }

    /// Sends an instruction as `send_instruction_with_whiteboards` does, answered with only the newest `last` messages of
    /// the conversation. A machine from before parts answers with all of them.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_instruction_for_part<F, Fut>(
        &self,
        card_id: Uuid,
        action: String,
        text: String,
        project_name: String,
        machine_name: String,
        attachments: Vec<String>,
        last: Option<u32>,
        confirm: F,
    ) -> CommandResult<Value>
    where
        F: FnOnce(ConfirmPrompt) -> Fut,
        Fut: Future<Output = CommandResult<()>>,
    {
        // A message may carry four pictures and a whiteboard kept on its machine, named by their SHA-256 and signed with it.
        if !attachments.is_empty() && (action != "message" || attachments.len() > 5 || !attachments.iter().all(|sha| sha.len() == 64 && sha.chars().all(|c| c.is_ascii_hexdigit()))) {
            return Err("That picture could not be sent.".to_string());
        }
        let kind = match action.as_str() {
            "message" if text.trim().is_empty() => return Err("Say something first.".to_string()),
            "message" => InstructionKind::Message,
            "proceed" => InstructionKind::Proceed,
            "answer" => {
                serde_json::from_str::<Answers>(&text).map_err(|_| "That answer could not be read.".to_string())?;
                InstructionKind::Answer
            }
            "permit" => InstructionKind::Permit,
            "cancel" => InstructionKind::Cancel,
            _ => return Err("unknown action".to_string()),
        };
        let allows = match kind {
            InstructionKind::Permit => serde_json::from_str::<Permit>(&text).map_err(|_| "That answer could not be read.".to_string())?.allow,
            InstructionKind::Proceed => true,
            _ => false,
        };
        let access = self.reach().await?;
        let app_id = access.app_id;
        let machine = self.link.machine_of_card(&access, card_id).await?;
        let card_path = format!("/v1/cards/{card_id}");
        // Only its card is needed, so no messages are asked for.
        let card_alone = serde_json::json!({ "after": i64::MAX });
        let (status, detail) = self.link.ask_ahead(&access, &machine, "GET", &card_path, Some(card_alone)).await?;
        if status != 200 {
            return Err(detail["error"].as_str().unwrap_or("That Card is not on its machine any more.").to_string());
        }
        let card = &detail["card"];
        if allows {
            let place = format!("{project_name} on {machine_name}");
            let place = match card["ask"]["secret"].as_str() {
                Some(secret) if kind == InstructionKind::Permit => format!("{secret} for {place}"),
                _ => place,
            };
            // Trusting a project's own start-up commands is told from allowing one step.
            let trusts = kind == InstructionKind::Permit && card["ask"]["id"].as_str().is_some_and(|id| id.starts_with("trust-"));
            let action = if trusts { "trust".to_string() } else { action };
            confirm(ConfirmPrompt { action, place }).await?;
        }
        let project_id: Uuid = card["project_id"]
            .as_str()
            .and_then(|value| value.parse().ok())
            .ok_or("the Card names no project")?;
        let machine_id = machine.id;
        let session_id = card["session_id"].as_str().map(str::to_string);
        let harness = card["harness"].as_str().unwrap_or_default();
        let snapshot = self.snapshot();
        let model = card["agent_model"].as_str().map(str::to_owned)
            .or_else(|| snapshot.models.get(harness).cloned())
            .or_else(|| card["bridge_model"].as_str().map(str::to_owned))
            .or_else(|| (harness == "claude").then(|| DEFAULT_CLAUDE_MODEL.to_string()));
        if model.as_deref().is_some_and(model_refused) {
            return Err("Haiku does not work on projects. Pick another model in Settings.".to_string());
        }
        let effort = if kind == InstructionKind::Cancel {
            None
        } else {
            let wanted = card["agent_effort"]
                .as_str()
                .and_then(unimatrix_protocol::effort_clean)
                .or_else(|| snapshot.efforts.get(harness).and_then(|s| unimatrix_protocol::effort_clean(s)))
                .map(str::to_string);
            match wanted {
                Some(level) if self.link.takes_effort(&access, &machine).await => Some(level),
                _ => None,
            }
        };
        let signed_text = if kind == InstructionKind::Cancel { "cancel".to_string() } else { text };
        let cancels = (kind == InstructionKind::Cancel)
            .then(|| card["current_instruction"].as_str().and_then(|id| id.parse().ok()))
            .flatten();
        let from = match person(&snapshot) {
            Some(name) if self.link.takes_names(&access, &machine).await => Some(name),
            _ => None,
        };
        let target = Target { machine_id, machine_name, project_id, project_name, card_id, session_id, model, effort, from };
        let mut signed = SignedInstruction::sign(&self.key, kind, app_id, target, cancels, None, signed_text);
        if !attachments.is_empty() {
            let mut instruction = signed.instruction;
            instruction.attachment_sha256 = attachments.iter().map(|sha| sha.to_ascii_lowercase()).collect();
            signed = SignedInstruction::seal(&self.key, instruction, signed.text);
        }
        let mut body = serde_json::to_value(signed).map_err(|e| e.to_string())?;
        if let Some(last) = last {
            body["last"] = last.into();
        }
        let (status, answer) = self.link.ask(&access, &machine, "POST", &format!("{card_path}/instructions"), Some(body)).await?;
        if status < 400 {
            Ok(answer)
        } else {
            Err(answer["error"].as_str().unwrap_or("The machine refused that.").to_string())
        }
    }

    pub async fn room_save(&self, room_id: Option<Uuid>, name: String, members: Vec<rooms::RoomSeat>, closed: bool) -> CommandResult<Value> {
        let access = self.reach().await?;
        let owner = person(&self.snapshot()).unwrap_or_else(|| "the person talking to you".to_string());
        rooms::save(&self.link, &self.key, &self.data_dir(), &access, owner, room_id, name, members, closed).await
    }

    pub async fn room_post(&self, room_id: Uuid, text: String, to: Vec<String>, transcribed: bool, stop: bool) -> CommandResult<Value> {
        let access = self.reach().await?;
        rooms::post(&self.link, &self.key, &self.data_dir(), &access, room_id, text, to, transcribed, stop).await
    }

    /// Posts in a room with up to four pictures, which every machine of the room that answers is sent first.
    pub async fn room_post_with_pictures(&self, room_id: Uuid, text: String, to: Vec<String>, transcribed: bool, pictures: Vec<rooms::NewPicture>) -> CommandResult<Value> {
        self.room_post_with_files(room_id, text, to, transcribed, pictures, Vec::new()).await
    }

    /// Posts in a room with up to four pictures and text files together, which every machine of the room that answers is
    /// sent first. The answer has the post's `id`, and `pictures` and `files` when it has any: the id of each picture and
    /// `{id, name}` of each file, one for each given, in that order.
    pub async fn room_post_with_files(
        &self,
        room_id: Uuid,
        text: String,
        to: Vec<String>,
        transcribed: bool,
        pictures: Vec<rooms::NewPicture>,
        files: Vec<rooms::NewFile>,
    ) -> CommandResult<Value> {
        let access = self.reach().await?;
        rooms::post_with_files(&self.link, &self.key, &self.data_dir(), &access, room_id, text, to, transcribed, pictures, files).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn set_access_with_confirm<F, Fut>(
        &self,
        project_id: Uuid,
        machine_id: Uuid,
        project_name: String,
        machine_name: String,
        access: String,
        confirm: F,
    ) -> CommandResult<()>
    where
        F: FnOnce(ConfirmPrompt) -> Fut,
        Fut: Future<Output = CommandResult<()>>,
    {
        match access.as_str() {
            "full_access" => confirm(ConfirmPrompt { action: "access".to_string(), place: format!("{project_name} on {machine_name}") }).await?,
            "edit_folder" => {}
            _ => return Err("unknown access".to_string()),
        }
        let reach = self.reach().await?;
        let machine = self.link.machine(machine_id).ok_or_else(|| format!("Pair with {machine_name} first."))?;
        let target = Target { machine_id, machine_name: machine_name.clone(), project_id, project_name, card_id: Uuid::nil(), session_id: None, model: None, effort: None, from: None };
        let signed = SignedInstruction::sign(&self.key, InstructionKind::Access, reach.app_id, target, None, None, access);
        let body = serde_json::to_value(signed).map_err(|e| e.to_string())?;
        let (status, answer) = self.link.ask(&reach, &machine, "POST", &format!("/v1/projects/{project_id}/access"), Some(body)).await?;
        match status {
            200..=399 => Ok(()),
            404 => Err(format!("Update the Bridge Service on {machine_name} to switch auto-approve here.")),
            _ => Err(answer["error"].as_str().unwrap_or("The machine refused that.").to_string()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn invite_person_with_confirm<F, Fut>(
        &self,
        machine_id: Uuid,
        machine_name: String,
        project_name: String,
        code: String,
        name: String,
        projects: HashMap<Uuid, String>,
        confirm: F,
    ) -> CommandResult<Value>
    where
        F: FnOnce(ConfirmPrompt) -> Fut,
        Fut: Future<Output = CommandResult<()>>,
    {
        if projects.is_empty() {
            return Err("Pick a project first.".to_string());
        }
        confirm(ConfirmPrompt { action: "invite".to_string(), place: format!("{project_name} on {machine_name}") }).await?;
        let reach = self.reach().await?;
        let machine = self.link.machine(machine_id).ok_or_else(|| format!("Pair with {machine_name} first."))?;
        let body = serde_json::json!({ "code": code, "name": name, "projects": projects });
        let (status, answer) = self.link.ask(&reach, &machine, "POST", "/v1/people", Some(body)).await?;
        match status {
            200..=399 => Ok(answer),
            404 => Err(format!("Update the Bridge Service on {machine_name} to invite people there.")),
            _ => Err(answer["error"].as_str().unwrap_or("The machine refused that.").to_string()),
        }
    }

    pub async fn people(&self, machine_id: Uuid, machine_name: String, pairing: bool) -> CommandResult<Value> {
        let reach = self.reach().await?;
        let machine = self.link.machine(machine_id).ok_or_else(|| format!("Pair with {machine_name} first."))?;
        let path = if pairing { "/v1/people/pairing" } else { "/v1/people" };
        let (status, answer) = self.link.ask(&reach, &machine, "GET", path, None).await?;
        match status {
            200..=399 => Ok(answer),
            403 | 404 => Ok(Value::Null),
            _ => Err(answer["error"].as_str().unwrap_or("The machine refused that.").to_string()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn set_person_with_confirm<F, Fut>(
        &self,
        machine_id: Uuid,
        machine_name: String,
        app_id: Uuid,
        shown_as: String,
        name: Option<String>,
        projects: HashMap<Uuid, String>,
        confirm: F,
    ) -> CommandResult<Value>
    where
        F: FnOnce(ConfirmPrompt) -> Fut,
        Fut: Future<Output = CommandResult<()>>,
    {
        if !projects.is_empty() {
            confirm(ConfirmPrompt { action: "person".to_string(), place: format!("{shown_as} on {machine_name}") }).await?;
        }
        let reach = self.reach().await?;
        let machine = self.link.machine(machine_id).ok_or_else(|| format!("Pair with {machine_name} first."))?;
        let mut body = serde_json::json!({ "projects": projects });
        if let Some(name) = name {
            body["name"] = Value::String(name);
        }
        let (status, answer) = self.link.ask(&reach, &machine, "PUT", &format!("/v1/people/{app_id}"), Some(body)).await?;
        match status {
            200..=399 => Ok(answer),
            _ => Err(answer["error"].as_str().unwrap_or("The machine refused that.").to_string()),
        }
    }

    pub async fn set_harness(
        &self,
        project_id: Uuid,
        machine_id: Uuid,
        project_name: String,
        machine_name: String,
        harness: String,
    ) -> CommandResult<()> {
        if unimatrix_protocol::Harness::parse(&harness).is_none() {
            return Err("unknown agent".to_string());
        }
        let reach = self.reach().await?;
        let machine = self.link.machine(machine_id).ok_or_else(|| format!("Pair with {machine_name} first."))?;
        let target = Target { machine_id, machine_name: machine_name.clone(), project_id, project_name, card_id: Uuid::nil(), session_id: None, model: None, effort: None, from: None };
        let signed = SignedInstruction::sign(&self.key, InstructionKind::Harness, reach.app_id, target, None, None, harness);
        let body = serde_json::to_value(signed).map_err(|e| e.to_string())?;
        let (status, answer) = self.link.ask(&reach, &machine, "POST", &format!("/v1/projects/{project_id}/harness"), Some(body)).await?;
        match status {
            200..=399 => Ok(()),
            404 => Err(format!("Update the Bridge Service on {machine_name} to switch agents here.")),
            _ => Err(answer["error"].as_str().unwrap_or("The machine refused that.").to_string()),
        }
    }

    /// Signs the state the person chose, so a press from another device cannot reverse its meaning.
    pub async fn set_next_locked(&self, project_id: Uuid, machine_id: Uuid, project_name: String, machine_name: String, locked: bool) -> CommandResult<()> {
        let reach = self.reach().await?;
        let machine = self.link.machine(machine_id).ok_or_else(|| format!("Pair with {machine_name} first."))?;
        let target = Target { machine_id, machine_name: machine_name.clone(), project_id, project_name, card_id: Uuid::nil(), session_id: None, model: None, effort: None, from: None };
        let text = if locked { "on" } else { "off" };
        let signed = SignedInstruction::sign(&self.key, InstructionKind::NextLock, reach.app_id, target, None, None, text.to_string());
        let body = serde_json::to_value(signed).map_err(|e| e.to_string())?;
        let (status, answer) = self.link.ask(&reach, &machine, "POST", &format!("/v1/projects/{project_id}/next-lock"), Some(body)).await?;
        match status {
            200..=399 => Ok(()),
            404 => Err(format!("Update the Bridge Service on {machine_name} to lock or unlock Next.")),
            _ => Err(answer["error"].as_str().unwrap_or("The machine refused that.").to_string()),
        }
    }

    /// Checks a board card for the project's Director to run, or takes the check back: its title and brief as the
    /// owner reads them, signed, so only an owner's App checks a card and a card that changed since is refused.
    #[allow(clippy::too_many_arguments)]
    pub async fn set_card_check(&self, project_id: Uuid, machine_id: Uuid, project_name: String, machine_name: String, task_id: Uuid, title: String, brief: String, checked: bool) -> CommandResult<()> {
        let reach = self.reach().await?;
        let machine = self.link.machine(machine_id).ok_or_else(|| format!("Pair with {machine_name} first."))?;
        let target = Target { machine_id, machine_name: machine_name.clone(), project_id, project_name, card_id: Uuid::nil(), session_id: None, model: None, effort: None, from: None };
        let check = unimatrix_protocol::CardCheck {
            task: task_id,
            title_sha256: unimatrix_protocol::sha256_hex(title.as_bytes()),
            brief_sha256: unimatrix_protocol::sha256_hex(brief.as_bytes()),
            checked,
        };
        let text = serde_json::to_string(&check).map_err(|e| e.to_string())?;
        let signed = SignedInstruction::sign(&self.key, InstructionKind::Approve, reach.app_id, target, None, None, text);
        let body = serde_json::to_value(signed).map_err(|e| e.to_string())?;
        let (status, answer) = self.link.ask(&reach, &machine, "POST", &format!("/v1/projects/{project_id}/approve"), Some(body)).await?;
        match status {
            200..=399 => Ok(()),
            404 => Err(format!("Update the Bridge Service on {machine_name} to check cards there.")),
            _ => Err(answer["error"].as_str().unwrap_or("The machine refused that.").to_string()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn set_schedule_with_confirm<F, Fut>(
        &self,
        project_id: Uuid,
        machine_id: Uuid,
        project_name: String,
        machine_name: String,
        harness: String,
        task_id: Uuid,
        brief: String,
        schedule: Schedule,
        run_now: bool,
        confirm: F,
    ) -> CommandResult<Value>
    where
        F: FnOnce(ConfirmPrompt) -> Fut,
        Fut: Future<Output = CommandResult<()>>,
    {
        if schedule.zone.trim().is_empty() {
            return Err("This device did not say its time zone.".to_string());
        }
        let reach = self.reach().await?;
        let machine = self.link.machine(machine_id).ok_or_else(|| format!("Pair with {machine_name} first."))?;
        confirm(ConfirmPrompt { action: "schedule".to_string(), place: format!("{project_name} on {machine_name}") }).await?;
        let model = self
            .snapshot()
            .models
            .get(&harness)
            .cloned()
            .or_else(|| (harness == "claude").then(|| DEFAULT_CLAUDE_MODEL.to_string()));
        if model.as_deref().is_some_and(model_refused) {
            return Err("Haiku does not work on projects. Pick another model in Settings.".to_string());
        }
        let approval = ScheduleApproval { task: task_id, schedule, brief_sha256: unimatrix_protocol::sha256_hex(brief.as_bytes()), run_now };
        let text = serde_json::to_string(&approval).map_err(|e| e.to_string())?;
        let effort = match self.snapshot().efforts.get(&harness).and_then(|s| unimatrix_protocol::effort_clean(s)).map(str::to_string) {
            Some(level) if self.link.takes_effort(&reach, &machine).await => Some(level),
            _ => None,
        };
        let target = Target { machine_id, machine_name: machine_name.clone(), project_id, project_name, card_id: Uuid::nil(), session_id: None, model, effort, from: None };
        let signed = SignedInstruction::sign(&self.key, InstructionKind::Schedule, reach.app_id, target, None, None, text);
        let body = serde_json::to_value(signed).map_err(|e| e.to_string())?;
        let (status, answer) = self.link.ask(&reach, &machine, "POST", &format!("/v1/projects/{project_id}/schedule"), Some(body)).await?;
        match status {
            200..=399 => Ok(answer),
            404 => Err(format!("Update the Bridge Service on {machine_name} to schedule cards there.")),
            _ => Err(answer["error"].as_str().unwrap_or("The machine refused that.").to_string()),
        }
    }

    /// Sends a live presence heartbeat to one paired machine and returns the currently
    /// online peers visible to this client. Returns an empty array on older Bridges
    /// that do not expose `/v1/presence` yet.
    pub async fn send_presence(&self, machine_id: Uuid, payload: Value) -> CommandResult<Value> {
        let reach = self.reach().await?;
        let Some(machine) = self.link.machine(machine_id) else {
            return Ok(Value::Array(Vec::new()));
        };
        let (status, answer) = self.link.ask(&reach, &machine, "POST", "/v1/presence", Some(payload)).await?;
        match status {
            200..=399 => Ok(answer),
            404 | 405 => Ok(serde_json::json!({ "ok": false, "unsupported": true, "peers": [] })),
            _ => Err(answer["error"].as_str().unwrap_or("The machine refused that.").to_string()),
        }
    }

    /// Reads the live online peers from one paired machine. Returns an empty array on
    /// older Bridges without `/v1/presence`.
    pub async fn presence(&self, machine_id: Uuid) -> CommandResult<Value> {
        let reach = self.reach().await?;
        let Some(machine) = self.link.machine(machine_id) else {
            return Ok(Value::Array(Vec::new()));
        };
        let (status, answer) = self.link.ask(&reach, &machine, "GET", "/v1/presence", None).await?;
        match status {
            200..=399 => Ok(answer),
            404 | 405 => Ok(Value::Array(Vec::new())),
            _ => Err(answer["error"].as_str().unwrap_or("The machine refused that.").to_string()),
        }
    }

    /// Collects sealed messages from the Task Hub forever, invoking `on_changed` whenever
    /// any machine notifies of a change.
    pub async fn listen_hub<F>(self: Arc<Self>, on_changed: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        let mut out_of_touch = false;
        loop {
            let access = match self.hub().await {
                Ok(Some(hub)) => Access { app_id: self.app_id().unwrap_or_default(), hub: Some(hub) },
                Ok(None) => {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    continue;
                }
                Err(_) => {
                    tokio::time::sleep(unimatrix_protocol::retry_delay()).await;
                    continue;
                }
            };
            match self.link.receive(&access, !out_of_touch).await {
                Err(reason) if reason == UNKNOWN_DEVICE => self.forget_token(),
                Ok(changed) => {
                    if changed || out_of_touch {
                        on_changed();
                    }
                    out_of_touch = false;
                }
                Err(_) => {
                    out_of_touch = true;
                    let delay = unimatrix_protocol::retry_delay();
                    let wait = self
                        .link
                        .retry_wait()
                        .map_or(delay, |wait| delay.max(wait))
                        .min(Duration::from_secs(60));
                    tokio::time::sleep(wait).await;
                }
            }
        }
    }

    /// Watches paired machines on the direct LAN/localhost path forever, invoking `on_changed`
    /// whenever a machine announces a change.
    pub async fn listen_directly<F>(self: Arc<Self>, on_changed: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        let on_changed = Arc::new(on_changed);
        let watching: Arc<Mutex<HashSet<Uuid>>> = Arc::default();
        loop {
            if let Some(access) = self.local_access() {
                for machine in self.link.machines() {
                    if !watching.lock().expect("watching lock").insert(machine.id) {
                        continue;
                    }
                    let (link, access, watching, on_changed) = (self.link.clone(), access.clone(), watching.clone(), on_changed.clone());
                    tokio::spawn(async move {
                        let mut since = None;
                        while let Some((changed, count)) = link.wait_directly(&access, &machine, since).await {
                            if changed {
                                on_changed();
                            }
                            since = Some(count);
                            if link.machine(machine.id).is_none() {
                                break;
                            }
                        }
                        watching.lock().expect("watching lock").remove(&machine.id);
                    });
                }
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    }
}

pub fn person(session: &Session) -> Option<String> {
    session.name.as_deref().map(tidy_name).filter(|name| !name.is_empty())
}

pub fn tidy_name(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(NAME_CHARS).collect::<String>().trim().to_string()
}

pub fn packed_recording(audio: &str) -> Option<String> {
    recording::packed(&recording::samples_of(audio)?)
}

pub async fn send_recording<F, Fut>(packed: Option<String>, audio: String, send: F) -> (CommandResult<Value>, bool)
where
    F: Fn(Value) -> Fut,
    Fut: Future<Output = CommandResult<Value>>,
{
    if let Some(packed) = packed {
        match send(serde_json::json!({ "opus": packed, "rate": RECORDING_RATE })).await {
            Err(reason) if reason == PACKED_UNREAD => return (send(serde_json::json!({ "audio": audio })).await, true),
            answer => return (answer, false),
        }
    }
    (send(serde_json::json!({ "audio": audio })).await, false)
}

pub fn playable(answer: Value) -> CommandResult<Value> {
    let Some(packed) = answer["opus"].as_str() else { return Ok(answer) };
    let rate = answer["rate"].as_u64().unwrap_or_default() as u32;
    let packed = data_encoding::BASE64.decode(packed.as_bytes()).map_err(|_| "the spoken sentence came broken".to_string())?;
    let samples = unimatrix_speech_codec::unpack(&packed, rate)?;
    let pcm: Vec<u8> = samples.iter().flat_map(|sample| sample.to_le_bytes()).collect();
    Ok(serde_json::json!({ "rate": rate, "pcm": data_encoding::BASE64.encode(&pcm), "voice": answer["voice"] }))
}

pub fn drop_sign_in(session: &mut Session) -> bool {
    let stale = session.token.is_some() && !session.registered;
    if stale {
        session.token = None;
    }
    stale
}

#[cfg(test)]
mod tests {
    use super::*;
    use unimatrix_protocol::generate_key;

    #[test]
    fn a_name_is_kept_tidy_and_a_blank_one_is_none() {
        assert_eq!(tidy_name("  Robin \n Hale  "), "Robin Hale");
        assert_eq!(tidy_name(&"x".repeat(60)).chars().count(), NAME_CHARS);
        let mut session: Session = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(person(&session), None);
        session.name = Some("   ".into());
        assert_eq!(person(&session), None);
        session.name = Some(" Robin ".into());
        assert_eq!(person(&session).as_deref(), Some("Robin"));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn an_opened_data_folder_is_its_users_alone() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("data");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        ClientCore::open(&dir, ClientConfig::new("UniMatrix Test")).unwrap();
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
    }

    #[test]
    fn a_packed_sentence_is_played_as_samples_and_an_unpacked_one_as_it_came() {
        let said: Vec<f32> = (0..2400).map(|i| 0.4 * (i as f32 * 0.07).sin()).collect();
        let packed = unimatrix_speech_codec::pack(&said, 24_000).unwrap();
        let answer = serde_json::json!({ "rate": 24_000, "opus": data_encoding::BASE64.encode(&packed), "voice": "miles" });
        let played = playable(answer).unwrap();
        assert_eq!((played["rate"].as_u64(), played["voice"].as_str(), played.get("opus")), (Some(24_000), Some("miles"), None));
        assert_eq!(data_encoding::BASE64.decode(played["pcm"].as_str().unwrap().as_bytes()).unwrap().len(), 2 * said.len());

        let before = serde_json::json!({ "rate": 24_000, "pcm": "AAA=", "voice": "default" });
        assert_eq!(playable(before.clone()).unwrap(), before);
        assert!(playable(serde_json::json!({ "rate": 24_000, "opus": "AAAA" })).is_err());
    }

    #[tokio::test]
    async fn a_recording_goes_packed_and_again_as_samples_to_a_machine_from_before() {
        let samples: Vec<u8> = (0..2 * 16_000).flat_map(|i| ((8_000.0 * (i as f32 * 0.05).sin()) as i16).to_le_bytes()).collect();
        let audio = data_encoding::BASE64.encode(&samples);
        let packed = packed_recording(&audio).unwrap();
        let bytes = data_encoding::BASE64.decode(packed.as_bytes()).unwrap();
        assert!(bytes.len() * 10 < samples.len(), "{} bytes packed", bytes.len());
        assert_eq!(unimatrix_speech_codec::unpack(&bytes, RECORDING_RATE).unwrap().len(), 2 * 16_000);
        assert!(packed_recording("not base64!").is_none());

        let asked = std::sync::Mutex::new(Vec::new());
        let machine = |reads_packed: bool| {
            let asked = &asked;
            move |body: Value| {
                let packed = body.get("opus").is_some();
                asked.lock().unwrap().push(if packed { "packed" } else { "samples" });
                async move {
                    if packed && !reads_packed {
                        Err(PACKED_UNREAD.to_string())
                    } else {
                        Ok(serde_json::json!({ "text": "Hello" }))
                    }
                }
            }
        };
        fn taken(asked: &std::sync::Mutex<Vec<&'static str>>) -> Vec<&'static str> {
            std::mem::take(&mut *asked.lock().unwrap())
        }

        let (heard, samples_only) = send_recording(Some(packed.clone()), audio.clone(), machine(true)).await;
        assert_eq!((heard.unwrap()["text"].as_str(), samples_only, taken(&asked)), (Some("Hello"), false, vec!["packed"]));
        let (heard, samples_only) = send_recording(Some(packed.clone()), audio.clone(), machine(false)).await;
        assert_eq!((heard.unwrap()["text"].as_str(), samples_only, taken(&asked)), (Some("Hello"), true, vec!["packed", "samples"]));
        let (heard, samples_only) = send_recording(None, audio.clone(), machine(false)).await;
        assert_eq!((heard.is_ok(), samples_only, taken(&asked)), (true, false, vec!["samples"]));
        let off = |_: Value| async { Err::<Value, String>("Voice messages are switched off on this machine.".to_string()) };
        let (heard, samples_only) = send_recording(Some(packed), audio, off).await;
        assert_eq!((heard.unwrap_err().as_str(), samples_only), ("Voice messages are switched off on this machine.", false));
    }

    #[test]
    fn a_session_from_when_there_were_accounts_keeps_the_app_and_drops_the_sign_in() {
        let app_id = Uuid::new_v4();
        let written = serde_json::json!({
            "hub_url": "https://unimatrix-eu.identivero.com", "token": "account-session", "name": "Robin",
            "email": "robin@example.com", "app_id": app_id, "hub_off": false, "models": { "claude": "opus" },
        });
        let mut session: Session = serde_json::from_value(written).unwrap();
        assert!(!session.registered);
        assert!(drop_sign_in(&mut session));
        assert_eq!((session.token.as_deref(), session.app_id, session.name.as_deref()), (None, Some(app_id), Some("Robin")));
        let saved = serde_json::to_value(&session).unwrap();
        assert!(saved.get("email").is_none() && saved.get("token").is_none(), "{saved}");
        assert_eq!(saved["models"]["claude"], "opus");

        let mut registered = Session { token: Some("device".into()), registered: true, ..session };
        assert!(!drop_sign_in(&mut registered));
        assert_eq!(registered.token.as_deref(), Some("device"));
    }

    #[tokio::test]
    async fn without_a_task_hub_to_register_with_the_app_goes_on_directly() {
        use axum::{http::StatusCode, Router};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let old = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        tokio::spawn(async move { axum::serve(listener, Router::new().fallback(|| async { StatusCode::NOT_FOUND })).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        for (url, said) in [("http://127.0.0.1:9".to_string(), link::HUB_UNREACHABLE), (old, OLD_HUB)] {
            let (http, key) = (reqwest::Client::new(), generate_key());
            let core = ClientCore {
                session: Mutex::new(Session { hub_url: Some(url.clone()), app_id: Some(Uuid::new_v4()), ..Session::default() }),
                link: Link::open(dir.path(), http.clone(), key.clone(), SealingKey::generate()),
                key,
                path: dir.path().join("session.json"),
                http,
                named: AtomicBool::new(false),
                registering: tokio::sync::Mutex::default(),
                unregistered: Mutex::default(),
                register_wait_until: Mutex::default(),
                code: Mutex::default(),
                recording: Mutex::default(),
                files: files::Files::open(dir.path()),
                secrets: SecretStore::new("UniMatrix Test", None::<&str>),
                default_hub: DEFAULT_HUB.to_string(),
            };
            let access = core.reach().await.unwrap();
            assert!(access.hub.is_none(), "{url}: the machines nearby are still reached");
            assert_eq!(core.hub().await.err().as_deref(), Some(said), "{url}");
            let asked = std::time::Instant::now();
            assert_eq!(core.hub().await.err().as_deref(), Some(said));
            assert!(asked.elapsed() < Duration::from_millis(200), "{url}: not asked again at once");
            assert!(!dir.path().join("session.json").exists(), "nothing was saved");
        }
    }

    /// A client in a folder of its own, keeping its token under a secret-store name of its own, which
    /// is cleared when it goes.
    pub(crate) struct TestClient {
        pub(crate) core: Arc<ClientCore>,
        dir: tempfile::TempDir,
    }

    impl TestClient {
        pub(crate) fn at(hub: &str, session: Session) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let (http, key) = (reqwest::Client::new(), generate_key());
            let core = ClientCore {
                session: Mutex::new(Session { hub_url: Some(hub.to_string()), ..session }),
                link: Link::open(dir.path(), http.clone(), key.clone(), SealingKey::generate()),
                key,
                path: dir.path().join("session.json"),
                http,
                named: AtomicBool::new(false),
                registering: tokio::sync::Mutex::default(),
                unregistered: Mutex::default(),
                register_wait_until: Mutex::default(),
                code: Mutex::default(),
                recording: Mutex::default(),
                files: files::Files::open(dir.path()),
                secrets: SecretStore::new(format!("UniMatrix Test {}", Uuid::new_v4()), None::<&str>),
                default_hub: DEFAULT_HUB.to_string(),
            };
            Self { core: Arc::new(core), dir }
        }

        fn written(&self) -> Session {
            serde_json::from_str(&std::fs::read_to_string(self.dir.path().join("session.json")).unwrap()).unwrap()
        }
    }

    impl Drop for TestClient {
        fn drop(&mut self) {
            let _ = self.core.secrets.delete(self.dir.path(), HUB_TOKEN);
        }
    }

    async fn task_hub() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hub = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        tokio::spawn(async move { unimatrix_hub::serve(listener, unimatrix_hub::Hub::open(":memory:").unwrap()).await.unwrap() });
        hub
    }

    /// Whether the Task Hub holds `app_id` for a key already: it refuses the ID to a new one.
    async fn hub_holds(core: &ClientCore, hub: &str, app_id: Uuid) -> bool {
        let request = serde_json::to_value(AppRegisterRequest::signed(&generate_key(), app_id, now())).unwrap();
        let answer = core.call_at(hub, None, "POST", "/v1/app/register", Some(request)).await;
        answer.err().is_some_and(|reason| reason.contains("another key"))
    }

    /// The tasks a client starts with all ask for its ID at once, on its first run. They get one, and
    /// the Task Hub knows the client by that one, the ID a machine pairs with.
    #[tokio::test(flavor = "multi_thread", worker_threads = 8)]
    async fn tasks_that_start_together_share_one_app_id_and_the_task_hub_knows_it() {
        let hub = task_hub().await;
        let client = TestClient::at(&hub, Session::default());
        let start = Arc::new(tokio::sync::Barrier::new(16));
        let tasks: Vec<_> = (0..16)
            .map(|_| {
                let (core, start) = (client.core.clone(), start.clone());
                tokio::spawn(async move {
                    start.wait().await;
                    let access = core.reach().await.unwrap();
                    (access.app_id, access.hub.is_some())
                })
            })
            .collect();
        let mut ids = HashSet::new();
        for task in tasks {
            let (id, on_hub) = task.await.unwrap();
            assert!(on_hub, "every task reaches the Task Hub");
            ids.insert(id);
        }
        assert_eq!(ids.len(), 1, "one ID, not {ids:?}");
        let id = ids.into_iter().next().unwrap();
        assert_eq!((client.core.snapshot().app_id, client.written().app_id), (Some(id), Some(id)));
        assert!(hub_holds(&client.core, &hub, id).await, "the Task Hub knows the client by the ID it pairs with");
        assert_eq!(client.written().registered_as, Some(id));
    }

    /// A client from before kept a token the Task Hub gave to another of its IDs, as two tasks on a first
    /// run could leave it. Its machines know it by its own ID, so it registers again as that.
    #[tokio::test]
    async fn a_token_given_to_another_id_is_replaced_by_one_for_this_id() {
        let hub = task_hub().await;
        let (mine, other) = (Uuid::new_v4(), Uuid::new_v4());
        let before: Session = serde_json::from_value(serde_json::json!({ "registered": true, "app_id": mine })).unwrap();
        let client = TestClient::at(&hub, before);
        let request = serde_json::to_value(AppRegisterRequest::signed(&client.core.key, other, now())).unwrap();
        let reply = client.core.call_at(&hub, None, "POST", "/v1/app/register", Some(request)).await.unwrap();
        let theirs = reply["token"].as_str().unwrap().to_string();
        client.core.save(Session { token: Some(theirs.clone()), ..client.core.snapshot() }).unwrap();
        assert_eq!(client.core.snapshot().hub_token(), None, "a token from before says nothing of whose it is");
        assert!(client.core.local_access().unwrap().hub.is_none());

        let reached = client.core.hub().await.unwrap().unwrap();
        assert_ne!(reached.token, theirs);
        let session = client.core.snapshot();
        assert_eq!((session.app_id, session.registered_as, session.hub_token()), (Some(mine), Some(mine), Some(reached.token.as_str())));
        assert!(hub_holds(&client.core, &hub, mine).await, "the Task Hub now knows the client by the ID its machines trust");
        assert_eq!(client.core.local_access().unwrap().hub.map(|hub| hub.token), Some(reached.token));
    }

    /// However a client came to hold a token given to another ID, even one it believes is its own, the
    /// Task Hub says so when the client names its ID, and the client registers again as itself.
    #[tokio::test]
    async fn the_task_hub_turns_away_a_token_given_to_another_id_and_the_client_registers_again() {
        let hub = task_hub().await;
        let (mine, other) = (Uuid::new_v4(), Uuid::new_v4());
        let client = TestClient::at(&hub, Session { app_id: Some(mine), ..Session::default() });
        let request = serde_json::to_value(AppRegisterRequest::signed(&client.core.key, other, now())).unwrap();
        let reply = client.core.call_at(&hub, None, "POST", "/v1/app/register", Some(request)).await.unwrap();
        let theirs = reply["token"].as_str().unwrap().to_string();
        let forged = Session { token: Some(theirs.clone()), registered: true, registered_as: Some(mine), ..client.core.snapshot() };
        client.core.save(forged).unwrap();
        assert_eq!(client.core.snapshot().hub_token(), Some(theirs.as_str()), "the client takes the token for its own");

        let reached = client.core.hub().await.unwrap().unwrap();
        assert_ne!(reached.token, theirs);
        assert_eq!(client.core.snapshot().hub_token(), Some(reached.token.as_str()));
        assert!(hub_holds(&client.core, &hub, mine).await, "the Task Hub knows the client by its own ID");
        assert!(client.core.named.load(Ordering::SeqCst), "and has been told its machines");
    }

    /// A client registered with a stand-in Task Hub that lists the machines the test puts in `listed`, paired with
    /// DESK and LAPTOP, which nothing answers for.
    struct Listing {
        client: TestClient,
        listed: Arc<Mutex<Value>>,
        app_id: Uuid,
        desk: Uuid,
        laptop: Uuid,
    }

    async fn listing() -> Listing {
        use axum::{routing::get, Json, Router};
        let listed = Arc::new(Mutex::new(serde_json::json!([])));
        let shown = listed.clone();
        let routes = Router::new().route("/v1/machines", get(move || {
            let shown = shown.lock().unwrap().clone();
            async move { Json(shown) }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hub = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });

        let app_id = Uuid::new_v4();
        let session = Session { token: Some("device".into()), registered: true, registered_as: Some(app_id), app_id: Some(app_id), ..Session::default() };
        let client = TestClient::at(&hub, session);
        // Its machines are named already, so only the list is asked of the stand-in.
        client.core.named.store(true, Ordering::SeqCst);
        let (desk, laptop) = (Uuid::new_v4(), Uuid::new_v4());
        for (id, name) in [(desk, "DESK"), (laptop, "LAPTOP")] {
            client.core.link.remember(PairedMachine { id, name: name.into(), signing: "a".into(), sealing: "b".into() }).unwrap();
        }
        Listing { client, listed, app_id, desk, laptop }
    }

    /// The machine of this ID in a list of them.
    fn of(machines: &Value, id: Uuid) -> Value {
        let id = id.to_string();
        machines.as_array().unwrap().iter().find(|machine| machine["id"].as_str() == Some(id.as_str())).cloned().expect("the machine is listed")
    }

    /// A machine that answered this client lately is listed as online though the Task Hub counts it off, and kept so
    /// for the next run. One that did not is as the Task Hub says.
    #[tokio::test]
    async fn the_list_shows_a_machine_that_answers_as_online() {
        let Listing { client, listed, app_id, desk, laptop } = listing().await;
        let hour_ago = now() - 3600;
        let row = |id: Uuid, name: &str, online: bool| {
            serde_json::json!({ "id": id, "name": name, "last_seen": hour_ago, "online": online, "linked_apps": [app_id], "version": "0.7.0", "os": "windows" })
        };
        *listed.lock().unwrap() = serde_json::json!([row(desk, "DESK", false), row(laptop, "LAPTOP", false)]);
        let heard = now() - 5;
        client.core.link.hear(desk, heard);

        let machines = client.core.machines().await.unwrap();
        assert_eq!(machines.as_array().unwrap().len(), 2, "{machines}");
        let shown = of(&machines, desk);
        assert_eq!((shown["online"].as_bool(), shown["last_seen"].as_i64()), (Some(true), Some(heard)), "it answered, whatever the Task Hub says");
        assert_eq!((shown["version"].as_str(), shown["linked_apps"].clone()), (Some("0.7.0"), serde_json::json!([app_id])));
        assert_eq!(of(&machines, laptop), row(laptop, "LAPTOP", false), "never heard, so as the Task Hub says");
        assert_eq!(client.core.kept().unwrap()["machines"], machines, "the next run shows the same");

        // The Task Hub counts it online again.
        *listed.lock().unwrap() = serde_json::json!([row(desk, "DESK", true), row(laptop, "LAPTOP", false)]);
        let again = client.core.machines().await.unwrap();
        assert_eq!((of(&again, desk)["online"].as_bool(), of(&again, laptop)["online"].as_bool()), (Some(true), Some(false)));
    }

    /// Machines the Task Hub says nothing of are online while they answer, and one that is merely off is still one
    /// this client paired with.
    #[tokio::test]
    async fn machines_the_task_hub_does_not_list_are_judged_by_their_answers() {
        let Listing { client, app_id, desk, laptop, .. } = listing().await;
        let heard = now() - 5;
        client.core.link.hear(desk, heard);

        let machines = client.core.machines().await.unwrap();
        assert_eq!(machines.as_array().unwrap().len(), 2, "{machines}");
        let (on, off) = (of(&machines, desk), of(&machines, laptop));
        assert_eq!((on["name"].as_str(), on["online"].as_bool(), on["last_seen"].as_i64()), (Some("DESK"), Some(true), Some(heard)));
        assert_eq!((off["name"].as_str(), off["online"].as_bool(), off["last_seen"].clone()), (Some("LAPTOP"), Some(false), Value::Null));
        for machine in [on, off] {
            assert_eq!(machine["linked_apps"], serde_json::json!([app_id]), "{machine}");
        }
    }

    #[tokio::test]
    async fn client_waits_for_retry_after_and_shows_pairing_limit_error() {
        use axum::{
            http::{header::RETRY_AFTER, StatusCode},
            response::IntoResponse,
            routing::{post, put},
            Json, Router,
        };
        use std::sync::atomic::AtomicUsize;

        let register_calls = Arc::new(AtomicUsize::new(0));
        let fail_register = Arc::new(AtomicBool::new(true));
        let calls = register_calls.clone();
        let failing = fail_register.clone();
        let routes = Router::new()
            .route(
                "/v1/app/register",
                post(move || {
                    let calls = calls.clone();
                    let failing = failing.clone();
                    async move {
                        calls.fetch_add(1, Ordering::SeqCst);
                        if failing.load(Ordering::SeqCst) {
                            (
                                StatusCode::TOO_MANY_REQUESTS,
                                [(RETRY_AFTER, "90")],
                                Json(serde_json::json!({ "error": "too many registrations" })),
                            )
                                .into_response()
                        } else {
                            (StatusCode::OK, Json(serde_json::json!({ "token": "fresh-token" }))).into_response()
                        }
                    }
                }),
            )
            .route("/v1/app/machines", put(|| async { (StatusCode::OK, Json(serde_json::json!({}))) }))
            .route(
                "/v1/pairing/{slot}",
                put(|| async {
                    (
                        StatusCode::TOO_MANY_REQUESTS,
                        [(RETRY_AFTER, "60")],
                        Json(serde_json::json!({ "error": "too many pairing codes lately. Try again in a few minutes." })),
                    )
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hub = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });

        let client = TestClient::at(&hub, Session { app_id: Some(Uuid::new_v4()), ..Session::default() });
        assert_eq!(client.core.hub().await.err().as_deref(), Some("too many registrations"));
        assert_eq!(register_calls.load(Ordering::SeqCst), 1);
        let deadline = client.core.register_wait_until.lock().unwrap().expect("Retry-After deadline recorded");
        assert!(deadline > std::time::Instant::now() + REGISTER_AGAIN_AFTER);

        // Even once REGISTER_AGAIN_AFTER has elapsed, hub() still waits for Retry-After.
        if let Some(past) = std::time::Instant::now().checked_sub(REGISTER_AGAIN_AFTER + Duration::from_secs(1)) {
            *client.core.unregistered.lock().unwrap() = Some((past, "too many registrations".to_string()));
            assert_eq!(client.core.hub().await.err().as_deref(), Some("too many registrations"));
            assert_eq!(register_calls.load(Ordering::SeqCst), 1, "must not hit the Task Hub before Retry-After");
        }

        // Once the wait passes (or is cleared), registration succeeds and clears the deadline.
        *client.core.unregistered.lock().unwrap() = None;
        *client.core.register_wait_until.lock().unwrap() = None;
        fail_register.store(false, Ordering::SeqCst);
        let reached = client.core.hub().await.unwrap().unwrap();
        assert_eq!(reached.token, "fresh-token");
        assert_eq!(register_calls.load(Ordering::SeqCst), 2);
        assert!(client.core.register_wait_until.lock().unwrap().is_none());

        // Showing a pairing code surfaces the Task Hub's 429 refusal in CodeView.error while staying waiting for LAN.
        let view = pairing::show_code(client.core.clone()).await.unwrap();
        assert_eq!(view.state, "waiting");
        assert!(!view.code.is_empty());
        assert_eq!(view.error.as_deref(), Some("too many pairing codes lately. Try again in a few minutes."));
        assert_eq!(
            pairing::code_state(&client.core).and_then(|shown| shown.error).as_deref(),
            Some("too many pairing codes lately. Try again in a few minutes.")
        );
        *client.core.code.lock().unwrap() = None;
        server.abort();
    }

    #[tokio::test]
    async fn client_reregisters_immediately_when_pruned_before_showing_a_code() {
        let hub = task_hub().await;
        let app_id = Uuid::new_v4();
        let stale = Session {
            token: Some("pruned-token".into()),
            registered: true,
            registered_as: Some(app_id),
            app_id: Some(app_id),
            ..Session::default()
        };
        let client = TestClient::at(&hub, stale);

        let view = pairing::show_code(client.core.clone()).await.unwrap();
        assert_eq!(view.state, "waiting");
        assert_eq!(view.error, None, "re-registering in hub() lets open_slot succeed on the first try");
        assert!(client.core.named.load(Ordering::SeqCst));
        let fresh = client.core.snapshot().hub_token().map(str::to_string).expect("registered fresh token");
        assert_ne!(fresh, "pruned-token");

        // Confirm the pairing slot is genuinely open on the Task Hub: a second PUT to the same slot reports taken.
        let slot = unimatrix_protocol::pairing::ShortCode::parse(&view.code).expect("valid short code").slot();
        let check = serde_json::to_value(unimatrix_protocol::pairing::PairingSay { message: "check".into() }).unwrap();
        let taken = client.core.call_at(&hub, Some(&fresh), "PUT", &format!("/v1/pairing/{slot}"), Some(check)).await;
        assert!(taken.err().is_some_and(|reason| reason.contains("taken")), "slot should already be open on the Task Hub");
        *client.core.code.lock().unwrap() = None;
    }
}
