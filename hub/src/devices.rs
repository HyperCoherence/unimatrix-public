//! Who is calling: a machine or an App, each registered with its own key and calling with the
//! token it was given then. There are no accounts: a device is trusted by the devices it paired
//! with, and the Task Hub only passes messages between devices that name each other.

use super::*;

/// What an App calling for an account is told, by a Task Hub that has none any more.
pub(crate) const NO_ACCOUNTS: &str = "This Task Hub has no accounts any more. Update the UniMatrix App, which pairs with a code instead.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Machine,
    App,
}

/// A registered device, found by the token it called with.
#[derive(Clone, Debug)]
pub(crate) struct Device {
    pub(crate) id: String,
    pub(crate) kind: Kind,
}

fn unknown_device() -> ApiError {
    ApiError::new(StatusCode::UNAUTHORIZED, "unknown device")
}

pub(crate) fn caller(db: &Connection, headers: &HeaderMap) -> ApiResult<Device> {
    let hash = token_hash(bearer(headers)?);
    if let Some(id) = row(db, "SELECT id FROM machines WHERE token_hash = ?1", [&hash], |row| row.get(0))? {
        return Ok(Device { id, kind: Kind::Machine });
    }
    let app = row(db, "SELECT id FROM apps WHERE token_hash = ?1", [&hash], |row| row.get(0))?;
    app.map(|id| Device { id, kind: Kind::App }).ok_or_else(unknown_device)
}

/// The App a request comes from. A machine is refused.
pub(crate) fn app_caller(db: &Connection, headers: &HeaderMap) -> ApiResult<String> {
    match caller(db, headers)? {
        Device { id, kind: Kind::App } => Ok(id),
        _ => fail(StatusCode::FORBIDDEN, "only an App asks that"),
    }
}

/// The time a device signed its registration must be close to the Task Hub's, so an old one
/// cannot be played again.
pub(crate) fn fresh(timestamp: i64) -> ApiResult<()> {
    if (now() - timestamp).abs() > 300 {
        return fail(StatusCode::BAD_REQUEST, "the device's clock is too far off");
    }
    Ok(())
}

/// An App registers with its own key, as a machine does, and gets the token it calls with. It
/// registers again with the same key whenever it has lost its token. An id stays with the key it
/// was first registered with.
pub(crate) async fn register_app(
    State(hub): State<Hub>,
    Peer(peer): Peer,
    headers: HeaderMap,
    Json(request): Json<AppRegisterRequest>,
) -> ApiResult<Json<RegisterResponse>> {
    let ip = hub.client_key(peer, &headers);
    let at = now();
    if let Err(wait) = hub.registrations.take(ip, at) {
        return fail_after(StatusCode::TOO_MANY_REQUESTS, "too many registrations from this address. Try again later.", wait);
    }
    fresh(request.timestamp)?;
    if request.public_key.len() > MAX_IDENTITY_CHARS || !request.verify() {
        return fail(StatusCode::UNAUTHORIZED, "invalid App signature");
    }
    let id = request.app_id.to_string();
    let db = hub.db.lock().expect("database lock");
    let taken = row(&db, "SELECT 1 FROM machines WHERE id = ?1", [&id], |_| Ok(()))?.is_some();
    let existing: Option<String> = row(&db, "SELECT public_key FROM apps WHERE id = ?1", [&id], |row| row.get(0))?;
    if taken || existing.as_ref().is_some_and(|key| key != &request.public_key) {
        return fail(StatusCode::CONFLICT, "this App ID belongs to another key");
    }
    if existing.is_none() {
        if let Err(wait) = hub.new_devices.take(at) {
            return fail_after(StatusCode::TOO_MANY_REQUESTS, "too many new devices registered lately. Try again later.", wait);
        }
    }
    let token = new_token();
    db.execute(
        "INSERT INTO apps (id, public_key, token_hash, created_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(id) DO UPDATE SET token_hash = excluded.token_hash, created_at = excluded.created_at",
        params![id, request.public_key, token_hash(&token), at],
    )?;
    Ok(Json(RegisterResponse { token }))
}

/// An App says which machines it paired with, whenever that changes. A machine it does not name
/// cannot reach it, and it sees nothing of one that does not name it.
pub(crate) async fn set_app_machines(
    State(hub): State<Hub>,
    headers: HeaderMap,
    Json(request): Json<AppMachines>,
) -> ApiResult<Json<serde_json::Value>> {
    if request.machines.len() > MAX_LINKS {
        return fail(StatusCode::BAD_REQUEST, "too many machines");
    }
    let mut db = hub.db.lock().expect("database lock");
    let app = app_caller(&db, &headers)?;
    // The machines know the App by the ID it names. A token given to another ID would link them to
    // that one instead, and they would never reach each other, so the App is told to register again.
    let named = headers.get(unimatrix_protocol::APP_HEADER).and_then(|value| value.to_str().ok()).and_then(|value| value.parse::<Uuid>().ok());
    if named.is_some_and(|named| named.to_string() != app) {
        return fail(StatusCode::CONFLICT, unimatrix_protocol::TOKEN_OF_ANOTHER_APP);
    }
    let machines: HashSet<String> = request.machines.iter().map(Uuid::to_string).filter(|machine| *machine != app).collect();
    set_links(&mut db, &app, &machines)?;
    Ok(Json(serde_json::json!({})))
}

/// Answers a call an App from before made for its account.
pub(crate) async fn no_accounts() -> ApiError {
    ApiError::new(StatusCode::GONE, NO_ACCOUNTS)
}

#[derive(Serialize)]
pub(crate) struct MachineView {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) last_seen: i64,
    pub(crate) online: bool,
    /// This App, when the machine trusts it. A machine tells nothing else to an App it does not trust.
    pub(crate) linked_apps: Vec<String>,
    /// The machine's Bridge Service, as it last said. Empty until it has.
    pub(crate) version: String,
    /// Its operating system (`windows`, `macos`, `linux`), as it last said. Empty until it has.
    pub(crate) os: String,
}

/// The machines the calling App paired with. Whether one is online, and its version, only when
/// that machine trusts the App too.
pub(crate) async fn list_machines(State(hub): State<Hub>, headers: HeaderMap) -> ApiResult<Json<Vec<MachineView>>> {
    let db = hub.db.lock().expect("database lock");
    let app = app_caller(&db, &headers)?;
    let mut statement = db.prepare_cached(
        "SELECT m.id, m.name, m.last_seen, m.version, m.os,
                EXISTS (SELECT 1 FROM links t WHERE t.owner_id = m.id AND t.peer_id = ?1)
         FROM links l JOIN machines m ON m.id = l.peer_id WHERE l.owner_id = ?1 ORDER BY m.name",
    )?;
    let rows = statement.query_map([&app], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, bool>(5)?,
        ))
    })?;
    let mut machines = Vec::new();
    for row in rows {
        let (id, name, written, version, os, trusts) = row?;
        if !trusts {
            machines.push(MachineView { id, name, last_seen: 0, online: false, linked_apps: Vec::new(), version: String::new(), os: String::new() });
            continue;
        }
        let last_seen = hub.last_seen(&id, written);
        machines.push(MachineView {
            id,
            name,
            last_seen,
            online: now() - last_seen <= OFFLINE_AFTER_SECONDS,
            linked_apps: vec![app.clone()],
            version,
            os,
        });
    }
    Ok(Json(machines))
}
