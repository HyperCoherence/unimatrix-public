//! The Task Hub: the place on the internet that a user's Apps and machines can
//! both reach.
//!
//! It is a relay. It knows devices, each registered with its own key, which
//! devices each one paired with, and how to pass a sealed message from one to
//! another. It has no accounts: no names, emails or passwords. It holds nothing
//! about anyone's work: the messages are encrypted between the devices, and it
//! cannot read, change or create one.
//!
//! Every device holds a call open here, so what it does for each of them has
//! to be cheap. Passing a message on and noting that a machine is here happen
//! in memory. The database is written when a device or what it trusts changes.

mod db;
mod devices;
mod ephemeral;
mod limits;
mod machines;
mod mail;
mod pairing;
mod push;
mod relay;
#[cfg(test)]
mod tests;

pub use limits::TrustedProxies;
pub use push::Push;

use axum::{
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{header::{AUTHORIZATION, RETRY_AFTER}, HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{any, get, post, put},
    Json, Router,
};
use rand::RngCore;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    sync::{
        atomic::{AtomicI64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Notify;
use unimatrix_protocol::{
    cut, verify_registration, AppIdentity, AppMachines, AppRegisterRequest, EphemeralSent, PairingClaim, PairingClaimRequest,
    PairingClaimResponse, PollRequest, PollResponse, RegisterRequest, RegisterResponse, RelayBatch, RelayItem, RelayReceive,
    RelaySend, Sealed, EPHEMERAL_CAPABILITY, MAX_EPHEMERAL_BYTES,
};
use uuid::Uuid;

use db::*;
use devices::*;
use ephemeral::*;
use limits::*;
use machines::*;
use mail::*;
use pairing::*;
use push::*;
use relay::*;

const PAIRING_SECONDS: i64 = 600;
/// A machine silent for this long is shown as off.
const OFFLINE_AFTER_SECONDS: i64 = 45;
/// When a machine was last here is kept in memory, and written to the database
/// this often, so it is roughly known after a restart too.
const SEEN_SAVED_SECONDS: i64 = 15 * 60;
const MAX_IDENTITY_CHARS: usize = 255;
/// How many devices one device may name as those it takes messages from.
const MAX_LINKS: usize = 1000;
/// How long a device's call is held open while there is nothing for it.
const WAIT_SECONDS: u64 = 25;
/// How long a sealed message waits for its receiver. Both sides are waiting on
/// each other while they talk, so a message nobody collected soon is of no use.
const RELAY_SECONDS: i64 = 10 * 60;
const MAX_RELAY_BYTES: usize = 8 * 1024 * 1024;
/// How many messages may wait for one device, and how much they may take up.
const MAX_WAITING_MESSAGES: usize = 500;
const MAX_WAITING_BYTES: usize = 2 * MAX_RELAY_BYTES;
/// How many are handed over in one call.
const MAX_BATCH: usize = 50;
/// How much memory all waiting messages together may take up, unless the Task
/// Hub is started with another figure.
pub const RELAY_ROOM_BYTES: usize = 256 * 1024 * 1024;
const TIDY_EVERY: Duration = Duration::from_secs(60);
const PRUNE_EVERY_SECONDS: i64 = 3600;
const REGISTRATION_WINDOW_SECONDS: i64 = 3600;
const MAX_REGISTRATIONS_PER_IP: u32 = 60;
const MAX_NEW_DEVICES_HUB: u32 = 5_000;
const CLAIM_WINDOW_SECONDS: i64 = 10 * 60;
const MAX_CLAIMS_PER_IP: u32 = 40;
const MAX_ALERTS_PER_IP: u32 = 300;
const MAX_ALERTS_HUB: u32 = 3_000;
const CONTROL_BODY_LIMIT: usize = 128 * 1024;

#[derive(Clone)]
pub struct Hub {
    db: Arc<Mutex<Connection>>,
    /// Sealed messages on their way, and the calls held open for them.
    mail: Arc<Mail>,
    slots: Arc<Slots>,
    /// When each machine was last here.
    seen: Arc<Mutex<HashMap<String, i64>>>,
    /// The slots devices meet in to pair with a short code.
    pairings: Arc<Pairings>,
    /// The phone vendors' push services, which wake an App when a Card needs its user.
    push: Arc<Push>,
    /// Alerts per App: how many, and when the first one was.
    alerts_sent: Arc<Mutex<HashMap<String, (u32, i64)>>>,
    /// Reverse proxies whose `X-Forwarded-For` header is trusted.
    trusted_proxies: Arc<TrustedProxies>,
    /// Per-address (and IPv6 `/48`) registration rate limit.
    registrations: Arc<RateLimit>,
    /// Hub-wide new-device registration rate limit.
    new_devices: Arc<GlobalLimit>,
    /// Per-address (and IPv6 `/48`) QR pairing claim rate limit.
    claims_by_ip: Arc<RateLimit>,
    /// Per-address (and IPv6 `/48`) alert rate limit.
    alerts_by_ip: Arc<RateLimit>,
    /// Hub-wide alert rate limit.
    alerts_global: Arc<GlobalLimit>,
    /// Timestamp of the last database pruning pass.
    last_pruned: Arc<AtomicI64>,
}

impl Hub {
    pub fn open(path: &str) -> anyhow::Result<Self> {
        Self::with_room(path, RELAY_ROOM_BYTES)
    }

    /// Opens a Task Hub whose waiting messages may take up `room` bytes of memory.
    pub fn with_room(path: &str, room: usize) -> anyhow::Result<Self> {
        Ok(Self {
            db: Arc::new(Mutex::new(open_database(path)?)),
            mail: Arc::new(Mail::new(room)),
            slots: Arc::default(),
            seen: Arc::default(),
            pairings: Arc::default(),
            push: Arc::new(Push::none()),
            alerts_sent: Arc::default(),
            trusted_proxies: Arc::new(TrustedProxies::empty()),
            registrations: Arc::new(RateLimit::new(MAX_REGISTRATIONS_PER_IP, REGISTRATION_WINDOW_SECONDS)),
            new_devices: Arc::new(GlobalLimit::new(MAX_NEW_DEVICES_HUB, REGISTRATION_WINDOW_SECONDS)),
            claims_by_ip: Arc::new(RateLimit::new(MAX_CLAIMS_PER_IP, CLAIM_WINDOW_SECONDS)),
            alerts_by_ip: Arc::new(RateLimit::new(MAX_ALERTS_PER_IP, ALERT_WINDOW_SECONDS)),
            alerts_global: Arc::new(GlobalLimit::new(MAX_ALERTS_HUB, ALERT_WINDOW_SECONDS)),
            last_pruned: Arc::new(AtomicI64::new(0)),
        })
    }

    /// Lets the Task Hub wake phones through `push`.
    pub fn with_push(mut self, push: Push) -> Self {
        self.push = Arc::new(push);
        self
    }

    /// Configures reverse proxies whose `X-Forwarded-For` header is trusted.
    pub fn with_trusted_proxies(mut self, proxies: TrustedProxies) -> Self {
        self.trusted_proxies = Arc::new(proxies);
        self
    }

    fn heard_from(&self, machine: &str) {
        let mut seen = self.seen.lock().expect("seen lock");
        match seen.get_mut(machine) {
            Some(at) => *at = now(),
            None => {
                seen.insert(machine.to_string(), now());
            }
        }
    }

    /// When a machine was last here: what is remembered, or else what was last written down.
    fn last_seen(&self, machine: &str, written: i64) -> i64 {
        self.seen.lock().expect("seen lock").get(machine).copied().unwrap_or(written).max(written)
    }

    /// Drops what is no longer needed: messages nobody collected, the places of
    /// devices that have gone, pairing slots that ran out, expired rate-limit
    /// entries, and machines not heard from in a while, whose last time is in
    /// the database.
    fn tidy(&self) {
        let at = now();
        self.mail.tidy();
        self.slots.tidy();
        self.pairings.tidy();
        self.seen.lock().expect("seen lock").retain(|_, seen_at| at - *seen_at < 2 * SEEN_SAVED_SECONDS);
        self.alerts_sent.lock().expect("alerts lock").retain(|_, (_, since)| at - *since < 3600);
        self.registrations.tidy(at);
        self.claims_by_ip.tidy(at);
        self.alerts_by_ip.tidy(at);
        let last = self.last_pruned.load(Ordering::Relaxed);
        if at - last >= PRUNE_EVERY_SECONDS
            && self.last_pruned.compare_exchange(last, at, Ordering::Relaxed, Ordering::Relaxed).is_ok()
        {
            let mut db = self.db.lock().expect("database lock");
            if let Err(error) = prune_unpaired(&mut db, at) {
                tracing::error!("pruning unpaired devices failed: {error}");
            }
        }
    }
}

#[derive(Debug)]
pub(crate) struct ApiError(pub(crate) StatusCode, pub(crate) String, pub(crate) Option<u64>);

impl ApiError {
    pub(crate) fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self(status, message.into(), None)
    }

    pub(crate) fn retry_after(status: StatusCode, message: impl Into<String>, seconds: u64) -> Self {
        Self(status, message.into(), Some(seconds.max(1)))
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = (self.0, Json(serde_json::json!({ "error": self.1 }))).into_response();
        if let Some(seconds) = self.2 {
            if matches!(self.0, StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE) {
                if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
                    response.headers_mut().insert(RETRY_AFTER, value);
                }
            }
        }
        response
    }
}

/// What a user is told when something breaks inside the Task Hub. The cause goes to its log.
const SOMETHING_BROKE: &str = "something went wrong on the Task Hub. Try again in a moment.";

impl From<rusqlite::Error> for ApiError {
    fn from(error: rusqlite::Error) -> Self {
        tracing::error!("database error: {error}");
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, SOMETHING_BROKE)
    }
}

type ApiResult<T> = Result<T, ApiError>;

fn fail<T>(status: StatusCode, message: &str) -> ApiResult<T> {
    Err(ApiError::new(status, message))
}

fn fail_after<T>(status: StatusCode, message: &str, seconds: u64) -> ApiResult<T> {
    Err(ApiError::retry_after(status, message, seconds))
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

fn new_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn bearer(headers: &HeaderMap) -> ApiResult<&str> {
    headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "register first"))
}

async fn timeout_request(request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let limit = if path == "/v1/relay/send" {
        Duration::from_secs(180)
    } else if path == "/v1/relay/receive" || (path.starts_with("/v1/pairing/") && path.ends_with("/hear")) {
        Duration::from_secs(45)
    } else {
        Duration::from_secs(15)
    };
    match tokio::time::timeout(limit, next.run(request)).await {
        Ok(response) => response,
        Err(_) => ApiError::new(StatusCode::REQUEST_TIMEOUT, "request timed out").into_response(),
    }
}

/// Every route the Task Hub answers.
pub fn router(hub: Hub) -> Router {
    Router::new()
        .route("/health", get(|| async { "ok" }))
        // Which Task Hub this is, for the App and the Bridge Service to show. Asks for no token.
        .route("/v1/version", get(|| async { Json(serde_json::json!({ "capabilities": [EPHEMERAL_CAPABILITY], "version": unimatrix_version::version() })) }))
        // What an App from before called for its account. There are none any more.
        .route("/v1/auth/{*rest}", any(no_accounts))
        .route("/v1/me", any(no_accounts))
        .route("/v1/me/{*rest}", any(no_accounts))
        .route("/v1/machine/register", post(register_machine))
        .route("/v1/machine/poll", post(poll))
        .route("/v1/machine/legacy", get(legacy_cards))
        .route("/v1/app/register", post(register_app))
        .route("/v1/app/machines", put(set_app_machines))
        .route("/v1/machines", get(list_machines))
        .route("/v1/pairing/claim", post(claim_pairing))
        .route("/v1/pairing/{slot}", put(open_slot).post(say_in_slot).delete(close_slot))
        .route("/v1/pairing/{slot}/join", post(join_slot))
        .route("/v1/pairing/{slot}/hear", post(hear_in_slot))
        .route("/v1/relay/ephemeral", post(relay_ephemeral).layer(DefaultBodyLimit::max(MAX_EPHEMERAL_BYTES + 4096)))
        .route("/v1/relay/send", post(relay_send).layer(DefaultBodyLimit::max(MAX_RELAY_BYTES + 4096)))
        .route("/v1/relay/receive", post(relay_receive))
        .route("/v1/push", put(register_push).delete(forget_push))
        .with_state(hub)
        .layer(DefaultBodyLimit::max(CONTROL_BODY_LIMIT))
        .layer(middleware::from_fn(timeout_request))
}

/// Serves the Task Hub on a listener that is already bound.
pub async fn serve(listener: tokio::net::TcpListener, hub: Hub) -> std::io::Result<()> {
    keep_tidy(&hub);
    axum::serve(listener, router(hub).into_make_service_with_connect_info::<SocketAddr>()).await
}

/// Tidies the Task Hub every so often for as long as the program runs. `serve`
/// does this itself, so call it only when serving `router` some other way.
pub fn keep_tidy(hub: &Hub) {
    tracing::info!("Task Hub starting");
    let tidying = hub.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(TIDY_EVERY).await;
            tidying.tidy();
        }
    });
}
