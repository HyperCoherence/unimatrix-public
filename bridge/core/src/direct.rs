//! The direct way in, beside the Task Hub. An App on this computer or on the
//! same network hands this machine its sealed messages here and gets the
//! answer back in the same call. They are the same sealed messages that go
//! through the Task Hub, checked the same way, so this way is trusted no more.
//! See `unimatrix_protocol::direct`.
//!
//! With the local network switched off, the way in listens on this computer
//! only, the machine is not announced, and a connection from anywhere else
//! that is still open is refused.

use crate::engine::Engine;
use anyhow::{anyhow, Context, Result};
use axum::{
    body::Bytes,
    extract::{ConnectInfo, DefaultBodyLimit, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use mdns_sd::{IfKind, ServiceDaemon, ServiceInfo};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    time::Duration,
};
use unimatrix_protocol::{
    direct::{self, DirectPort},
    pairing::{DirectPairing, PairingSay},
    PairingClaimRequest, Sealed,
};

/// How long an App waiting for a change is held before it is told nothing changed.
const CHANGES_WAIT: Duration = Duration::from_secs(25);
/// As much as the Task Hub carries in one message.
const MAX_BYTES: usize = 8 * 1024 * 1024 + 4096;

pub struct DirectOptions {
    /// The port to listen on. Any free one when 0.
    pub port: u16,
    /// Whether Apps on the network may reach this machine, unless the user has
    /// switched the local network off. Without it, only Apps on this computer can.
    pub network: bool,
    /// Where to tell Apps on this computer the port. `None` tells none.
    pub discovery_dir: Option<PathBuf>,
}

impl Default for DirectOptions {
    fn default() -> Self {
        Self { port: 0, network: true, discovery_dir: direct::discovery_dir() }
    }
}

/// The way in while it is open. Dropping it closes it and withdraws the announcement.
struct Opened {
    port: u16,
    server: tokio::task::JoinHandle<()>,
    announcer: Option<Announcer>,
}

struct Announcer {
    daemon: ServiceDaemon,
    name: String,
}

impl Drop for Opened {
    fn drop(&mut self) {
        self.server.abort();
        if let Some(announcer) = self.announcer.take() {
            // Says goodbye on the network, so Apps forget this address at once.
            let _ = announcer.daemon.unregister(&announcer.name);
            let _ = announcer.daemon.shutdown();
        }
    }
}

impl Engine {
    /// Opens the direct way in, for as long as the program runs, and returns
    /// its port. It opens again whenever the local network is switched on or off.
    pub async fn serve_directly(&self, options: DirectOptions) -> Result<u16> {
        let first = self.open_directly(&options, options.port).await?;
        let port = first.port;
        let engine = self.clone();
        tokio::spawn(async move {
            let mut opened = Some(first);
            loop {
                engine.direct_changed.notified().await;
                let port = opened.as_ref().map_or(0, |opened| opened.port);
                if let Some(mut closing) = opened.take() {
                    // Wait until the old one has let go of the port, so the new one can keep it.
                    closing.server.abort();
                    let _ = (&mut closing.server).await;
                }
                opened = match engine.open_directly(&options, port).await {
                    Ok(reopened) => Some(reopened),
                    Err(error) => {
                        tracing::error!("the direct way in could not open again: {error:#}");
                        None
                    }
                };
            }
        });
        Ok(port)
    }

    async fn open_directly(&self, options: &DirectOptions, port: u16) -> Result<Opened> {
        let network = options.network && self.uses_local_network();
        let ip = if network { IpAddr::V4(Ipv4Addr::UNSPECIFIED) } else { IpAddr::V4(Ipv4Addr::LOCALHOST) };
        let listener = match tokio::net::TcpListener::bind((ip, port)).await {
            Ok(listener) => listener,
            // Still held by a connection to the old way in. Any port will do, as Apps look it up.
            Err(_) if port != 0 => tokio::net::TcpListener::bind((ip, 0)).await.context("opening the direct way in")?,
            Err(error) => return Err(error).context("opening the direct way in"),
        };
        let port = listener.local_addr()?.port();
        let here = DirectPort { machine_id: self.machine_id(), port, keys: self.keys(), capabilities: vec![unimatrix_protocol::rooms::CAPABILITY.to_string(), direct::ACTIVITY_CAPABILITY.to_string()] };
        // Other machines of this machine's rooms are looked for where Apps look for this one.
        self.rooms_find_peers(options.discovery_dir.clone(), network);
        if let Some(dir) = &options.discovery_dir {
            if let Err(error) = write_discovery_file(dir, &here) {
                tracing::warn!("Apps on this computer cannot find the direct way in: {error:#}");
            }
        }
        let announcer = match network.then(|| announce(port)) {
            Some(Err(error)) => {
                tracing::warn!("Apps on the network cannot find the direct way in: {error:#}");
                None
            }
            Some(Ok(announcer)) => Some(announcer),
            None => None,
        };
        let routes = Router::new()
            .route(direct::PATH, get(which).post(take))
            .route(direct::PAIR, post(pair))
            .route(direct::CODE_PAIR, post(pair_by_code))
            .layer(DefaultBodyLimit::max(MAX_BYTES))
            .with_state((self.clone(), here));
        let server = tokio::spawn(async move {
            let service = routes.into_make_service_with_connect_info::<SocketAddr>();
            if let Err(error) = axum::serve(listener, service).await {
                tracing::error!("the direct way in closed: {error:#}");
            }
        });
        tracing::info!(port, network, "direct way in open");
        Ok(Opened { port, server, announcer })
    }

    /// Whether a connection from this address may use the direct way in now.
    /// One from the network may not once the local network is switched off,
    /// even if it was opened before.
    fn lets_in(&self, peer: SocketAddr) -> bool {
        peer.ip().is_loopback() || self.uses_local_network()
    }
}

type Here = State<(Engine, DirectPort)>;

/// Says which machine listens here, so an App can tell its addresses apart.
async fn which(State((engine, here)): Here, ConnectInfo(peer): ConnectInfo<SocketAddr>) -> Response {
    if !engine.lets_in(peer) {
        return StatusCode::FORBIDDEN.into_response();
    }
    Json(here).into_response()
}

/// Opens a sealed message and answers it, sealed for the App that wrote it.
/// A message this machine will not act on is refused before anything is done,
/// so the App may send it again another way.
async fn take(State((engine, _)): Here, ConnectInfo(peer): ConnectInfo<SocketAddr>, body: Bytes) -> Response {
    if !engine.lets_in(peer) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(message) = serde_json::from_slice::<Sealed>(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    // Not from an App: another machine, with a post of a room they share. Its confirmation goes back
    // in the same call.
    if engine.store.trusted_app(message.from).ok().flatten().is_none() {
        return match engine.take_from_machine(&message) {
            Ok(Some((machine, answer))) => match engine.machine_keys(machine).map(|keys| engine.seal_for_machine(machine, &keys, &answer)) {
                Some(Ok(sealed)) => Json(sealed).into_response(),
                _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
            },
            Ok(None) => StatusCode::NO_CONTENT.into_response(),
            Err(crate::engine::rooms::Refused::Room(why)) => (StatusCode::CONFLICT, Json(serde_json::json!({ "error": why }))).into_response(),
            // Such as an App that lost the ID this machine paired with: it is told so, rather than
            // seeing this machine as off.
            Err(crate::engine::rooms::Refused::Unopened(_)) => {
                (StatusCode::FORBIDDEN, Json(serde_json::json!({ "error": unimatrix_protocol::NOT_PAIRED_WITH_APP }))).into_response()
            }
        };
    }
    let Some((app, asked)) = engine.open_request(&message) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let answer = if asked.path == direct::CHANGES {
        engine.wait_for_change(&asked, CHANGES_WAIT).await
    } else if asked.method == "GET" && asked.path == direct::WATCH_ACTIVITY {
        let answer = engine.watch_activity(asked, CHANGES_WAIT).await;
        if !engine.lets_in(peer) {
            return StatusCode::FORBIDDEN.into_response();
        }
        answer
    } else {
        engine.respond(asked).await
    };
    match engine.seal_for(&app, &answer) {
        Ok(sealed) => Json(sealed).into_response(),
        Err(error) => {
            tracing::warn!("could not answer an App directly: {error:#}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// Pairs an App that has the code on this machine's screen.
async fn pair(State((engine, _)): Here, ConnectInfo(peer): ConnectInfo<SocketAddr>, body: Bytes) -> Response {
    if !engine.lets_in(peer) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(request) = serde_json::from_slice::<PairingClaimRequest>(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match engine.claim_directly(request) {
        Ok(reply) => Json(reply).into_response(),
        Err(error) => {
            tracing::warn!("rejected a pairing claim made directly: {error:#}");
            engine.note_pairing_refused(&error);
            (StatusCode::NOT_FOUND, Json(serde_json::json!({ "error": format!("{error:#}") }))).into_response()
        }
    }
}

/// Takes an App's message for the short code typed on this machine, when the App comes directly
/// rather than through the Task Hub, and answers with this machine's next one.
async fn pair_by_code(State((engine, _)): Here, ConnectInfo(peer): ConnectInfo<SocketAddr>, body: Bytes) -> Response {
    if !engine.lets_in(peer) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(request) = serde_json::from_slice::<DirectPairing>(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match engine.pair_directly(request) {
        Ok(message) => Json(PairingSay { message }).into_response(),
        Err((status, reason)) => {
            let status = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST);
            (status, Json(serde_json::json!({ "error": reason }))).into_response()
        }
    }
}

fn write_discovery_file(dir: &Path, here: &DirectPort) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let path = direct::discovery_file(dir, here.machine_id);
    std::fs::write(&path, serde_json::to_string(here)?).with_context(|| format!("writing {}", path.display()))
}

/// Announces the way in on the network under a name made up for this time,
/// so nothing in it names the machine or its owner, or stays the same from
/// one network to the next. Apps ask the address which machine it is.
fn announce(port: u16) -> Result<Announcer> {
    let daemon = ServiceDaemon::new().map_err(|error| anyhow!("mDNS could not start: {error}"))?;
    // An App on a phone reaches a computer by IPv4, and loopback is for this computer's file.
    let _ = daemon.disable_interface(IfKind::IPv6);
    let _ = daemon.disable_interface(IfKind::LoopbackV4);
    let instance = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
    let host = format!("unimatrix-{instance}.local.");
    let info = ServiceInfo::new(direct::SERVICE_TYPE, &instance, &host, (), port, None::<std::collections::HashMap<String, String>>)
        .map_err(|error| anyhow!("the mDNS announcement is not valid: {error}"))?
        .enable_addr_auto();
    let name = info.get_fullname().to_string();
    daemon.register(info).map_err(|error| anyhow!("mDNS could not announce this machine: {error}"))?;
    Ok(Announcer { daemon, name })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_the_local_network_off_only_this_computer_is_let_in() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path()).unwrap();
        let (here, there): (SocketAddr, SocketAddr) = ("127.0.0.1:5000".parse().unwrap(), "192.168.1.20:5000".parse().unwrap());
        assert!(engine.lets_in(here) && engine.lets_in(there));
        engine.set_local_network(false).unwrap();
        assert!(engine.lets_in(here));
        assert!(!engine.lets_in(there));
        assert!(!engine.status().local_network);
    }

    /// Anyone on the network can seal a message for this machine, so what a stranger sent is refused before
    /// its free-form JSON is read. serde_json before 1.0.157 starts counting the depth again at every such
    /// `RawValue`, and ten of them overflowed the stack, which ended the program.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_strangers_deeply_nested_message_is_refused_and_the_way_in_stays_open() {
        let (data, found) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let engine = Engine::open(data.path()).unwrap();
        let options = DirectOptions { port: 0, network: false, discovery_dir: Some(found.path().to_path_buf()) };
        let port = engine.serve_directly(options).await.unwrap();
        let address = format!("http://127.0.0.1:{port}{}", direct::PATH);

        let mut nested = "0".to_string();
        for _ in 0..10 {
            let inner = serde_json::to_string(&nested).unwrap();
            nested = format!("{}{{\"$serde_json::private::RawValue\":{inner}}}{}", "[".repeat(120), "]".repeat(120));
        }
        let stranger = uuid::Uuid::new_v4();
        let body = format!(r#"{{"kind":"request","id":"{stranger}","method":"GET","path":"/v1/cards","body":{nested}}}"#);
        let key = unimatrix_protocol::generate_key();
        let sealed = unimatrix_protocol::seal::seal(stranger, &key, engine.machine_id(), &engine.keys().sealing, 1, body.as_bytes()).unwrap();

        let client = reqwest::Client::new();
        let refused = client.post(&address).json(&sealed).send().await.unwrap();
        assert_eq!(refused.status().as_u16(), 403);
        let here: DirectPort = client.get(&address).send().await.unwrap().json().await.unwrap();
        assert_eq!(here.machine_id, engine.machine_id());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_way_in_opens_again_when_the_local_network_is_switched() {
        let (data, found) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let engine = Engine::open(data.path()).unwrap();
        let options = DirectOptions { port: 0, network: false, discovery_dir: Some(found.path().to_path_buf()) };
        engine.serve_directly(options).await.unwrap();
        let answers = |port: u16| async move {
            let response = reqwest::get(format!("http://127.0.0.1:{port}{}", direct::PATH)).await.ok()?;
            response.json::<DirectPort>().await.ok()
        };
        for on in [false, true, false] {
            engine.set_local_network(on).unwrap();
            let mut here = None;
            for _ in 0..50 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let Some(port) = direct::read_discovery_file(found.path(), engine.machine_id()) else { continue };
                here = answers(port).await;
                if here.is_some() {
                    break;
                }
            }
            let here = here.expect("the way in answers after the switch");
            assert_eq!((here.machine_id, &here.keys), (engine.machine_id(), &engine.keys()));
        }
    }
}
