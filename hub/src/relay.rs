//! The relay: sealed messages between Apps and machines that paired.
//!
//! The Task Hub sees who a message is from and who it is for, and nothing of
//! what is in it. It passes one only between two devices that name each other:
//! a machine names the Apps it trusts and the machines of its rooms, an App the
//! machines it paired with. Two machines both paired with one App pass each other
//! posts as well. So nobody can leave a message for a device that never paired
//! with them. Then it waits in memory until its receiver collects it.

use super::*;

/// What a device is told when it sends to one it has not paired with. It must not read as a Task
/// Hub from before rooms, which said "that App is not on this machine's account" to a machine
/// writing to another, and which a Bridge Service tells apart by those words.
pub(crate) const NOT_PAIRED: &str = "that device has not paired with this one";
pub(crate) const MAX_RECEIVED_CONFIRMATIONS: usize = 1_000;

/// Takes a sealed message for a device the sender paired with.
pub(crate) async fn relay_send(
    State(hub): State<Hub>,
    Peer(peer): Peer,
    headers: HeaderMap,
    Json(request): Json<RelaySend>,
) -> ApiResult<Json<serde_json::Value>> {
    let ip = hub.client_key(peer, &headers);
    let message = request.message;
    if size_of(&message) > MAX_RELAY_BYTES {
        return fail(StatusCode::PAYLOAD_TOO_LARGE, "that message is too large");
    }
    let (from, to) = (message.from.to_string(), message.to.to_string());
    {
        let db = hub.db.lock().expect("database lock");
        let sender = caller(&db, &headers)?;
        if sender.id != from {
            return fail(StatusCode::FORBIDDEN, "a device can only send as itself");
        }
        // An alert wakes a phone, so only a machine raises one, and only for an App.
        if message.alert && sender.kind != Kind::Machine {
            return fail(StatusCode::BAD_REQUEST, "only a machine sends alerts");
        }
        let to_machine = || row(&db, "SELECT 1 FROM machines WHERE id = ?1", [&to], |_| Ok(())).map(|found| found.is_some());
        let together = sender.kind == Kind::Machine && !message.alert && to_machine()? && share_an_app(&db, &from, &to)?;
        if !together && !paired(&db, &from, &to)? {
            return fail(StatusCode::NOT_FOUND, NOT_PAIRED);
        }
        if message.alert && row(&db, "SELECT 1 FROM apps WHERE id = ?1", [&to], |_| Ok(()))?.is_none() {
            return fail(StatusCode::NOT_FOUND, NOT_PAIRED);
        }
    }
    // An alert goes to the App's phone, now or not at all. It is not kept for the App.
    if message.alert {
        let at = now();
        if let Err(wait) = hub.alerts_by_ip.check(ip, at) {
            return fail_after(StatusCode::TOO_MANY_REQUESTS, "too many alerts from this address. Try again in a few minutes.", wait);
        }
        if let Err(wait) = hub.alerts_global.check(at) {
            return fail_after(StatusCode::TOO_MANY_REQUESTS, "too many alerts on the Task Hub right now. Try again shortly.", wait);
        }
        hub.alerts_by_ip.record(ip, at);
        hub.alerts_global.record(at);
        hub.wake(&to, message);
        return Ok(Json(serde_json::json!({})));
    }
    match hub.mail.post(message, ip) {
        Ok(()) => Ok(Json(serde_json::json!({}))),
        Err(Full::Device) => fail_after(
            StatusCode::TOO_MANY_REQUESTS,
            "too many messages are waiting for that device. Check that it is on, and that its Bridge Service or App is running.",
            5,
        ),
        Err(Full::Sender) => fail_after(
            StatusCode::TOO_MANY_REQUESTS,
            "this device has too many uncollected messages waiting on the Task Hub. Try again shortly.",
            5,
        ),
        Err(Full::Address) => fail_after(
            StatusCode::TOO_MANY_REQUESTS,
            "too many uncollected messages are waiting from this network. Try again shortly.",
            5,
        ),
        Err(Full::Hub) => fail_after(
            StatusCode::SERVICE_UNAVAILABLE,
            "the Task Hub is carrying too much just now. Try again shortly.",
            5,
        ),
    }
}

/// Hands a device the sealed messages waiting for it. A message stays until
/// the device says, in its next call, that it arrived. With `wait`, the call is
/// held open until there is something to hand over.
pub(crate) async fn relay_receive(
    State(hub): State<Hub>,
    headers: HeaderMap,
    Json(request): Json<RelayReceive>,
) -> ApiResult<Json<RelayBatch>> {
    if request.received.len() > MAX_RECEIVED_CONFIRMATIONS {
        return fail(StatusCode::BAD_REQUEST, "too many confirmed message IDs");
    }
    let device = {
        let db = hub.db.lock().expect("database lock");
        let device = caller(&db, &headers)?;
        // An App names itself, as it did when it called for an account. It can only be itself.
        if request.device.is_some_and(|named| named.to_string() != device.id) {
            return fail(StatusCode::FORBIDDEN, "a device collects only its own messages");
        }
        // A machine holding a call open is a machine that is here.
        if device.kind == Kind::Machine {
            hub.heard_from(&device.id);
        }
        device.id
    };
    if !request.ephemeral {
        let messages = hub.mail.collect(&device, &request.received, request.wait).await;
        return Ok(Json(RelayBatch { messages, ephemeral: vec![] }));
    }
    let listening = hub.slots.listen(&device);
    let arrived = hub.mail.confirm(&device, &request.received);
    let mail = arrived.notified();
    let live = listening.2.notified();
    tokio::pin!(mail, live);
    mail.as_mut().enable();
    live.as_mut().enable();
    let collect = || RelayBatch { messages: hub.mail.look(&device), ephemeral: hub.slots.take(&device) };
    let batch = collect();
    if !request.wait || !batch.messages.is_empty() || !batch.ephemeral.is_empty() {
        return Ok(Json(batch));
    }
    tokio::select! {
        _ = mail => {},
        _ = live => {},
        _ = tokio::time::sleep(Duration::from_secs(WAIT_SECONDS)) => {},
    }
    Ok(Json(collect()))
}

pub(crate) async fn relay_ephemeral(
    State(hub): State<Hub>,
    Peer(peer): Peer,
    headers: HeaderMap,
    Json(request): Json<RelaySend>,
) -> ApiResult<Json<EphemeralSent>> {
    let ip = hub.client_key(peer, &headers);
    let message = request.message;
    let (from, to) = (message.from.to_string(), message.to.to_string());
    {
        let db = hub.db.lock().expect("database lock");
        let sender = caller(&db, &headers)?;
        if sender.id != from { return fail(StatusCode::FORBIDDEN, "a device can only send as itself"); }
        if sender.kind != Kind::Machine || message.alert {
            return fail(StatusCode::BAD_REQUEST, "only machines send live updates without alerts");
        }
        if !paired(&db, &from, &to)? || row(&db, "SELECT 1 FROM apps WHERE id = ?1", [&to], |_| Ok(()))?.is_none() {
            return fail(StatusCode::NOT_FOUND, NOT_PAIRED);
        }
    }
    if size_of(&message) > MAX_EPHEMERAL_BYTES {
        return fail(StatusCode::PAYLOAD_TOO_LARGE, "that update is too large");
    }
    match hub.slots.post(message, ip) {
        Ok(kept) => Ok(Json(EphemeralSent { kept })),
        Err(Full::Device | Full::Sender | Full::Address) => fail_after(StatusCode::TOO_MANY_REQUESTS, "too many live updates", 1),
        Err(Full::Hub) => fail_after(StatusCode::SERVICE_UNAVAILABLE, "no room for live updates", 1),
    }
}
