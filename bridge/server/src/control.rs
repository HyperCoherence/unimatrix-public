//! What a command asks the running service, and how the service answers.
//!
//! The pairing code and the live conversations exist only in the running engine,
//! so a command never opens the data folder itself: it sends one request to the
//! service and prints the answer. This part is the same on every platform; the
//! socket that carries it is in `socket.rs`.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
use unimatrix_bridge_core::{harness, Engine, Invite, Project, Role};
use unimatrix_protocol::{Access, Harness};
use uuid::Uuid;

/// The Task Hub a machine uses until another is set, as in the Bridge Service's
/// window (`DEFAULT_HUB` in `shared-ui/dom.js`).
pub const DEFAULT_HUB: &str = "https://unimatrix-eu.identivero.com";

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Request {
    Status,
    Projects,
    AddProject { folder: String, name: Option<String>, agent: Option<String>, access: Option<String> },
    ChangeProject { project: String, name: Option<String>, agent: Option<String>, access: Option<String> },
    RemoveProject { project: String },
    /// Pairs with the App showing this short code, such as D4S1-DFR4: to do everything, or let in to the
    /// projects given as `project=plan|proceed|allow`, under the name given or its App's own.
    PairWith {
        code: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        projects: Vec<String>,
    },
    /// How pairing with the code typed last is going.
    CodePairing,
    /// A new long pairing code, for a phone to scan as a QR code.
    Pair,
    /// What became of the last long code.
    Pairing,
    Apps,
    RemoveApp { app: String },
    Hub { address: String },
    TaskHub { on: bool },
    /// What the Apps call this machine; empty for the computer's name.
    Name { name: String },
    LocalNetwork { on: bool },
    Voice { on: bool },
    VoiceModel { model: String },
    VoiceQuality { quality: String },
    Voices,
    AddVoice {
        wav: String,
        name: String,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        lang: Option<String>,
        #[serde(default)]
        consent: bool,
    },
    RemoveVoice { voice: String },
    /// Offers an agent program to this machine's projects, which the Apps then let the user pick, or stops offering it.
    Agent { agent: String, on: bool },
    UsageFloor { percent: u8 },
    /// How many of the cards a Director hands out are worked on side by side, how many agents it may have looking something
    /// up at once, and how many characters a card's brief may have; None for the usual number of each.
    CardsAtOnce { cards: Option<usize> },
    LookupsAtOnce { lookups: Option<usize> },
    LongestBrief { characters: Option<usize> },
    /// How many conversations may change one project's folder at once; None for any number.
    AgentsAtOnce { cap: Option<usize> },
}

/// The last pairing code made here: when, and until when it works.
#[derive(Clone, Copy)]
struct Shown {
    at: i64,
    until: i64,
}

/// The running service's side of the commands.
pub struct Control {
    engine: Engine,
    shown: Mutex<Option<Shown>>,
}

impl Control {
    pub fn new(engine: Engine) -> Self {
        Self { engine, shown: Mutex::default() }
    }

    pub async fn handle(&self, request: Request) -> Result<Value> {
        let engine = &self.engine;
        match request {
            Request::Status => Ok(status(engine)),
            Request::Projects => Ok(json!(projects(engine)?)),
            Request::AddProject { folder, name, agent, access } => {
                let found = std::fs::canonicalize(&folder).with_context(|| format!("{folder} is not a folder on this machine"))?;
                let folder = found.to_string_lossy().trim_start_matches(r"\\?\").to_string();
                if let Some(known) = engine.projects()?.into_iter().find(|project| project.folder == folder) {
                    bail!("{folder} is already the project {}", known.name);
                }
                let name = match name {
                    Some(name) => name,
                    None => Path::new(&folder).file_name().map_or("Project".into(), |name| name.to_string_lossy().into_owned()),
                };
                let harness = agent_named(agent.as_deref().unwrap_or("claude"))?;
                let access = access_named(access.as_deref().unwrap_or("edit_folder"))?;
                Ok(json!(engine.add_project(&name, &folder, harness, access)?))
            }
            Request::ChangeProject { project, name, agent, access } => {
                let was = project_named(engine, &project)?;
                let harness = agent.as_deref().map(agent_named).transpose()?.unwrap_or(was.harness);
                let access = access.as_deref().map(access_named).transpose()?.unwrap_or(was.access);
                engine.update_project(was.id, name.as_deref().unwrap_or(&was.name), harness, access)?;
                let now = engine.projects()?.into_iter().find(|project| project.id == was.id).ok_or_else(|| anyhow!("the project went away"))?;
                Ok(json!(now))
            }
            Request::RemoveProject { project } => {
                let project = project_named(engine, &project)?;
                engine.remove_project(project.id)?;
                Ok(json!(project))
            }
            Request::PairWith { code, name, projects } => {
                link_to_hub(engine)?;
                if projects.is_empty() {
                    engine.pair_with_code(&code)?;
                } else {
                    let mut invite = Invite { name: name.unwrap_or_default(), projects: Default::default() };
                    for given in &projects {
                        let (project, role) = given.rsplit_once('=').ok_or_else(|| anyhow!("--project takes <project>=plan|proceed|allow, not {given}"))?;
                        let role = Role::parse(role).ok_or_else(|| anyhow!("the role is plan, proceed or allow, not {role}"))?;
                        invite.projects.insert(project_named(engine, project)?.id, role);
                    }
                    engine.invite(&code, invite)?;
                }
                Ok(json!(engine.code_pairing()))
            }
            Request::CodePairing => Ok(json!(engine.code_pairing())),
            Request::Pair => {
                link_to_hub(engine)?;
                let shown = engine.start_pairing();
                let at = now();
                *self.shown.lock().expect("shown lock") = Some(Shown { at, until: at + shown.expires_in_secs as i64 });
                Ok(json!({ "code": shown.code, "expires_in_secs": shown.expires_in_secs }))
            }
            Request::Pairing => Ok(self.pairing()?),
            Request::Apps => Ok(json!(apps(engine)?)),
            Request::RemoveApp { app } => {
                let app = app_named(engine, &app)?;
                engine.revoke_app(app.app_id)?;
                Ok(json!(app))
            }
            Request::Hub { address } => {
                engine.set_hub_url(&address)?;
                Ok(status(engine))
            }
            Request::TaskHub { on } => {
                engine.set_task_hub(on)?;
                if on {
                    link_to_hub(engine)?;
                }
                Ok(status(engine))
            }
            Request::Name { name } => {
                engine.set_machine_name(&name)?;
                Ok(status(engine))
            }
            Request::LocalNetwork { on } => {
                engine.set_local_network(on)?;
                Ok(status(engine))
            }
            Request::Voice { on } => {
                engine.set_voice_messages(on)?;
                Ok(status(engine))
            }
            Request::VoiceModel { model } => {
                let model = unimatrix_bridge_core::VoiceModel::parse(&model)
                    .ok_or_else(|| anyhow!("voice model is neutts or phonon, not {model}"))?;
                engine.set_voice_model(model)?;
                Ok(status(engine))
            }
            Request::VoiceQuality { quality } => {
                let quality = unimatrix_bridge_core::VoiceQuality::parse(&quality).ok_or_else(|| anyhow!("voice quality is q4k (4-bit) or q8 (8-bit), not {quality}"))?;
                engine.set_voice_quality(quality)?;
                Ok(status(engine))
            }
            Request::Voices => Ok(json!(engine.custom_voices())),
            Request::AddVoice { wav, name, text, lang, consent } => {
                if !consent {
                    bail!("pass --consent to confirm you have the speaker's explicit consent to clone this voice");
                }
                let path = Path::new(&wav);
                let (transcript, auto_transcribed) = match text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
                    Some(words) => (words, false),
                    None => {
                        let preview = engine.transcribe_voice_sample(path).await?;
                        if preview.transcript.trim().is_empty() {
                            let reason = preview.transcript_error.unwrap_or_else(|| "no words were heard in the recording".into());
                            bail!("{reason}. Pass --text <words> instead.");
                        }
                        (preview.transcript, true)
                    }
                };
                let lang = lang.unwrap_or_else(|| "en".to_string());
                let saved = engine.add_custom_voice(path, &name, &transcript, &lang, consent).await?;
                Ok(json!({ "voice": saved, "auto_transcribed": auto_transcribed }))
            }
            Request::RemoveVoice { voice } => {
                let removed = engine.remove_custom_voice(&voice).await?;
                Ok(json!(removed))
            }
            Request::Agent { agent, on } => {
                engine.set_agent_offered(agent_named(&agent)?, on)?;
                Ok(status(engine))
            }
            Request::UsageFloor { percent } => {
                engine.set_usage_floor_percent(percent)?;
                Ok(status(engine))
            }
            Request::CardsAtOnce { cards } => {
                engine.set_cards_at_once(cards)?;
                Ok(status(engine))
            }
            Request::LookupsAtOnce { lookups } => {
                engine.set_lookups_at_once(lookups)?;
                Ok(status(engine))
            }
            Request::LongestBrief { characters } => {
                engine.set_longest_brief(characters)?;
                Ok(status(engine))
            }
            Request::AgentsAtOnce { cap } => {
                engine.set_agents_at_once(cap)?;
                Ok(status(engine))
            }
        }
    }

    /// What became of the last code: still waiting, refused, used, or run out.
    fn pairing(&self) -> Result<Value> {
        let Some(shown) = *self.shown.lock().expect("shown lock") else {
            return Ok(json!({ "state": "none" }));
        };
        if let Some(reason) = self.engine.status().pairing_error {
            return Ok(json!({ "state": "refused", "reason": reason }));
        }
        if self.engine.current_pairing().is_some() {
            return Ok(json!({ "state": "waiting", "expires_in_secs": (shown.until - now()).max(0) }));
        }
        if now() >= shown.until {
            return Ok(json!({ "state": "expired" }));
        }
        // An App paired again keeps the time it first paired, so a code used by one finds no new App.
        let newest = apps(&self.engine)?.into_iter().filter(|app| app.added_at >= shown.at).max_by_key(|app| app.added_at);
        Ok(json!({ "state": "paired", "app": newest }))
    }
}

/// Links to the Task Hub when none is set yet: at the start, before a code is made (only a
/// linked machine's code can be claimed), and when the Task Hub is switched back on. The
/// window does the same with the address it shows.
pub fn link_to_hub(engine: &Engine) -> Result<()> {
    if engine.uses_task_hub() && engine.status().hub_url.is_none() {
        engine.set_hub_url(&first_hub())?;
    }
    Ok(())
}

/// `UNIMATRIX_HUB` from the service's environment, so a machine that uses its own Task Hub
/// never calls the hosted one, or else the hosted one.
fn first_hub() -> String {
    std::env::var("UNIMATRIX_HUB").ok().filter(|address| !address.trim().is_empty()).unwrap_or_else(|| DEFAULT_HUB.to_string())
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as i64)
}

/// Everything `status` shows. Where the agents are found is where this service
/// finds them, on its own PATH, which may not be the caller's.
fn status(engine: &Engine) -> Value {
    let found = |harness| harness::resolve(harness).ok().map(|(program, _)| program.to_string_lossy().into_owned());
    let agents: serde_json::Map<String, Value> = Harness::ALL.into_iter().map(|harness| (harness.as_str().to_string(), json!(found(harness)))).collect();
    json!({
        "status": engine.status(),
        "agents": agents,
        "running_agents": engine.running_agents(),
        "projects": engine.projects().map(|projects| projects.len()).unwrap_or(0),
        "apps": engine.trusted_apps().map(|apps| apps.len()).unwrap_or(0),
    })
}

#[derive(Serialize)]
struct ProjectRow {
    #[serde(flatten)]
    project: Project,
    busy: bool,
}

fn projects(engine: &Engine) -> Result<Vec<ProjectRow>> {
    Ok(engine.projects()?.into_iter().map(|project| ProjectRow { busy: engine.is_busy(project.id), project }).collect())
}

/// A paired App, without its keys: an owner, or someone invited with their projects and roles.
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AppRow {
    pub app_id: Uuid,
    pub device_name: String,
    pub added_at: i64,
    pub version: String,
    #[serde(default)]
    pub owner: bool,
    /// The name its words go out under, as far as this machine knows it.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub projects: Vec<ProjectRole>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ProjectRole {
    pub project: String,
    pub role: String,
}

fn apps(engine: &Engine) -> Result<Vec<AppRow>> {
    let names: std::collections::HashMap<Uuid, String> = engine.projects()?.into_iter().map(|project| (project.id, project.name)).collect();
    Ok(engine
        .people()?
        .into_iter()
        .map(|person| {
            let mut projects: Vec<ProjectRole> = person
                .projects
                .iter()
                .map(|(project, role)| ProjectRole { project: names.get(project).cloned().unwrap_or_else(|| project.to_string()), role: role.as_str().to_string() })
                .collect();
            projects.sort_by(|a, b| a.project.cmp(&b.project));
            AppRow { app_id: person.app_id, device_name: person.device, added_at: person.added_at, version: person.version, owner: person.owner, name: person.name, projects }
        })
        .collect())
}

/// A project by its name, ignoring case, or by its id.
fn project_named(engine: &Engine, named: &str) -> Result<Project> {
    let projects = engine.projects()?;
    let matching: Vec<Project> =
        projects.into_iter().filter(|project| project.name.eq_ignore_ascii_case(named) || project.id.to_string() == named).collect();
    match matching.len() {
        1 => Ok(matching.into_iter().next().expect("one")),
        0 => bail!("no project is called {named}"),
        _ => bail!("more than one project is called {named}: use its id"),
    }
}

/// A paired App by the start of its id, or by its device's name.
fn app_named(engine: &Engine, named: &str) -> Result<AppRow> {
    let matching: Vec<AppRow> = apps(engine)?
        .into_iter()
        .filter(|app| app.app_id.to_string().starts_with(&named.to_ascii_lowercase()) || app.device_name.eq_ignore_ascii_case(named))
        .collect();
    match matching.len() {
        1 => Ok(matching.into_iter().next().expect("one")),
        0 => bail!("no paired App is {named}"),
        _ => bail!("more than one paired App matches {named}: give more of its id"),
    }
}

fn agent_named(name: &str) -> Result<Harness> {
    Harness::parse(name).ok_or_else(|| anyhow!("the agent is claude, codex or agy, not {name}"))
}

fn access_named(name: &str) -> Result<Access> {
    match Access::parse(name) {
        Some(Access::ReadOnly) | None => bail!("the access is edit_folder or full_access, not {name}"),
        Some(access) => Ok(access),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn control() -> (Control, tempfile::TempDir) {
        let data = tempfile::tempdir().unwrap();
        (Control::new(Engine::open(data.path()).unwrap()), data)
    }

    #[test]
    fn requests_travel_as_one_line_of_json() {
        let request = Request::AddProject { folder: "/srv/game".into(), name: None, agent: Some("codex".into()), access: None };
        let line = serde_json::to_string(&request).unwrap();
        assert!(!line.contains('\n'));
        assert_eq!(serde_json::from_str::<Request>(&line).unwrap(), request);
        assert_eq!(serde_json::to_string(&Request::Status).unwrap(), r#"{"do":"status"}"#);
    }

    #[tokio::test]
    async fn projects_are_added_changed_and_removed_by_name() {
        let (control, _data) = control();
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().to_string_lossy().into_owned();
        let added = control.handle(Request::AddProject { folder: path.clone(), name: Some("Game".into()), agent: None, access: None }).await.unwrap();
        assert_eq!((added["name"].as_str(), added["harness"].as_str(), added["access"].as_str()), (Some("Game"), Some("claude"), Some("edit_folder")));

        let again = control.handle(Request::AddProject { folder: path, name: None, agent: None, access: None }).await;
        assert!(again.unwrap_err().to_string().contains("already the project Game"));
        let refused = control.handle(Request::ChangeProject { project: "game".into(), name: None, agent: None, access: Some("read_only".into()) }).await;
        assert!(refused.is_err(), "a project's agent has to be able to work in it");

        let changed = control.handle(Request::ChangeProject { project: "game".into(), name: Some("Storefront".into()), agent: Some("codex".into()), access: Some("full_access".into()) }).await.unwrap();
        assert_eq!((changed["name"].as_str(), changed["harness"].as_str(), changed["access"].as_str()), (Some("Storefront"), Some("codex"), Some("full_access")));
        let listed = control.handle(Request::Projects).await.unwrap();
        assert_eq!((listed[0]["name"].as_str(), listed[0]["busy"].as_bool()), (Some("Storefront"), Some(false)));

        assert!(control.handle(Request::RemoveProject { project: "Game".into() }).await.is_err());
        control.handle(Request::RemoveProject { project: "storefront".into() }).await.unwrap();
        assert_eq!(control.handle(Request::Projects).await.unwrap(), json!([]));
        let missing = control.handle(Request::AddProject { folder: "/no/such/folder".into(), name: None, agent: None, access: None }).await;
        assert!(missing.unwrap_err().to_string().contains("not a folder"));
    }

    #[tokio::test]
    async fn status_says_where_this_service_finds_the_agents_and_settings_change_it() {
        let (control, _data) = control();
        let status = control.handle(Request::Status).await.unwrap();
        assert!(["claude", "codex", "agy"].iter().all(|agent| status["agents"].get(agent).is_some()), "{}", status["agents"]);
        assert_eq!((status["projects"].as_u64(), status["apps"].as_u64(), status["running_agents"].as_u64()), (Some(0), Some(0), Some(0)));
        assert_eq!(status["status"]["hub_url"], Value::Null, "not linked until it is started or asked to pair");

        let off = control.handle(Request::LocalNetwork { on: false }).await.unwrap();
        assert_eq!(off["status"]["local_network"], false);
        assert_eq!(off["status"]["agents_at_once"], Value::Null, "any number at once until one is set");
        assert_eq!(off["status"]["usage_floor_percent"], 10);
        assert!(control.handle(Request::UsageFloor { percent: 101 }).await.is_err());
        assert_eq!(control.handle(Request::UsageFloor { percent: 0 }).await.unwrap()["status"]["usage_floor_percent"], 0);
        let two = control.handle(Request::AgentsAtOnce { cap: Some(2) }).await.unwrap();
        assert_eq!(two["status"]["agents_at_once"], 2);
        let any = control.handle(Request::AgentsAtOnce { cap: None }).await.unwrap();
        assert_eq!(any["status"]["agents_at_once"], Value::Null);
        let off = control.handle(Request::TaskHub { on: false }).await.unwrap();
        assert_eq!(off["status"]["task_hub"], false);
        let on = control.handle(Request::TaskHub { on: true }).await.unwrap();
        assert_eq!((on["status"]["task_hub"].as_bool(), on["status"]["hub_url"].as_str()), (Some(true), Some(DEFAULT_HUB)));
        let moved = control.handle(Request::Hub { address: "http://127.0.0.1:8787".into() }).await.unwrap();
        assert_eq!(moved["status"]["hub_url"], "http://127.0.0.1:8787");
        assert!(control.handle(Request::Hub { address: "not an address".into() }).await.is_err());
    }

    #[tokio::test]
    async fn an_agent_is_switched_off_for_the_apps_unless_a_project_uses_it() {
        let (control, _data) = control();
        let offer = |answer: &Value, agent: &str| answer["status"]["agents"].as_array().unwrap().iter().find(|offer| offer["harness"] == agent).cloned().unwrap();
        let off = control.handle(Request::Agent { agent: "codex".into(), on: false }).await.unwrap();
        assert_eq!(offer(&off, "codex")["offered"], false, "{off}");
        let on = control.handle(Request::Agent { agent: "codex".into(), on: true }).await.unwrap();
        let codex = offer(&on, "codex");
        assert_eq!(codex["offered"], codex["found"], "offered again wherever Codex is on this machine");
        assert!(control.handle(Request::Agent { agent: "opencode".into(), on: false }).await.unwrap_err().to_string().contains("claude, codex or agy"));

        let folder = tempfile::tempdir().unwrap();
        control.handle(Request::AddProject { folder: folder.path().to_string_lossy().into_owned(), name: Some("Game".into()), agent: None, access: None }).await.unwrap();
        let refused = control.handle(Request::Agent { agent: "claude".into(), on: false }).await.unwrap_err().to_string();
        assert_eq!(refused, "Game uses Claude Code. Give it another agent first");
    }

    #[tokio::test]
    async fn a_pairing_code_waits_until_it_is_used_or_runs_out() {
        let (control, _data) = control();
        assert_eq!(control.handle(Request::Pairing).await.unwrap()["state"], "none");
        let shown = control.handle(Request::Pair).await.unwrap();
        assert!(shown["code"].as_str().unwrap().contains('-'));
        assert_eq!(shown["expires_in_secs"], 600);
        let waiting = control.handle(Request::Pairing).await.unwrap();
        assert_eq!(waiting["state"], "waiting");
        assert!(waiting["expires_in_secs"].as_i64().unwrap() > 590);
        assert_eq!(control.engine.status().hub_url.as_deref(), Some(DEFAULT_HUB), "linked so the code can be claimed");
    }

    /// A Task Hub in this process, and an App registered with it by its own key.
    async fn hub_and_app() -> (String, reqwest::Client, Uuid, ed25519_dalek::SigningKey, String) {
        use unimatrix_protocol::{generate_key, unix_now, AppRegisterRequest};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hub = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        tokio::spawn(async move { unimatrix_hub::serve(listener, unimatrix_hub::Hub::open(":memory:").unwrap()).await.unwrap() });
        let http = reqwest::Client::new();
        let (app_id, signing) = (Uuid::new_v4(), generate_key());
        let registration = AppRegisterRequest::signed(&signing, app_id, unix_now());
        let registered: Value = http.post(format!("{hub}/v1/app/register")).json(&registration).send().await.unwrap().json().await.unwrap();
        let token = registered["token"].as_str().unwrap().to_string();
        (hub, http, app_id, signing, token)
    }

    /// An App claims the QR code through a real Task Hub, as a phone does, and the
    /// service says which App it was; it can then be found and removed by name.
    #[tokio::test]
    async fn the_service_says_which_app_used_its_code() {
        use unimatrix_protocol::{public_key_hex, AppIdentity, DeviceKeys, PairingClaimRequest, PairingCode, SealingKey};
        let (hub, http, app_id, signing, token) = hub_and_app().await;
        let token = token.as_str();

        let (control, _data) = control();
        control.handle(Request::Hub { address: hub.clone() }).await.unwrap();
        let shown = control.handle(Request::Pair).await.unwrap();
        control.engine.poll_once().await.unwrap();

        let code = PairingCode::decode(shown["code"].as_str().unwrap()).unwrap();
        let sealing = SealingKey::generate();
        let keys = DeviceKeys { signing: public_key_hex(&signing), sealing: sealing.public_hex() };
        let identity = AppIdentity { device_name: "Pixel 9".into(), account_email: String::new() };
        let claim = PairingClaimRequest {
            pairing_id: code.pairing_id(),
            app_id,
            mac: code.mac(app_id, &keys, &identity),
            identity,
            app_public_key: keys.signing.clone(),
            app_sealing_key: keys.sealing.clone(),
        };
        let claimed = http.post(format!("{hub}/v1/pairing/claim")).bearer_auth(token).json(&claim).send().await.unwrap();
        assert!(claimed.status().is_success());
        assert_eq!(control.handle(Request::Pairing).await.unwrap()["state"], "waiting", "until the machine hears of it");
        control.engine.poll_once().await.unwrap();
        control.engine.poll_once().await.unwrap();

        let outcome = control.handle(Request::Pairing).await.unwrap();
        assert_eq!((outcome["state"].as_str(), outcome["app"]["device_name"].as_str()), (Some("paired"), Some("Pixel 9")));
        assert_eq!(control.handle(Request::Status).await.unwrap()["apps"], 1);
        let removed = control.handle(Request::RemoveApp { app: "pixel 9".into() }).await.unwrap();
        assert_eq!(removed["app_id"], app_id.to_string());
        assert_eq!(control.handle(Request::Apps).await.unwrap(), json!([]));
    }

    /// `pair D4S1-DFR4` joins the code's slot on the Task Hub, runs the exchange with the App
    /// showing it, and says which App it paired with. Something that is not a code is refused.
    #[tokio::test]
    async fn the_service_pairs_with_the_code_an_app_shows() {
        use unimatrix_protocol::{
            pairing::{DeviceKind, Introduction, Opener, PairingHear, PairingHeard, PairingSay, ShortCode},
            public_key_hex, unix_now, DeviceKeys, SealingKey,
        };
        let (hub, http, app_id, signing, token) = hub_and_app().await;
        let (control, _data) = control();
        control.handle(Request::Hub { address: hub.clone() }).await.unwrap();
        assert!(control.handle(Request::PairWith { code: "D4S1".into(), name: None, projects: vec![] }).await.unwrap_err().to_string().contains("isn't a code"));
        // Let in to projects, each named with its role.
        for (given, expected) in [("Nowhere=plan", "no project is called Nowhere"), ("Nowhere", "<project>=plan"), ("Nowhere=admin", "plan, proceed or allow")] {
            let err = control.handle(Request::PairWith { code: "D4S1-DFR4".into(), name: None, projects: vec![given.into()] }).await.unwrap_err().to_string();
            assert!(err.contains(expected), "{given}: {err}");
        }

        let code = ShortCode::generate();
        let me = Introduction { kind: DeviceKind::App, id: app_id, name: "Pixel 9".into(), keys: DeviceKeys { signing: public_key_hex(&signing), sealing: SealingKey::generate().public_hex() } };
        let (mut opener, opening) = Opener::new(code.clone(), me, unix_now());
        let at = |path: &str| format!("{hub}/v1/pairing/{}{path}", code.slot());
        http.put(at("")).bearer_auth(&token).json(&PairingSay { message: opening }).send().await.unwrap();
        let started = control.handle(Request::PairWith { code: code.to_string(), name: None, projects: vec![] }).await.unwrap();
        assert_eq!(started["state"], "waiting");

        let hear = |after: usize| http.post(at("/hear")).bearer_auth(&token).json(&PairingHear { after, wait: true }).send();
        let heard: PairingHeard = hear(0).await.unwrap().json().await.unwrap();
        let answer = opener.take_join(&heard.messages[0], unix_now()).unwrap();
        http.post(at("")).bearer_auth(&token).json(&PairingSay { message: answer }).send().await.unwrap();
        let heard: PairingHeard = hear(1).await.unwrap().json().await.unwrap();
        assert_eq!(opener.take_done(&heard.messages[0]).unwrap().id, control.engine.machine_id());
        for _ in 0..100 {
            if control.handle(Request::CodePairing).await.unwrap()["state"] == "paired" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let outcome = control.handle(Request::CodePairing).await.unwrap();
        assert_eq!((outcome["state"].as_str(), outcome["app"].as_str()), (Some("paired"), Some("Pixel 9")));
        assert_eq!(control.handle(Request::Apps).await.unwrap()[0]["device_name"], "Pixel 9");
        assert_eq!(control.handle(Request::Apps).await.unwrap()[0]["owner"], true, "a code typed without projects lets in to everything");
    }

    #[tokio::test]
    async fn a_machine_is_named_and_named_back() {
        let (control, _data) = control();
        let named = control.handle(Request::Name { name: "Build box".into() }).await.unwrap();
        assert_eq!(named["status"]["machine_name"], "Build box");
        let back = control.handle(Request::Name { name: String::new() }).await.unwrap();
        assert_eq!(back["status"]["machine_name"], back["status"]["computer_name"]);
    }

    #[tokio::test]
    async fn apps_are_found_by_device_name_or_the_start_of_their_id() {
        let (control, _data) = control();
        assert_eq!(control.handle(Request::Apps).await.unwrap(), json!([]));
        assert!(control.handle(Request::RemoveApp { app: "Pixel".into() }).await.unwrap_err().to_string().contains("no paired App"));
    }
}
