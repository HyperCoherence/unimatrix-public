//! Tests of the Task Hub's rules, against a database in memory.

use super::*;
use std::net::{IpAddr, Ipv4Addr};
use unimatrix_protocol::{
    generate_key, pairing::{DeviceKind, Introduction, Joiner, Opener, PairingHear, PairingSay, ShortCode},
    public_key_hex, sign_registration, DeviceKeys, SealingKey,
};

fn local_peer() -> Peer {
    Peer(IpAddr::V4(Ipv4Addr::LOCALHOST))
}

fn local_ip() -> IpKey {
    IpKey::from(IpAddr::V4(Ipv4Addr::LOCALHOST))
}

fn bearer_headers(token: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(AUTHORIZATION, format!("Bearer {token}").parse().unwrap());
    headers
}

/// A registered machine, and the headers it calls with.
fn machine_on(hub: &Hub) -> (Uuid, HeaderMap) {
    let (id, token) = (Uuid::new_v4(), new_token());
    hub.db
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO machines (id, public_key, name, token_hash, last_seen) VALUES (?1, 'k', 'M', ?2, ?3)",
            params![id.to_string(), token_hash(&token), now()],
        )
        .unwrap();
    (id, bearer_headers(&token))
}

/// A registered App, and the headers it calls with.
fn app_on(hub: &Hub) -> (Uuid, HeaderMap) {
    let (id, token) = (Uuid::new_v4(), new_token());
    hub.db
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO apps (id, public_key, token_hash, created_at) VALUES (?1, 'k', ?2, ?3)",
            params![id.to_string(), token_hash(&token), now()],
        )
        .unwrap();
    (id, bearer_headers(&token))
}

/// Has `owner` name `peers` as the devices it takes messages from, as its check-in or its App would.
fn names(hub: &Hub, owner: Uuid, peers: &[Uuid]) {
    let peers = peers.iter().map(Uuid::to_string).collect();
    set_links(&mut hub.db.lock().unwrap(), &owner.to_string(), &peers).unwrap();
}

/// Two devices that paired: each names the other.
fn pair(hub: &Hub, one: Uuid, other: Uuid) {
    let add = |owner: Uuid, peer: Uuid| {
        hub.db
            .lock()
            .unwrap()
            .execute("INSERT OR IGNORE INTO links (owner_id, peer_id) VALUES (?1, ?2)", params![owner.to_string(), peer.to_string()])
            .unwrap();
    };
    add(one, other);
    add(other, one);
}

fn sealed(from: Uuid, to: Uuid) -> Sealed {
    Sealed { from, to, key: "key".to_string(), content: "content".to_string(), alert: false }
}

async fn send(hub: &Hub, headers: &HeaderMap, from: Uuid, to: Uuid) -> Result<(), StatusCode> {
    relay_send(State(hub.clone()), local_peer(), headers.clone(), Json(RelaySend { message: sealed(from, to) }))
        .await
        .map(|_| ())
        .map_err(|error| error.0)
}

async fn receive(hub: &Hub, headers: &HeaderMap, device: Option<Uuid>, received: Vec<i64>) -> Vec<RelayItem> {
    let request = RelayReceive { ephemeral: false, device, received, wait: false };
    relay_receive(State(hub.clone()), headers.clone(), Json(request)).await.unwrap().0.messages
}

fn count(hub: &Hub, table: &str) -> i64 {
    hub.db.lock().unwrap().query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0)).unwrap()
}

// ----- registering -----

/// An App that names its own ID when it tells its machines finds out when its token was given to
/// another ID, and nothing is linked to that one. One that names none is taken at its token, as before.
#[tokio::test]
async fn a_token_given_to_another_id_is_refused_when_the_app_names_its_own() {
    let hub = Hub::open(":memory:").unwrap();
    let (app, headers) = app_on(&hub);
    let (machine, _) = machine_on(&hub);
    let naming = |id: Uuid| {
        let mut headers = headers.clone();
        headers.insert(unimatrix_protocol::APP_HEADER, id.to_string().parse().unwrap());
        headers
    };
    let tell = |headers: HeaderMap| set_app_machines(State(hub.clone()), headers, Json(AppMachines { machines: vec![machine] }));
    let refused = tell(naming(Uuid::new_v4())).await.unwrap_err();
    assert_eq!((refused.0, refused.1.as_str()), (StatusCode::CONFLICT, unimatrix_protocol::TOKEN_OF_ANOTHER_APP));
    assert_eq!(count(&hub, "links"), 0, "nothing is linked to the other ID");
    tell(naming(app)).await.unwrap();
    assert_eq!(count(&hub, "links"), 1);
    tell(headers.clone()).await.unwrap();
    assert_eq!(count(&hub, "links"), 1);
}

async fn register(hub: &Hub, request: AppRegisterRequest) -> Result<String, StatusCode> {
    register_app(State(hub.clone()), local_peer(), HeaderMap::new(), Json(request))
        .await
        .map(|answer| answer.0.token)
        .map_err(|error| error.0)
}

/// An App registers as a machine does, with a signature of its own key. Registering again with the
/// same key gives a new token and retires the old; another key cannot take its id.
#[tokio::test]
async fn an_app_registers_with_its_own_key_and_keeps_its_id() {
    let hub = Hub::open(":memory:").unwrap();
    let (key, id) = (generate_key(), Uuid::new_v4());
    let first = register(&hub, AppRegisterRequest::signed(&key, id, now())).await.unwrap();
    let headers = bearer_headers(&first);
    assert_eq!(app_caller(&hub.db.lock().unwrap(), &headers).unwrap(), id.to_string());

    let again = register(&hub, AppRegisterRequest::signed(&key, id, now())).await.unwrap();
    assert_ne!(again, first);
    assert_eq!(caller(&hub.db.lock().unwrap(), &headers).unwrap_err().0, StatusCode::UNAUTHORIZED, "the old token is retired");
    assert_eq!(register(&hub, AppRegisterRequest::signed(&generate_key(), id, now())).await, Err(StatusCode::CONFLICT));

    // A bad signature, a stale one, and a machine's id are all refused.
    let mut forged = AppRegisterRequest::signed(&key, Uuid::new_v4(), now());
    forged.public_key = public_key_hex(&generate_key());
    assert_eq!(register(&hub, forged).await, Err(StatusCode::UNAUTHORIZED));
    assert_eq!(register(&hub, AppRegisterRequest::signed(&key, Uuid::new_v4(), now() - 3600)).await, Err(StatusCode::BAD_REQUEST));
    let (machine_id, _) = machine_on(&hub);
    assert_eq!(register(&hub, AppRegisterRequest::signed(&key, machine_id, now())).await, Err(StatusCode::CONFLICT));
    // Only the id, the key and its token are kept.
    let columns: Vec<String> = hub
        .db
        .lock()
        .unwrap()
        .prepare("SELECT name FROM pragma_table_info('apps')")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(columns, ["id", "public_key", "token_hash", "created_at"]);
}

/// An App from before, calling for its account, is told the Task Hub has none.
#[tokio::test]
async fn calls_for_an_account_are_told_there_are_none() {
    let hub = Hub::open(":memory:").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });
    let http = reqwest::Client::new();
    for (method, path) in [("POST", "/v1/auth/login"), ("POST", "/v1/auth/register"), ("GET", "/v1/me"), ("POST", "/v1/me/password"), ("DELETE", "/v1/me")] {
        let response = http.request(method.parse().unwrap(), format!("{base}{path}")).json(&serde_json::json!({})).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::GONE, "{method} {path}");
        let body: serde_json::Value = response.json().await.unwrap();
        assert_eq!(body["error"], NO_ACCOUNTS);
    }
}

// ----- moving from accounts -----

/// The tables of a Task Hub from when it had accounts, with an account, its sign-in, an App, a
/// machine on the account that trusts the App, and the App's phone.
const WITH_ACCOUNTS: &str = "
    CREATE TABLE accounts (
        id TEXT PRIMARY KEY, email TEXT NOT NULL UNIQUE, name TEXT NOT NULL,
        password_hash TEXT NOT NULL, created_at INTEGER NOT NULL);
    CREATE TABLE sessions (
        token_hash TEXT PRIMARY KEY, account_id TEXT NOT NULL, created_at INTEGER NOT NULL);
    CREATE TABLE machines (
        id TEXT PRIMARY KEY, public_key TEXT NOT NULL, name TEXT NOT NULL,
        token_hash TEXT NOT NULL, account_id TEXT, last_seen INTEGER NOT NULL,
        pairing_id TEXT, pairing_expires INTEGER, sealing_key TEXT NOT NULL DEFAULT '',
        version TEXT NOT NULL DEFAULT '', os TEXT NOT NULL DEFAULT '');
    CREATE TABLE pairing_claims (
        id INTEGER PRIMARY KEY AUTOINCREMENT, machine_id TEXT NOT NULL, app_id TEXT NOT NULL,
        app_public_key TEXT NOT NULL, mac TEXT NOT NULL, delivered INTEGER NOT NULL DEFAULT 0,
        device_name TEXT NOT NULL DEFAULT '', account_email TEXT NOT NULL DEFAULT '', app_sealing_key TEXT NOT NULL DEFAULT '');
    CREATE TABLE app_links (machine_id TEXT NOT NULL, app_id TEXT NOT NULL, PRIMARY KEY (machine_id, app_id));
    CREATE TABLE apps (id TEXT PRIMARY KEY, account_id TEXT NOT NULL);
    CREATE TABLE push_tokens (
        app_id TEXT PRIMARY KEY, account_id TEXT NOT NULL, kind TEXT NOT NULL,
        token TEXT NOT NULL, updated_at INTEGER NOT NULL);
    CREATE INDEX machines_token ON machines (token_hash);
    CREATE INDEX machines_account ON machines (account_id);
    CREATE INDEX machines_pairing ON machines (pairing_id);
    CREATE INDEX pairing_claims_machine ON pairing_claims (machine_id);
    INSERT INTO accounts VALUES ('acc', 'robin-was-here@example.com', 'Robin', '$argon2id$v=19$secret-hash', 1);
    INSERT INTO sessions VALUES ('session-hash', 'acc', 1);
    INSERT INTO machines (id, public_key, name, token_hash, account_id, last_seen, sealing_key)
        VALUES ('11111111-1111-4111-8111-111111111111', 'machine-key', 'DESK', 'machine-token-hash', 'acc', 1, 'seal');
    INSERT INTO app_links VALUES ('11111111-1111-4111-8111-111111111111', '22222222-2222-4222-8222-222222222222');
    INSERT INTO apps VALUES ('22222222-2222-4222-8222-222222222222', 'acc');
    INSERT INTO push_tokens VALUES ('22222222-2222-4222-8222-222222222222', 'acc', 'fcm', 'phone-token', 1);";

/// The accounts go, emails and password hashes out of the file too. What the machine trusts, its
/// own registration and the phone's push address stay, so once the App registers again under its
/// id the two talk as before, without pairing again.
#[tokio::test]
async fn accounts_are_dropped_and_every_pairing_stays() {
    let dir = std::env::temp_dir().join(format!("unimatrix-hub-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("hub.db");
    Connection::open(&path).unwrap().execute_batch(WITH_ACCOUNTS).unwrap();

    let hub = Hub::open(&path.to_string_lossy()).unwrap();
    for gone in ["accounts", "sessions", "app_links"] {
        assert!(!table_exists(&hub.db.lock().unwrap(), gone).unwrap(), "{gone}");
    }
    assert_eq!(count(&hub, "machines"), 1);
    assert_eq!(count(&hub, "apps"), 0, "the App registers again with its key");
    let (machine_id, app_id): (Uuid, Uuid) =
        ("11111111-1111-4111-8111-111111111111".parse().unwrap(), "22222222-2222-4222-8222-222222222222".parse().unwrap());
    assert_eq!(links_of(&hub.db.lock().unwrap(), &machine_id.to_string()).unwrap(), HashSet::from([app_id.to_string()]));
    let push: (String, String) =
        hub.db.lock().unwrap().query_row("SELECT app_id, token FROM push_tokens", [], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
    assert_eq!(push, (app_id.to_string(), "phone-token".to_string()));
    for file in [path.clone(), path.with_extension("db-wal")] {
        let bytes = std::fs::read(&file).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("robin-was-here@example.com") && !text.contains("secret-hash"), "nothing of the account is left in {}", file.display());
    }

    // The App registers again under the id the machine trusts, and says which machine it holds.
    let token = register(&hub, AppRegisterRequest::signed(&generate_key(), app_id, now())).await.unwrap();
    let app_headers = bearer_headers(&token);
    let _ = set_app_machines(State(hub.clone()), app_headers.clone(), Json(AppMachines { machines: vec![machine_id] })).await.unwrap();
    let machine_token = new_token();
    hub.db
        .lock()
        .unwrap()
        .execute("UPDATE machines SET token_hash = ?1", [token_hash(&machine_token)])
        .unwrap();
    let machine_headers = bearer_headers(&machine_token);
    send(&hub, &app_headers, app_id, machine_id).await.unwrap();
    assert_eq!(receive(&hub, &machine_headers, None, vec![]).await.len(), 1);
    send(&hub, &machine_headers, machine_id, app_id).await.unwrap();
    assert_eq!(receive(&hub, &app_headers, None, vec![]).await.len(), 1);
    let listed = list_machines(State(hub.clone()), app_headers).await.unwrap().0;
    assert_eq!((listed.len(), listed[0].linked_apps.clone()), (1, vec![app_id.to_string()]));
    drop(hub);

    // Opened again, there is nothing more to move.
    let hub = Hub::open(&path.to_string_lossy()).unwrap();
    assert_eq!((count(&hub, "apps"), count(&hub, "links")), (1, 2));
    drop(hub);
    let _ = std::fs::remove_dir_all(&dir);
}

// ----- devices and the relay -----

#[tokio::test]
async fn a_message_reaches_its_device_and_stays_until_it_is_confirmed() {
    let hub = Hub::open(":memory:").unwrap();
    let (machine, machine_headers) = machine_on(&hub);
    let (app, app_headers) = app_on(&hub);
    pair(&hub, app, machine);

    send(&hub, &app_headers, app, machine).await.unwrap();
    let first = receive(&hub, &machine_headers, None, vec![]).await;
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].message, sealed(app, machine));
    // Not confirmed yet, so it is handed over again.
    assert_eq!(receive(&hub, &machine_headers, None, vec![]).await.len(), 1);
    assert!(receive(&hub, &machine_headers, None, vec![first[0].id]).await.is_empty());

    // And the other way.
    send(&hub, &machine_headers, machine, app).await.unwrap();
    assert_eq!(receive(&hub, &app_headers, Some(app), vec![]).await.len(), 1);
    // The machine's own mailbox is not the App's, and nobody collects another device's.
    assert!(receive(&hub, &machine_headers, None, vec![]).await.is_empty());
    let request = RelayReceive { ephemeral: false, device: Some(app), received: vec![], wait: false };
    assert_eq!(relay_receive(State(hub.clone()), machine_headers, Json(request)).await.unwrap_err().0, StatusCode::FORBIDDEN);
}

/// Nobody can leave a message for a device that has not named them. A machine that names an App
/// it never paired with still cannot reach it, nor wake its phone.
#[tokio::test]
async fn messages_pass_only_between_devices_that_name_each_other() {
    let hub = Hub::open(":memory:").unwrap();
    let (machine, machine_headers) = machine_on(&hub);
    let (app, app_headers) = app_on(&hub);
    pair(&hub, app, machine);
    let (stranger, stranger_headers) = app_on(&hub);
    let (intruder, intruder_headers) = machine_on(&hub);
    // The intruding machine names the App, and the stranger names the machine; neither is named back.
    names(&hub, intruder, &[app]);
    names(&hub, stranger, &[machine]);

    assert_eq!(send(&hub, &stranger_headers, stranger, machine).await, Err(StatusCode::NOT_FOUND));
    assert_eq!(send(&hub, &machine_headers, machine, stranger).await, Err(StatusCode::NOT_FOUND));
    assert_eq!(send(&hub, &intruder_headers, intruder, app).await, Err(StatusCode::NOT_FOUND));
    let wake = Sealed { alert: true, ..sealed(intruder, app) };
    let woken = relay_send(State(hub.clone()), local_peer(), intruder_headers.clone(), Json(RelaySend { message: wake })).await;
    assert_eq!(woken.map(|_| ()).map_err(|error| error.0), Err(StatusCode::NOT_FOUND));
    // Nobody can send in another device's name.
    assert_eq!(send(&hub, &stranger_headers, app, machine).await, Err(StatusCode::FORBIDDEN));
    assert_eq!(send(&hub, &intruder_headers, machine, app).await, Err(StatusCode::FORBIDDEN));
    assert!(receive(&hub, &machine_headers, None, vec![]).await.is_empty());
    assert!(receive(&hub, &app_headers, None, vec![]).await.is_empty());

    // Once the App stops naming the machine, as after Remove, neither reaches the other.
    names(&hub, app, &[]);
    assert_eq!(send(&hub, &app_headers, app, machine).await, Err(StatusCode::NOT_FOUND));
    assert_eq!(send(&hub, &machine_headers, machine, app).await, Err(StatusCode::NOT_FOUND));
}

/// Machines pass each other the posts of the rooms they share, once each names the other in its
/// check-in. One named by only one side, and a machine writing to itself, are refused, and nothing
/// a machine sends another can wake a phone.
#[tokio::test]
async fn machines_in_a_room_reach_each_other_and_no_one_else() {
    let hub = Hub::open(":memory:").unwrap();
    let (desk, desk_headers) = machine_on(&hub);
    let (server, server_headers) = machine_on(&hub);
    let (stranger, stranger_headers) = machine_on(&hub);
    let check_in = |headers: &HeaderMap, peers: Vec<Uuid>| {
        let (hub, headers) = (hub.clone(), headers.clone());
        async move {
            let _ = poll(State(hub), headers, Json(PollRequest { peers, ..PollRequest::default() })).await.unwrap();
        }
    };
    check_in(&desk_headers, vec![server]).await;
    check_in(&server_headers, vec![desk]).await;
    check_in(&stranger_headers, vec![desk]).await;

    send(&hub, &desk_headers, desk, server).await.unwrap();
    let arrived = receive(&hub, &server_headers, None, vec![]).await;
    assert_eq!(arrived.len(), 1);
    assert_eq!(arrived[0].message, sealed(desk, server));
    send(&hub, &server_headers, server, desk).await.unwrap();
    assert_eq!(receive(&hub, &desk_headers, None, vec![]).await.len(), 1);

    let refused = |result: Result<(), StatusCode>| assert_eq!(result, Err(StatusCode::NOT_FOUND));
    refused(send(&hub, &desk_headers, desk, stranger).await);
    refused(send(&hub, &stranger_headers, stranger, desk).await);
    refused(send(&hub, &desk_headers, desk, desk).await);
    // Nobody sends in another machine's name.
    assert_eq!(send(&hub, &stranger_headers, desk, server).await, Err(StatusCode::FORBIDDEN));
    // An alert wakes a phone, so a machine never sends one to a machine.
    let alert = Sealed { alert: true, ..sealed(desk, server) };
    let sent = relay_send(State(hub.clone()), local_peer(), desk_headers.clone(), Json(RelaySend { message: alert })).await;
    assert_eq!(sent.map(|_| ()).map_err(|error| error.0), Err(StatusCode::NOT_FOUND));
    // A refusal never reads as a Task Hub from before rooms, which a Bridge Service tells apart by its words.
    let words = relay_send(State(hub.clone()), local_peer(), stranger_headers.clone(), Json(RelaySend { message: sealed(stranger, desk) })).await.err().unwrap().1;
    assert_eq!(words, NOT_PAIRED);
    assert!(!words.contains("is not on this machine's account"));
    assert!(receive(&hub, &stranger_headers, None, vec![]).await.is_empty());
    assert!(receive(&hub, &server_headers, None, vec![arrived[0].id]).await.is_empty());

    // A machine that leaves the room stops naming the other, and they part.
    check_in(&desk_headers, vec![]).await;
    refused(send(&hub, &server_headers, server, desk).await);
}

/// Two machines both paired with one App reach each other before either names the other, as one
/// that missed a room's record does. A stranger naming that App, which never named it back, does
/// not; nor does one whose App stopped naming it.
#[tokio::test]
async fn machines_paired_with_one_app_reach_each_other() {
    let hub = Hub::open(":memory:").unwrap();
    let (desk, desk_headers) = machine_on(&hub);
    let (server, server_headers) = machine_on(&hub);
    let (stranger, stranger_headers) = machine_on(&hub);
    let (phone, _) = app_on(&hub);
    pair(&hub, phone, desk);
    pair(&hub, phone, server);
    names(&hub, stranger, &[phone]);

    send(&hub, &desk_headers, desk, server).await.unwrap();
    send(&hub, &server_headers, server, desk).await.unwrap();
    assert_eq!(send(&hub, &stranger_headers, stranger, desk).await, Err(StatusCode::NOT_FOUND));
    assert_eq!(send(&hub, &desk_headers, desk, stranger).await, Err(StatusCode::NOT_FOUND));
    // Nor is an App reached that way, nor a phone woken.
    let (other_phone, _) = app_on(&hub);
    pair(&hub, other_phone, server);
    assert_eq!(send(&hub, &desk_headers, desk, other_phone).await, Err(StatusCode::NOT_FOUND));
    let alert = Sealed { alert: true, ..sealed(desk, server) };
    let woken = relay_send(State(hub.clone()), local_peer(), desk_headers.clone(), Json(RelaySend { message: alert })).await;
    assert_eq!(woken.map(|_| ()).map_err(|error| error.0), Err(StatusCode::NOT_FOUND));

    names(&hub, phone, &[desk]);
    assert_eq!(send(&hub, &desk_headers, desk, server).await, Err(StatusCode::NOT_FOUND), "the App let the server go");
}

#[tokio::test]
async fn a_waiting_call_returns_the_moment_a_message_arrives() {
    let hub = Hub::open(":memory:").unwrap();
    let (machine, machine_headers) = machine_on(&hub);
    let (app, app_headers) = app_on(&hub);
    pair(&hub, app, machine);
    let waiting = {
        let (hub, headers) = (hub.clone(), machine_headers.clone());
        tokio::spawn(async move {
            let request = RelayReceive { ephemeral: false, device: None, received: vec![], wait: true };
            relay_receive(State(hub), headers, Json(request)).await.unwrap().0.messages
        })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!waiting.is_finished());
    send(&hub, &app_headers, app, machine).await.unwrap();
    let messages = tokio::time::timeout(Duration::from_secs(3), waiting).await.expect("woken promptly").unwrap();
    assert_eq!(messages.len(), 1);
}

#[tokio::test]
async fn a_message_nobody_collected_is_dropped() {
    let hub = Hub::open(":memory:").unwrap();
    let (machine, machine_headers) = machine_on(&hub);
    let (app, app_headers) = app_on(&hub);
    pair(&hub, app, machine);
    send(&hub, &app_headers, app, machine).await.unwrap();
    hub.mail.age(RELAY_SECONDS + 5);
    assert!(receive(&hub, &machine_headers, None, vec![]).await.is_empty());
    assert_eq!(hub.mail.holding(), (0, 0, 1));
    // One that its device never asks for goes too, with the place kept for that device.
    send(&hub, &app_headers, app, machine).await.unwrap();
    hub.mail.age(RELAY_SECONDS + 5);
    hub.tidy();
    assert_eq!(hub.mail.holding(), (0, 0, 0));
}

#[tokio::test]
async fn a_call_is_held_again_once_its_message_is_confirmed() {
    let hub = Hub::open(":memory:").unwrap();
    let (machine, machine_headers) = machine_on(&hub);
    let (app, app_headers) = app_on(&hub);
    pair(&hub, app, machine);
    send(&hub, &app_headers, app, machine).await.unwrap();
    let first = receive(&hub, &machine_headers, None, vec![]).await;
    let waiting = {
        let (hub, headers, confirmed) = (hub.clone(), machine_headers.clone(), vec![first[0].id]);
        tokio::spawn(async move {
            let request = RelayReceive { ephemeral: false, device: None, received: confirmed, wait: true };
            relay_receive(State(hub), headers, Json(request)).await.unwrap().0.messages
        })
    };
    // Nothing is waiting any more, so the call stays open and costs nothing.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!waiting.is_finished());
    send(&hub, &app_headers, app, machine).await.unwrap();
    let messages = tokio::time::timeout(Duration::from_secs(3), waiting).await.expect("woken promptly").unwrap();
    assert_eq!(messages.len(), 1);
    assert!(messages[0].id > first[0].id);
}

#[tokio::test]
async fn waiting_messages_take_up_only_so_much_memory() {
    // Room for two of the small messages these tests send.
    let hub = Hub::with_room(":memory:", 2 * size_of(&sealed(Uuid::nil(), Uuid::nil()))).unwrap();
    let (machine, machine_headers) = machine_on(&hub);
    let (other_machine, _) = machine_on(&hub);
    let (app, app_headers) = app_on(&hub);
    pair(&hub, app, machine);
    pair(&hub, app, other_machine);
    send(&hub, &app_headers, app, machine).await.unwrap();
    send(&hub, &app_headers, app, machine).await.unwrap();
    assert_eq!(send(&hub, &app_headers, app, other_machine).await, Err(StatusCode::SERVICE_UNAVAILABLE));
    // Collected and confirmed, they make room again.
    let collected = receive(&hub, &machine_headers, None, vec![]).await;
    receive(&hub, &machine_headers, None, collected.iter().map(|item| item.id).collect()).await;
    assert_eq!(hub.mail.holding().1, 0);
    send(&hub, &app_headers, app, other_machine).await.unwrap();
}

#[tokio::test]
async fn one_device_can_only_have_so_much_waiting_for_it() {
    let hub = Hub::open(":memory:").unwrap();
    let (machine, _) = machine_on(&hub);
    let (other_machine, _) = machine_on(&hub);
    let (app, app_headers) = app_on(&hub);
    pair(&hub, app, machine);
    pair(&hub, app, other_machine);
    let large = |chars: usize| RelaySend { message: Sealed { from: app, to: machine, key: String::new(), content: "x".repeat(chars), alert: false } };
    let send_large = |chars: usize| {
        let (hub, headers) = (hub.clone(), app_headers.clone());
        async move { relay_send(State(hub), local_peer(), headers, Json(large(chars))).await.map(|_| ()).map_err(|error| error.0) }
    };
    assert_eq!(send_large(MAX_RELAY_BYTES + 1).await, Err(StatusCode::PAYLOAD_TOO_LARGE));
    for _ in 0..MAX_WAITING_BYTES / MAX_RELAY_BYTES {
        send_large(MAX_RELAY_BYTES).await.unwrap();
    }
    assert_eq!(send_large(MAX_RELAY_BYTES).await, Err(StatusCode::TOO_MANY_REQUESTS));
    // Another device is not held up by it.
    for _ in 0..MAX_WAITING_MESSAGES {
        send(&hub, &app_headers, app, other_machine).await.unwrap();
    }
    assert_eq!(send(&hub, &app_headers, app, other_machine).await, Err(StatusCode::TOO_MANY_REQUESTS));
}

#[test]
fn message_numbers_do_not_repeat_after_a_restart() {
    let numbers = |mail: &Mail| -> Vec<i64> {
        let to = Uuid::new_v4();
        for _ in 0..3 {
            mail.post(sealed(Uuid::new_v4(), to), local_ip()).unwrap();
        }
        mail.look(&to.to_string()).iter().map(|item| item.id).collect()
    };
    let before = numbers(&Mail::new(RELAY_ROOM_BYTES));
    std::thread::sleep(Duration::from_millis(20));
    let after = numbers(&Mail::new(RELAY_ROOM_BYTES));
    assert!(after.iter().min() > before.iter().max());
}

// ----- what an App sees of its machines -----

/// An App sees the machines it paired with. Whether one is online, and its version, only when the
/// machine trusts it too; a machine it never named it does not see at all.
#[tokio::test]
async fn an_app_sees_only_its_machines_and_their_state_only_when_they_trust_it() {
    let hub = Hub::open(":memory:").unwrap();
    let (trusting, _) = machine_on(&hub);
    let (removed_it, _) = machine_on(&hub);
    let (unknown, _) = machine_on(&hub);
    let (app, app_headers) = app_on(&hub);
    pair(&hub, app, trusting);
    names(&hub, app, &[trusting, removed_it]);
    names(&hub, unknown, &[app]);
    hub.heard_from(&removed_it.to_string());
    let listed = list_machines(State(hub.clone()), app_headers).await.unwrap().0;
    let ids: Vec<&str> = listed.iter().map(|machine| machine.id.as_str()).collect();
    assert_eq!(ids.len(), 2);
    assert!(!ids.contains(&unknown.to_string().as_str()));
    for view in &listed {
        if view.id == trusting.to_string() {
            assert!(view.online && view.linked_apps == [app.to_string()]);
        } else {
            assert!(!view.online && view.linked_apps.is_empty() && view.last_seen == 0, "nothing of a machine that does not trust it");
        }
    }
    // A machine asks nothing of the kind.
    let (_, machine_headers) = machine_on(&hub);
    assert_eq!(list_machines(State(hub.clone()), machine_headers).await.err().unwrap().0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn an_app_names_its_machines_and_nothing_else() {
    let hub = Hub::open(":memory:").unwrap();
    let (app, app_headers) = app_on(&hub);
    let (machine_id, machine_headers) = machine_on(&hub);
    let say = |headers: &HeaderMap, machines: Vec<Uuid>| {
        let (hub, headers) = (hub.clone(), headers.clone());
        async move { set_app_machines(State(hub), headers, Json(AppMachines { machines })).await.map(|_| ()).map_err(|error| error.0) }
    };
    say(&app_headers, vec![machine_id, app]).await.unwrap();
    assert_eq!(links_of(&hub.db.lock().unwrap(), &app.to_string()).unwrap(), HashSet::from([machine_id.to_string()]), "never itself");
    assert_eq!(say(&machine_headers, vec![app]).await, Err(StatusCode::FORBIDDEN), "a machine says its own in its check-in");
    assert_eq!(say(&app_headers, vec![Uuid::nil(); MAX_LINKS + 1]).await, Err(StatusCode::BAD_REQUEST));
    // Saying the same again writes nothing.
    let before = written(&hub);
    say(&app_headers, vec![machine_id]).await.unwrap();
    assert_eq!(written(&hub), before);
}

// ----- checking in -----

fn written(hub: &Hub) -> i64 {
    hub.db.lock().unwrap().query_row("SELECT total_changes()", [], |row| row.get(0)).unwrap()
}

#[tokio::test]
async fn a_check_in_that_says_nothing_new_writes_nothing() {
    let hub = Hub::open(":memory:").unwrap();
    let (machine, machine_headers) = machine_on(&hub);
    let (app, peer) = (Uuid::new_v4(), Uuid::new_v4());
    let check_in = |pairing_id: Option<&str>, trusted_apps: Vec<Uuid>, peers: Vec<Uuid>| {
        let request = PollRequest { name: "DESK".into(), sealing_key: "abc".into(), pairing_id: pairing_id.map(str::to_string), trusted_apps, peers, ..PollRequest::default() };
        let (hub, headers) = (hub.clone(), machine_headers.clone());
        async move { poll(State(hub), headers, Json(request)).await.unwrap().0 }
    };
    let on_file = |hub: &Hub| -> (Option<String>, Option<i64>, usize) {
        let db = hub.db.lock().unwrap();
        let (pairing_id, expires) = db
            .query_row("SELECT pairing_id, pairing_expires FROM machines WHERE id = ?1", [machine.to_string()], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap();
        (pairing_id, expires, links_of(&db, &machine.to_string()).unwrap().len())
    };

    check_in(Some("p1"), vec![app], vec![peer]).await;
    let first = on_file(&hub);
    assert_eq!((first.0.as_deref(), first.2), (Some("p1"), 2));
    let before = written(&hub);
    for _ in 0..3 {
        check_in(Some("p1"), vec![app], vec![peer]).await;
    }
    assert_eq!(written(&hub), before);
    assert_eq!(on_file(&hub), first, "a code that is still shown keeps the time it runs out");

    // What is new is written: the code is gone and nothing is trusted any more.
    check_in(None, vec![], vec![]).await;
    assert_eq!(on_file(&hub), (None, None, 0));
}

#[tokio::test]
async fn a_pairing_claim_is_handed_to_its_machine_once() {
    let hub = Hub::open(":memory:").unwrap();
    let (machine, machine_headers) = machine_on(&hub);
    let (app, app_headers) = app_on(&hub);
    let check_in = |pairing_id: Option<&str>| {
        let request = PollRequest { pairing_id: pairing_id.map(str::to_string), ..PollRequest::default() };
        let (hub, headers) = (hub.clone(), machine_headers.clone());
        async move { poll(State(hub), headers, Json(request)).await.unwrap().0.pairing_claims }
    };
    assert!(check_in(Some("p1")).await.is_empty());
    let claim = |app_id: Uuid| PairingClaimRequest {
        pairing_id: "p1".into(),
        app_id,
        app_public_key: "signing".into(),
        app_sealing_key: "sealing".into(),
        identity: AppIdentity { device_name: "PHONE".into(), account_email: String::new() },
        mac: "mac".into(),
    };
    // An App claims only as itself.
    let other = claim_pairing(State(hub.clone()), local_peer(), app_headers.clone(), Json(claim(Uuid::new_v4()))).await;
    assert_eq!(other.err().unwrap().0, StatusCode::FORBIDDEN);
    let reply = claim_pairing(State(hub.clone()), local_peer(), app_headers, Json(claim(app))).await.unwrap().0;
    assert_eq!(reply.machine_id, machine);
    let claims = check_in(Some("p1")).await;
    assert_eq!(claims.len(), 1);
    assert_eq!((claims[0].app_id, claims[0].identity.device_name.as_str()), (app, "PHONE"));
    assert!(check_in(Some("p1")).await.is_empty());
}

#[tokio::test]
async fn whether_a_machine_is_here_is_kept_in_memory() {
    let hub = Hub::open(":memory:").unwrap();
    let (machine, machine_headers) = machine_on(&hub);
    let (app, app_headers) = app_on(&hub);
    pair(&hub, app, machine);
    let write_down = |at: i64| {
        hub.db.lock().unwrap().execute("UPDATE machines SET last_seen = ?1 WHERE id = ?2", params![at, machine.to_string()]).unwrap();
    };
    let written_down = || -> i64 {
        hub.db.lock().unwrap().query_row("SELECT last_seen FROM machines WHERE id = ?1", [machine.to_string()], |row| row.get(0)).unwrap()
    };
    let listed = || {
        let (hub, headers) = (hub.clone(), app_headers.clone());
        async move { list_machines(State(hub), headers).await.unwrap().0.remove(0) }
    };
    let check_in = || {
        let (hub, headers) = (hub.clone(), machine_headers.clone());
        async move {
            let request = PollRequest { trusted_apps: vec![app], ..PollRequest::default() };
            let _ = poll(State(hub), headers, Json(request)).await.unwrap();
        }
    };

    // Last here an hour ago, as far as the database knows.
    let an_hour_ago = now() - 3600;
    write_down(an_hour_ago);
    let before = listed().await;
    assert!(!before.online);
    assert_eq!(before.last_seen, an_hour_ago);

    // It checks in. What was written down was old, so it is written again.
    check_in().await;
    assert!(listed().await.online);
    assert!(now() - written_down() < 5);

    // While what is written down is recent, checking in leaves the database alone.
    let a_minute_ago = now() - 60;
    write_down(a_minute_ago);
    let changes = written(&hub);
    check_in().await;
    assert_eq!(written(&hub), changes);
    assert_eq!(written_down(), a_minute_ago);
    let after = listed().await;
    assert!(after.online && now() - after.last_seen < 5);

    // A machine holding a call open is here too, even before it has checked in.
    hub.seen.lock().unwrap().clear();
    assert!(!listed().await.online);
    receive(&hub, &machine_headers, None, vec![]).await;
    assert!(listed().await.online);
}

#[tokio::test]
async fn cards_from_before_they_moved_can_be_collected_by_their_machine() {
    let hub = Hub::open(":memory:").unwrap();
    let (machine, machine_headers) = machine_on(&hub);
    let empty = legacy_cards(State(hub.clone()), machine_headers.clone()).await.unwrap().0;
    assert_eq!(empty["cards"], serde_json::json!([]));

    hub.db
        .lock()
        .unwrap()
        .execute_batch(&format!(
            "CREATE TABLE cards (id TEXT PRIMARY KEY, machine_id TEXT NOT NULL, title TEXT NOT NULL);
             CREATE TABLE messages (id INTEGER PRIMARY KEY, card_id TEXT NOT NULL, text TEXT NOT NULL);
             INSERT INTO cards VALUES ('c1', '{machine}', 'Kept'), ('c2', 'another-machine', 'Not mine');
             INSERT INTO messages VALUES (1, 'c1', 'hello'), (2, 'c2', 'private');"
        ))
        .unwrap();
    let found = legacy_cards(State(hub.clone()), machine_headers).await.unwrap().0;
    assert_eq!(found["cards"].as_array().unwrap().len(), 1);
    assert_eq!(found["cards"][0]["title"], "Kept");
    assert_eq!(found["messages"], serde_json::json!([{ "id": 1, "card_id": "c1", "text": "hello" }]));
    assert_eq!(found["plan_ideas"], serde_json::json!([]));
}

#[tokio::test]
async fn a_machine_registered_before_it_had_a_sealing_key_supplies_it_when_checking_in() {
    let hub = Hub::open(":memory:").unwrap();
    let (machine, machine_headers) = machine_on(&hub);
    let key_on_file = |hub: &Hub| -> String {
        hub.db.lock().unwrap().query_row("SELECT sealing_key FROM machines WHERE id = ?1", [machine.to_string()], |row| row.get(0)).unwrap()
    };
    assert_eq!(key_on_file(&hub), "");
    let request = PollRequest { name: "DESK".to_string(), sealing_key: "abc123".to_string(), ..PollRequest::default() };
    let _ = poll(State(hub.clone()), machine_headers.clone(), Json(request)).await.unwrap();
    assert_eq!(key_on_file(&hub), "abc123");
    // A check-in without one does not wipe it.
    let _ = poll(State(hub.clone()), machine_headers, Json(PollRequest::default())).await.unwrap();
    assert_eq!(key_on_file(&hub), "abc123");
}

#[tokio::test]
async fn a_machine_and_the_task_hub_tell_each_other_their_versions_and_the_machine_its_system() {
    let hub = Hub::open(":memory:").unwrap();
    let (machine, machine_headers) = machine_on(&hub);
    let (app, app_headers) = app_on(&hub);
    names(&hub, app, &[machine]);
    let check_in = |version: &str, os: &str| {
        let request = PollRequest { version: version.to_string(), os: os.to_string(), trusted_apps: vec![app], ..PollRequest::default() };
        let (hub, headers) = (hub.clone(), machine_headers.clone());
        async move { poll(State(hub), headers, Json(request)).await.unwrap().0 }
    };
    let listed = || {
        let (hub, headers) = (hub.clone(), app_headers.clone());
        async move {
            let machine = list_machines(State(hub), headers).await.unwrap().0.remove(0);
            (machine.version, machine.os)
        }
    };
    let said = |version: &str, os: &str| (version.to_string(), os.to_string());

    // Until it says, the App is told nothing rather than a guess.
    check_in("", "").await;
    assert_eq!(listed().await, said("", ""));
    let answer = check_in("0.2.0 (1a2b3c4)", "windows").await;
    assert_eq!(answer.version, unimatrix_version::version());
    assert_eq!(listed().await, said("0.2.0 (1a2b3c4)", "windows"));

    // Saying the same again writes nothing.
    let before = written(&hub);
    check_in("0.2.0 (1a2b3c4)", "windows").await;
    assert_eq!(written(&hub), before);

    // Updated, it says so, and that is what the App is shown.
    check_in("0.3.0 (5d6e7f8)", "windows").await;
    assert_eq!(listed().await, said("0.3.0 (5d6e7f8)", "windows"));

    // Put back to a Bridge Service from before either, it says none, and the App is not told what it said before.
    check_in("", "").await;
    assert_eq!(listed().await, said("", ""));
}

// ----- pairing with a short code -----

fn introduction(kind: DeviceKind, id: Uuid, name: &str) -> Introduction {
    Introduction { kind, id, name: name.into(), keys: DeviceKeys { signing: public_key_hex(&generate_key()), sealing: SealingKey::generate().public_hex() } }
}

async fn open(hub: &Hub, headers: &HeaderMap, slot: &str, message: &str) -> Result<(), StatusCode> {
    open_slot(State(hub.clone()), local_peer(), headers.clone(), Path(slot.to_string()), Json(PairingSay { message: message.into() }))
        .await
        .map(|_| ())
        .map_err(|error| error.0)
}

async fn join(hub: &Hub, headers: &HeaderMap, slot: &str) -> Result<Vec<String>, StatusCode> {
    join_slot(State(hub.clone()), local_peer(), headers.clone(), Path(slot.to_string()))
        .await
        .map(|heard| heard.0.messages)
        .map_err(|error| error.0)
}

async fn say(hub: &Hub, headers: &HeaderMap, slot: &str, message: &str) -> Result<(), StatusCode> {
    say_in_slot(State(hub.clone()), headers.clone(), Path(slot.to_string()), Json(PairingSay { message: message.into() }))
        .await
        .map(|_| ())
        .map_err(|error| error.0)
}

async fn hear(hub: &Hub, headers: &HeaderMap, slot: &str, after: usize) -> (Vec<String>, bool) {
    let heard = hear_in_slot(State(hub.clone()), headers.clone(), Path(slot.to_string()), Json(PairingHear { after, wait: false })).await.unwrap().0;
    (heard.messages, heard.closed)
}

async fn close(hub: &Hub, headers: &HeaderMap, slot: &str) {
    let _ = close_slot(State(hub.clone()), headers.clone(), Path(slot.to_string())).await.unwrap();
}

/// The whole exchange through a slot: the Task Hub carries four messages and learns the slot alone.
#[tokio::test]
async fn an_app_and_a_machine_pair_through_a_slot() {
    let hub = Hub::open(":memory:").unwrap();
    let (app_id, app_headers) = app_on(&hub);
    let (machine_id, machine_headers) = machine_on(&hub);
    let code = ShortCode::generate();
    let slot = code.slot();
    let (mut opener, opening) = Opener::new(code.clone(), introduction(DeviceKind::App, app_id, "Pixel 9"), now());
    assert!(!opening.contains(&code.to_string()[4..]), "the secret never travels");
    open(&hub, &app_headers, &slot, &opening).await.unwrap();

    let opened = join(&hub, &machine_headers, &slot).await.unwrap();
    let (joiner, joining) = Joiner::join(&code, &opened[0], introduction(DeviceKind::Machine, machine_id, "DESK")).unwrap();
    say(&hub, &machine_headers, &slot, &joining).await.unwrap();

    let (from_machine, _) = hear(&hub, &app_headers, &slot, 0).await;
    let answer = opener.take_join(&from_machine[0], now()).unwrap();
    say(&hub, &app_headers, &slot, &answer).await.unwrap();

    let (from_app, closed) = hear(&hub, &machine_headers, &slot, 1).await;
    assert!(!closed);
    let (app_seen, done) = joiner.take_answer(&from_app[0]).unwrap();
    assert_eq!(app_seen.id, app_id);
    say(&hub, &machine_headers, &slot, &done).await.unwrap();

    let (from_machine, _) = hear(&hub, &app_headers, &slot, 1).await;
    assert_eq!(opener.take_done(&from_machine[0]).unwrap().id, machine_id);
    close(&hub, &app_headers, &slot).await;
    assert!(hear(&hub, &machine_headers, &slot, 2).await.1, "the machine hears it is over");
}

/// A wrong code fails its proof at the App, which closes the slot: the machine hears it closed with
/// no answer, and nobody can join it again.
#[tokio::test]
async fn a_wrong_code_burns_the_slot() {
    let hub = Hub::open(":memory:").unwrap();
    let (app_id, app_headers) = app_on(&hub);
    let (machine_id, machine_headers) = machine_on(&hub);
    let code = ShortCode::generate();
    let slot = code.slot();
    let (mut opener, opening) = Opener::new(code, introduction(DeviceKind::App, app_id, "Pixel 9"), now());
    open(&hub, &app_headers, &slot, &opening).await.unwrap();
    let guess = ShortCode::parse(&format!("{slot}00000")).unwrap();
    let opened = join(&hub, &machine_headers, &slot).await.unwrap();
    let (_, joining) = Joiner::join(&guess, &opened[0], introduction(DeviceKind::Machine, machine_id, "DESK")).unwrap();
    say(&hub, &machine_headers, &slot, &joining).await.unwrap();

    let (heard, _) = hear(&hub, &app_headers, &slot, 0).await;
    assert!(opener.take_join(&heard[0], now()).is_err());
    close(&hub, &app_headers, &slot).await;
    assert_eq!(hear(&hub, &machine_headers, &slot, 1).await, (vec![], true));
    let (_, again) = machine_on(&hub);
    assert_eq!(join(&hub, &again, &slot).await, Err(StatusCode::GONE));
    assert_eq!(say(&hub, &machine_headers, &slot, "more").await, Err(StatusCode::GONE));
}

#[tokio::test]
async fn a_slot_runs_out_after_five_minutes() {
    let hub = Hub::open(":memory:").unwrap();
    let (_, app_headers) = app_on(&hub);
    let (_, machine_headers) = machine_on(&hub);
    open(&hub, &app_headers, "D4S", "first").await.unwrap();
    hub.pairings.age(unimatrix_protocol::pairing::CODE_SECS);
    assert_eq!(join(&hub, &machine_headers, "D4S").await, Err(StatusCode::GONE));
    // Tidied away, it is not active at all, and the slot can be opened again.
    hub.tidy();
    assert_eq!(join(&hub, &machine_headers, "D4S").await, Err(StatusCode::NOT_FOUND));
    open(&hub, &app_headers, "D4S", "second").await.unwrap();
}

/// A slot that was used stays used until it runs out, and while it is open nobody else takes it.
#[tokio::test]
async fn a_used_slot_cannot_be_used_again() {
    let hub = Hub::open(":memory:").unwrap();
    let (_, app_headers) = app_on(&hub);
    let (_, other_app) = app_on(&hub);
    let (_, machine_headers) = machine_on(&hub);
    open(&hub, &app_headers, "D4S", "first").await.unwrap();
    assert_eq!(open(&hub, &other_app, "D4S", "mine").await, Err(StatusCode::CONFLICT));
    join(&hub, &machine_headers, "D4S").await.unwrap();
    close(&hub, &app_headers, "D4S").await;
    assert_eq!(join(&hub, &machine_headers, "D4S").await, Err(StatusCode::GONE));
    assert_eq!(open(&hub, &other_app, "D4S", "mine").await, Err(StatusCode::CONFLICT));
}

/// A slot takes one joiner. The same one may ask again; another device is refused, and so is the
/// App joining its own code. Nobody who is not in the slot hears or says anything there.
#[tokio::test]
async fn a_slot_takes_one_try() {
    let hub = Hub::open(":memory:").unwrap();
    let (_, app_headers) = app_on(&hub);
    let (_, machine_headers) = machine_on(&hub);
    let (_, second_headers) = machine_on(&hub);
    open(&hub, &app_headers, "D4S", "first").await.unwrap();
    assert_eq!(join(&hub, &app_headers, "D4S").await, Err(StatusCode::CONFLICT));
    assert_eq!(join(&hub, &machine_headers, "D4S").await.unwrap(), vec!["first".to_string()]);
    assert_eq!(join(&hub, &machine_headers, "D4S").await.unwrap(), vec!["first".to_string()], "the same joiner, asking again");
    assert_eq!(join(&hub, &second_headers, "D4S").await, Err(StatusCode::CONFLICT));
    assert_eq!(say(&hub, &second_headers, "D4S", "noise").await, Err(StatusCode::NOT_FOUND));
    let heard = hear_in_slot(State(hub.clone()), second_headers, Path("D4S".into()), Json(PairingHear::default())).await;
    assert_eq!(heard.err().unwrap().0, StatusCode::NOT_FOUND);
    assert_eq!(PAIRING_TRIES, 1);
}

/// One device can open and join only so many slots in a while, so nobody sweeps through them.
#[tokio::test]
async fn a_device_tries_only_so_many_slots() {
    let hub = Hub::open(":memory:").unwrap();
    let (_, app_headers) = app_on(&hub);
    let (_, machine_headers) = machine_on(&hub);
    for tried in 0..MAX_JOINS {
        assert_eq!(join(&hub, &machine_headers, &format!("{tried:03}")).await, Err(StatusCode::NOT_FOUND));
    }
    assert_eq!(join(&hub, &machine_headers, "ZZZ").await, Err(StatusCode::TOO_MANY_REQUESTS));
    for opened in 0..MAX_OPENS {
        open(&hub, &app_headers, &format!("A{opened:02}"), "first").await.unwrap();
    }
    assert_eq!(open(&hub, &app_headers, "ZZZ", "first").await, Err(StatusCode::TOO_MANY_REQUESTS));
    // Nor sends anything that is not a slot, or a message too long to be one.
    assert_eq!(open(&hub, &machine_headers, "d4s", "first").await, Err(StatusCode::NOT_FOUND));
    let long = "x".repeat(unimatrix_protocol::pairing::MAX_MESSAGE_CHARS + 1);
    assert_eq!(open(&hub, &machine_headers, "D4T", &long).await, Err(StatusCode::BAD_REQUEST));
}

/// The App waits for the machine's message, and is answered the moment it comes.
#[tokio::test]
async fn hearing_waits_for_the_other_side() {
    let hub = Hub::open(":memory:").unwrap();
    let (_, app_headers) = app_on(&hub);
    let (_, machine_headers) = machine_on(&hub);
    open(&hub, &app_headers, "D4S", "first").await.unwrap();
    join(&hub, &machine_headers, "D4S").await.unwrap();
    let waiting = {
        let (hub, headers) = (hub.clone(), app_headers.clone());
        tokio::spawn(async move {
            hear_in_slot(State(hub), headers, Path("D4S".into()), Json(PairingHear { after: 0, wait: true })).await.unwrap().0.messages
        })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!waiting.is_finished());
    say(&hub, &machine_headers, "D4S", "second").await.unwrap();
    let heard = tokio::time::timeout(Duration::from_secs(3), waiting).await.expect("woken promptly").unwrap();
    assert_eq!(heard, vec!["second".to_string()]);
}

// ----- waking phones -----

/// A key made for these tests. It signs nothing real.
const TEST_KEY: &str = include_str!("test_key.pem");

/// A stand-in for Google's token service and Firebase. It keeps what it was
/// sent, and says a phone is gone when its token is "gone".
async fn fake_firebase() -> (Push, Arc<Mutex<Vec<serde_json::Value>>>) {
    let sent: Arc<Mutex<Vec<serde_json::Value>>> = Arc::default();
    let record = sent.clone();
    let routes = Router::new()
        .route("/token", post(|| async { Json(serde_json::json!({ "access_token": "granted", "expires_in": 3600 })) }))
        .route(
            "/send",
            post(move |headers: HeaderMap, Json(body): Json<serde_json::Value>| {
                let record = record.clone();
                async move {
                    assert_eq!(headers[AUTHORIZATION], "Bearer granted");
                    let gone = body["message"]["token"] == "gone";
                    record.lock().unwrap().push(body);
                    if gone { (StatusCode::NOT_FOUND, "{}") } else { (StatusCode::OK, "{}") }
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let credentials = serde_json::json!({
        "project_id": "unimatrix-test", "client_email": "hub@unimatrix-test.iam.gserviceaccount.com",
        "private_key": TEST_KEY, "token_uri": format!("{base}/token"),
    });
    (Push::fcm(&credentials.to_string()).unwrap().sending_to(&format!("{base}/send")), sent)
}

async fn keep_push(hub: &Hub, headers: &HeaderMap, app: Option<Uuid>, token: &str) -> Result<serde_json::Value, StatusCode> {
    let request = PushRegistration { app_id: app, kind: "fcm".to_string(), token: token.to_string() };
    register_push(State(hub.clone()), headers.clone(), Json(request)).await.map(|answer| answer.0).map_err(|error| error.0)
}

async fn alert(hub: &Hub, headers: &HeaderMap, from: Uuid, to: Uuid) -> Result<(), StatusCode> {
    let message = Sealed { alert: true, ..sealed(from, to) };
    relay_send(State(hub.clone()), local_peer(), headers.clone(), Json(RelaySend { message })).await.map(|_| ()).map_err(|error| error.0)
}

async fn settle_pushes(sent: &Arc<Mutex<Vec<serde_json::Value>>>, count: usize) {
    for _ in 0..200 {
        if sent.lock().unwrap().len() >= count {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn an_alert_wakes_the_apps_phone_sealed_as_it_came_and_is_not_kept() {
    let (push, sent) = fake_firebase().await;
    let hub = Hub::open(":memory:").unwrap().with_push(push);
    let (machine, machine_headers) = machine_on(&hub);
    let (app, app_headers) = app_on(&hub);
    pair(&hub, app, machine);
    assert_eq!(keep_push(&hub, &app_headers, Some(app), "phone-1").await.unwrap()["delivers"], true);

    alert(&hub, &machine_headers, machine, app).await.unwrap();
    settle_pushes(&sent, 1).await;
    let body = sent.lock().unwrap()[0].clone();
    assert_eq!((body["message"]["token"].as_str(), body["message"]["android"]["priority"].as_str()), (Some("phone-1"), Some("HIGH")));
    let pushed: Sealed = serde_json::from_str(body["message"]["data"]["sealed"].as_str().unwrap()).unwrap();
    assert_eq!(pushed, sealed(machine, app), "passed on as it came, still sealed");
    assert!(receive(&hub, &app_headers, Some(app), vec![]).await.is_empty(), "an alert is not kept for the App");

    // Only a machine raises alerts, and only for an App it paired with.
    assert_eq!(alert(&hub, &app_headers, app, machine).await, Err(StatusCode::BAD_REQUEST));
    let (stranger, _) = app_on(&hub);
    assert_eq!(alert(&hub, &machine_headers, machine, stranger).await, Err(StatusCode::NOT_FOUND));
}

#[tokio::test]
async fn a_phone_whose_token_is_gone_is_forgotten() {
    let (push, sent) = fake_firebase().await;
    let hub = Hub::open(":memory:").unwrap().with_push(push);
    let (machine, machine_headers) = machine_on(&hub);
    let (app, app_headers) = app_on(&hub);
    pair(&hub, app, machine);
    keep_push(&hub, &app_headers, None, "gone").await.unwrap();
    alert(&hub, &machine_headers, machine, app).await.unwrap();
    settle_pushes(&sent, 1).await;
    for _ in 0..200 {
        if count(&hub, "push_tokens") == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(count(&hub, "push_tokens"), 0);
}

/// A push address belongs to the App's own token: no other App or machine keeps or drops it.
#[tokio::test]
async fn a_push_token_belongs_to_the_app_that_keeps_it() {
    let hub = Hub::open(":memory:").unwrap();
    let (app, app_headers) = app_on(&hub);
    // A Task Hub with no push service keeps the token and says it cannot deliver.
    assert_eq!(keep_push(&hub, &app_headers, Some(app), "phone-1").await.unwrap()["delivers"], false);
    let (_, stranger_headers) = app_on(&hub);
    assert_eq!(keep_push(&hub, &stranger_headers, Some(app), "phone-2").await, Err(StatusCode::FORBIDDEN));
    let (_, machine_headers) = machine_on(&hub);
    assert_eq!(keep_push(&hub, &machine_headers, None, "phone-3").await, Err(StatusCode::FORBIDDEN));
    assert_eq!(keep_push(&hub, &app_headers, None, " ").await, Err(StatusCode::BAD_REQUEST));

    let _ = forget_push(State(hub.clone()), stranger_headers).await.unwrap();
    assert_eq!(count(&hub, "push_tokens"), 1, "another App cannot remove it");
    let _ = forget_push(State(hub.clone()), app_headers).await.unwrap();
    assert_eq!(count(&hub, "push_tokens"), 0);
}

#[tokio::test]
async fn a_machine_cannot_flood_a_phone() {
    let (push, sent) = fake_firebase().await;
    let hub = Hub::open(":memory:").unwrap().with_push(push);
    let (machine, machine_headers) = machine_on(&hub);
    let (app, app_headers) = app_on(&hub);
    pair(&hub, app, machine);
    keep_push(&hub, &app_headers, None, "phone-1").await.unwrap();
    for _ in 0..40 {
        alert(&hub, &machine_headers, machine, app).await.unwrap();
    }
    settle_pushes(&sent, 40).await;
    assert_eq!(sent.lock().unwrap().len(), 30);
}


async fn live_post(hub: &Hub, headers: &HeaderMap, message: Sealed) -> Result<bool, StatusCode> {
    relay_ephemeral(State(hub.clone()), local_peer(), headers.clone(), Json(RelaySend { message })).await
        .map(|r| r.0.kept).map_err(|e| e.0)
}

async fn live_batch(hub: &Hub, headers: &HeaderMap, wait: bool) -> RelayBatch {
    relay_receive(State(hub.clone()), headers.clone(), Json(RelayReceive { ephemeral: true, wait, ..Default::default() }))
        .await.unwrap().0
}

#[tokio::test]
async fn live_slots_replace_expire_and_do_not_wake_phones() {
    let (push, sent) = fake_firebase().await;
    let hub = Hub::open(":memory:").unwrap().with_push(push);
    let (app, headers) = app_on(&hub);
    let (a, auth) = machine_on(&hub);
    let (b, other) = machine_on(&hub);
    pair(&hub, app, a);
    pair(&hub, app, b);
    keep_push(&hub, &headers, Some(app), "phone-1").await.unwrap();
    let post = || live_post(&hub, &auth, sealed(a, app));
    assert_eq!(post().await, Ok(false));
    let old = relay_receive(State(hub.clone()), headers.clone(), Json(RelayReceive { wait: true, ..Default::default() }));
    tokio::pin!(old);
    tokio::select! { biased; _ = &mut old => panic!(), _ = tokio::task::yield_now() => {} }
    assert_eq!(post().await, Ok(false));
    {
        let waiting = live_batch(&hub, &headers, true);
        tokio::pin!(waiting);
        tokio::select! { biased; _ = &mut waiting => panic!(), _ = tokio::task::yield_now() => {} }
        assert_eq!(post().await, Ok(true));
        assert_eq!(tokio::time::timeout(Duration::from_secs(1), waiting).await.unwrap().ephemeral.len(), 1);
    }
    tokio::select! { biased; _ = &mut old => panic!(), _ = tokio::task::yield_now() => {} }
    assert!(live_batch(&hub, &headers, false).await.ephemeral.is_empty());
    assert_eq!(post().await, Ok(true));
    let mut latest = sealed(a, app);
    latest.content.push('2');
    assert_eq!(live_post(&hub, &auth, latest.clone()).await, Ok(true));
    assert_eq!(live_post(&hub, &other, sealed(b, app)).await, Ok(true));
    assert_eq!(hub.mail.holding().1, 0);
    assert!(sent.lock().unwrap().is_empty());
    send(&hub, &auth, a, app).await.unwrap();
    let batch = live_batch(&hub, &headers, false).await;
    assert_eq!((batch.messages.len(), batch.ephemeral.len()), (1, 2));
    assert!(batch.ephemeral.contains(&latest) && batch.ephemeral.contains(&sealed(b, app)));
    assert_eq!(hub.slots.bytes(), 0);
    for mode in 0..3 {
        live_batch(&hub, &headers, false).await;
        assert_eq!(post().await, Ok(true));
        hub.slots.age(3000);
        match mode {
            0 => assert!(hub.slots.take(&app.to_string()).is_empty()),
            1 => assert_eq!(post().await, Ok(false)),
            _ => hub.tidy(),
        }
        assert_eq!(hub.slots.bytes(), 0);
    }
    receive(&hub, &headers, Some(app), vec![batch.messages[0].id]).await;
    {
        let cancelled = live_batch(&hub, &headers, true);
        tokio::pin!(cancelled);
        tokio::select! { biased; _ = &mut cancelled => panic!(), _ = tokio::task::yield_now() => {} }
        hub.slots.age(4000);
    }
    assert_eq!(post().await, Ok(true));
    hub.slots.age(3000);
    assert_eq!(post().await, Ok(false));
}

#[tokio::test]
async fn live_authentication_limits_and_independent_budgets() {
    let mut hub = Hub::with_room(":memory:", 10).unwrap();
    hub.slots = Arc::new(Slots::small(10));
    let (app, headers) = app_on(&hub);
    let (a, auth) = machine_on(&hub);
    let message = || sealed(a, app);
    for bad in [HeaderMap::new(), bearer_headers("unknown")] {
        assert_eq!(live_post(&hub, &bad, message()).await, Err(StatusCode::UNAUTHORIZED));
    }
    assert_eq!(live_post(&hub, &headers, message()).await, Err(StatusCode::FORBIDDEN));
    assert_eq!(live_post(&hub, &headers, sealed(app, a)).await, Err(StatusCode::BAD_REQUEST));
    assert_eq!(live_post(&hub, &auth, Sealed { alert: true, ..message() }).await, Err(StatusCode::BAD_REQUEST));
    assert_eq!(live_post(&hub, &auth, message()).await, Err(StatusCode::NOT_FOUND));
    names(&hub, a, &[app]);
    assert_eq!(live_post(&hub, &auth, message()).await, Err(StatusCode::NOT_FOUND));
    pair(&hub, a, app);
    live_batch(&hub, &headers, false).await;
    let large = Sealed { content: "x".repeat(MAX_EPHEMERAL_BYTES), ..message() };
    assert_eq!(live_post(&hub, &auth, large.clone()).await, Err(StatusCode::PAYLOAD_TOO_LARGE));
    assert_eq!(live_post(&hub, &auth, message()).await, Ok(true));
    assert_eq!(live_post(&hub, &auth, Sealed { content: "x".repeat(8), ..message() }).await, Err(StatusCode::SERVICE_UNAVAILABLE));
    send(&hub, &auth, a, app).await.unwrap();
    assert!(send(&hub, &auth, a, app).await.is_err());
    assert_eq!(live_batch(&hub, &headers, false).await.ephemeral, vec![message()]);
    hub.slots.age(2000);
    for _ in 0..20 { assert_eq!(hub.slots.post(message(), local_ip()), Ok(true)); }
    assert_eq!(live_post(&hub, &auth, message()).await, Err(StatusCode::TOO_MANY_REQUESTS));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1/relay/ephemeral", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });
    let response = reqwest::Client::new().post(url).headers(auth).json(&RelaySend { message: large }).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    server.abort();
}

// ----- rate limits, fair share, and pruning -----

#[test]
fn proxy_headers_are_trusted_only_from_configured_proxies_and_ipv6_counts_by_64_and_48() {
    let ip = |text: &str| text.parse::<IpAddr>().unwrap();
    let xff = |value: &str| {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", value.parse().unwrap());
        headers
    };

    // By default no proxy is trusted, so forwarding headers are ignored.
    let bare = Hub::open(":memory:").unwrap();
    assert_eq!(bare.client_key(ip("10.0.0.1"), &xff("203.0.113.5")), IpKey::from(ip("10.0.0.1")));

    // Configured proxies trust the rightmost untrusted IP in X-Forwarded-For.
    let proxies = TrustedProxies::parse("127.0.0.1, 10.0.0.0/8, ::1").unwrap();
    let behind_proxy = Hub::open(":memory:").unwrap().with_trusted_proxies(proxies);
    assert_eq!(
        behind_proxy.client_key(ip("10.0.0.1"), &xff("198.51.100.9, 203.0.113.5, 10.0.0.2")),
        IpKey::from(ip("203.0.113.5")),
        "rightmost untrusted IP wins over spoofed prefix and trusted hops"
    );
    assert_eq!(
        behind_proxy.client_key(ip("192.0.2.7"), &xff("203.0.113.5")),
        IpKey::from(ip("192.0.2.7")),
        "untrusted peer cannot spoof X-Forwarded-For"
    );
    assert_eq!(
        behind_proxy.client_key(ip("10.0.0.1"), &xff("10.0.0.2, 127.0.0.1")),
        IpKey::from(ip("10.0.0.1")),
        "all-trusted chain falls back to peer"
    );
    // IPv4-mapped IPv6 normalizes to IPv4 for both trusted-proxy checks and bucket keys.
    let mapped = behind_proxy.client_key(ip("::ffff:127.0.0.1"), &xff("::ffff:203.0.113.8"));
    assert_eq!(mapped, IpKey::from(ip("203.0.113.8")));
    assert_eq!(mapped.ipv6_prefix48(), None);

    // IPv6 counts by /64 and enforces a 4x cap per /48 without letting rejected requests burn the /48.
    let a1 = IpKey::from(ip("2001:db8:1:0::1"));
    let a2 = IpKey::from(ip("2001:db8:1:0::ffff"));
    let b = IpKey::from(ip("2001:db8:1:1::1"));
    let c = IpKey::from(ip("2001:db8:1:2::1"));
    let d = IpKey::from(ip("2001:db8:1:3::1"));
    let e = IpKey::from(ip("2001:db8:1:4::1"));
    let other_48 = IpKey::from(ip("2001:db8:2:0::1"));
    assert_eq!(a1, a2);
    assert_ne!(a1, b);
    assert_eq!(a1.ipv6_prefix48(), b.ipv6_prefix48());
    assert_ne!(a1.ipv6_prefix48(), other_48.ipv6_prefix48());

    let limit = RateLimit::new(2, 600);
    let t = 1_000;
    limit.take(a1, t).unwrap();
    limit.take(a2, t).unwrap();
    // Repeated rejections on a saturated /64 must not increment the /48 counter.
    for _ in 0..20 {
        assert_eq!(limit.take(a1, t), Err(600));
    }
    for net in [b, c, d] {
        limit.take(net, t).unwrap();
        limit.take(net, t).unwrap();
    }
    // Four /64s have consumed 8 = 4 * 2 on the /48, so a fifth /64 in the same /48 is blocked.
    assert_eq!(limit.take(e, t), Err(600));
    assert_eq!(limit.take(other_48, t), Ok(()));

    // Retry-After header is emitted on 429 and 503 with JSON error body preserved.
    let resp = ApiError::retry_after(StatusCode::TOO_MANY_REQUESTS, "slow down", 42).into_response();
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(resp.headers().get(RETRY_AFTER).and_then(|v| v.to_str().ok()), Some("42"));
    let resp_503 = ApiError::retry_after(StatusCode::SERVICE_UNAVAILABLE, "busy", 5).into_response();
    assert_eq!(resp_503.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(resp_503.headers().get(RETRY_AFTER).and_then(|v| v.to_str().ok()), Some("5"));
}

#[tokio::test]
async fn registrations_and_pairing_are_limited_per_address_and_globally() {
    let ip_a = Peer("203.0.113.10".parse().unwrap());
    let ip_b = Peer("203.0.113.11".parse().unwrap());
    let ip_c = Peer("203.0.113.12".parse().unwrap());

    // Per-address registration limit (60 / hour) and created_at refresh on re-register.
    let hub = Hub::open(":memory:").unwrap();
    let (first_key, first_id) = (generate_key(), Uuid::new_v4());
    register_app(State(hub.clone()), ip_a, HeaderMap::new(), Json(AppRegisterRequest::signed(&first_key, first_id, now())))
        .await
        .unwrap();
    for _ in 1..MAX_REGISTRATIONS_PER_IP {
        let req = AppRegisterRequest::signed(&generate_key(), Uuid::new_v4(), now());
        register_app(State(hub.clone()), ip_a, HeaderMap::new(), Json(req)).await.unwrap();
    }
    let blocked = register_app(
        State(hub.clone()),
        ip_a,
        HeaderMap::new(),
        Json(AppRegisterRequest::signed(&generate_key(), Uuid::new_v4(), now())),
    )
    .await
    .unwrap_err();
    assert_eq!(blocked.0, StatusCode::TOO_MANY_REQUESTS);
    assert!(blocked.2.is_some());

    // Another address can still register a machine.
    let (m_key, m_id, ts) = (generate_key(), Uuid::new_v4(), now());
    let m_req = RegisterRequest {
        machine_id: m_id,
        public_key: public_key_hex(&m_key),
        sealing_key: String::new(),
        name: "M".into(),
        timestamp: ts,
        signature: sign_registration(&m_key, m_id, ts),
    };
    register_machine(State(hub.clone()), ip_b, HeaderMap::new(), Json(m_req)).await.unwrap();

    // Re-registering an App refreshes created_at and bypasses the hub-wide new-device cap.
    hub.db
        .lock()
        .unwrap()
        .execute("UPDATE apps SET created_at = ?1 WHERE id = ?2", params![now() - 10_000, first_id.to_string()])
        .unwrap();
    hub.new_devices.set_for_test(MAX_NEW_DEVICES_HUB - 1, now());
    register_app(
        State(hub.clone()),
        ip_b,
        HeaderMap::new(),
        Json(AppRegisterRequest::signed(&generate_key(), Uuid::new_v4(), now())),
    )
    .await
    .unwrap();
    let global_full = register_app(
        State(hub.clone()),
        ip_c,
        HeaderMap::new(),
        Json(AppRegisterRequest::signed(&generate_key(), Uuid::new_v4(), now())),
    )
    .await
    .unwrap_err();
    assert_eq!(global_full.0, StatusCode::TOO_MANY_REQUESTS);
    assert!(global_full.2.is_some());
    register_app(
        State(hub.clone()),
        ip_c,
        HeaderMap::new(),
        Json(AppRegisterRequest::signed(&first_key, first_id, now())),
    )
    .await
    .unwrap();
    let refreshed: i64 = hub
        .db
        .lock()
        .unwrap()
        .query_row("SELECT created_at FROM apps WHERE id = ?1", [first_id.to_string()], |row| row.get(0))
        .unwrap();
    assert!(now() - refreshed <= 5);

    // Pairing: per-address live slot cap (20) and per-address open rate (60 / 10 min).
    let hub = Hub::open(":memory:").unwrap();
    let (_, app1) = app_on(&hub);
    let (_, app2) = app_on(&hub);
    for i in 0..15 {
        open_slot(State(hub.clone()), ip_a, app1.clone(), Path(format!("{i:03}")), Json(PairingSay { message: "m".into() }))
            .await
            .unwrap();
    }
    for i in 15..MAX_LIVE_SLOTS_PER_IP {
        open_slot(State(hub.clone()), ip_a, app2.clone(), Path(format!("{i:03}")), Json(PairingSay { message: "m".into() }))
            .await
            .unwrap();
    }
    let live_full = open_slot(State(hub.clone()), ip_a, app2.clone(), Path("020".into()), Json(PairingSay { message: "m".into() }))
        .await
        .unwrap_err();
    assert_eq!(live_full.0, StatusCode::TOO_MANY_REQUESTS);
    assert!(live_full.2.is_some());
    close(&hub, &app1, "000").await;
    open_slot(State(hub.clone()), ip_a, app2.clone(), Path("020".into()), Json(PairingSay { message: "m".into() }))
        .await
        .unwrap();

    // Per-address open rate across multiple Apps that close their slots.
    for batch in 0..4 {
        let (_, app) = app_on(&hub);
        for i in 0..15 {
            let slot = format!("{:03}", 100 + batch * 15 + i);
            open_slot(State(hub.clone()), ip_b, app.clone(), Path(slot.clone()), Json(PairingSay { message: "m".into() }))
                .await
                .unwrap();
            close(&hub, &app, &slot).await;
        }
    }
    let (_, app5) = app_on(&hub);
    let open_rate_full = open_slot(State(hub.clone()), ip_b, app5, Path("200".into()), Json(PairingSay { message: "m".into() }))
        .await
        .unwrap_err();
    assert_eq!(open_rate_full.0, StatusCode::TOO_MANY_REQUESTS);
    assert!(open_rate_full.2.is_some());

    // Hub-wide live slot cap returns 503 + Retry-After.
    let mut small = Hub::open(":memory:").unwrap();
    small.pairings = Arc::new(Pairings::with_max_live_hub(2));
    let (_, sa) = app_on(&small);
    open_slot(State(small.clone()), ip_a, sa.clone(), Path("001".into()), Json(PairingSay { message: "m".into() }))
        .await
        .unwrap();
    open_slot(State(small.clone()), ip_b, sa.clone(), Path("002".into()), Json(PairingSay { message: "m".into() }))
        .await
        .unwrap();
    let hub_live_full = open_slot(State(small.clone()), ip_c, sa, Path("003".into()), Json(PairingSay { message: "m".into() }))
        .await
        .unwrap_err();
    assert_eq!(hub_live_full.0, StatusCode::SERVICE_UNAVAILABLE);
    assert!(hub_live_full.2.is_some());

    // Missed joins cap (15 / 10 min per address) must reject before mutating held.joiner.
    let (_, opener) = app_on(&hub);
    open_slot(State(hub.clone()), ip_c, opener, Path("D4S".into()), Json(PairingSay { message: "hello".into() }))
        .await
        .unwrap();
    let (_, m1) = machine_on(&hub);
    let (_, m2) = machine_on(&hub);
    let (_, m3) = machine_on(&hub);
    for i in 0..8 {
        let err = join_slot(State(hub.clone()), ip_a, m1.clone(), Path(format!("{:03}", 800 + i))).await.unwrap_err();
        assert_eq!(err.0, StatusCode::NOT_FOUND);
    }
    for i in 0..7 {
        let err = join_slot(State(hub.clone()), ip_a, m2.clone(), Path(format!("{:03}", 810 + i))).await.unwrap_err();
        assert_eq!(err.0, StatusCode::NOT_FOUND);
    }
    let blocked_join = join_slot(State(hub.clone()), ip_a, m2, Path("D4S".into())).await.unwrap_err();
    assert_eq!(blocked_join.0, StatusCode::TOO_MANY_REQUESTS);
    assert!(blocked_join.2.is_some());
    // Live slot D4S was NOT burned by the blocked address, so m3 on another address joins cleanly.
    let joined = join_slot(State(hub.clone()), ip_b, m3, Path("D4S".into())).await.unwrap().0;
    assert_eq!(joined.messages, vec!["hello".to_string()]);

    // QR claims: 20 pending per machine and 40 / 10 min per address.
    let (qr_app, qr_app_headers) = app_on(&hub);
    let make_machine = |code: &str| {
        let (_, headers) = machine_on(&hub);
        let code = code.to_string();
        let hub = hub.clone();
        async move {
            poll(State(hub), headers, Json(PollRequest { pairing_id: Some(code), ..PollRequest::default() }))
                .await
                .unwrap();
        }
    };
    make_machine("qr1").await;
    make_machine("qr2").await;
    make_machine("qr3").await;
    let claim_req = |code: &str| PairingClaimRequest {
        pairing_id: code.into(),
        app_id: qr_app,
        app_public_key: "pub".into(),
        app_sealing_key: "seal".into(),
        identity: AppIdentity { device_name: "PHONE".into(), account_email: String::new() },
        mac: "mac".into(),
    };
    for _ in 0..MAX_PENDING_CLAIMS_PER_MACHINE {
        claim_pairing(State(hub.clone()), ip_a, qr_app_headers.clone(), Json(claim_req("qr1")))
            .await
            .unwrap();
    }
    let pending_full = claim_pairing(State(hub.clone()), ip_b, qr_app_headers.clone(), Json(claim_req("qr1")))
        .await
        .unwrap_err();
    assert_eq!(pending_full.0, StatusCode::TOO_MANY_REQUESTS);
    assert!(pending_full.2.is_some());

    for _ in 0..20 {
        claim_pairing(State(hub.clone()), ip_c, qr_app_headers.clone(), Json(claim_req("qr2")))
            .await
            .unwrap();
    }
    for _ in 0..20 {
        claim_pairing(State(hub.clone()), ip_c, qr_app_headers.clone(), Json(claim_req("qr3")))
            .await
            .unwrap();
    }
    let claims_rate_full = claim_pairing(State(hub.clone()), ip_c, qr_app_headers, Json(claim_req("qr3")))
        .await
        .unwrap_err();
    assert_eq!(claims_rate_full.0, StatusCode::TOO_MANY_REQUESTS);
    assert!(claims_rate_full.2.is_some());
}

#[tokio::test]
async fn relay_and_live_slots_give_each_sender_and_address_a_fair_share() {
    let ip_a = Peer("203.0.113.20".parse().unwrap());
    let ip_b = Peer("203.0.113.21".parse().unwrap());
    let hub = Hub::open(":memory:").unwrap();

    let (s1, s1_h) = app_on(&hub);
    let (s2, s2_h) = app_on(&hub);
    let (s3, s3_h) = app_on(&hub);
    let (m1, m1_h) = machine_on(&hub);
    let (m2, _) = machine_on(&hub);
    let (m3, _) = machine_on(&hub);
    let (m4, _) = machine_on(&hub);
    pair(&hub, s1, m1);
    pair(&hub, s1, m2);
    pair(&hub, s2, m3);
    pair(&hub, s3, m4);

    let big = |from: Uuid, to: Uuid, len: usize| RelaySend {
        message: Sealed { from, to, key: String::new(), content: "x".repeat(len), alert: false },
    };

    // One sender is capped at 24 MiB across receivers (16 MiB to m1 + 8 MiB to m2).
    relay_send(State(hub.clone()), ip_a, s1_h.clone(), Json(big(s1, m1, MAX_RELAY_BYTES))).await.unwrap();
    relay_send(State(hub.clone()), ip_a, s1_h.clone(), Json(big(s1, m1, MAX_RELAY_BYTES))).await.unwrap();
    relay_send(State(hub.clone()), ip_a, s1_h.clone(), Json(big(s1, m2, MAX_RELAY_BYTES))).await.unwrap();
    let sender_full = relay_send(State(hub.clone()), ip_a, s1_h.clone(), Json(big(s1, m2, 1))).await.unwrap_err();
    assert_eq!(sender_full.0, StatusCode::TOO_MANY_REQUESTS);
    assert!(sender_full.2.is_some());

    // One address is capped at 32 MiB across senders (s1 holds 24 MiB + s2 holds 8 MiB).
    relay_send(State(hub.clone()), ip_a, s2_h.clone(), Json(big(s2, m3, MAX_RELAY_BYTES))).await.unwrap();
    let addr_full = relay_send(State(hub.clone()), ip_a, s3_h.clone(), Json(big(s3, m4, 1))).await.unwrap_err();
    assert_eq!(addr_full.0, StatusCode::TOO_MANY_REQUESTS);
    assert!(addr_full.2.is_some());
    // Another address is unaffected.
    relay_send(State(hub.clone()), ip_b, s3_h.clone(), Json(big(s3, m4, 1))).await.unwrap();

    // Confirming m1's messages frees both sender and address budgets symmetrically.
    let batch = receive(&hub, &m1_h, None, vec![]).await;
    assert_eq!(batch.len(), 2);
    receive(&hub, &m1_h, None, batch.iter().map(|item| item.id).collect()).await;
    relay_send(State(hub.clone()), ip_a, s3_h.clone(), Json(big(s3, m4, 1))).await.unwrap();
    relay_send(State(hub.clone()), ip_a, s1_h.clone(), Json(big(s1, m1, 1))).await.unwrap();

    // Confirming more than 1,000 IDs at once is rejected with 400 Bad Request.
    let too_many = RelayReceive { ephemeral: false, device: None, received: (0..1_001).collect(), wait: false };
    let bad = relay_receive(State(hub.clone()), m1_h, Json(too_many)).await.unwrap_err();
    assert_eq!(bad.0, StatusCode::BAD_REQUEST);

    // IPv6 /48 relay cap (128 MiB = 4 * 32 MiB).
    let hub_v6 = Hub::open(":memory:").unwrap();
    for subnet in 0..4u16 {
        let peer = Peer(format!("2001:db8:9:{subnet:x}::1").parse().unwrap());
        for _ in 0..2 {
            let (s, sh) = app_on(&hub_v6);
            let (m, _) = machine_on(&hub_v6);
            pair(&hub_v6, s, m);
            relay_send(State(hub_v6.clone()), peer, sh.clone(), Json(big(s, m, MAX_RELAY_BYTES))).await.unwrap();
            relay_send(State(hub_v6.clone()), peer, sh, Json(big(s, m, MAX_RELAY_BYTES))).await.unwrap();
        }
    }
    let (extra_s, extra_h) = app_on(&hub_v6);
    let (extra_m, _) = machine_on(&hub_v6);
    pair(&hub_v6, extra_s, extra_m);
    let v6_same_48 = Peer("2001:db8:9:4::1".parse().unwrap());
    let v6_other_48 = Peer("2001:db8:a:0::1".parse().unwrap());
    let v6_full = relay_send(State(hub_v6.clone()), v6_same_48, extra_h.clone(), Json(big(extra_s, extra_m, 1)))
        .await
        .unwrap_err();
    assert_eq!(v6_full.0, StatusCode::TOO_MANY_REQUESTS);
    assert!(v6_full.2.is_some());
    relay_send(State(hub_v6.clone()), v6_other_48, extra_h, Json(big(extra_s, extra_m, 1))).await.unwrap();

    // Live activity slots: 256 KiB per sender, 1 MiB per address, 4 MiB per IPv6 /48.
    let hub_live = Hub::open(":memory:").unwrap();
    let apps: Vec<(Uuid, HeaderMap)> = (0..17).map(|_| app_on(&hub_live)).collect();
    let machines: Vec<(Uuid, HeaderMap)> = (0..5).map(|_| machine_on(&hub_live)).collect();
    for (m, _) in &machines {
        for (a, _) in &apps {
            pair(&hub_live, *m, *a);
        }
    }
    for (_, ah) in &apps {
        live_batch(&hub_live, ah, false).await;
    }
    let full_live = |from: Uuid, to: Uuid| RelaySend {
        message: Sealed { from, to, key: String::new(), content: "x".repeat(MAX_EPHEMERAL_BYTES), alert: false },
    };
    for (a, _) in &apps[..16] {
        let kept = relay_ephemeral(State(hub_live.clone()), ip_a, machines[0].1.clone(), Json(full_live(machines[0].0, *a)))
            .await
            .unwrap()
            .0
            .kept;
        assert!(kept);
    }
    let live_sender_full = relay_ephemeral(
        State(hub_live.clone()),
        ip_a,
        machines[0].1.clone(),
        Json(full_live(machines[0].0, apps[16].0)),
    )
    .await
    .unwrap_err();
    assert_eq!(live_sender_full.0, StatusCode::TOO_MANY_REQUESTS);
    assert!(live_sender_full.2.is_some());

    for m_idx in 1..4 {
        for (a, _) in &apps[..16] {
            relay_ephemeral(
                State(hub_live.clone()),
                ip_a,
                machines[m_idx].1.clone(),
                Json(full_live(machines[m_idx].0, *a)),
            )
            .await
            .unwrap();
        }
    }
    let live_addr_full = relay_ephemeral(
        State(hub_live.clone()),
        ip_a,
        machines[4].1.clone(),
        Json(full_live(machines[4].0, apps[0].0)),
    )
    .await
    .unwrap_err();
    assert_eq!(live_addr_full.0, StatusCode::TOO_MANY_REQUESTS);
    assert!(live_addr_full.2.is_some());
    // Different address succeeds.
    assert!(
        relay_ephemeral(
            State(hub_live.clone()),
            ip_b,
            machines[4].1.clone(),
            Json(full_live(machines[4].0, apps[0].0)),
        )
        .await
        .unwrap()
        .0
        .kept
    );
    // Taking an App's live updates frees sender and address budgets.
    let taken = live_batch(&hub_live, &apps[0].1, false).await;
    assert_eq!(taken.ephemeral.len(), 5);
    assert!(
        relay_ephemeral(
            State(hub_live.clone()),
            ip_a,
            machines[4].1.clone(),
            Json(full_live(machines[4].0, apps[0].0)),
        )
        .await
        .unwrap()
        .0
        .kept
    );
    hub_live.slots.age(3000);
    hub_live.tidy();
    assert_eq!(hub_live.slots.bytes(), 0);
}

#[tokio::test]
async fn unpaired_devices_are_pruned_after_seven_days_without_touching_paired_or_linked_ones() {
    let hub = Hub::open(":memory:").unwrap();
    let t = now();
    let day = 24 * 3600;

    // 1. Old unpaired machine (8d) + claim -> pruned.
    let (old_machine, _) = machine_on(&hub);
    // 2. Recent unpaired machine (6d) -> kept.
    let (recent_machine, _) = machine_on(&hub);
    // 3. Old mutually paired machine + app (120d) -> both kept.
    let (paired_machine, _) = machine_on(&hub);
    let (paired_app, _) = app_on(&hub);
    pair(&hub, paired_machine, paired_app);
    // 4. Machine seen 30d ago with one-sided link to old app (30d) -> both kept.
    let (linked_machine, _) = machine_on(&hub);
    let (linked_app, _) = app_on(&hub);
    names(&hub, linked_machine, &[linked_app]);
    // 5. Machine seen 100d ago with one-sided link to old app (100d) + push token -> both pruned.
    let (expired_linked_machine, _) = machine_on(&hub);
    let (expired_linked_app, expired_linked_app_h) = app_on(&hub);
    names(&hub, expired_linked_machine, &[expired_linked_app]);
    keep_push(&hub, &expired_linked_app_h, None, "old-linked-push").await.unwrap();
    // 6. Old unpaired app (8d) with real signing key and push token -> pruned, then re-registers cleanly.
    let (returning_key, returning_app) = (generate_key(), Uuid::new_v4());
    let old_token = register(&hub, AppRegisterRequest::signed(&returning_key, returning_app, t)).await.unwrap();
    let returning_h = bearer_headers(&old_token);
    keep_push(&hub, &returning_h, None, "returning-push").await.unwrap();
    // 7. Old stranger app (8d) unilaterally naming an active machine -> stranger pruned, machine kept.
    let (stranger_app, _) = app_on(&hub);
    names(&hub, stranger_app, &[recent_machine]);
    // 8. Recent unpaired app (6d) -> kept.
    let (recent_app, _) = app_on(&hub);

    {
        let db = hub.db.lock().unwrap();
        db.execute("UPDATE machines SET last_seen = ?1 WHERE id = ?2", params![t - 8 * day, old_machine.to_string()]).unwrap();
        db.execute("UPDATE machines SET last_seen = ?1 WHERE id = ?2", params![t - 6 * day, recent_machine.to_string()]).unwrap();
        db.execute("UPDATE machines SET last_seen = ?1 WHERE id = ?2", params![t - 120 * day, paired_machine.to_string()]).unwrap();
        db.execute("UPDATE machines SET last_seen = ?1 WHERE id = ?2", params![t - 30 * day, linked_machine.to_string()]).unwrap();
        db.execute("UPDATE machines SET last_seen = ?1 WHERE id = ?2", params![t - 100 * day, expired_linked_machine.to_string()]).unwrap();
        db.execute("UPDATE apps SET created_at = ?1 WHERE id = ?2", params![t - 120 * day, paired_app.to_string()]).unwrap();
        db.execute("UPDATE apps SET created_at = ?1 WHERE id = ?2", params![t - 30 * day, linked_app.to_string()]).unwrap();
        db.execute("UPDATE apps SET created_at = ?1 WHERE id = ?2", params![t - 100 * day, expired_linked_app.to_string()]).unwrap();
        db.execute("UPDATE apps SET created_at = ?1 WHERE id = ?2", params![t - 8 * day, returning_app.to_string()]).unwrap();
        db.execute("UPDATE apps SET created_at = ?1 WHERE id = ?2", params![t - 8 * day, stranger_app.to_string()]).unwrap();
        db.execute("UPDATE apps SET created_at = ?1 WHERE id = ?2", params![t - 6 * day, recent_app.to_string()]).unwrap();

        // Claims: one on old_machine, one expired on recent_machine, one orphan, one live on paired_machine.
        db.execute("UPDATE machines SET pairing_id = 'p-old', pairing_expires = ?1 WHERE id = ?2", params![t + 300, old_machine.to_string()]).unwrap();
        db.execute("UPDATE machines SET pairing_id = 'p-exp', pairing_expires = ?1 WHERE id = ?2", params![t - 10, recent_machine.to_string()]).unwrap();
        db.execute("UPDATE machines SET pairing_id = 'p-ok', pairing_expires = ?1 WHERE id = ?2", params![t + 300, paired_machine.to_string()]).unwrap();
        for machine_id in [old_machine.to_string(), recent_machine.to_string(), Uuid::new_v4().to_string(), paired_machine.to_string()] {
            db.execute(
                "INSERT INTO pairing_claims (machine_id, app_id, app_public_key, mac) VALUES (?1, ?2, 'k', 'm')",
                params![machine_id, recent_app.to_string()],
            )
            .unwrap();
        }
    }

    hub.tidy();

    let exists = |table: &str, id: Uuid| -> bool {
        hub.db
            .lock()
            .unwrap()
            .query_row(&format!("SELECT 1 FROM {table} WHERE id = ?1"), [id.to_string()], |_| Ok(()))
            .optional()
            .unwrap()
            .is_some()
    };

    assert!(!exists("machines", old_machine));
    assert!(exists("machines", recent_machine));
    assert!(exists("machines", paired_machine));
    assert!(exists("machines", linked_machine));
    assert!(!exists("machines", expired_linked_machine));

    assert!(exists("apps", paired_app));
    assert!(exists("apps", linked_app));
    assert!(!exists("apps", expired_linked_app));
    assert!(!exists("apps", returning_app));
    assert!(!exists("apps", stranger_app));
    assert!(exists("apps", recent_app));

    // Only the live claim on paired_machine remains; pruned apps' push tokens and links are gone.
    assert_eq!(count(&hub, "pairing_claims"), 1);
    assert_eq!(count(&hub, "push_tokens"), 0);
    assert!(links_of(&hub.db.lock().unwrap(), &stranger_app.to_string()).unwrap().is_empty());
    assert!(links_of(&hub.db.lock().unwrap(), &expired_linked_machine.to_string()).unwrap().is_empty());

    // Returning App gets 401 "unknown device" on its old token and re-registers under the same key.
    let stale = caller(&hub.db.lock().unwrap(), &returning_h).unwrap_err();
    assert_eq!((stale.0, stale.1.as_str()), (StatusCode::UNAUTHORIZED, "unknown device"));
    let fresh_token = register(&hub, AppRegisterRequest::signed(&returning_key, returning_app, now())).await.unwrap();
    assert_eq!(app_caller(&hub.db.lock().unwrap(), &bearer_headers(&fresh_token)).unwrap(), returning_app.to_string());

    // Second tidy() within the same hour does not prune again.
    let (another_old, _) = app_on(&hub);
    hub.db
        .lock()
        .unwrap()
        .execute("UPDATE apps SET created_at = ?1 WHERE id = ?2", params![t - 8 * day, another_old.to_string()])
        .unwrap();
    hub.tidy();
    assert!(exists("apps", another_old));
}

#[tokio::test]
async fn alerts_are_limited_per_address_and_concurrency_to_firebase_is_capped() {
    use std::sync::atomic::AtomicUsize;

    let ip_a = Peer("203.0.113.30".parse().unwrap());
    let ip_b = Peer("203.0.113.31".parse().unwrap());
    let ip_c = Peer("203.0.113.32".parse().unwrap());
    let ip_d = Peer("203.0.113.33".parse().unwrap());

    // Part A: 300 alerts / 10 min per address and 3,000 / 10 min hub-wide.
    let hub = Hub::open(":memory:").unwrap();
    let (machine, m_h) = machine_on(&hub);
    let (app, _) = app_on(&hub);
    pair(&hub, app, machine);
    let alert_req = || RelaySend { message: Sealed { alert: true, ..sealed(machine, app) } };

    for _ in 0..MAX_ALERTS_PER_IP {
        relay_send(State(hub.clone()), ip_a, m_h.clone(), Json(alert_req())).await.unwrap();
    }
    let ip_full = relay_send(State(hub.clone()), ip_a, m_h.clone(), Json(alert_req())).await.unwrap_err();
    assert_eq!(ip_full.0, StatusCode::TOO_MANY_REQUESTS);
    assert!(ip_full.2.is_some());
    // Another address still sends alerts.
    relay_send(State(hub.clone()), ip_b, m_h.clone(), Json(alert_req())).await.unwrap();

    // Hub-wide alert cap (3,000 / 10 min).
    hub.alerts_global.set_for_test(MAX_ALERTS_HUB - 1, now());
    relay_send(State(hub.clone()), ip_c, m_h.clone(), Json(alert_req())).await.unwrap();
    let global_full = relay_send(State(hub.clone()), ip_d, m_h, Json(alert_req())).await.unwrap_err();
    assert_eq!(global_full.0, StatusCode::TOO_MANY_REQUESTS);
    assert!(global_full.2.is_some());

    // Part B: outbound concurrency to Firebase is capped at 32 permits; excess alerts drop without spawning.
    let (gate_tx, gate_rx) = tokio::sync::watch::channel(false);
    let in_flight = Arc::new(AtomicUsize::new(0));
    let max_in_flight = Arc::new(AtomicUsize::new(0));
    let total_seen = Arc::new(AtomicUsize::new(0));
    let routes = Router::new()
        .route("/token", post(|| async { Json(serde_json::json!({ "access_token": "granted", "expires_in": 3600 })) }))
        .route(
            "/send",
            post({
                let (in_flight, max_in_flight, total_seen) = (in_flight.clone(), max_in_flight.clone(), total_seen.clone());
                move || {
                    let (in_flight, max_in_flight, total_seen, mut rx) =
                        (in_flight.clone(), max_in_flight.clone(), total_seen.clone(), gate_rx.clone());
                    async move {
                        let current = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                        max_in_flight.fetch_max(current, Ordering::SeqCst);
                        total_seen.fetch_add(1, Ordering::SeqCst);
                        let _ = rx.wait_for(|&open| open).await;
                        in_flight.fetch_sub(1, Ordering::SeqCst);
                        (StatusCode::OK, "{}")
                    }
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let credentials = serde_json::json!({
        "project_id": "unimatrix-test",
        "client_email": "hub@unimatrix-test.iam.gserviceaccount.com",
        "private_key": TEST_KEY,
        "token_uri": format!("{base}/token"),
    });
    let push = Push::fcm(&credentials.to_string()).unwrap().sending_to(&format!("{base}/send"));
    let hub = Hub::open(":memory:").unwrap().with_push(push);
    let (machine, m_h) = machine_on(&hub);

    let mut apps = Vec::new();
    for i in 0..40 {
        let (a, ah) = app_on(&hub);
        pair(&hub, a, machine);
        keep_push(&hub, &ah, Some(a), &format!("phone-{i}")).await.unwrap();
        apps.push(a);
    }

    for &a in &apps {
        let req = RelaySend { message: Sealed { alert: true, ..sealed(machine, a) } };
        relay_send(State(hub.clone()), ip_a, m_h.clone(), Json(req)).await.unwrap();
    }

    for _ in 0..500 {
        if total_seen.load(Ordering::SeqCst) >= MAX_CONCURRENT_PUSHES {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(total_seen.load(Ordering::SeqCst), MAX_CONCURRENT_PUSHES);
    assert_eq!(max_in_flight.load(Ordering::SeqCst), MAX_CONCURRENT_PUSHES);

    // Releasing the in-flight sends frees permits for subsequent alerts.
    let _ = gate_tx.send(true);
    for _ in 0..500 {
        if in_flight.load(Ordering::SeqCst) == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(in_flight.load(Ordering::SeqCst), 0);

    let req = RelaySend { message: Sealed { alert: true, ..sealed(machine, apps[0]) } };
    relay_send(State(hub.clone()), ip_a, m_h, Json(req)).await.unwrap();
    for _ in 0..500 {
        if total_seen.load(Ordering::SeqCst) >= MAX_CONCURRENT_PUSHES + 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(total_seen.load(Ordering::SeqCst), MAX_CONCURRENT_PUSHES + 1);
    server.abort();
}
