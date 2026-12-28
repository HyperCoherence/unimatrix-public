//! The three programs talking to each other: a real Task Hub, a real Bridge
//! Service engine, and the App's side done with the sealing and signing code
//! the App uses. Everything between App and machine goes through the Task Hub
//! as sealed messages.
//!
//! The ordinary tests give the machine a project folder that is gone, so a run
//! ends at once and no agent is started. `a_real_agent_...` starts Claude Code
//! and is skipped unless asked for:
//! `cargo test -p unimatrix-bridge-core --test end_to_end -- --ignored`

use reqwest::{Method, StatusCode};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::Mutex, time::Duration};
use unimatrix_bridge_core::{CodePairing, Engine, Invite, Role};
use unimatrix_protocol::{
    generate_key,
    pairing::{DeviceKind, Introduction, Opener, PairingHear, PairingHeard, PairingSay, ShortCode},
    public_key_hex,
    seal::{open, seal},
    unix_now, Access, AppIdentity, AppMachines, AppRegisterRequest, Counter, DeviceKeys, Envelope, Harness, InstructionKind,
    PairingClaimRequest, PairingClaimResponse, PairingCode, RelayBatch, RelayReceive, RelaySend, Sealed, SealingKey,
    SignedInstruction, Target,
};
use uuid::Uuid;

/// The App's side: its keys, its token at the Task Hub, and the machine it has paired with.
struct App {
    id: Uuid,
    signing: ed25519_dalek::SigningKey,
    sealing: SealingKey,
    counter: Counter,
    token: String,
    received: Mutex<Vec<i64>>,
}

impl App {
    /// A new App, registered with the Task Hub by its own key, as the App does at its first start.
    async fn registered(http: &reqwest::Client, hub: &str) -> Self {
        let (id, signing) = (Uuid::new_v4(), generate_key());
        let request = serde_json::to_value(AppRegisterRequest::signed(&signing, id, unix_now())).unwrap();
        let (status, answer) = call(http, Method::POST, &format!("{hub}/v1/app/register"), None, Some(request)).await;
        assert!(status.is_success(), "{status} {answer}");
        Self {
            id,
            signing,
            sealing: SealingKey::generate(),
            counter: Counter::default(),
            token: answer["token"].as_str().unwrap().to_string(),
            received: Mutex::default(),
        }
    }

    fn keys(&self) -> DeviceKeys {
        DeviceKeys { signing: public_key_hex(&self.signing), sealing: self.sealing.public_hex() }
    }

    fn introduction(&self, name: &str) -> Introduction {
        Introduction { kind: DeviceKind::App, id: self.id, name: name.into(), keys: self.keys() }
    }

    /// Tells the Task Hub which machines this App paired with, as the App does after pairing.
    async fn names(&self, http: &reqwest::Client, hub: &str, machines: Vec<Uuid>) {
        let body = serde_json::to_value(AppMachines { machines }).unwrap();
        let (status, answer) = call(http, Method::PUT, &format!("{hub}/v1/app/machines"), Some(&self.token), Some(body)).await;
        assert!(status.is_success(), "{status} {answer}");
    }
}

/// One user with one App, one Task Hub and one machine with one project.
struct World {
    hub: String,
    http: reqwest::Client,
    app: App,
    engine: Engine,
    machine_id: Uuid,
    /// The machine's keys as the App verified them when pairing.
    machine: DeviceKeys,
    machine_name: String,
    project: Value,
    folder: Option<tempfile::TempDir>,
    _data: tempfile::TempDir,
}

async fn call(http: &reqwest::Client, method: Method, url: &str, token: Option<&str>, body: Option<Value>) -> (StatusCode, Value) {
    let mut request = http.request(method, url);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request.send().await.unwrap();
    let status = response.status();
    (status, response.json().await.unwrap_or(Value::Null))
}

impl World {
    /// Something the App asks the Task Hub itself, such as its list of machines.
    async fn hub_call(&self, method: Method, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        call(&self.http, method, &format!("{}{path}", self.hub), Some(&self.app.token), body).await
    }

    fn seal_request(&self, app: &App, envelope: &Envelope) -> Sealed {
        seal(app.id, &app.signing, self.machine_id, &self.machine.sealing, app.counter.next(), &envelope.to_bytes()).unwrap()
    }

    async fn relay_send(&self, app: &App, message: Sealed) -> StatusCode {
        let body = serde_json::to_value(RelaySend { message }).unwrap();
        call(&self.http, Method::POST, &format!("{}/v1/relay/send", self.hub), Some(&app.token), Some(body)).await.0
    }

    /// What is waiting for the App at the Task Hub, opened and checked.
    async fn relay_receive(&self, app: &App) -> Vec<Envelope> {
        let confirmed = std::mem::take(&mut *app.received.lock().unwrap());
        let request = RelayReceive { ephemeral: false, device: Some(app.id), received: confirmed, wait: false };
        let (status, body) = call(
            &self.http,
            Method::POST,
            &format!("{}/v1/relay/receive", self.hub),
            Some(&app.token),
            Some(serde_json::to_value(request).unwrap()),
        )
        .await;
        assert!(status.is_success(), "{status} {body}");
        let batch: RelayBatch = serde_json::from_value(body).unwrap();
        let mut envelopes = Vec::new();
        for item in batch.messages {
            app.received.lock().unwrap().push(item.id);
            let opened = open(&item.message, app.id, &app.sealing, &self.machine.signing).expect("only the machine can have written this");
            envelopes.push(Envelope::from_bytes(&opened.body).unwrap());
        }
        envelopes
    }

    /// One request from the App to the machine and its answer, both sealed and
    /// both carried by the Task Hub.
    async fn ask(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        match self.ask_as(&self.app, method, path, body).await {
            Some(answer) => answer,
            None => panic!("the machine did not answer {method} {path}"),
        }
    }

    /// The same from another App, which the machine may not answer at all, nor the Task Hub carry.
    async fn ask_as(&self, app: &App, method: &str, path: &str, body: Option<Value>) -> Option<(u16, Value)> {
        let id = Uuid::new_v4();
        let request = Envelope::Request { id, method: method.to_string(), path: path.to_string(), body, since: None, app_version: None };
        if !self.relay_send(app, self.seal_request(app, &request)).await.is_success() {
            return None;
        }
        self.engine.receive_once(false).await.unwrap();
        self.relay_receive(app).await.into_iter().find_map(|envelope| match envelope {
            Envelope::Response { id: answered, status, body, .. } if answered == id => Some((status, body)),
            _ => None,
        })
    }

    async fn get(&self, path: &str) -> Value {
        let (status, body) = self.ask("GET", path, None).await;
        assert_eq!(status, 200, "GET {path}: {body}");
        body
    }

    fn project_id(&self) -> Uuid {
        self.project["id"].as_str().unwrap().parse().unwrap()
    }

    async fn new_card(&self) -> String {
        let (status, card) = self.ask("POST", "/v1/cards", Some(json!({ "project_id": self.project["id"] }))).await;
        assert_eq!(status, 200, "{card}");
        card["id"].as_str().unwrap().to_string()
    }

    async fn card(&self, id: &str) -> Value {
        self.get(&format!("/v1/cards/{id}")).await
    }

    /// What the App does when the user presses a button: it reads the Card, signs
    /// the text with the names on screen and the message it answers, and sends it.
    async fn press(&self, card_id: &str, kind: InstructionKind, text: String, project_name: &str) -> (u16, Value) {
        let detail = self.card(card_id).await;
        let card = &detail["card"];
        let answers = detail["messages"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|message| message["role"] == "project_agent")
            .and_then(|message| message["text"].as_str());
        let target = Target {
            machine_id: self.machine_id,
            machine_name: self.machine_name.clone(),
            project_id: card["project_id"].as_str().unwrap().parse().unwrap(),
            project_name: project_name.to_string(),
            card_id: card_id.parse().unwrap(),
            session_id: card["session_id"].as_str().map(str::to_string),
            model: None,
            effort: None,
            from: None,
        };
        let cancels = (kind == InstructionKind::Cancel)
            .then(|| card["current_instruction"].as_str().and_then(|id| id.parse().ok()))
            .flatten();
        let signed = SignedInstruction::sign(&self.app.signing, kind, self.app.id, target, cancels, answers, text);
        self.ask("POST", &format!("/v1/cards/{card_id}/instructions"), Some(serde_json::to_value(signed).unwrap())).await
    }

    /// Waits until the machine's Project Agent has stopped.
    async fn machine_rests(&self) {
        for _ in 0..1000 {
            if !self.engine.is_busy(self.project_id()) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the run did not finish");
    }

    /// With the folder gone, a run fails before any agent is started.
    fn remove_project_folder(&mut self) {
        self.folder = None;
    }
}

fn stage(detail: &Value) -> &str {
    detail["card"]["stage"].as_str().unwrap()
}

fn messages(detail: &Value, role: &str) -> Vec<String> {
    detail["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == role)
        .map(|message| message["text"].as_str().unwrap().to_string())
        .collect()
}

/// Pairs an App with the machine, as a phone does it by scanning the QR code the Bridge Service
/// shows. Returns the machine's keys once the App has verified them.
async fn pair(http: &reqwest::Client, hub: &str, engine: &Engine, app: &App) -> PairingClaimResponse {
    let shown = engine.start_pairing();
    engine.poll_once().await.unwrap();
    let code = PairingCode::decode(&shown.code).unwrap();
    let identity = AppIdentity { device_name: "TEST-APP".to_string(), account_email: String::new() };
    let claim = PairingClaimRequest {
        pairing_id: code.pairing_id(),
        app_id: app.id,
        mac: code.mac(app.id, &app.keys(), &identity),
        identity,
        app_public_key: app.keys().signing,
        app_sealing_key: app.keys().sealing,
    };
    let (status, reply) =
        call(http, Method::POST, &format!("{hub}/v1/pairing/claim"), Some(&app.token), Some(serde_json::to_value(claim).unwrap())).await;
    assert!(status.is_success(), "{status} {reply}");
    let reply: PairingClaimResponse = serde_json::from_value(reply).unwrap();
    assert!(code.matches_machine(&reply.keys()), "the Task Hub handed over the keys the machine showed");
    app.names(http, hub, vec![reply.machine_id]).await;
    engine.poll_once().await.unwrap();
    engine.poll_once().await.unwrap();
    reply
}

async fn world() -> World {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hub = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let task_hub = unimatrix_hub::Hub::open(":memory:").unwrap();
    tokio::spawn(async move { unimatrix_hub::serve(listener, task_hub).await.unwrap() });

    let http = reqwest::Client::new();
    let app = App::registered(&http, &hub).await;

    let data = tempfile::tempdir().unwrap();
    let engine = Engine::open(data.path()).unwrap();
    engine.set_hub_url(&hub).unwrap();
    let folder = tempfile::tempdir().unwrap();
    engine
        .add_project("Sample", folder.path().to_str().unwrap(), Harness::Claude, Access::EditFolder)
        .unwrap();

    let paired = pair(&http, &hub, &engine, &app).await;
    let mut world = World {
        hub,
        http,
        app,
        engine,
        machine_id: paired.machine_id,
        machine: paired.keys(),
        machine_name: paired.machine_name,
        project: Value::Null,
        folder: Some(folder),
        _data: data,
    };
    world.project = world.get("/v1/projects").await[0].clone();
    assert_eq!(world.project["name"], "Sample");
    world
}

#[tokio::test]
async fn pairing_links_the_app_and_removing_it_on_the_machine_unlinks_it() {
    let world = world().await;
    let linked = |machines: &Value| machines[0]["linked_apps"].as_array().unwrap().iter().any(|app| *app == world.app.id.to_string());
    assert!(linked(&world.hub_call(Method::GET, "/v1/machines", None).await.1));

    world.engine.revoke_app(world.app.id).unwrap();
    world.engine.poll_once().await.unwrap();
    assert!(!linked(&world.hub_call(Method::GET, "/v1/machines", None).await.1));
}

#[tokio::test]
async fn an_app_that_has_just_paired_is_told_it_may_ask() {
    let world = world().await;
    tokio::spawn(world.engine.clone().run_forever());
    // Whatever the machine had to say before this is said.
    tokio::time::sleep(Duration::from_millis(600)).await;

    let phone = App::registered(&world.http, &world.hub).await;
    pair(&world.http, &world.hub, &world.engine, &phone).await;
    for _ in 0..50 {
        if world.relay_receive(&phone).await.iter().any(|envelope| matches!(envelope, Envelope::Changed { .. })) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the machine did not tell the App it had just paired with");
}

#[tokio::test]
async fn a_message_travels_sealed_to_the_machine_and_its_outcome_comes_back() {
    let mut world = world().await;
    world.remove_project_folder();
    let card = world.new_card().await;
    let (status, queued) = world.press(&card, InstructionKind::Message, "Say hello.".to_string(), "Sample").await;
    assert_eq!((status, stage(&queued)), (200, "queued"), "{queued}");

    world.machine_rests().await;
    let detail = world.card(&card).await;
    // The machine accepted the seal, the signature and the names, then could
    // not run in a folder that is gone.
    let reported = messages(&detail, "system");
    assert_eq!(reported.len(), 1, "{detail}");
    assert!(reported[0].contains("does not exist"), "{reported:?}");
    assert_eq!(stage(&detail), "drafting");
}

#[tokio::test]
async fn work_addressed_to_a_project_under_another_name_is_refused_by_the_machine() {
    let mut world = world().await;
    world.remove_project_folder();
    let card = world.new_card().await;
    assert_eq!(world.press(&card, InstructionKind::Message, "Say hello.".to_string(), "Scratch").await.0, 200);
    world.machine_rests().await;
    assert_eq!(
        messages(&world.card(&card).await, "system"),
        vec!["Rejected by the Bridge Service: the App showed this project as \"Scratch\", but on this machine it is \"Sample\".".to_string()]
    );
}

#[tokio::test]
async fn the_task_hub_never_holds_the_work_and_cannot_alter_or_replay_it() {
    let world = world().await;
    let secret = "Rewrite the billing module, and tell nobody.";
    let titled = |cards: &Value| cards.as_array().unwrap().iter().filter(|card| card["title"] == secret).count();

    // What the Task Hub is handed does not contain what the user said.
    let request = Envelope::Request {
        id: Uuid::new_v4(),
        method: "POST".to_string(),
        path: "/v1/cards".to_string(),
        body: Some(json!({ "project_id": world.project["id"], "title": secret })),
        since: None,
        app_version: None,
    };
    let sealed = world.seal_request(&world.app, &request);
    assert!(!serde_json::to_string(&sealed).unwrap().contains("billing"));

    // A message changed on the way is dropped by the machine.
    let mut changed = sealed.clone();
    changed.content = changed.content.replace('A', "B").replace('a', "b");
    assert!(world.relay_send(&world.app, changed).await.is_success());
    world.engine.receive_once(false).await.unwrap();
    assert!(world.relay_receive(&world.app).await.is_empty(), "a changed message gets no answer");
    assert_eq!(titled(&world.get("/v1/cards").await), 0);

    // A message held back longer than a moment is refused, as a copy would be.
    let held_back = world.app.counter.next() - unimatrix_bridge_core::store::COUNTER_WINDOW_MS - 1_000;
    let held = seal(world.app.id, &world.app.signing, world.machine_id, &world.machine.sealing, held_back, &request.to_bytes()).unwrap();
    assert!(world.relay_send(&world.app, held).await.is_success());
    world.engine.receive_once(false).await.unwrap();
    assert!(world.relay_receive(&world.app).await.is_empty(), "a message from long before the last one is not accepted");
    assert_eq!(titled(&world.get("/v1/cards").await), 0);

    // One that arrives a moment after a newer one, as when the App also reaches the
    // machine directly, is applied once, however often the Task Hub passes it on.
    // The unchanged original was sealed before the App's last request.
    for _ in 0..2 {
        assert!(world.relay_send(&world.app, sealed.clone()).await.is_success());
    }
    world.engine.receive_once(false).await.unwrap();
    let answers = world.relay_receive(&world.app).await;
    assert_eq!(answers.len(), 1, "the second copy is ignored");
    assert_eq!(titled(&world.get("/v1/cards").await), 1);
}

#[tokio::test]
async fn an_app_that_has_not_paired_cannot_even_leave_the_machine_a_message() {
    let world = world().await;
    // A second App, registered with the same Task Hub but never paired. Naming the machine is not
    // enough: the machine has to name it too.
    let second = App::registered(&world.http, &world.hub).await;
    second.names(&world.http, &world.hub, vec![world.machine_id]).await;
    let request = Envelope::Request { id: Uuid::new_v4(), method: "GET".into(), path: "/v1/cards".into(), body: None, since: None, app_version: None };
    assert_eq!(world.relay_send(&second, world.seal_request(&second, &request)).await, StatusCode::NOT_FOUND);
    world.engine.receive_once(false).await.unwrap();
    assert!(world.relay_receive(&second).await.is_empty());

    // Once it has paired in front of the machine, it is answered.
    let paired = pair(&world.http, &world.hub, &world.engine, &second).await;
    assert_eq!(paired.keys(), world.machine);
    let request = Envelope::Request { id: Uuid::new_v4(), method: "GET".into(), path: "/v1/cards".into(), body: None, since: None, app_version: None };
    assert!(world.relay_send(&second, world.seal_request(&second, &request)).await.is_success());
    world.engine.receive_once(false).await.unwrap();
    assert_eq!(world.relay_receive(&second).await.len(), 1);
}

#[tokio::test]
async fn the_machine_tells_its_apps_when_something_changes() {
    let world = world().await;
    world.new_card().await;
    world.relay_receive(&world.app).await;
    world.engine.announce().await;
    let notes = world.relay_receive(&world.app).await;
    assert!(matches!(notes.as_slice(), [Envelope::Changed { .. }]), "{notes:?}");

    // An App that already has the latest is told so and is not sent it all again.
    let Envelope::Changed { revision } = notes[0] else { unreachable!() };
    let id = Uuid::new_v4();
    let request = Envelope::Request { id, method: "GET".into(), path: "/v1/cards".into(), body: None, since: Some(revision), app_version: None };
    world.relay_send(&world.app, world.seal_request(&world.app, &request)).await;
    world.engine.receive_once(false).await.unwrap();
    let answers = world.relay_receive(&world.app).await;
    assert!(matches!(answers.as_slice(), [Envelope::Response { unchanged: true, .. }]), "{answers:?}");
}

#[tokio::test]
async fn a_machine_the_app_removes_is_cut_off_and_keeps_its_cards() {
    let world = world().await;
    let card = world.new_card().await;
    // Remove in the App: it forgets the machine, and stops naming it to the Task Hub.
    world.app.names(&world.http, &world.hub, vec![]).await;
    assert_eq!(world.hub_call(Method::GET, "/v1/machines", None).await.1, json!([]));

    let request = Envelope::Request { id: Uuid::new_v4(), method: "GET".into(), path: "/v1/cards".into(), body: None, since: None, app_version: None };
    assert_eq!(world.relay_send(&world.app, world.seal_request(&world.app, &request)).await, StatusCode::NOT_FOUND);
    // The Card never left the machine.
    let (status, kept) = world.engine.cards().call("GET", &format!("/v1/cards/{card}"), None).await;
    assert_eq!((status, kept["card"]["id"].as_str()), (200, Some(card.as_str())));
}

/// The App's side of pairing by short code through the Task Hub. It opens the code's slot, waits
/// for the machine's message, answers it once the machine proved the code, and waits for the last.
/// A wrong proof burns the code: the App closes the slot. Gives the machine, or why not.
async fn show_code(world: &World, app: &App, code: &ShortCode, typed: &str) -> Result<Introduction, String> {
    exchange(world, app, code, || world.engine.pair_with_code(typed).unwrap()).await
}

/// The same, with the code typed on the machine however `type_it` types it.
async fn exchange(world: &World, app: &App, code: &ShortCode, type_it: impl FnOnce()) -> Result<Introduction, String> {
    let slot = code.slot();
    let (mut opener, opening) = Opener::new(code.clone(), app.introduction("Pixel 9"), unix_now());
    let at = |path: &str| format!("{}/v1/pairing/{slot}{path}", world.hub);
    let say = |message: String| serde_json::to_value(PairingSay { message }).unwrap();
    let hear = |after: usize| serde_json::to_value(PairingHear { after, wait: true }).unwrap();
    let (status, _) = call(&world.http, Method::PUT, &at(""), Some(&app.token), Some(say(opening))).await;
    assert!(status.is_success());
    type_it();

    let (_, heard) = call(&world.http, Method::POST, &at("/hear"), Some(&app.token), Some(hear(0))).await;
    let heard: PairingHeard = serde_json::from_value(heard).unwrap();
    let answer = match opener.take_join(&heard.messages[0], unix_now()) {
        Ok(answer) => answer,
        Err(error) => {
            call(&world.http, Method::DELETE, &at(""), Some(&app.token), None).await;
            return Err(error.to_string());
        }
    };
    call(&world.http, Method::POST, &at(""), Some(&app.token), Some(say(answer))).await;
    let (_, heard) = call(&world.http, Method::POST, &at("/hear"), Some(&app.token), Some(hear(1))).await;
    let heard: PairingHeard = serde_json::from_value(heard).unwrap();
    let machine = opener.take_done(&heard.messages[0]).map_err(|error| error.to_string())?;
    call(&world.http, Method::DELETE, &at(""), Some(&app.token), None).await;
    Ok(machine)
}

/// What became of the code typed on the machine, once it is settled.
async fn settled(engine: &Engine) -> CodePairing {
    for _ in 0..200 {
        let now = engine.code_pairing();
        if !matches!(now, CodePairing::Waiting | CodePairing::Idle) {
            return now;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the machine never settled the code");
}

/// The App shows a short code, the user types it on the machine, and the two exchange their keys
/// through the Task Hub. Then the App reaches the machine with nothing else to do.
#[tokio::test]
async fn an_app_pairs_by_the_short_code_it_shows() {
    let world = world().await;
    let phone = App::registered(&world.http, &world.hub).await;
    let code = ShortCode::generate();
    let machine = show_code(&world, &phone, &code, &code.to_string().to_lowercase()).await.unwrap();
    assert_eq!((machine.id, machine.keys.clone()), (world.machine_id, world.machine.clone()), "the keys the machine has");
    assert_eq!(settled(&world.engine).await, CodePairing::Paired { app: "Pixel 9".into() });
    let trusted = world.engine.trusted_apps().unwrap();
    let kept = trusted.iter().find(|app| app.app_id == phone.id).expect("the machine trusts the App");
    assert_eq!((kept.public_key.clone(), kept.sealing_key.clone(), kept.device_name.as_str()), (phone.keys().signing, phone.keys().sealing, "Pixel 9"));

    phone.names(&world.http, &world.hub, vec![machine.id]).await;
    world.engine.poll_once().await.unwrap();
    let request = Envelope::Request { id: Uuid::new_v4(), method: "GET".into(), path: "/v1/cards".into(), body: None, since: None, app_version: None };
    assert!(world.relay_send(&phone, world.seal_request(&phone, &request)).await.is_success());
    world.engine.receive_once(false).await.unwrap();
    assert_eq!(world.relay_receive(&phone).await.len(), 1);
}

/// Someone the owner invites to plan on one project pairs by the code their App shows, reaches that project
/// alone through the Task Hub, can't approve work there while the owner can, and is cut off when removed.
#[tokio::test]
async fn someone_invited_to_plan_on_one_project_reaches_only_that() {
    let world = world().await;
    let other = tempfile::tempdir().unwrap();
    world.engine.add_project("Other", other.path().to_str().unwrap(), Harness::Claude, Access::EditFolder).unwrap();
    let anna = App::registered(&world.http, &world.hub).await;
    let code = ShortCode::generate();
    let invite = Invite { name: "Anna".into(), projects: HashMap::from([(world.project_id(), Role::Plan)]) };
    let machine = exchange(&world, &anna, &code, || world.engine.invite(&code.to_string(), invite).unwrap()).await.unwrap();
    assert!(matches!(settled(&world.engine).await, CodePairing::Paired { .. }));
    anna.names(&world.http, &world.hub, vec![machine.id]).await;
    world.engine.poll_once().await.unwrap();

    let (status, projects) = world.ask_as(&anna, "GET", "/v1/projects", None).await.expect("answered");
    assert_eq!(status, 200);
    assert_eq!(projects.as_array().unwrap().len(), 1, "{projects}");
    assert_eq!((projects[0]["name"].as_str(), projects[0]["role"].as_str()), (Some("Sample"), Some("plan")));
    assert_eq!(world.get("/v1/projects").await.as_array().unwrap().len(), 2, "the owner sees both");

    // A conversation the owner started: Anna writes in it, and her Proceed is refused where the owner's goes.
    let card = world.new_card().await;
    let target = Target {
        machine_id: world.machine_id,
        machine_name: world.machine_name.clone(),
        project_id: world.project_id(),
        project_name: "Sample".into(),
        card_id: card.parse().unwrap(),
        session_id: None,
        model: None,
        effort: None,
        from: None,
    };
    let signed = |kind: InstructionKind, text: &str| SignedInstruction::sign(&anna.signing, kind, anna.id, target.clone(), None, None, text.to_string());
    let path = format!("/v1/cards/{card}/instructions");
    let (status, refused) = world.ask_as(&anna, "POST", &path, Some(serde_json::to_value(signed(InstructionKind::Proceed, "The plan.")).unwrap())).await.unwrap();
    assert_eq!(status, 403, "{refused}");
    let (status, written) = world.ask_as(&anna, "POST", &path, Some(serde_json::to_value(signed(InstructionKind::Message, "Use blue buttons.")).unwrap())).await.unwrap();
    assert_eq!(status, 200, "{written}");
    assert_eq!(written["messages"].as_array().unwrap().last().unwrap()["author"], "Anna");
    assert_eq!(world.press(&card, InstructionKind::Message, "Carry on.".into(), "Sample").await.0, 200, "the owner writes as ever");

    // Removed, she is answered no more.
    world.engine.set_person(anna.id, None, HashMap::new()).unwrap();
    world.engine.poll_once().await.unwrap();
    assert!(world.ask_as(&anna, "GET", "/v1/projects", None).await.is_none());
}

/// With the Task Hub on at both ends and the App on the same computer, the App's first message
/// reaches the machine both ways at once: through the slot, and offered directly. Whichever way
/// the machine answers first carries the exchange, and the other stands down, so the pairing holds.
#[tokio::test(flavor = "multi_thread")]
async fn a_code_that_arrives_both_ways_at_once_pairs_once() {
    use unimatrix_protocol::{direct, pairing::DirectPairing};
    let world = world().await;
    let found = tempfile::tempdir().unwrap();
    let options = unimatrix_bridge_core::DirectOptions { port: 0, network: false, discovery_dir: Some(found.path().to_path_buf()) };
    let port = world.engine.serve_directly(options).await.unwrap();
    let direct_at = format!("http://127.0.0.1:{port}{}", direct::CODE_PAIR);
    for round in 0..4 {
        let phone = App::registered(&world.http, &world.hub).await;
        let code = ShortCode::generate();
        let slot = code.slot();
        let (mut opener, opening) = Opener::new(code.clone(), phone.introduction("Pixel 9"), unix_now());
        let at = |path: &str| format!("{}/v1/pairing/{slot}{path}", world.hub);
        let say = |message: String| serde_json::to_value(PairingSay { message }).unwrap();
        let hear = |after: usize| serde_json::to_value(PairingHear { after, wait: true }).unwrap();
        call(&world.http, Method::PUT, &at(""), Some(&phone.token), Some(say(opening.clone()))).await;
        world.engine.pair_with_code(&code.to_string()).unwrap();
        // Offered directly at once, racing the machine's own call to the Task Hub.
        let offer = serde_json::to_value(DirectPairing { slot: slot.clone(), message: opening.clone() }).unwrap();
        let (status, offered) = call(&world.http, Method::POST, &direct_at, None, Some(offer)).await;
        let machine = if status.is_success() {
            let answer = opener.take_join(offered["message"].as_str().unwrap(), unix_now()).unwrap();
            let reply = serde_json::to_value(DirectPairing { slot: slot.clone(), message: answer }).unwrap();
            let (status, done) = call(&world.http, Method::POST, &direct_at, None, Some(reply)).await;
            assert!(status.is_success(), "round {round}: {done}");
            opener.take_done(done["message"].as_str().unwrap()).unwrap()
        } else {
            assert_eq!(status, StatusCode::CONFLICT, "round {round}: {offered}");
            let (_, heard) = call(&world.http, Method::POST, &at("/hear"), Some(&phone.token), Some(hear(0))).await;
            let heard: PairingHeard = serde_json::from_value(heard).unwrap();
            let answer = opener.take_join(&heard.messages[0], unix_now()).unwrap();
            call(&world.http, Method::POST, &at(""), Some(&phone.token), Some(say(answer))).await;
            let (_, heard) = call(&world.http, Method::POST, &at("/hear"), Some(&phone.token), Some(hear(1))).await;
            let heard: PairingHeard = serde_json::from_value(heard).unwrap();
            opener.take_done(&heard.messages[0]).unwrap()
        };
        call(&world.http, Method::DELETE, &at(""), Some(&phone.token), None).await;
        assert_eq!(machine.id, world.machine_id, "round {round}");
        assert_eq!(settled(&world.engine).await, CodePairing::Paired { app: "Pixel 9".into() }, "round {round}");
        assert!(world.engine.trusted_apps().unwrap().iter().any(|app| app.app_id == phone.id), "round {round}");
    }
}

/// A wrong code fails at the App, which burns it: the machine says so, trusts nothing, and the
/// right code typed after it finds the code used.
#[tokio::test]
async fn a_wrong_short_code_burns_the_code() {
    let world = world().await;
    let phone = App::registered(&world.http, &world.hub).await;
    let code = ShortCode::generate();
    let wrong = format!("{}00000", code.slot());
    assert_eq!(show_code(&world, &phone, &code, &wrong).await.unwrap_err(), "That code didn't match.");
    assert!(matches!(settled(&world.engine).await, CodePairing::Failed { reason } if reason.contains("didn't work")));
    assert!(world.engine.trusted_apps().unwrap().iter().all(|app| app.app_id != phone.id));

    world.engine.pair_with_code(&code.to_string()).unwrap();
    assert!(matches!(settled(&world.engine).await, CodePairing::Failed { reason } if reason.contains("used or has run out")), "the code is burned");
    assert!(world.engine.pair_with_code("D4S1-DFR").is_err(), "not a code at all");
}

/// The whole path with a real agent, through a Task Hub: a message, the agent's
/// plan, Proceed, the work, and a follow-up in the same session. It starts
/// The board, end to end through the Task Hub: an idea briefed by Opus on request goes to To do,
/// and with a second card in Next, Start runs both as one task in one conversation, which works
/// without a plan first, and both cards move themselves to Done. Starts real Claude Code sessions.
#[tokio::test]
#[ignore = "starts real Claude Code sessions"]
async fn real_board_cards_are_briefed_started_together_and_done() {
    let world = world().await;
    let folder = world.folder.as_ref().unwrap().path().to_path_buf();
    std::fs::write(folder.join("greeting.txt"), "Hello\n").unwrap();
    let project = world.project_id();
    let tasks = format!("/v1/projects/{project}/tasks");
    let note = "greeting.txt should say Hello Robin instead of Hello. Nothing else changes.";
    let (status, made) = world.ask("POST", &tasks, Some(json!({ "title": "Greet Robin", "note": note }))).await;
    assert_eq!(status, 200, "{made}");
    assert_eq!((made["lane"].as_str(), made["briefing"].as_bool()), (Some("ideas"), Some(false)), "an idea waits to be briefed");
    let id = made["id"].as_str().unwrap().to_string();
    let (status, asked) = world.ask("POST", &format!("{tasks}/{id}/brief"), None).await;
    assert_eq!((status, asked["briefing"].as_bool()), (200, Some(true)), "{asked}");
    let find = |listed: &Value, id: &str| listed.as_array().unwrap().iter().find(|task| task["id"] == id).cloned().unwrap();
    let mut briefed = Value::Null;
    for _ in 0..120 {
        let task = find(&world.get(&tasks).await, &id);
        if task["briefing"] == false && !task["brief"].as_str().unwrap_or_default().is_empty() {
            briefed = task;
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert!(briefed["brief"].as_str().unwrap_or_default().contains("Robin"), "Opus wrote the brief: {briefed}");
    assert_eq!(briefed["lane"], "todo", "and the idea went to To do");
    // A second card, briefed by hand, and both into Next.
    let (_, second) = world.ask("POST", &tasks, Some(json!({ "title": "Farewell", "lane": "todo", "brief": "Create farewell.txt containing the single word Goodbye." }))).await;
    let second_id = second["id"].as_str().unwrap().to_string();
    for card in [&id, &second_id] {
        let (status, moved) = world.ask("POST", &format!("{tasks}/{card}"), Some(json!({ "lane": "next" }))).await;
        assert_eq!((status, moved["lane"].as_str()), (200, Some("next")), "{moved}");
    }
    let (status, ready) = world.ask("POST", &format!("{tasks}/start"), None).await;
    assert_eq!(status, 200, "{ready}");
    let card_id = ready["card"]["id"].as_str().unwrap().to_string();
    let text = ready["text"].as_str().unwrap().to_string();
    let (status, started) = world.press(&card_id, InstructionKind::Proceed, text.clone(), "Sample").await;
    assert_eq!(status, 200, "{started}");
    assert_eq!(world.press(&card_id, InstructionKind::Proceed, text.clone(), "Sample").await.0, 409, "a second start is refused");
    let (mut done, mut moved_while_working) = (false, false);
    for _ in 0..300 {
        let detail = world.card(&card_id).await;
        if detail["card"]["ask"]["kind"] == "permission" {
            let permit = json!({ "ask": detail["card"]["ask"]["id"], "allow": true }).to_string();
            world.press(&card_id, InstructionKind::Permit, permit, "Sample").await;
        }
        assert_ne!(detail["card"]["ask"]["kind"], "plan", "no second plan: {detail}");
        let listed = world.get(&tasks).await;
        let in_done = [&id, &second_id].iter().filter(|card| find(&listed, card)["lane"] == "done").count();
        // A card in Done while its conversation still works was moved there by the agent, told which cards are its own.
        if in_done > 0 && detail["card"]["stage"] == "running" {
            moved_while_working = true;
        }
        if in_done == 2 {
            done = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
    assert!(done, "both cards moved to Done");
    println!("moved to Done by the agent while it worked: {moved_while_working}");
    assert!(moved_while_working, "the agent moved its cards to Done itself, before its turn ended");
    assert!(std::fs::read_to_string(folder.join("greeting.txt")).unwrap().contains("Robin"), "one conversation did the first card's work");
    assert!(std::fs::read_to_string(folder.join("farewell.txt")).unwrap_or_default().contains("Goodbye"), "and the second's");
}

/// Asked in plain words to put something on the board, a real Claude Code conversation adds the card
/// at once, without a plan, and Opus writes its brief from the agent's note, through the engine
/// as a note from an App is. Starts real Claude Code sessions.
#[tokio::test]
#[ignore = "starts real Claude Code sessions"]
async fn a_real_agent_adds_a_card_without_a_plan_and_it_gets_its_brief() {
    let world = world().await;
    let project = world.project_id();
    let card = world.new_card().await;
    let ask = "Put this on the board in To do for later, with a note: greeting.txt should say Hello Robin instead of Hello. Don't do it now.";
    assert_eq!(world.press(&card, InstructionKind::Message, ask.into(), "Sample").await.0, 200);
    let mut briefed = Value::Null;
    for _ in 0..300 {
        let detail = world.card(&card).await;
        assert_ne!(detail["card"]["ask"]["kind"], "plan", "no plan for a card: {detail}");
        let listed = world.get(&format!("/v1/projects/{project}/tasks")).await;
        if let Some(task) = listed.as_array().unwrap().iter().find(|task| task["briefing"] == false && !task["brief"].as_str().unwrap_or_default().is_empty()) {
            briefed = task.clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
    assert_eq!(briefed["lane"], "todo", "the card is in To do: {briefed}");
    assert!(briefed["brief"].as_str().unwrap_or_default().contains("Robin"), "Opus wrote its brief from the agent's note: {briefed}");
    assert!(!world.folder.as_ref().unwrap().path().join("greeting.txt").exists(), "nothing was done yet");
}

/// Two conversations in one project plan at the same time, since before Proceed they only read.
/// Both are then given Proceed: the first changes the folder, and the second waits until its turn
/// is over. Starts two real Claude Code sessions.
#[tokio::test]
#[ignore = "starts real Claude Code sessions"]
async fn two_real_conversations_plan_at_once_and_change_the_folder_in_turn() {
    let world = world().await;
    let folder = world.folder.as_ref().unwrap().path().to_path_buf();
    let (first, second) = (world.new_card().await, world.new_card().await);
    for (card, file) in [(&first, "first.txt"), (&second, "second.txt")] {
        let ask = format!("Create a file named {file} in this folder containing the single word hello. Nothing else. Do not ask me anything: present your plan for approval.");
        assert_eq!(world.press(card, InstructionKind::Message, ask, "Sample").await.0, 200);
    }
    // Both reach their plans while the other's turn is still open, waiting on its plan.
    let mut plans = [None, None];
    for _ in 0..300 {
        for (index, card) in [&first, &second].into_iter().enumerate() {
            let detail = world.card(card).await;
            if detail["card"]["ask"]["kind"] == "plan" {
                plans[index] = detail["card"]["ask"]["plan"].as_str().map(str::to_string);
            }
        }
        if plans.iter().all(Option::is_some) {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let [Some(first_plan), Some(second_plan)] = plans else { panic!("both conversations should plan at once: {plans:?}") };
    assert!(!folder.join("first.txt").exists() && !folder.join("second.txt").exists(), "nothing changes before Proceed");

    assert_eq!(world.press(&first, InstructionKind::Proceed, first_plan, "Sample").await.0, 200);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(world.press(&second, InstructionKind::Proceed, second_plan, "Sample").await.0, 200);
    let mut waited = false;
    for _ in 0..300 {
        let (one, two) = (world.card(&first).await, world.card(&second).await);
        // What either asks to run on the way is allowed.
        for (card, detail) in [(&first, &one), (&second, &two)] {
            if detail["card"]["ask"]["kind"] == "permission" {
                let permit = json!({ "ask": detail["card"]["ask"]["id"], "allow": true }).to_string();
                world.press(card, InstructionKind::Permit, permit, "Sample").await;
            }
        }
        if stage(&one) == "running" && stage(&two) == "queued" {
            waited = true;
        }
        if folder.join("first.txt").exists() && folder.join("second.txt").exists() && stage(&two) == "your_turn" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(folder.join("first.txt").exists() && folder.join("second.txt").exists(), "both carried out their plans");
    assert!(waited, "the second Proceed waited while the first changed the folder");
}

/// Claude Code on the machine's default model and uses the usage allowance.
#[tokio::test]
#[ignore = "starts a real Claude Code session"]
async fn a_real_agent_plans_proceeds_and_answers_a_follow_up() {
    let world = world().await;
    let folder = world.folder.as_ref().unwrap().path().to_path_buf();
    let card = world.new_card().await;
    let ask = "Create a file named probe.txt in this folder containing the single word hello. Nothing else. Do not ask me anything: present your plan for approval.";
    assert_eq!(world.press(&card, InstructionKind::Message, ask.to_string(), "Sample").await.0, 200);

    // Waits for the agent's plan, or for the end of its turn. What it asks to run on the way, such
    // as a command to check its work that an Edit-this-folder project does not allow by itself, is allowed.
    let settle = |wants_plan: bool| {
        let (world, card) = (&world, card.clone());
        async move {
            for _ in 0..300 {
                let detail = world.card(&card).await;
                if stage(&detail) == "your_turn" {
                    let ask = &detail["card"]["ask"];
                    match ask["kind"].as_str() {
                        Some("permission") => {
                            let permit = json!({ "ask": ask["id"], "allow": true }).to_string();
                            assert_eq!(world.press(&card, InstructionKind::Permit, permit, "Sample").await.0, 200);
                            continue;
                        }
                        Some("plan") if wants_plan => return detail,
                        None if !wants_plan => return detail,
                        _ => {}
                    }
                }
                assert_ne!(stage(&detail), "history", "{detail}");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            panic!("the conversation did not settle");
        }
    };

    let planned = settle(true).await;
    assert_eq!(planned["card"]["ask"]["kind"], "plan", "{planned}");
    assert!(!folder.join("probe.txt").exists(), "nothing changes before Proceed");
    let session = planned["card"]["session_id"].as_str().unwrap().to_string();

    let plan = planned["card"]["ask"]["plan"].as_str().unwrap().to_string();
    let (status, proceeded) = world.press(&card, InstructionKind::Proceed, plan, "Sample").await;
    assert_eq!(status, 200, "{proceeded}");
    let worked = settle(false).await;
    assert!(folder.join("probe.txt").exists(), "Proceed let it write the file: {worked}");

    let (status, reply) = world.press(&card, InstructionKind::Message, "Reply with the single word DONE and change nothing.".to_string(), "Sample").await;
    assert_eq!(status, 200, "{reply}");
    let answered = settle(false).await;
    assert_eq!(answered["card"]["session_id"], session, "the follow-up continues the same session");
    assert!(messages(&answered, "system").is_empty(), "{answered}");
}

/// A user thinking aloud gets a reply, and another to the next message, with no plan and nothing changed:
/// plan mode's rule to end every turn with a question or a plan gives way to talking it over.
/// Claude Code on the machine's default model and uses the usage allowance.
#[tokio::test]
#[ignore = "starts a real Claude Code session"]
async fn a_real_agent_talks_it_over_without_a_plan() {
    let world = world().await;
    let folder = world.folder.as_ref().unwrap().path().to_path_buf();
    let card = world.new_card().await;

    // Waits for the end of the agent's turn, which must end with a reply rather than a plan or a question.
    let reply = || {
        let (world, card) = (&world, card.clone());
        async move {
            for _ in 0..300 {
                let detail = world.card(&card).await;
                if stage(&detail) == "your_turn" {
                    assert!(detail["card"]["ask"]["kind"].is_null(), "a reply, not an ask: {detail}");
                    return detail;
                }
                assert_ne!(stage(&detail), "history", "{detail}");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            panic!("the conversation did not settle");
        }
    };

    let musing = "I'm weighing whether a greeting file in this folder should say hello or hi. What do you think?";
    assert_eq!(world.press(&card, InstructionKind::Message, musing.to_string(), "Sample").await.0, 200);
    let first = reply().await;
    let said = messages(&first, "project_agent");
    println!("first reply: {said:?}");
    assert!(!said.is_empty(), "the agent replied: {first}");

    let back = "Hi feels a bit casual to me though. Would hello sound stiff?";
    assert_eq!(world.press(&card, InstructionKind::Message, back.to_string(), "Sample").await.0, 200);
    let second = reply().await;
    let said_again = messages(&second, "project_agent");
    println!("second reply: {said_again:?}");
    assert!(said_again.len() > said.len(), "and replied again: {second}");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0, "nothing changed while talking");
}
