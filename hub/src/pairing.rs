//! Slots where two devices meet to pair with a short code (`unimatrix_protocol::pairing`).
//!
//! The App names the slot, the first characters of its code, and leaves its first message there.
//! The device the code is typed on joins the slot, and the two pass their messages through it.
//! The Task Hub never sees the rest of the code, and cannot read or forge what passes: one guess
//! of its own would fail its proof and burn the code at the App.
//!
//! What it does limit is strangers. A slot takes one joiner. It closes when either side says so,
//! which the App does after a wrong proof, and it runs out after five minutes. A device can open
//! and join only so many slots in a while, so nobody can sweep through them. All of this is kept
//! in memory: a slot is of no use after five minutes, nor after a restart.

use super::*;
use unimatrix_protocol::pairing::{is_slot, PairingHeard, PairingHear, PairingSay, CODE_SECS, MAX_MESSAGE_CHARS};

/// How many devices may join one slot. One: a code is a single try.
pub(crate) const PAIRING_TRIES: u32 = 1;
/// How many messages each side of a slot may leave. The exchange takes two each.
const MAX_SLOT_MESSAGES: usize = 4;
/// How many slots one device may open, and join, in `LIMIT_WINDOW_SECONDS`.
pub(crate) const MAX_OPENS: u32 = 20;
pub(crate) const MAX_JOINS: u32 = 10;
/// Per-address limits in `LIMIT_WINDOW_SECONDS` (IPv6 `/48` gets 4x).
pub(crate) const MAX_OPENS_PER_IP: u32 = 60;
pub(crate) const MAX_LIVE_SLOTS_PER_IP: usize = 20;
pub(crate) const MAX_LIVE_SLOTS_PER_V6_48: usize = 4 * MAX_LIVE_SLOTS_PER_IP;
pub(crate) const MAX_LIVE_SLOTS_HUB: usize = 4_000;
pub(crate) const MAX_JOINS_PER_IP: u32 = 40;
pub(crate) const MAX_MISSED_JOINS_PER_IP: u32 = 15;
const LIMIT_WINDOW_SECONDS: i64 = 10 * 60;

struct Slot {
    opener: String,
    opener_ip: IpKey,
    joiner: Option<String>,
    tries: u32,
    expires: i64,
    from_opener: Vec<String>,
    from_joiner: Vec<String>,
    closed: bool,
    changed: Arc<Notify>,
}

impl Slot {
    fn live(&self, at: i64) -> bool {
        !self.closed && at < self.expires
    }
}

pub(crate) struct Pairings {
    slots: Mutex<HashMap<String, Slot>>,
    /// Slots each device opened and tried to join lately: how many, and since when.
    opens: Mutex<HashMap<String, (u32, i64)>>,
    joins: Mutex<HashMap<String, (u32, i64)>>,
    opens_by_ip: RateLimit,
    joins_by_ip: RateLimit,
    missed_joins_by_ip: RateLimit,
    max_live_hub: usize,
}

impl Default for Pairings {
    fn default() -> Self {
        Self {
            slots: Mutex::default(),
            opens: Mutex::default(),
            joins: Mutex::default(),
            opens_by_ip: RateLimit::new(MAX_OPENS_PER_IP, LIMIT_WINDOW_SECONDS),
            joins_by_ip: RateLimit::new(MAX_JOINS_PER_IP, LIMIT_WINDOW_SECONDS),
            missed_joins_by_ip: RateLimit::new(MAX_MISSED_JOINS_PER_IP, LIMIT_WINDOW_SECONDS),
            max_live_hub: MAX_LIVE_SLOTS_HUB,
        }
    }
}

fn check_device(counts: &Mutex<HashMap<String, (u32, i64)>>, device: &str, most: u32, at: i64) -> Result<(), u64> {
    let counts = counts.lock().expect("pairing limits lock");
    if let Some(&(count, since)) = counts.get(device) {
        if at.saturating_sub(since) < LIMIT_WINDOW_SECONDS && count >= most {
            return Err((since + LIMIT_WINDOW_SECONDS - at).max(1) as u64);
        }
    }
    Ok(())
}

fn record_device(counts: &Mutex<HashMap<String, (u32, i64)>>, device: &str, at: i64) {
    let mut counts = counts.lock().expect("pairing limits lock");
    let entry = counts.entry(device.to_string()).or_insert((0, at));
    if at.saturating_sub(entry.1) >= LIMIT_WINDOW_SECONDS {
        *entry = (1, at);
    } else {
        entry.0 = entry.0.saturating_add(1);
    }
}

fn not_active() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "that code isn't active. Show a new one in the App.")
}

fn ended() -> ApiError {
    ApiError::new(StatusCode::GONE, "that code has been used or has run out. Show a new one in the App.")
}

fn checked(slot: &str, message: Option<&str>) -> ApiResult<()> {
    if !is_slot(slot) {
        return Err(not_active());
    }
    if message.is_some_and(|message| message.is_empty() || message.len() > MAX_MESSAGE_CHARS) {
        return fail(StatusCode::BAD_REQUEST, "that pairing message is not valid");
    }
    Ok(())
}

impl Pairings {
    fn open(&self, slot: &str, device: &str, ip: IpKey, message: String) -> ApiResult<i64> {
        let at = now();
        let mut slots = self.slots.lock().expect("slots lock");
        if slots.get(slot).is_some_and(|held| at < held.expires) {
            return fail(StatusCode::CONFLICT, "that slot is taken");
        }
        let prefix48 = ip.ipv6_prefix48();
        let (mut live_hub, mut live_ip, mut live_v6_48) = (0usize, 0usize, 0usize);
        let (mut soonest_hub, mut soonest_ip, mut soonest_v6_48) = (i64::MAX, i64::MAX, i64::MAX);
        for held in slots.values().filter(|held| held.live(at)) {
            live_hub += 1;
            soonest_hub = soonest_hub.min(held.expires);
            if held.opener_ip == ip {
                live_ip += 1;
                soonest_ip = soonest_ip.min(held.expires);
            }
            if let Some(p48) = prefix48 {
                if held.opener_ip.ipv6_prefix48() == Some(p48) {
                    live_v6_48 += 1;
                    soonest_v6_48 = soonest_v6_48.min(held.expires);
                }
            }
        }
        if live_hub >= self.max_live_hub {
            let wait = (soonest_hub.saturating_sub(at)).max(1) as u64;
            return fail_after(StatusCode::SERVICE_UNAVAILABLE, "too many active pairing codes right now. Try again shortly.", wait);
        }
        if live_ip >= MAX_LIVE_SLOTS_PER_IP {
            let wait = (soonest_ip.saturating_sub(at)).max(1) as u64;
            return fail_after(StatusCode::TOO_MANY_REQUESTS, "too many active pairing codes from this address. Try again in a few minutes.", wait);
        }
        if prefix48.is_some() && live_v6_48 >= MAX_LIVE_SLOTS_PER_V6_48 {
            let wait = (soonest_v6_48.saturating_sub(at)).max(1) as u64;
            return fail_after(StatusCode::TOO_MANY_REQUESTS, "too many active pairing codes from this network. Try again in a few minutes.", wait);
        }
        if let Err(wait) = self.opens_by_ip.check(ip, at) {
            return fail_after(StatusCode::TOO_MANY_REQUESTS, "too many pairing codes from this address lately. Try again in a few minutes.", wait);
        }
        if let Err(wait) = check_device(&self.opens, device, MAX_OPENS, at) {
            return fail_after(StatusCode::TOO_MANY_REQUESTS, "too many pairing codes lately. Try again in a few minutes.", wait);
        }
        self.opens_by_ip.record(ip, at);
        record_device(&self.opens, device, at);
        let expires = at + CODE_SECS;
        slots.insert(
            slot.to_string(),
            Slot {
                opener: device.to_string(),
                opener_ip: ip,
                joiner: None,
                tries: 0,
                expires,
                from_opener: vec![message],
                from_joiner: Vec::new(),
                closed: false,
                changed: Arc::default(),
            },
        );
        Ok(expires)
    }

    fn join(&self, slot: &str, device: &str, ip: IpKey) -> ApiResult<PairingHeard> {
        let at = now();
        if let Err(wait) = self.missed_joins_by_ip.check(ip, at) {
            return fail_after(StatusCode::TOO_MANY_REQUESTS, "too many wrong pairing codes from this address. Try again in a few minutes.", wait);
        }
        if let Err(wait) = self.joins_by_ip.check(ip, at) {
            return fail_after(StatusCode::TOO_MANY_REQUESTS, "too many pairing codes tried from this address lately. Try again in a few minutes.", wait);
        }
        if let Err(wait) = check_device(&self.joins, device, MAX_JOINS, at) {
            return fail_after(StatusCode::TOO_MANY_REQUESTS, "too many pairing codes tried lately. Try again in a few minutes.", wait);
        }
        self.joins_by_ip.record(ip, at);
        record_device(&self.joins, device, at);
        let mut slots = self.slots.lock().expect("slots lock");
        let Some(held) = slots.get_mut(slot) else {
            self.missed_joins_by_ip.record(ip, at);
            return Err(not_active());
        };
        if !held.live(at) {
            self.missed_joins_by_ip.record(ip, at);
            return Err(ended());
        }
        if held.opener == device {
            return fail(StatusCode::CONFLICT, "a device cannot pair with itself");
        }
        match &held.joiner {
            Some(joiner) if joiner == device => {}
            Some(_) => return fail(StatusCode::CONFLICT, "that code is already being used"),
            None if held.tries >= PAIRING_TRIES => {
                self.missed_joins_by_ip.record(ip, at);
                return Err(ended());
            }
            None => {
                held.tries += 1;
                held.joiner = Some(device.to_string());
            }
        }
        Ok(PairingHeard { messages: held.from_opener.clone(), closed: false })
    }

    fn say(&self, slot: &str, device: &str, message: String) -> ApiResult<()> {
        let mut slots = self.slots.lock().expect("slots lock");
        let held = slots.get_mut(slot).ok_or_else(not_active)?;
        if !held.live(now()) {
            return Err(ended());
        }
        let side = if held.opener == device {
            &mut held.from_opener
        } else if held.joiner.as_deref() == Some(device) {
            &mut held.from_joiner
        } else {
            return Err(not_active());
        };
        if side.len() >= MAX_SLOT_MESSAGES {
            return fail(StatusCode::TOO_MANY_REQUESTS, "too many pairing messages");
        }
        side.push(message);
        held.changed.notify_waiters();
        Ok(())
    }

    /// The other side's messages from `after` on, or a way to wait for one.
    fn heard(&self, slot: &str, device: &str, after: usize) -> ApiResult<(PairingHeard, Arc<Notify>)> {
        let slots = self.slots.lock().expect("slots lock");
        // Gone when tidied away after it closed or ran out.
        let Some(held) = slots.get(slot) else {
            return Ok((PairingHeard { messages: Vec::new(), closed: true }, Arc::default()));
        };
        let theirs = if held.opener == device {
            &held.from_joiner
        } else if held.joiner.as_deref() == Some(device) {
            &held.from_opener
        } else {
            return Err(not_active());
        };
        let messages = theirs.iter().skip(after).cloned().collect();
        Ok((PairingHeard { messages, closed: !held.live(now()) }, held.changed.clone()))
    }

    fn close(&self, slot: &str, device: &str) -> ApiResult<()> {
        let mut slots = self.slots.lock().expect("slots lock");
        let held = slots.get_mut(slot).ok_or_else(not_active)?;
        if held.opener != device && held.joiner.as_deref() != Some(device) {
            return Err(not_active());
        }
        held.closed = true;
        held.changed.notify_waiters();
        Ok(())
    }

    pub(crate) fn tidy(&self) {
        let at = now();
        self.slots.lock().expect("slots lock").retain(|_, held| at < held.expires);
        for counts in [&self.opens, &self.joins] {
            counts.lock().expect("pairing limits lock").retain(|_, (_, since)| at - *since < LIMIT_WINDOW_SECONDS);
        }
        self.opens_by_ip.tidy(at);
        self.joins_by_ip.tidy(at);
        self.missed_joins_by_ip.tidy(at);
    }

    /// Moves every slot's end `seconds` nearer, for tests.
    #[cfg(test)]
    pub(crate) fn age(&self, seconds: i64) {
        for held in self.slots.lock().unwrap().values_mut() {
            held.expires -= seconds;
        }
    }

    #[cfg(test)]
    pub(crate) fn with_max_live_hub(max_live_hub: usize) -> Self {
        Self { max_live_hub, ..Self::default() }
    }
}

fn device_calling(hub: &Hub, headers: &HeaderMap) -> ApiResult<String> {
    Ok(caller(&hub.db.lock().expect("database lock"), headers)?.id)
}

/// Opens a slot with the opener's first message. A slot that is taken is refused, and the App
/// makes another code.
pub(crate) async fn open_slot(
    State(hub): State<Hub>,
    Peer(peer): Peer,
    headers: HeaderMap,
    Path(slot): Path<String>,
    Json(request): Json<PairingSay>,
) -> ApiResult<Json<serde_json::Value>> {
    checked(&slot, Some(&request.message))?;
    let device = device_calling(&hub, &headers)?;
    let ip = hub.client_key(peer, &headers);
    let expires = hub.pairings.open(&slot, &device, ip, request.message)?;
    Ok(Json(serde_json::json!({ "expires_in": expires - now() })))
}

/// Joins a slot as the device the code was typed on, and gives the opener's messages so far.
pub(crate) async fn join_slot(
    State(hub): State<Hub>,
    Peer(peer): Peer,
    headers: HeaderMap,
    Path(slot): Path<String>,
) -> ApiResult<Json<PairingHeard>> {
    checked(&slot, None)?;
    let device = device_calling(&hub, &headers)?;
    let ip = hub.client_key(peer, &headers);
    Ok(Json(hub.pairings.join(&slot, &device, ip)?))
}

pub(crate) async fn say_in_slot(
    State(hub): State<Hub>,
    headers: HeaderMap,
    Path(slot): Path<String>,
    Json(request): Json<PairingSay>,
) -> ApiResult<Json<serde_json::Value>> {
    checked(&slot, Some(&request.message))?;
    let device = device_calling(&hub, &headers)?;
    hub.pairings.say(&slot, &device, request.message)?;
    Ok(Json(serde_json::json!({})))
}

/// The other side's messages. With `wait`, held open until there is one or the slot closes.
pub(crate) async fn hear_in_slot(
    State(hub): State<Hub>,
    headers: HeaderMap,
    Path(slot): Path<String>,
    Json(request): Json<PairingHear>,
) -> ApiResult<Json<PairingHeard>> {
    checked(&slot, None)?;
    let device = device_calling(&hub, &headers)?;
    let until = tokio::time::Instant::now() + Duration::from_secs(WAIT_SECONDS);
    loop {
        let (heard, changed) = hub.pairings.heard(&slot, &device, request.after)?;
        if !request.wait || !heard.messages.is_empty() || heard.closed {
            return Ok(Json(heard));
        }
        let notified = changed.notified();
        // Asked again, so nothing said between the look and the wait is missed.
        let (heard, _) = hub.pairings.heard(&slot, &device, request.after)?;
        if !heard.messages.is_empty() || heard.closed {
            return Ok(Json(heard));
        }
        if tokio::time::timeout_at(until, notified).await.is_err() {
            return Ok(Json(heard));
        }
    }
}

/// Closes a slot: the pairing is done, or the App burned the code after a wrong proof.
pub(crate) async fn close_slot(
    State(hub): State<Hub>,
    headers: HeaderMap,
    Path(slot): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    checked(&slot, None)?;
    let device = device_calling(&hub, &headers)?;
    hub.pairings.close(&slot, &device)?;
    Ok(Json(serde_json::json!({})))
}
