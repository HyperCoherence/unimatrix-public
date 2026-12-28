//! Machines: registering, checking in, and pairing by the long code a machine shows as a QR code.

use super::*;

pub(crate) const MAX_PENDING_CLAIMS_PER_MACHINE: i64 = 20;

fn unknown_machine() -> ApiError {
    ApiError::new(StatusCode::UNAUTHORIZED, "unknown machine")
}

pub(crate) fn machine_of(db: &Connection, headers: &HeaderMap) -> ApiResult<String> {
    row(db, "SELECT id FROM machines WHERE token_hash = ?1", [token_hash(bearer(headers)?)], |row| row.get(0))?
        .ok_or_else(unknown_machine)
}

pub(crate) async fn register_machine(
    State(hub): State<Hub>,
    Peer(peer): Peer,
    headers: HeaderMap,
    Json(request): Json<RegisterRequest>,
) -> ApiResult<Json<RegisterResponse>> {
    let ip = hub.client_key(peer, &headers);
    let at = now();
    if let Err(wait) = hub.registrations.take(ip, at) {
        return fail_after(StatusCode::TOO_MANY_REQUESTS, "too many registrations from this address. Try again later.", wait);
    }
    if (at - request.timestamp).abs() > 300 {
        return fail(StatusCode::BAD_REQUEST, "the machine clock is too far off");
    }
    if !verify_registration(
        &request.public_key,
        request.machine_id,
        request.timestamp,
        &request.signature,
    ) {
        return fail(StatusCode::UNAUTHORIZED, "invalid machine signature");
    }
    if request.name.chars().count() > MAX_IDENTITY_CHARS || request.sealing_key.len() > MAX_IDENTITY_CHARS {
        return fail(StatusCode::BAD_REQUEST, "the machine name or key is too long");
    }
    let db = hub.db.lock().expect("database lock");
    let existing: Option<String> = db
        .query_row(
            "SELECT public_key FROM machines WHERE id = ?1",
            [request.machine_id.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    let an_app = row(&db, "SELECT 1 FROM apps WHERE id = ?1", [request.machine_id.to_string()], |_| Ok(()))?.is_some();
    if an_app || existing.as_ref().is_some_and(|key| key != &request.public_key) {
        return fail(StatusCode::CONFLICT, "this machine ID belongs to another key");
    }
    if existing.is_none() {
        if let Err(wait) = hub.new_devices.take(at) {
            return fail_after(StatusCode::TOO_MANY_REQUESTS, "too many new devices registered lately. Try again later.", wait);
        }
    }
    let token = new_token();
    db.execute(
        "INSERT INTO machines (id, public_key, sealing_key, name, token_hash, last_seen) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(id) DO UPDATE SET name = excluded.name, sealing_key = excluded.sealing_key,
             token_hash = excluded.token_hash, last_seen = excluded.last_seen",
        params![request.machine_id.to_string(), request.public_key, request.sealing_key, request.name, token_hash(&token), at],
    )?;
    hub.heard_from(&request.machine_id.to_string());
    Ok(Json(RegisterResponse { token }))
}

/// What the database says about a machine that is checking in.
struct Known {
    id: String,
    name: String,
    sealing_key: String,
    pairing_id: Option<String>,
    pairing_expires: Option<i64>,
    last_seen: i64,
    version: String,
    os: String,
}

/// A machine checks in: it says it is here, what it is called, whether it is
/// showing a pairing code, which Apps it trusts and which machines share its
/// rooms, and collects pairing claims.
///
/// Every machine does this every few seconds and nearly always says what it
/// said before. So this compares first, and writes only what is new.
pub(crate) async fn poll(
    State(hub): State<Hub>,
    headers: HeaderMap,
    Json(request): Json<PollRequest>,
) -> ApiResult<Json<PollResponse>> {
    let mut db = hub.db.lock().expect("database lock");
    let at = now();
    let known = row(
        &db,
        "SELECT id, name, sealing_key, pairing_id, pairing_expires, last_seen, version, os FROM machines WHERE token_hash = ?1",
        [token_hash(bearer(&headers)?)],
        |row| {
            Ok(Known {
                id: row.get(0)?,
                name: row.get(1)?,
                sealing_key: row.get(2)?,
                pairing_id: row.get(3)?,
                pairing_expires: row.get(4)?,
                last_seen: row.get(5)?,
                version: row.get(6)?,
                os: row.get(7)?,
            })
        },
    )?
    .ok_or_else(unknown_machine)?;
    hub.heard_from(&known.id);

    // Instructions are signed with the machine's name, so the App must show the current one.
    let name = Some(request.name.trim())
        .filter(|name| !name.is_empty() && name.chars().count() <= MAX_IDENTITY_CHARS && *name != known.name);
    // The Task Hub only hands this key to an App that is pairing. The App checks
    // it against the code on the machine's screen, so a wrong one pairs nothing.
    let sealing_key = Some(request.sealing_key.as_str())
        .filter(|key| !key.is_empty() && key.len() <= MAX_IDENTITY_CHARS && *key != known.sealing_key);
    // Written only when it changes, which is when the Bridge Service is updated. One from before
    // versions says none, and is shown as not knowing rather than as the version it replaced.
    let version = Some(request.version.trim())
        .filter(|version| version.chars().count() <= MAX_IDENTITY_CHARS && *version != known.version);
    // Its operating system, the same way: one from before says none.
    let os = Some(request.os.trim()).filter(|os| os.chars().count() <= MAX_IDENTITY_CHARS && *os != known.os);
    // A code that is still being shown keeps the time it runs out.
    let pairing = match (&request.pairing_id, &known.pairing_id) {
        (Some(shown), Some(stored)) if shown == stored && known.pairing_expires.is_some() => None,
        (Some(shown), _) => Some((Some(shown), Some(at + PAIRING_SECONDS))),
        (None, Some(_)) => Some((None, None)),
        (None, None) => None,
    };
    // The machine's own lists are the truth about which Apps it accepts work from, and which
    // machines it takes posts from.
    if request.trusted_apps.len() + request.peers.len() > MAX_LINKS {
        return fail(StatusCode::BAD_REQUEST, "too many devices");
    }
    let trusted: HashSet<String> =
        request.trusted_apps.iter().chain(&request.peers).map(Uuid::to_string).filter(|peer| *peer != known.id).collect();
    let links = (links_of(&db, &known.id)? != trusted).then_some(trusted);

    let mut pairing_claims = Vec::new();
    let mut handed_over = Vec::new();
    {
        let mut statement = db.prepare_cached(
            "SELECT id, app_id, app_public_key, app_sealing_key, mac, device_name, account_email FROM pairing_claims
             WHERE machine_id = ?1 ORDER BY id",
        )?;
        let rows = statement.query_map([&known.id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
            ))
        })?;
        for row in rows {
            let (id, app_id, app_public_key, app_sealing_key, mac, device_name, account_email) = row?;
            if let Ok(app_id) = app_id.parse() {
                let identity = AppIdentity { device_name, account_email };
                pairing_claims.push(PairingClaim { app_id, app_public_key, app_sealing_key, identity, mac });
            }
            handed_over.push(id);
        }
    }
    let seen = Some(at).filter(|at| at - known.last_seen > SEEN_SAVED_SECONDS);

    if name.is_some() || sealing_key.is_some() || version.is_some() || os.is_some() || pairing.is_some() || links.is_some() || seen.is_some() || !handed_over.is_empty() {
        let tx = db.transaction()?;
        if let Some(name) = name {
            tx.execute("UPDATE machines SET name = ?1 WHERE id = ?2", params![name, known.id])?;
        }
        if let Some(sealing_key) = sealing_key {
            tx.execute("UPDATE machines SET sealing_key = ?1 WHERE id = ?2", params![sealing_key, known.id])?;
        }
        if let Some(version) = version {
            tx.execute("UPDATE machines SET version = ?1 WHERE id = ?2", params![version, known.id])?;
        }
        if let Some(os) = os {
            tx.execute("UPDATE machines SET os = ?1 WHERE id = ?2", params![os, known.id])?;
        }
        if let Some((pairing_id, expires)) = pairing {
            tx.execute(
                "UPDATE machines SET pairing_id = ?1, pairing_expires = ?2 WHERE id = ?3",
                params![pairing_id, expires, known.id],
            )?;
        }
        if let Some(trusted) = links {
            tx.execute("DELETE FROM links WHERE owner_id = ?1", [&known.id])?;
            for peer in trusted {
                tx.execute("INSERT INTO links (owner_id, peer_id) VALUES (?1, ?2)", params![known.id, peer])?;
            }
        }
        if let Some(at) = seen {
            tx.execute("UPDATE machines SET last_seen = ?1 WHERE id = ?2", params![at, known.id])?;
        }
        // A claim is handed to its machine once.
        for id in handed_over {
            tx.execute("DELETE FROM pairing_claims WHERE id = ?1", [id])?;
        }
        tx.commit()?;
    }
    Ok(Json(PollResponse { capabilities: vec![EPHEMERAL_CAPABILITY.into()], pairing_claims, version: unimatrix_version::version() }))
}

/// Pairs an App with the machine showing a long code, which a phone reads from its QR code. The
/// App proves it knows the code, which the machine checks, and checks the machine's keys against
/// the code itself, so the Task Hub only carries both.
pub(crate) async fn claim_pairing(
    State(hub): State<Hub>,
    Peer(peer): Peer,
    headers: HeaderMap,
    Json(request): Json<PairingClaimRequest>,
) -> ApiResult<Json<PairingClaimResponse>> {
    let ip = hub.client_key(peer, &headers);
    let at = now();
    if let Err(wait) = hub.claims_by_ip.take(ip, at) {
        return fail_after(StatusCode::TOO_MANY_REQUESTS, "too many pairing claims from this address. Try again in a few minutes.", wait);
    }
    let identity = &request.identity;
    let too_long = |text: &str| text.chars().count() > MAX_IDENTITY_CHARS;
    if too_long(&identity.device_name) || too_long(&identity.account_email) {
        return fail(StatusCode::BAD_REQUEST, "the device name is too long");
    }
    if too_long(&request.app_public_key) || too_long(&request.app_sealing_key) || too_long(&request.mac) {
        return fail(StatusCode::BAD_REQUEST, "that pairing request is not valid");
    }
    let db = hub.db.lock().expect("database lock");
    if app_caller(&db, &headers)? != request.app_id.to_string() {
        return fail(StatusCode::FORBIDDEN, "an App pairs only as itself");
    }
    let found: Option<(String, String, String, String, Option<i64>)> = db
        .query_row(
            "SELECT id, name, public_key, sealing_key, pairing_expires FROM machines WHERE pairing_id = ?1",
            [&request.pairing_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .optional()?;
    let Some((machine_id, machine_name, machine_public_key, machine_sealing_key, expires)) = found else {
        return fail(StatusCode::NOT_FOUND, "that code is not active. Create a new one in the Bridge Service, under Settings.");
    };
    if expires.unwrap_or(0) < at {
        return fail(StatusCode::GONE, "that code has expired. Create a new one in the Bridge Service, under Settings.");
    }
    let pending: i64 = db.query_row(
        "SELECT COUNT(*) FROM pairing_claims WHERE machine_id = ?1",
        [&machine_id],
        |row| row.get(0),
    )?;
    if pending >= MAX_PENDING_CLAIMS_PER_MACHINE {
        return fail_after(
            StatusCode::TOO_MANY_REQUESTS,
            "too many pairing requests are waiting for that machine. Try again shortly.",
            30,
        );
    }
    db.execute(
        "INSERT INTO pairing_claims (machine_id, app_id, app_public_key, app_sealing_key, mac, device_name, account_email)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            machine_id,
            request.app_id.to_string(),
            request.app_public_key,
            request.app_sealing_key,
            request.mac,
            identity.device_name,
            identity.account_email
        ],
    )?;
    Ok(Json(PairingClaimResponse {
        machine_id: machine_id.parse().map_err(|_| {
            tracing::error!("the stored id of machine {machine_id} is not valid");
            ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, SOMETHING_BROKE)
        })?,
        machine_name,
        machine_public_key,
        machine_sealing_key,
    }))
}

/// The Cards this Task Hub stored for a machine before Cards moved to the
/// machines. A machine collects them once. A Task Hub that never stored any
/// answers with nothing.
pub(crate) async fn legacy_cards(State(hub): State<Hub>, headers: HeaderMap) -> ApiResult<Json<serde_json::Value>> {
    let db = hub.db.lock().expect("database lock");
    let machine_id = machine_of(&db, &headers)?;
    let mut tables = serde_json::Map::new();
    let wanted = [
        ("cards", "SELECT * FROM cards WHERE machine_id = ?1"),
        ("messages", "SELECT * FROM messages WHERE card_id IN (SELECT id FROM cards WHERE machine_id = ?1) ORDER BY id"),
        ("instructions", "SELECT * FROM instructions WHERE machine_id = ?1 ORDER BY rowid"),
        ("project_briefings", "SELECT * FROM project_briefings WHERE card_id IN (SELECT id FROM cards WHERE machine_id = ?1)"),
        ("plan_ideas", "SELECT * FROM plan_ideas WHERE card_id IN (SELECT id FROM cards WHERE machine_id = ?1) ORDER BY position"),
    ];
    for (table, query) in wanted {
        let rows = if table_exists(&db, table)? { rows_as_json(&db, query, &machine_id)? } else { Vec::new() };
        tables.insert(table.to_string(), serde_json::Value::Array(rows));
    }
    Ok(Json(serde_json::Value::Object(tables)))
}

fn rows_as_json(db: &Connection, query: &str, machine_id: &str) -> rusqlite::Result<Vec<serde_json::Value>> {
    let mut statement = db.prepare(query)?;
    let names: Vec<String> = statement.column_names().map(str::to_string).collect();
    let rows = statement.query_map([machine_id], |row| {
        let mut object = serde_json::Map::new();
        for (index, name) in names.iter().enumerate() {
            let value = match row.get_ref(index)? {
                rusqlite::types::ValueRef::Null => serde_json::Value::Null,
                rusqlite::types::ValueRef::Integer(number) => number.into(),
                rusqlite::types::ValueRef::Real(number) => number.into(),
                rusqlite::types::ValueRef::Text(text) => String::from_utf8_lossy(text).into_owned().into(),
                rusqlite::types::ValueRef::Blob(_) => serde_json::Value::Null,
            };
            object.insert(name.clone(), value);
        }
        Ok(serde_json::Value::Object(object))
    })?;
    rows.collect()
}
