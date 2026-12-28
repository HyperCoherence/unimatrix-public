//! The App's link to its machines.
//!
//! The Cards live on the machines, so everything the page shows about them is
//! asked of a machine in a sealed message and answered in one. The Task Hub
//! carries both and can read neither. This keeps the machines the App has
//! paired with, sends the requests, and matches the answers to them.
//!
//! A machine on the same computer or the same network is asked directly
//! instead, with the same sealed messages, and the Task Hub is the way back
//! whenever the direct way fails. With the Task Hub switched off, the direct
//! way is the only one, and pairing goes that way too.
//!
//! The App calls the Task Hub with the token it got by registering its own key
//! there. It has no account.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;
use unimatrix_protocol::{
    direct::{self, DirectPort},
    pairing::{DirectPairing, PairingSay},
    seal::{open, seal},
    speaks, transcribes, Counter, DeviceKeys, Envelope, PairingClaimRequest, PairingClaimResponse, PairingCode, RelayBatch, RelayReceive, RelaySend,
    carries_image, image_wait_secs, Sealed, SealingKey, SPEAK_WAIT_SECS, TRANSCRIBE_WAIT_SECS,
};
use uuid::Uuid;

/// How long the App waits for a machine before saying it is not answering.
const ANSWER_WAIT: Duration = Duration::from_secs(8);
/// A machine that did not answer is not asked again for this long, so one that
/// is off does not hold up every refresh. What it last sent is shown meanwhile.
const QUIET_FOR: Duration = Duration::from_secs(20);
/// How long a machine has to take a direct connection before the Task Hub is used.
const DIRECT_CONNECT: Duration = Duration::from_millis(1500);
/// A direct address that failed is left alone for this long.
const DIRECT_REST: Duration = Duration::from_secs(30);
/// A little longer than a machine holds a wait for a change.
const CHANGES_WAIT: Duration = Duration::from_secs(35);
/// How long pairing looks for the machine showing the code. Machines on the
/// network take a moment to answer once the App starts looking.
const PAIR_SEARCH: Duration = Duration::from_secs(4);
/// A machine that did not take names is asked again after this long, in case it was updated meanwhile.
const NAMED_AGAIN_AFTER: Duration = Duration::from_secs(300);
pub const HUB_OFF: &str = "The Task Hub is off.";
pub const HUB_UNREACHABLE: &str = "The Task Hub cannot be reached.";
/// Part of what is said when a machine to pair with states the ID of another one, which stays as it is.
pub(crate) const OTHER_KEYS: &str = "which is already paired here with other keys";
/// The Task Hub no longer knows this App's token, as after it lost its database. The App
/// registers again with its key, under the same id, and nothing else is lost.
pub const UNKNOWN_DEVICE: &str = "The Task Hub does not know this App.";
/// A machine that answered this lately counts as online.
pub const ONLINE_FOR_SECS: i64 = 45;
/// What every machine's agents are doing right now, which Home asks for every few seconds.
const LEASE: &str = "/v1/activity/lease";
const ACTIVITY: &str = "/v1/activity";
/// What became of the requests for secrets on each machine, for Secrets under Decisions.
const SECRET_USES: &str = "/v1/secret-uses";
const SECRET_GRANTS: &str = "/v1/secret-grants";
/// The decisions the owner settled last on each machine. The open ones come on their Director's Card.
const DECISIONS: &str = "/v1/decisions";
/// What agents said aloud on each machine, a page at a time. Its query names one project, or up to when.
const SPOKEN: &str = "/v1/spoken";
/// What is left of the plan of each machine's agent programs, as last read, and the same with the programs read again.
const USAGE: &str = "/v1/usage";
const USAGE_NOW: &str = "/v1/usage?refresh=1";
/// What a machine says about itself: its name, version and system, and what it takes.
const ABOUT: &str = "/v1/about";
/// The reads kept on this device between runs, with the machine's revision each was true for, so the App shows
/// what it last knew at once and then asks each machine only whether anything changed since. A conversation, what
/// agents are doing, what they said aloud, sessions, images, settled decisions and what became of secrets are never kept.
const KEPT_READS: [&str; 5] = ["/v1/cards", "/v1/projects", "/v1/scheduled", "/v1/rooms", ABOUT];
/// How long after a change the kept copy is written, so a run of changes writes it once.
const KEEP_AFTER: Duration = Duration::from_secs(3);
/// The most conversations held at once, whole ones and newest parts together.
const KEPT_CONVERSATIONS: usize = 40;
/// What the key of a conversation's newest part ends in, beside the whole one's, which is its path. It is never sent.
const PART_KEY: &str = "#part";
/// The most messages of a part, and the most they take, as a machine sends it: see `card_part` in `crates/cards`.
const PART_MESSAGES: u64 = 1000;
const PART_BYTES: usize = 512 * 1024;
/// A newest part that later messages joined is cut back once they take more than this.
const PART_GROWS_TO: usize = 1024 * 1024;

/// How a direct request went wrong.
#[derive(Debug, PartialEq)]
enum Direct {
    /// The machine never acted on it, so it may go through the Task Hub instead.
    NotDelivered,
    /// The machine may have acted on it, so it is not sent again.
    NoAnswer,
    /// The machine did nothing with it, because it is not paired with this App.
    NotPaired,
}

/// A machine this App has paired with, and the keys it showed when pairing.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PairedMachine {
    pub id: Uuid,
    pub name: String,
    /// Checks that an answer was written by this machine.
    pub signing: String,
    /// What requests for this machine are sealed to.
    pub sealing: String,
}

impl PairedMachine {
    /// Refuses keys stated for this machine's ID when either is not its own. A machine makes its ID and both keys once and
    /// keeps them together. Its ID and its signing key are no secret, and no way of pairing proves that the key is the
    /// other side's: with another sealing key beside them, what is meant for this machine could be read elsewhere.
    fn admits(&self, keys: &DeviceKeys) -> Result<(), String> {
        if self.signing.eq_ignore_ascii_case(&keys.signing) && self.sealing.eq_ignore_ascii_case(&keys.sealing) {
            return Ok(());
        }
        let name = &self.name;
        Err(format!("That computer says it is {name}, {OTHER_KEYS}. If it really is {name}, remove it here first, then pair again."))
    }
}

/// Which App this is, and how it reaches the Task Hub unless that is switched off.
#[derive(Clone, PartialEq, Eq)]
pub struct Access {
    pub app_id: Uuid,
    pub hub: Option<Hub>,
}

/// Where the Task Hub is, and the token this App registered there.
#[derive(Clone, PartialEq, Eq)]
pub struct Hub {
    pub url: String,
    pub token: String,
}

/// A machine found on the network: where it answers, and the name it announced itself under.
#[derive(Clone, Debug)]
struct Nearby {
    address: String,
    // Read only by the network search, which an iPhone leaves out.
    #[cfg_attr(target_os = "ios", allow(dead_code))]
    name: String,
}

struct Answer {
    counter: i64,
    status: u16,
    body: Value,
    revision: i64,
    unchanged: bool,
}

/// How the answer to a request is kept here.
#[derive(Clone, Copy)]
enum Keeps {
    /// Not at all: a press, an image, which is kept on the device, or a part of a conversation other than its newest.
    Nothing,
    /// As it comes, by its path.
    Answer,
    /// As a whole conversation, by its path. Later messages join it.
    Whole,
    /// As a conversation's newest part, beside the whole one. Later messages join it, and it is cut back to so many.
    Newest(usize),
}

impl Keeps {
    fn of(method: &str, path: &str, body: Option<&Value>) -> Self {
        if method != "GET" || carries_image(path) {
            return Self::Nothing;
        }
        if !is_conversation(path) {
            return Self::Answer;
        }
        let Some(body) = body.filter(|body| !body.is_null()) else { return Self::Whole };
        match body["last"].as_u64() {
            Some(last) if body["before"].is_null() && body["after"].is_null() => Self::Newest(last.clamp(1, PART_MESSAGES) as usize),
            _ => Self::Nothing,
        }
    }

    /// Whether later messages join what is kept.
    fn joins(self) -> bool {
        matches!(self, Self::Whole | Self::Newest(_))
    }

    /// What the answer is kept under.
    fn key(self, machine: Uuid, path: &str) -> Option<(Uuid, String)> {
        match self {
            Self::Nothing => None,
            Self::Answer | Self::Whole => Some((machine, path.to_string())),
            Self::Newest(_) => Some((machine, format!("{path}{PART_KEY}"))),
        }
    }
}

/// One request to a machine, as it is sent, and how its answer is kept.
struct Asked<'a> {
    method: &'a str,
    path: &'a str,
    body: Option<Value>,
    /// The machine's revision that the copy kept here is true for, so nothing comes when nothing changed since.
    since: Option<i64>,
    keeps: Keeps,
    /// Goes ahead of the reads waiting for the machine.
    press: bool,
}

/// What `kept.json` holds: each machine's kept reads, and the machines as the Task Hub last listed them.
#[derive(Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    reads: Vec<KeptRead>,
    #[serde(default)]
    machines: Option<Value>,
}

#[derive(Serialize, Deserialize)]
struct KeptRead {
    machine: Uuid,
    path: String,
    revision: i64,
    body: Value,
}

#[derive(Clone)]
pub struct Link(Arc<Inner>);

/// How one machine's messages go to the Task Hub. A machine refuses a message more than 30 s older than the
/// newest it took, and a long recording on a slow link can take that long to send, so a machine's messages go
/// one at a time, each numbered as it goes. What the user pressed goes ahead of the reads waiting for that
/// machine: they wait at a gate of their own first, so at most one of them is ever ahead of a press.
#[derive(Default)]
struct Lane {
    order: tokio::sync::Mutex<()>,
    reads: tokio::sync::Mutex<()>,
}

impl Lane {
    /// Waits for this machine's next turn to send. A press waits only for the message being sent and one read.
    async fn turn(&self, press: bool) -> tokio::sync::MutexGuard<'_, ()> {
        let waiting = if press { None } else { Some(self.reads.lock().await) };
        let turn = self.order.lock().await;
        drop(waiting);
        turn
    }
}

/// Parses integer seconds from a `Retry-After` header, clamped to `1s..=300s`.
pub(crate) fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let secs = headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()?;
    Some(Duration::from_secs(secs.clamp(1, 300)))
}

struct Inner {
    http: reqwest::Client,
    signing: ed25519_dalek::SigningKey,
    sealing: SealingKey,
    counter: Counter,
    /// Where the paired machines are kept between runs.
    path: PathBuf,
    machines: Mutex<Vec<PairedMachine>>,
    /// Each machine's messages go to the Task Hub one at a time, so their numbers reach it in order.
    lanes: Mutex<HashMap<Uuid, Arc<Lane>>>,
    waiting: Mutex<HashMap<Uuid, oneshot::Sender<Answer>>>,
    /// The last answer to each read, with the machine's revision it was true for. Those of `KEPT_READS` are
    /// kept in `kept.json` between runs.
    last: Mutex<HashMap<(Uuid, String), (i64, Value)>>,
    /// The conversations among them, the one asked for longest ago first.
    conversations: Mutex<Vec<(Uuid, String)>>,
    /// Where the reads are kept between runs.
    kept_path: PathBuf,
    /// The machines as the Task Hub last listed them, this run or one before, for the page to show at once.
    listed: Mutex<Option<Value>>,
    /// Whether the Task Hub counts each machine it lists as online. One it counts off, with no direct way to
    /// it, is not waited for: what it last sent is shown at once.
    presence: Mutex<HashMap<Uuid, bool>>,
    /// Whether the kept copy is to be written shortly, and one writing at a time.
    keeping: std::sync::atomic::AtomicBool,
    writing: Mutex<()>,
    /// Which machine holds a Card or a project, by its ID: the one it was first learned from, for as long as that is
    /// paired. Kept in `places.json` between runs, so the next one does not depend on which machine answers first.
    places: Mutex<HashMap<String, Uuid>>,
    /// Where the places are kept between runs, and whether they changed since they were written.
    places_path: PathBuf,
    unsaved: std::sync::atomic::AtomicBool,
    /// Machines from before recordings were packed, which read only their samples.
    samples_only: Mutex<HashSet<Uuid>>,
    /// Whether each machine takes the name of who pressed, signed with an instruction, and when it said so.
    named: Mutex<HashMap<Uuid, (bool, Instant)>>,
    /// Whether each machine takes reasoning effort signed with an instruction, and when it said so.
    effort: Mutex<HashMap<Uuid, (bool, Instant)>>,
    /// Machines that hear a recording in pieces, as they said in this run of the App.
    pieces: Mutex<HashSet<Uuid>>,
    activity_lease: Mutex<HashMap<Uuid, (bool, Instant)>>,
    quiet: Mutex<HashMap<Uuid, Instant>>,
    received: Mutex<Vec<i64>>,
    /// Talks to machines directly: never through a proxy, and quick to give up on one that is not there.
    direct: reqwest::Client,
    /// Where machines on this computer say how to reach them.
    discovery_dir: Mutex<Option<PathBuf>>,
    /// Machines found on the network, at the address where each said it was itself.
    nearby: Mutex<HashMap<Uuid, Nearby>>,
    /// When each machine last answered, in seconds since 1970.
    heard: Mutex<HashMap<Uuid, i64>>,
    /// Machines that said directly they are not paired with this App, until one answers it again.
    unpaired: Mutex<HashSet<Uuid>>,
    /// Direct addresses that said they were the machine, as (machine, address).
    confirmed: Mutex<HashMap<(Uuid, String), Vec<String>>>,
    activity: Mutex<HashMap<Uuid, Activity>>,
    watching: tokio::sync::watch::Sender<Watch>,
    retry_activity: Mutex<HashMap<Uuid, Instant>>,
    following: Mutex<HashSet<Uuid>>,
    remote: Mutex<HashMap<Uuid, Remote>>,
    arrivals: Mutex<HashSet<Uuid>>,
    arrived: tokio::sync::Notify,
    recovered: tokio::sync::watch::Sender<u64>,
    failed_receive: std::sync::atomic::AtomicBool,
    /// Direct addresses that failed lately, and until when they are left alone.
    resting: Mutex<HashMap<String, Instant>>,
    /// Deadline from the Task Hub's `Retry-After` header on `429`/`503`.
    retry_until: Mutex<Option<Instant>>,
}

#[derive(Clone, Copy, Default)]
struct Watch {
    until: Option<tokio::time::Instant>,
    epoch: u64,
}

struct Remote {
    id: Uuid,
    epoch: u64,
    until: Option<Instant>,
}

struct Activity {
    counter: i64,
    complete: bool,
    generation: i64,
    seq: i64,
    items: Vec<Value>,
    at: Instant,
    pushing: bool,
}

impl Activity {
    fn current(&self) -> Vec<Value> {
        let mut items = self.items.clone();
        let elapsed = self.at.elapsed().as_secs() as i64;
        for item in &mut items {
            if let Some(now) = item["now"].as_i64() {
                item["now"] = Value::from(now.saturating_add(elapsed));
            }
        }
        items
    }
}

impl Link {
    pub(crate) fn watch_activity(&self, on: bool) {
        self.0.watching.send_modify(|watch| {
            let now = tokio::time::Instant::now();
            if !on || watch.until.is_none_or(|end| end <= now) { watch.epoch += 1; }
            watch.until = on.then_some(now + Duration::from_secs(90));
        });
    }

    fn position(&self, machine: Uuid) -> Option<(i64, i64, i64)> {
        self.0.activity.lock().unwrap().get(&machine).map(|a| (a.generation, a.seq, a.counter))
    }

    fn take_activity(&self, machine: Uuid, generation: i64, seq: i64, mut items: Vec<Value>, counter: i64, complete: bool) -> Option<crate::MachineActivity> {
        let mut cache = self.0.activity.lock().unwrap();
        if self.machine(machine).is_none() { return None; }
        if let Some(last) = cache.get_mut(&machine) {
            // Generations identify runs. Only the authenticated counter orders restarts.
            if generation == last.generation {
                if seq < last.seq { return None; }
                if seq == last.seq && (last.complete || !complete) {
                    last.items = last.current();
                    last.at = Instant::now();
                    last.counter = last.counter.max(counter);
                    if last.pushing { return None; }
                    // A fresh watch can resume the same view without accepting a replay.
                    last.pushing = true;
                    return Some(crate::MachineActivity { machine_id: machine, items: Some(last.current()) });
                }
            } else if counter <= last.counter { return None; }
            if !complete {
                for old in last.current() {
                    if !items.iter().any(|new| new["card_id"] == old["card_id"] && new["session_id"] == old["session_id"]
                        && new["project_id"] == old["project_id"]) { items.push(old); }
                }
            }
        }
        for item in &items { self.learn(machine, ACTIVITY, item); }
        let items = self.own_rows(machine, ACTIVITY, &items);
        cache.insert(machine, Activity { generation, seq, counter, complete, items: items.clone(), at: Instant::now(), pushing: true });
        Some(crate::MachineActivity { machine_id: machine, items: Some(items) })
    }

    fn end_remote(&self, access: &Access, machine: &PairedMachine) {
        let Some(remote) = self.0.remote.lock().unwrap().remove(&machine.id) else { return };
        let (link, access, machine) = (self.clone(), access.clone(), machine.clone());
        tokio::spawn(async move {
            let _ = link.ask(&access, &machine, "POST", LEASE, Some(serde_json::json!({"id":remote.id,"end":true}))).await;
        });
    }

    fn granted(&self, id: Uuid) -> bool {
        let watch = *self.0.watching.borrow();
        watch.until.is_some_and(|end| end > tokio::time::Instant::now()) &&
            self.0.remote.lock().unwrap().get(&id).filter(|r| r.epoch == watch.epoch)
                .and_then(|r| r.until).is_some_and(|end| end > Instant::now())
    }

    async fn renew_activity(&self, access: &Access, machine: &PairedMachine, epoch: u64, tell: &impl Fn(crate::MachineActivity)) -> Duration {
        let key = machine.id;
        let retry = Duration::from_secs(3);
        if self.0.presence.lock().expect("presence lock").get(&key) == Some(&false) { return retry; }
        let known = self.0.activity_lease.lock().unwrap().get(&key).copied();
        match known {
            Some((true, _)) => {}
            Some((false, at)) if at.elapsed() < NAMED_AGAIN_AFTER => return NAMED_AGAIN_AFTER,
            _ => {
                let Some(about) = self.about(access, machine).await else { return retry };
                let supported = about["activity_lease"] == true;
                self.0.activity_lease.lock().unwrap().insert(key, (supported, Instant::now()));
                if !supported { return NAMED_AGAIN_AFTER; }
            }
        }
        if self.0.following.lock().unwrap().contains(&key) || self.0.watching.borrow().epoch != epoch { return retry; }
        let id = self.0.remote.lock().unwrap().entry(key).or_insert_with(|| Remote {
            id: Uuid::new_v4(), epoch, until: None,
        }).id;
        let before = self.position(key);
        let asked = Instant::now();
        let reply = self.ask(access, machine, "POST", LEASE, Some(serde_json::json!({"id":id,"end":false}))).await;
        let Ok((status, body)) = reply else { return retry };
        let mut leases = self.0.remote.lock().unwrap();
        if self.0.watching.borrow().epoch != epoch { return retry; }
        let Some(remote) = leases.get_mut(&key).filter(|r| r.id == id) else { return retry };
        if status != 200 || body["granted"] != true {
            leases.remove(&key);
            return NAMED_AGAIN_AFTER;
        }
        remote.until = Some(asked + Duration::from_secs(45));
        let snapshot = &body["snapshot"];
        if self.position(key) == before {
            if let (Some(g), Some(s), Some(items), Some(c)) = (snapshot["generation"].as_i64(), snapshot["seq"].as_i64(),
                snapshot["items"].as_array(), body["counter"].as_i64()) {
                let news = self.take_activity(key, g, s, items.clone(), c, true);
                drop(leases);
                if let Some(news) = news { tell(news); }
            }
        }
        Duration::from_secs(20)
    }

    async fn track_activity(&self, access: Access, machine: PairedMachine, epoch: u64, tell: &impl Fn(crate::MachineActivity)) {
        use tokio::time::{self, Instant as Tick};
        let id = machine.id;
        let mut recovered = self.0.recovered.subscribe();
        let mut next = Tick::now();
        loop {
            // Probe Direct even during the five-minute cooldown for a refused lease.
            let retry = self.0.retry_activity.lock().unwrap().get(&id).copied();
            if retry.is_none_or(|at| at <= Instant::now()) {
                self.follow_activity(access.clone(), machine.clone(), tell).await;
                if self.0.following.lock().unwrap().contains(&id) {
                    // Keep the current view until the replacement lease answers.
                    self.0.following.lock().unwrap().remove(&id);
                    next = Tick::now();
                }
            }
            if access.hub.is_some() && Tick::now() >= next {
                next = Tick::now() + self.renew_activity(&access, &machine, epoch, tell).await;
            }
            if !self.granted(id) {
                let stopped = self.0.activity.lock().unwrap().get_mut(&id).is_some_and(|a| std::mem::take(&mut a.pushing));
                if stopped { tell(crate::MachineActivity { machine_id: id, items: None }); }
            }
            tokio::select! {
                _ = time::sleep_until(next.min(Tick::now() + Duration::from_secs(3))), if access.hub.is_some() => {}
                _ = time::sleep(Duration::from_secs(3)), if access.hub.is_none() => {}
                _ = recovered.changed() => if self.0.remote.lock().unwrap().contains_key(&id) { next = Tick::now(); }
            }
        }
    }

    async fn follow_activity(&self, access: Access, machine: PairedMachine, tell: &impl Fn(crate::MachineActivity)) {
        let key = machine.id;
        let mut position = None;
        let Some(address) = self.direct_way(key).await else { return };
        loop {
            if !self.0.confirmed.lock().unwrap().get(&(key, address.clone()))
                .is_some_and(|caps| caps.iter().any(|c| c == direct::ACTIVITY_CAPABILITY)) { break; }

            let request = Envelope::Request {
                id: Uuid::new_v4(), method: "GET".into(), path: direct::WATCH_ACTIVITY.into(),
                body: position.take(), since: None, app_version: Some(unimatrix_version::version()),
            };
            let answer = self.ask_directly(&address, &access, &machine, &request, CHANGES_WAIT).await;
            if self.machine(key).is_none() { break; }
            match answer {
                Ok((Envelope::Activity { generation, seq, items, .. }, counter)) => {
                    self.0.following.lock().unwrap().insert(key);
                    self.heard_from(key);
                    if let Some(news) = self.take_activity(key, generation, seq, items, counter, true) { tell(news); }
                    self.end_remote(&access, &machine);
                }
                Ok((Envelope::Response { unchanged: true, status: 200, .. }, _)) => {
                    self.heard_from(key);
                    let mut cache = self.0.activity.lock().unwrap();
                    let Some(last) = cache.get_mut(&key) else { break };
                    last.items = last.current();
                    last.at = Instant::now();
                }
                Ok((Envelope::Response { .. }, _)) => {
                    self.heard_from(key);
                    self.0.retry_activity.lock().unwrap().insert(key, Instant::now() + Duration::from_secs(300));
                    break;
                }
                refused => {
                    if matches!(refused, Err(Direct::NotPaired)) {
                        self.0.unpaired.lock().unwrap().insert(key);
                    }
                    self.rest(&address);
                    break;
                }
            }
            let cache = self.0.activity.lock().unwrap();
            let Some(last) = cache.get(&key) else { break };
            position = Some(serde_json::json!({"generation": last.generation, "seq": last.seq}));
        }
    }

    // Poll each machine independently. Dropping the collection cancels all held
    // requests together, even if a page switched off and back on between polls.
    pub(crate) async fn listen_activity(&self, access: impl Fn() -> Option<Access>, tell: impl Fn(crate::MachineActivity)) {
        use futures_util::{stream::FuturesUnordered, StreamExt};
        use tokio::time::{self, Instant as Tick};
        let mut lease = self.0.watching.subscribe();
        loop {
            let watch = *lease.borrow_and_update();
            if watch.until.is_none_or(|end| end <= Tick::now()) {
                let _ = lease.changed().await;
                continue;
            }
            let session = access();
            let mut active = HashSet::new();
            let mut requests = FuturesUnordered::new();
            let mut discover = time::interval(Duration::from_secs(3));
            loop {
                let current = *lease.borrow_and_update();
                let Some(end) = current.until.filter(|end| *end > Tick::now() && current.epoch == watch.epoch) else { break };
                tokio::select! {
                    biased;
                    _ = lease.changed() => continue,
                    _ = time::sleep_until(end) => break,
                    Some(id) = requests.next(), if !requests.is_empty() => { active.remove(&id); }
                    _ = self.0.arrived.notified() => {
                        let ids = std::mem::take(&mut *self.0.arrivals.lock().unwrap());
                        for id in ids {
                            if !self.0.remote.lock().unwrap().contains_key(&id) { continue; }
                            let items = self.0.activity.lock().unwrap().get(&id).map(Activity::current);
                            if items.is_some() { tell(crate::MachineActivity { machine_id: id, items }); }
                        }
                    }
                    _ = discover.tick() => {
                        if access() != session { break; }
                        let Some(access) = session.as_ref() else { continue };
                        for machine in self.machines() {
                            let id = machine.id;
                            if !active.insert(id) {
                                continue;
                            }
                            let (mut control, access, tell) = (lease.clone(), access.clone(), &tell);
                            requests.push(async move {
                                let follow = self.track_activity(access, machine, watch.epoch, tell);
                                tokio::pin!(follow);
                                loop {
                                    if self.machine(id).is_none() { break; }
                                    tokio::select! {
                                        biased;
                                        _ = control.changed() => continue,
                                        _ = &mut follow => break,
                                    }
                                }
                                self.stop_activity(id, tell);
                                id
                            });
                        }
                    }
                }
            }
            drop(requests);
            for id in active {
                if let (Some(access), Some(machine)) = (&session, self.machine(id)) { self.end_remote(access, &machine); }
                self.stop_activity(id, &tell);
            }
        }
    }

    fn stop_activity(&self, id: Uuid, tell: &impl Fn(crate::MachineActivity)) {
        let stopped = self.0.activity.lock().unwrap().get_mut(&id).is_some_and(|a| std::mem::take(&mut a.pushing));
        if self.0.following.lock().unwrap().remove(&id) || stopped {
            tell(crate::MachineActivity { machine_id: id, items: None });
        }
    }
}

impl Link {
    pub fn open(dir: &std::path::Path, http: reqwest::Client, signing: ed25519_dalek::SigningKey, sealing: SealingKey) -> Self {
        let path = dir.join("machines.json");
        let machines: Vec<PairedMachine> = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        // What was kept of the machines still paired, as if this run had read it.
        let kept_path = dir.join("kept.json");
        let kept: Kept = std::fs::read(&kept_path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        let last: HashMap<(Uuid, String), (i64, Value)> = kept
            .reads
            .into_iter()
            .filter(|read| KEPT_READS.contains(&read.path.as_str()) && machines.iter().any(|machine| machine.id == read.machine))
            .map(|read| ((read.machine, read.path), (read.revision, read.body)))
            .collect();
        let places_path = dir.join("places.json");
        let held: HashMap<Uuid, Vec<Uuid>> = std::fs::read(&places_path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        let places: HashMap<String, Uuid> = held
            .into_iter()
            .filter(|(holder, _)| machines.iter().any(|machine| machine.id == *holder))
            .flat_map(|(holder, ids)| ids.into_iter().map(move |id| (id.to_string(), holder)))
            .collect();
        let direct = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(DIRECT_CONNECT)
            .build()
            .expect("a plain HTTP client can be built");
        let link = Self(Arc::new(Inner {
            http,
            signing,
            sealing,
            counter: Counter::default(),
            path,
            machines: Mutex::new(machines),
            lanes: Mutex::default(),
            waiting: Mutex::default(),
            last: Mutex::new(last),
            conversations: Mutex::default(),
            kept_path,
            listed: Mutex::new(kept.machines.filter(|listed| listed.as_array().is_some_and(|machines| !machines.is_empty()))),
            presence: Mutex::default(),
            keeping: std::sync::atomic::AtomicBool::new(false),
            writing: Mutex::default(),
            places: Mutex::new(places),
            places_path,
            unsaved: std::sync::atomic::AtomicBool::new(false),
            samples_only: Mutex::default(),
            named: Mutex::default(),
            effort: Mutex::default(),
            pieces: Mutex::default(),
            activity_lease: Mutex::default(),
            quiet: Mutex::default(),
            received: Mutex::default(),
            direct,
            discovery_dir: Mutex::new(direct::discovery_dir()),
            nearby: Mutex::default(),
            heard: Mutex::default(),
            unpaired: Mutex::default(),
            confirmed: Mutex::default(),
            activity: Mutex::default(),
            watching: tokio::sync::watch::channel(Watch::default()).0,
            retry_activity: Mutex::default(),
            following: Mutex::default(),
            remote: Mutex::default(),
            arrivals: Mutex::default(),
            arrived: Default::default(),
            recovered: tokio::sync::watch::channel(0).0,
            failed_receive: Default::default(),
            resting: Mutex::default(),
            retry_until: Mutex::default(),
        }));
        // Where the kept Cards and projects are, so a press needs no read of every machine first.
        link.relearn();
        link
    }

    /// Looks for machines on this computer somewhere other than the usual folder.
    #[cfg(test)]
    fn use_discovery_dir(&self, dir: Option<PathBuf>) {
        *self.0.discovery_dir.lock().expect("discovery lock") = dir;
    }

    /// This App's two public keys, as a machine receives them when pairing.
    pub fn keys(&self) -> DeviceKeys {
        DeviceKeys {
            signing: unimatrix_protocol::public_key_hex(&self.0.signing),
            sealing: self.0.sealing.public_hex(),
        }
    }

    pub fn machines(&self) -> Vec<PairedMachine> {
        self.0.machines.lock().expect("machines lock").clone()
    }

    pub fn machine(&self, id: Uuid) -> Option<PairedMachine> {
        self.machines().into_iter().find(|machine| machine.id == id)
    }

    /// Keeps a machine's keys after pairing. Pairing again brings its name up to date. One that states the ID of another
    /// machine is refused, and that one stays as it is.
    pub fn remember(&self, machine: PairedMachine) -> Result<(), String> {
        let mut machines = self.0.machines.lock().expect("machines lock");
        match machines.iter_mut().find(|known| known.id == machine.id) {
            Some(known) => {
                known.admits(&DeviceKeys { signing: machine.signing, sealing: machine.sealing })?;
                known.name = machine.name;
            }
            None => machines.push(machine),
        }
        self.store(&machines)
    }

    /// Whether a machine that states this ID and these keys may pair, asked before this App hands over its own.
    pub(crate) fn admits(&self, id: Uuid, keys: &DeviceKeys) -> Result<(), String> {
        self.machine(id).map_or(Ok(()), |known| known.admits(keys))
    }

    /// Forgets a machine, what was kept of it, and that it held anything.
    pub fn forget(&self, id: Uuid) -> Result<(), String> {
        {
            let mut machines = self.0.machines.lock().expect("machines lock");
            machines.retain(|known| known.id != id);
            self.store(&machines)?;
        }
        self.0.remote.lock().unwrap().remove(&id);
        self.0.activity_lease.lock().unwrap().remove(&id);
        self.0.activity.lock().unwrap().remove(&id);
        self.0.retry_activity.lock().unwrap().remove(&id);
        self.0.confirmed.lock().unwrap().retain(|(machine, _), _| *machine != id);
        self.0.watching.send_modify(|_| {});
        self.0.last.lock().expect("last lock").retain(|(machine, _), _| *machine != id);
        self.0.places.lock().expect("places lock").retain(|_, holder| *holder != id);
        self.0.unsaved.store(true, std::sync::atomic::Ordering::SeqCst);
        // What another machine named as well is its own now. It does not send its lists again while nothing changes there.
        self.relearn();
        self.0.presence.lock().expect("presence lock").remove(&id);
        if let Some(Value::Array(listed)) = self.0.listed.lock().expect("listed lock").as_mut() {
            listed.retain(|machine| machine["id"].as_str() != Some(id.to_string().as_str()));
        }
        self.write_kept();
        Ok(())
    }

    fn store(&self, machines: &[PairedMachine]) -> Result<(), String> {
        let text = serde_json::to_string_pretty(machines).map_err(|e| e.to_string())?;
        std::fs::write(&self.0.path, text).map_err(|e| e.to_string())
    }

    /// Drops everything learned from machines, as when the App moves to another Task Hub, and what was kept of it.
    /// The machines stay paired, so which of them holds what stays too.
    pub fn clear(&self) {
        self.0.remote.lock().unwrap().clear();
        self.0.activity_lease.lock().unwrap().clear();
        self.0.activity.lock().unwrap().clear();
        self.0.retry_activity.lock().unwrap().clear();
        self.0.confirmed.lock().unwrap().clear();
        self.0.watching.send_modify(|watch| watch.epoch += 1);
        self.0.last.lock().expect("last lock").clear();
        self.0.quiet.lock().expect("quiet lock").clear();
        self.0.waiting.lock().expect("waiting lock").clear();
        self.0.presence.lock().expect("presence lock").clear();
        *self.0.listed.lock().expect("listed lock") = None;
        *self.0.retry_until.lock().expect("retry_until lock") = None;
        self.write_kept();
    }

    /// What this device last knew of its machines, this run or one before, for the page to show at once while
    /// the machines are asked what changed since: their Cards, projects and scheduled cards, and the machines as
    /// the Task Hub last listed them. Nothing is asked of anyone. `None` while no machine has been listed yet.
    pub fn kept(&self) -> Option<Value> {
        let machines = self.0.listed.lock().expect("listed lock").clone()?;
        let paired = self.machines();
        let last = self.0.last.lock().expect("last lock");
        // As `everywhere` puts each machine's list together.
        let list = |path: &str| {
            Value::Array(
                paired
                    .iter()
                    .filter_map(|machine| last.get(&(machine.id, path.to_string())).and_then(|(_, body)| Some(self.own_rows(machine.id, path, body.as_array()?))))
                    .flatten()
                    .collect(),
            )
        };
        Some(serde_json::json!({ "machines": machines, "cards": list("/v1/cards"), "projects": list("/v1/projects"), "scheduled": list("/v1/scheduled") }))
    }

    /// Takes in which machines the Task Hub counts as online, from its own list of them.
    pub fn hub_listed(&self, listed: &[Value]) {
        let presence = listed
            .iter()
            .filter_map(|machine| Some((machine["id"].as_str()?.parse::<Uuid>().ok()?, machine["online"].as_bool()?)))
            .collect();
        *self.0.presence.lock().expect("presence lock") = presence;
    }

    /// Keeps the machines as the page was last shown them. Only a change to more than when each was last seen
    /// is written to the device.
    pub fn keep_listed(&self, machines: &Value) {
        let without_times = |value: &Value| {
            let mut value = value.clone();
            for machine in value.as_array_mut().into_iter().flatten() {
                if let Some(fields) = machine.as_object_mut() {
                    fields.remove("last_seen");
                }
            }
            value
        };
        let changed = {
            let mut listed = self.0.listed.lock().expect("listed lock");
            let changed = listed.as_ref().is_none_or(|before| without_times(before) != without_times(machines));
            *listed = Some(machines.clone()).filter(|listed| listed.as_array().is_some_and(|machines| !machines.is_empty()));
            changed
        };
        if changed {
            self.keep_soon();
        }
    }

    /// Writes the kept copy a moment from now, once for a run of changes, or at once where nothing runs to wait.
    fn keep_soon(&self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            self.write_kept();
            return;
        };
        if self.0.keeping.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let link = self.clone();
        runtime.spawn(async move {
            tokio::time::sleep(KEEP_AFTER).await;
            link.0.keeping.store(false, std::sync::atomic::Ordering::SeqCst);
            link.write_kept();
        });
    }

    /// Writes what is kept between runs, all at once, so a run that ends while writing leaves the copy before.
    /// With nothing to keep there is no file.
    fn write_kept(&self) {
        let _one_at_a_time = self.0.writing.lock().expect("writing lock");
        let paired: HashSet<Uuid> = self.machines().iter().map(|machine| machine.id).collect();
        self.write_places(&paired);
        let reads: Vec<KeptRead> = self
            .0
            .last
            .lock()
            .expect("last lock")
            .iter()
            .filter(|((machine, path), _)| paired.contains(machine) && KEPT_READS.contains(&path.as_str()))
            .map(|((machine, path), (revision, body))| KeptRead { machine: *machine, path: path.clone(), revision: *revision, body: body.clone() })
            .collect();
        let machines = self.0.listed.lock().expect("listed lock").clone();
        if reads.is_empty() && machines.is_none() {
            let _ = std::fs::remove_file(&self.0.kept_path);
            return;
        }
        let Ok(bytes) = serde_json::to_vec(&Kept { reads, machines }) else { return };
        replace_file(&self.0.kept_path, &bytes);
    }

    /// Writes which paired machine holds what, if that changed since it was last written.
    fn write_places(&self, paired: &HashSet<Uuid>) {
        use std::sync::atomic::Ordering;
        if !self.0.unsaved.swap(false, Ordering::SeqCst) {
            return;
        }
        let mut held: HashMap<Uuid, Vec<String>> = HashMap::new();
        for (id, holder) in self.0.places.lock().expect("places lock").iter().filter(|(_, holder)| paired.contains(*holder)) {
            held.entry(*holder).or_default().push(id.clone());
        }
        if held.is_empty() {
            let _ = std::fs::remove_file(&self.0.places_path);
        } else if !serde_json::to_vec(&held).is_ok_and(|bytes| replace_file(&self.0.places_path, &bytes)) {
            self.0.unsaved.store(true, Ordering::SeqCst);
        }
    }

    /// Whether the machine holding a Card or a project reads a recording packed with Opus, as far as this
    /// run of the App knows.
    pub fn takes_packed(&self, named: &str) -> bool {
        self.holder(named).is_none_or(|machine| !self.0.samples_only.lock().expect("samples lock").contains(&machine.id))
    }

    /// The machine holding a Card or a project read only a recording's samples, as one from before does.
    pub fn sends_samples_to(&self, named: &str) {
        if let Some(machine) = self.holder(named) {
            self.0.samples_only.lock().expect("samples lock").insert(machine.id);
        }
    }

    /// Whether a machine said directly it is not paired with this App, and has not answered it since.
    pub fn refuses_this_app(&self, machine: Uuid) -> bool {
        self.0.unpaired.lock().expect("unpaired lock").contains(&machine)
    }

    /// When a machine last answered, in seconds since 1970, if it has in this run.
    pub fn last_heard(&self, machine: Uuid) -> Option<i64> {
        self.0.heard.lock().expect("heard lock").get(&machine).copied()
    }

    /// Whether a machine answered this App, by either way, within the time it counts as online.
    pub(crate) fn heard_lately(&self, machine: Uuid, now: i64) -> bool {
        self.last_heard(machine).is_some_and(|heard| now - heard <= ONLINE_FOR_SECS)
    }

    /// Whether a machine of this name answered this App, by either way, within the time it counts as
    /// online. The Task Hub may count a machine off that still answers on the same network.
    pub fn answered_lately(&self, name: &str) -> bool {
        let now = now();
        self.machines().iter().filter(|machine| machine.name == name).any(|machine| self.heard_lately(machine.id, now))
    }

    /// Adds this App's own word to the machines as listed: one that answered it lately, by either way, is online
    /// whatever the Task Hub says of it. The Task Hub's word stands for the rest, so nothing is ever turned off here.
    pub(crate) fn add_own_word(&self, listed: &mut [Value], app_id: Option<Uuid>, now: i64) {
        for entry in listed {
            let Some(id) = entry["id"].as_str().and_then(|id| id.parse::<Uuid>().ok()) else { continue };
            if self.machine(id).is_none() {
                continue;
            }
            let Some(heard) = self.last_heard(id) else { continue };
            let seen = entry["last_seen"].as_i64().map_or(heard, |seen| seen.max(heard));
            entry["last_seen"] = Value::from(seen);
            if !self.heard_lately(id, now) {
                continue;
            }
            entry["online"] = Value::Bool(true);
            // The Task Hub names no App for a machine that has not named this one to it, but one that answered
            // this App trusts it.
            let Some(app) = app_id.filter(|_| !self.refuses_this_app(id)).map(|app| app.to_string()) else { continue };
            if let Some(linked) = entry.get_mut("linked_apps").and_then(Value::as_array_mut) {
                if !linked.iter().any(|known| known.as_str() == Some(app.as_str())) {
                    linked.push(Value::String(app));
                }
            }
        }
    }

    /// Takes a machine as having answered at a time, for tests outside this file.
    #[cfg(test)]
    pub(crate) fn hear(&self, machine: Uuid, at: i64) {
        self.0.heard.lock().expect("heard lock").insert(machine, at);
    }

    /// A machine that speaks is there to be asked, whatever it left unanswered, or the Task Hub said, before.
    fn heard_from(&self, machine: Uuid) {
        self.0.quiet.lock().expect("quiet lock").remove(&machine);
        self.0.unpaired.lock().expect("unpaired lock").remove(&machine);
        if let Some(online) = self.0.presence.lock().expect("presence lock").get_mut(&machine) {
            *online = true;
        }
        self.0.heard.lock().expect("heard lock").insert(machine, now());
    }

    /// Remaining wait requested by the Task Hub's `Retry-After` header on `429`/`503`, if still active.
    pub(crate) fn retry_wait(&self) -> Option<Duration> {
        let mut guard = self.0.retry_until.lock().expect("retry_until lock");
        let until = (*guard)?;
        match until.checked_duration_since(Instant::now()) {
            Some(wait) if !wait.is_zero() => Some(wait),
            _ => {
                *guard = None;
                None
            }
        }
    }

    async fn post<T: Serialize>(&self, access: &Access, path: &str, body: &T) -> Result<reqwest::Response, String> {
        let hub = access.hub.as_ref().ok_or(HUB_OFF)?;
        let response = self
            .0
            .http
            .post(format!("{}{path}", hub.url))
            .bearer_auth(&hub.token)
            .json(body)
            .send()
            .await
            .map_err(|_| HUB_UNREACHABLE.to_string())?;
        if response.status().is_success() {
            *self.0.retry_until.lock().expect("retry_until lock") = None;
            return Ok(response);
        }
        let status = response.status();
        if matches!(status, reqwest::StatusCode::TOO_MANY_REQUESTS | reqwest::StatusCode::SERVICE_UNAVAILABLE) {
            if let Some(wait) = retry_after(response.headers()) {
                let until = Instant::now() + wait;
                let mut guard = self.0.retry_until.lock().expect("retry_until lock");
                *guard = Some(guard.map_or(until, |existing| existing.max(until)));
            }
        }
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(UNKNOWN_DEVICE.to_string());
        }
        let value: Value = response.json().await.unwrap_or(Value::Null);
        Err(value["error"].as_str().map(str::to_string).unwrap_or_else(|| format!("The Task Hub returned {status}.")))
    }

    /// Asks one machine for something and waits for its answer. Anything but a read goes ahead of the reads
    /// waiting for the same machine: a press, a message, a recording, or an agent's line to be heard.
    pub async fn ask(
        &self,
        access: &Access,
        machine: &PairedMachine,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<(u16, Value), String> {
        let keeps = Keeps::of(method, path, body.as_ref());
        let first = keeps.joins() && keeps.key(machine.id, path).is_some_and(|key| !self.0.last.lock().expect("last lock").contains_key(&key));
        let answer = self.ask_in_turn(access, machine, method, path, body, method != "GET").await;
        if !first || answer.as_ref().err() != Some(&not_answering(machine)) {
            return answer;
        }
        // The Task Hub refuses a conversation too long for it, and a machine from before parts says nothing of that. One that
        // said it sends parts is really not answering.
        let parts = |about: &Value| about["parts"] == true;
        if self.last_answer(&(machine.id, ABOUT.to_string())).as_ref().is_some_and(parts) {
            return answer;
        }
        match self.about_now(access, machine, true).await {
            (true, Some(about)) if !parts(&about) => {
                Err(format!("This conversation may be too long for the UniMatrix version on {}. Update it there.", machine.name))
            }
            _ => answer,
        }
    }

    /// What is kept under a key.
    fn last_answer(&self, key: &(Uuid, String)) -> Option<Value> {
        self.0.last.lock().expect("last lock").get(key).map(|(_, body)| body.clone())
    }

    /// Asks as `ask` does, ahead of the reads waiting for the machine: a read that a press waits on.
    pub async fn ask_ahead(
        &self,
        access: &Access,
        machine: &PairedMachine,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<(u16, Value), String> {
        self.ask_in_turn(access, machine, method, path, body, true).await
    }

    /// A read of a conversation whose copy is kept here asks for only the messages after the last it holds,
    /// and they join that copy, so the page still gets the whole conversation, or its newest part when it asks for
    /// that (`{"last": n}`). When they do not join, as after the one-time import of a Task Hub's conversations, it
    /// is asked for as the page did. A machine from before answers whole either way.
    async fn ask_in_turn(
        &self,
        access: &Access,
        machine: &PairedMachine,
        method: &str,
        path: &str,
        body: Option<Value>,
        press: bool,
    ) -> Result<(u16, Value), String> {
        let keeps = Keeps::of(method, path, body.as_ref());
        let key = keeps.key(machine.id, path);
        let since = key.as_ref().and_then(|key| self.0.last.lock().expect("last lock").get(key).map(|(revision, _)| *revision));
        let mut later = body.clone();
        if let Some(after) = key.and_then(|(machine, key)| self.read_after(machine, &key)) {
            later.get_or_insert_with(|| serde_json::json!({}))["after"] = after.into();
        }
        let answer = match self.ask_once(access, machine, Asked { method, path, body: later, since, keeps, press }).await? {
            Some(answer) => answer,
            // Asked again once the machine's turn is over: the lane's lock is not taken twice.
            None => self
                .ask_once(access, machine, Asked { method, path, body, since: None, keeps, press })
                .await?
                .ok_or_else(|| format!("{} answered with a conversation this App cannot read.", machine.name))?,
        };
        // A machine from before parts answers with nothing when a conversation is more than it can send.
        if method == "GET" && is_conversation(path) && answer == (200, Value::Null) {
            return Err(format!("This conversation is too long for the UniMatrix version on {}. Update it there.", machine.name));
        }
        Ok(answer)
    }

    /// The message a read of a conversation asks after, from the copy kept of it under `key`: the last one, or the
    /// one before the first still queued, whose mark may have gone since. `None` when the key is not one
    /// conversation's, or no copy with message ids is kept, as from a machine from before.
    fn read_after(&self, machine: Uuid, key: &str) -> Option<i64> {
        if !is_conversation(path_of(key)) {
            return None;
        }
        let last = self.0.last.lock().expect("last lock");
        let messages = last.get(&(machine, key.to_string()))?.1["messages"].as_array()?;
        let ids = messages.iter().map(|message| message["id"].as_i64()).collect::<Option<Vec<_>>>()?;
        let queued = messages.iter().zip(&ids).find(|(message, _)| message["queued"].as_bool() == Some(true)).map(|(_, id)| id - 1);
        Some(queued.or(ids.last().copied()).unwrap_or(0))
    }

    /// A conversation's messages after `after` joined to the copy kept of it, or `None` when, with those before a
    /// newest part (`earlier`), they do not make as many as the machine says it has.
    fn joined(&self, key: &(Uuid, String), after: i64, later: &Value) -> Option<Value> {
        let last = self.0.last.lock().expect("last lock");
        let kept = &last.get(key)?.1;
        let earlier = kept["earlier"].as_u64();
        let mut messages: Vec<Value> = kept["messages"].as_array()?.iter().filter(|message| message["id"].as_i64().is_some_and(|id| id <= after)).cloned().collect();
        messages.extend(later["messages"].as_array()?.iter().cloned());
        if later["count"].as_u64() != Some(earlier.unwrap_or(0) + messages.len() as u64) {
            return None;
        }
        let mut joined = later.clone();
        let fields = joined.as_object_mut()?;
        fields.remove("after");
        if earlier.is_some() {
            for name in ["earlier", "pictures_before"] {
                fields.insert(name.into(), kept[name].clone());
            }
        } else {
            fields.remove("count");
        }
        fields.insert("messages".into(), Value::Array(messages));
        Some(joined)
    }

    /// Asks once. `None` when what it brought is of no use with what is kept here: later messages that do not join the
    /// copy, or word that nothing changed of one that went meanwhile.
    async fn ask_once(&self, access: &Access, machine: &PairedMachine, asked: Asked<'_>) -> Result<Option<(u16, Value)>, String> {
        let Asked { method, path, body, since, keeps, press } = asked;
        // An image is kept on the device, not here, and taking long to send one over a slow link
        // says nothing about whether the machine answers the rest.
        let image = carries_image(path);
        let fall_quiet = |link: &Self| {
            if !image && path != LEASE {
                link.0.quiet.lock().expect("quiet lock").insert(machine.id, Instant::now() + QUIET_FOR);
            }
        };
        let id = Uuid::new_v4();
        let wait = answer_wait(path);
        let request = Envelope::Request { id, method: method.to_string(), path: path.to_string(), body, since, app_version: Some(unimatrix_version::version()) };
        if let Some(address) = self.direct_way(machine.id).await {
            match self.ask_directly(&address, access, machine, &request, wait).await {
                Ok((Envelope::Response { status, body, revision, unchanged, .. }, counter)) => {
                    return Ok(self.settle(machine.id, path, keeps, Answer { counter, status, body, revision, unchanged }));
                }
                // The machine refused it before doing anything, so it goes through the Task Hub instead.
                Err(Direct::NotDelivered) => self.rest(&address),
                // It answers, but not this App's ID: the way to it is fine, the pairing is not.
                Err(Direct::NotPaired) => {
                    self.0.unpaired.lock().expect("unpaired lock").insert(machine.id);
                    if access.hub.is_none() {
                        return Err(format!("{} is not paired with this App. Pair with it again in Settings.", machine.name));
                    }
                }
                Ok(_) | Err(Direct::NoAnswer) => {
                    self.rest(&address);
                    fall_quiet(self);
                    return Err(not_answering(machine));
                }
            }
        }
        if access.hub.is_none() {
            fall_quiet(self);
            return Err(format!("{} cannot be reached on this computer or network.", machine.name));
        }
        let (sender, receiver) = oneshot::channel();
        // Hiding the App can cancel a lease request before the reply or timeout.
        struct Pending<'a>(&'a Link, Uuid);
        impl Drop for Pending<'_> {
            fn drop(&mut self) {
                self.0.0.waiting.lock().expect("waiting lock").remove(&self.1);
            }
        }
        self.0.waiting.lock().expect("waiting lock").insert(id, sender);
        let _pending = Pending(self, id);
        let lane = self.0.lanes.lock().expect("lanes lock").entry(machine.id).or_default().clone();
        let sent = {
            let _in_order = lane.turn(press).await;
            let sealed = seal(access.app_id, &self.0.signing, machine.id, &machine.sealing, self.0.counter.next(), &request.to_bytes())
                .map_err(|error| format!("{}'s key cannot be used: {error}. Pair with it again.", machine.name));
            match sealed {
                Ok(message) => self.post(access, "/v1/relay/send", &RelaySend { message }).await.map(|_| ()),
                Err(reason) => Err(reason),
            }
        };
        sent?;
        let Ok(Ok(answer)) = tokio::time::timeout(wait, receiver).await else {
            fall_quiet(self);
            return Err(not_answering(machine));
        };
        Ok(self.settle(machine.id, path, keeps, answer))
    }

    /// Takes in a machine's answer, whichever way it came. `None` when it is of no use with what is kept here: a
    /// conversation's later messages that do not join the copy, which is then dropped, or word that nothing changed of a
    /// copy that went meanwhile.
    fn settle(&self, machine: Uuid, path: &str, keeps: Keeps, mut answer: Answer) -> Option<(u16, Value)> {
        self.heard_from(machine);
        if path == LEASE && answer.body["granted"] == true {
            answer.body["counter"] = Value::from(answer.counter);
        }
        let key = keeps.key(machine, path);
        if answer.unchanged {
            // Nothing is asked twice but a read: a press would be done twice.
            let Some(key) = key else { return Some((200, Value::Null)) };
            let kept = self.last_answer(&key)?;
            if keeps.joins() {
                self.asked_for(&key);
            }
            return Some((200, kept));
        }
        let after = answer.body.get("after").and_then(Value::as_i64).filter(|_| answer.status == 200 && keeps.joins());
        if let (Some(after), Some(key)) = (after, &key) {
            let Some(mut joined) = self.joined(key, after, &answer.body) else {
                self.0.last.lock().expect("last lock").remove(key);
                return None;
            };
            if let Keeps::Newest(last) = keeps {
                cut_back(&mut joined, last);
            }
            answer.body = joined;
        }
        if let Some(key) = key.filter(|_| answer.status == 200 && !answer.body.is_null()) {
            let before = self.0.last.lock().expect("last lock").insert(key.clone(), (answer.revision, answer.body.clone()));
            if keeps.joins() {
                self.asked_for(&key);
            }
            // Kept on the device only when what it says changed: a newer revision alone is not worth writing.
            if KEPT_READS.contains(&path) && before.is_none_or(|(_, body)| body != answer.body) {
                self.keep_soon();
            }
        }
        self.learn(machine, path, &answer.body);
        Some((answer.status, answer.body))
    }

    /// Notes that a conversation kept here was just asked for. When there are too many, the one asked for longest ago goes.
    fn asked_for(&self, key: &(Uuid, String)) {
        let mut last = self.0.last.lock().expect("last lock");
        let mut conversations = self.0.conversations.lock().expect("conversations lock");
        conversations.retain(|other| other != key && last.contains_key(other));
        conversations.push(key.clone());
        if conversations.len() > KEPT_CONVERSATIONS {
            last.remove(&conversations.remove(0));
        }
    }

    // ----- the direct way ---------------------------------------------------------

    /// A direct address of a machine that said it was that machine and has not
    /// failed lately: first on this computer, then on the network.
    async fn direct_way(&self, machine: Uuid) -> Option<String> {
        let dir = self.0.discovery_dir.lock().expect("discovery lock").clone();
        let here = dir.and_then(|dir| direct::read_discovery_file(&dir, machine)).map(|port| format!("http://127.0.0.1:{port}"));
        let nearby = self.0.nearby.lock().expect("nearby lock").get(&machine).map(|found| found.address.clone());
        for address in [here, nearby].into_iter().flatten() {
            let resting = self.0.resting.lock().expect("resting lock").get(&address).is_some_and(|until| *until > Instant::now());
            if resting {
                continue;
            }
            let confirmed = self.0.confirmed.lock().expect("confirmed lock").contains_key(&(machine, address.clone()));
            if confirmed || self.is_at(&address, machine).await {
                return Some(address);
            }
            self.rest(&address);
        }
        None
    }

    /// Whether the machine listening at an address says it is this one. Only
    /// what it signs is believed, but this keeps the App from writing to a
    /// stranger, and from waiting on an address it cannot reach.
    async fn is_at(&self, address: &str, machine: Uuid) -> bool {
        let Some(port) = self.which(address).await.filter(|port| port.machine_id == machine) else { return false };
        self.0.confirmed.lock().unwrap().insert((machine, address.to_owned()), port.capabilities);
        true
    }

    /// Which machine listens at an address, as it says itself.
    async fn which(&self, address: &str) -> Option<DirectPort> {
        let response = self.0.direct.get(format!("{address}{}", direct::PATH)).timeout(DIRECT_CONNECT).send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        response.json::<DirectPort>().await.ok()
    }

    /// Every direct address known now: the machines on this computer, then those on the network.
    fn direct_addresses(&self) -> Vec<String> {
        let dir = self.0.discovery_dir.lock().expect("discovery lock").clone();
        let here = dir.map(|dir| direct::read_discovery_files(&dir)).unwrap_or_default();
        let nearby = self.0.nearby.lock().expect("nearby lock").values().map(|found| found.address.clone()).collect::<Vec<_>>();
        here.into_iter().map(|port| format!("http://127.0.0.1:{}", port.port)).chain(nearby).collect()
    }

    /// Pairs with the machine showing a code, on this computer or the network,
    /// with no Task Hub between them. The claim goes only to the machine whose
    /// keys the code names, and the keys it answers with must be those too.
    pub async fn pair_directly(&self, code: &PairingCode, claim: &PairingClaimRequest) -> Result<PairingClaimResponse, String> {
        let until = Instant::now() + PAIR_SEARCH;
        loop {
            for address in self.direct_addresses() {
                let Some(port) = self.which(&address).await.filter(|port| code.matches_machine(&port.keys)) else { continue };
                self.admits(port.machine_id, &port.keys)?;
                let response = self
                    .0
                    .direct
                    .post(format!("{address}{}", direct::PAIR))
                    .json(claim)
                    .timeout(ANSWER_WAIT)
                    .send()
                    .await
                    .map_err(|_| "The machine showing this code stopped answering.".to_string())?;
                if !response.status().is_success() {
                    let value: Value = response.json().await.unwrap_or(Value::Null);
                    return Err(value["error"].as_str().unwrap_or("The machine refused this code.").to_string());
                }
                let reply: PairingClaimResponse =
                    response.json().await.map_err(|_| "The machine sent an unreadable reply.".to_string())?;
                if reply.machine_id != port.machine_id || !code.matches_machine(&reply.keys()) {
                    return Err("A different machine than the one showing this code answered. Pairing stopped.".to_string());
                }
                self.0.confirmed.lock().expect("confirmed lock").insert((reply.machine_id, address), port.capabilities);
                self.heard_from(reply.machine_id);
                return Ok(reply);
            }
            if Instant::now() >= until {
                return Err("No machine showing this code was found on this computer or network.".to_string());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// Offers the first message of a short code's exchange to every machine on this computer and
    /// network, for the one the code was typed on. Gives where it answered and its message.
    pub async fn offer_directly(&self, slot: &str, message: &str) -> Option<(String, String)> {
        for address in self.direct_addresses() {
            if let Ok(answer) = self.answer_directly(&address, slot, message).await {
                return Some((address, answer));
            }
        }
        None
    }

    /// Hands a machine a message of a short code's exchange directly, and gives its answer.
    pub async fn answer_directly(&self, address: &str, slot: &str, message: &str) -> Result<String, String> {
        let request = DirectPairing { slot: slot.to_string(), message: message.to_string() };
        let response = self
            .0
            .direct
            .post(format!("{address}{}", direct::CODE_PAIR))
            .json(&request)
            .timeout(ANSWER_WAIT)
            .send()
            .await
            .map_err(|_| "The machine stopped answering.".to_string())?;
        if !response.status().is_success() {
            let value: Value = response.json().await.unwrap_or(Value::Null);
            return Err(value["error"].as_str().unwrap_or("The machine refused this code.").to_string());
        }
        let said: PairingSay = response.json().await.map_err(|_| "The machine sent an unreadable reply.".to_string())?;
        Ok(said.message)
    }

    fn rest(&self, address: &str) {
        self.0.resting.lock().expect("resting lock").insert(address.to_string(), Instant::now() + DIRECT_REST);
        self.0.confirmed.lock().expect("confirmed lock").retain(|(_, known), _| known != address);
    }

    /// Hands a machine a sealed request directly and opens its sealed answer.
    async fn ask_directly(
        &self,
        address: &str,
        access: &Access,
        machine: &PairedMachine,
        request: &Envelope,
        wait: Duration,
    ) -> Result<(Envelope, i64), Direct> {
        let Envelope::Request { id: asked, .. } = request else { return Err(Direct::NotDelivered) };
        let sealed = seal(access.app_id, &self.0.signing, machine.id, &machine.sealing, self.0.counter.next(), &request.to_bytes())
            .map_err(|_| Direct::NotDelivered)?;
        let sent = self.0.direct.post(format!("{address}{}", direct::PATH)).json(&sealed).timeout(wait).send().await;
        let response = sent.map_err(|error| if error.is_connect() { Direct::NotDelivered } else { Direct::NoAnswer })?;
        match response.status().as_u16() {
            200 => {}
            403 => {
                let said: Value = response.json().await.unwrap_or(Value::Null);
                return Err(if said["error"] == unimatrix_protocol::NOT_PAIRED_WITH_APP { Direct::NotPaired } else { Direct::NotDelivered });
            }
            // Unreadable, or not opened: the machine did nothing with it.
            400 => return Err(Direct::NotDelivered),
            _ => return Err(Direct::NoAnswer),
        }
        let answer: Sealed = response.json().await.map_err(|_| Direct::NoAnswer)?;
        let opened = open(&answer, access.app_id, &self.0.sealing, &machine.signing).map_err(|_| Direct::NoAnswer)?;
        match Envelope::from_bytes(&opened.body) {
            // An answer to another request, handed back by someone in between, is not this one's.
            Some(Envelope::Activity { id, .. }) if id != Some(*asked) => Err(Direct::NoAnswer),
            Some(Envelope::Response { id, .. }) if id != *asked => Err(Direct::NoAnswer),
            Some(envelope) => Ok((envelope, opened.counter)),
            None => Err(Direct::NoAnswer),
        }
    }

    /// Waits on the direct way until the machine says something changed.
    /// Returns whether it did and the count to wait from next, or `None` when
    /// there is no direct way to it now.
    pub async fn wait_directly(&self, access: &Access, machine: &PairedMachine, since: Option<i64>) -> Option<(bool, i64)> {
        let address = self.direct_way(machine.id).await?;
        let id = Uuid::new_v4();
        let request = Envelope::Request { id, method: "GET".to_string(), path: direct::CHANGES.to_string(), body: None, since, app_version: Some(unimatrix_version::version()) };
        let heard = match self.ask_directly(&address, access, machine, &request, CHANGES_WAIT).await {
            Ok((Envelope::Changed { revision }, _)) => (true, revision),
            Ok((Envelope::Response { revision, .. }, _)) => (false, revision),
            refused => {
                if matches!(refused, Err(Direct::NotPaired)) {
                    self.0.unpaired.lock().expect("unpaired lock").insert(machine.id);
                }
                self.rest(&address);
                return None;
            }
        };
        // A machine that speaks is there to be asked.
        self.heard_from(machine.id);
        Some(heard)
    }

    /// Looks for machines on the same network for as long as the App runs.
    #[cfg(not(target_os = "ios"))]
    pub async fn find_nearby(self) {
        use mdns_sd::{IfKind, ServiceDaemon, ServiceEvent};
        let Ok(daemon) = ServiceDaemon::new() else { return };
        let _ = daemon.disable_interface(IfKind::IPv6);
        let Ok(events) = daemon.browse(direct::SERVICE_TYPE) else { return };
        while let Ok(event) = events.recv_async().await {
            match event {
                ServiceEvent::ServiceResolved(found) => {
                    let addresses: Vec<String> = found
                        .addresses
                        .iter()
                        .filter(|ip| ip.is_ipv4() && !ip.is_loopback())
                        .map(|ip| format!("http://{}:{}", ip.to_ip_addr(), found.port))
                        .collect();
                    let link = self.clone();
                    tokio::spawn(async move { link.meet(found.fullname.clone(), addresses).await });
                }
                ServiceEvent::ServiceRemoved(_, name) => {
                    self.0.nearby.lock().expect("nearby lock").retain(|_, found| found.name != name);
                }
                _ => {}
            }
        }
    }

    /// Asks a machine found on the network which machine it is, at the first
    /// of its addresses that answers. A computer announces all its addresses,
    /// some of which a phone cannot reach.
    #[cfg(not(target_os = "ios"))]
    async fn meet(&self, name: String, addresses: Vec<String>) {
        let tried = addresses.into_iter().map(|address| async move { self.which(&address).await.map(|port| (port, address)) });
        let Some((port, address)) = futures_util::future::join_all(tried).await.into_iter().flatten().next() else { return };
        self.0.resting.lock().expect("resting lock").remove(&address);
        self.0.confirmed.lock().expect("confirmed lock").insert((port.machine_id, address.clone()), port.capabilities);
        self.0.nearby.lock().expect("nearby lock").insert(port.machine_id, Nearby { address, name });
    }

    /// Collects what is waiting for this App at the Task Hub. Answers go to
    /// whoever asked. Returns true when a machine said that something changed.
    pub async fn receive(&self, access: &Access, wait: bool) -> Result<bool, String> {
        let confirmed = std::mem::take(&mut *self.0.received.lock().expect("received lock"));
        let request = RelayReceive { ephemeral: true, device: Some(access.app_id), received: confirmed.clone(), wait };
        let response = match self.post(access, "/v1/relay/receive", &request).await {
            Ok(response) => response,
            Err(reason) => {
                self.0.failed_receive.store(true, std::sync::atomic::Ordering::Relaxed);
                self.0.received.lock().expect("received lock").extend(confirmed);
                return Err(reason);
            }
        };
        let batch: RelayBatch = response.json().await.map_err(|_| {
            self.0.failed_receive.store(true, std::sync::atomic::Ordering::Relaxed);
            "The Task Hub sent an unreadable reply.".to_string()
        })?;
        Ok(self.take_batch(access, batch))
    }

    fn take_batch(&self, access: &Access, batch: RelayBatch) -> bool {
        let mut changed = false;
        if self.0.failed_receive.swap(false, std::sync::atomic::Ordering::Relaxed) {
            self.0.recovered.send_modify(|n| *n += 1);
        }
        for message in batch.ephemeral {
            let Some(machine) = self.machine(message.from) else { continue };
            let Ok(opened) = open(&message, access.app_id, &self.0.sealing, &machine.signing) else { continue };
            let Some(Envelope::Activity { id: None, lease, complete, generation, seq, items }) = Envelope::from_bytes(&opened.body) else { continue };
            let watch = *self.0.watching.borrow();
            let leases = self.0.remote.lock().unwrap();
            if !watch.until.is_some_and(|end| end > tokio::time::Instant::now()) ||
                !leases.get(&machine.id).is_some_and(|r| r.epoch == watch.epoch && r.id == lease && r.until.is_none_or(|end| end > Instant::now())) {
                continue;
            }
            self.heard_from(machine.id);
            if self.take_activity(machine.id, generation, seq, items, opened.counter, complete).is_some() {
                self.0.arrivals.lock().unwrap().insert(machine.id);
                self.0.arrived.notify_one();
            }
        }
        for item in batch.messages {
            self.0.received.lock().expect("received lock").push(item.id);
            // Only a machine this App paired with can have written something it will read.
            let Some(machine) = self.machine(item.message.from) else { continue };
            let Ok(opened) = open(&item.message, access.app_id, &self.0.sealing, &machine.signing) else { continue };
            // A machine that speaks is there to be asked, whatever it left unanswered before.
            self.heard_from(machine.id);
            match Envelope::from_bytes(&opened.body) {
                Some(Envelope::Response { id, status, body, revision, unchanged }) => {
                    if let Some(asker) = self.0.waiting.lock().expect("waiting lock").remove(&id) {
                        let _ = asker.send(Answer { counter: opened.counter, status, body, revision, unchanged });
                    }
                }
                Some(Envelope::Changed { .. }) => changed = true,
                _ => {}
            }
        }
        changed
    }

    /// Notes that a machine holds the Cards and projects its answer to `path` names as its own, and keeps that.
    fn learn(&self, machine: Uuid, path: &str, body: &Value) {
        if self.note(machine, path, body) {
            self.keep_soon();
        }
    }

    /// Notes it, and returns whether any of it was new. What another paired machine holds stays there, whoever else
    /// names it, so nothing meant for one machine goes to another that only knows an ID of it. Nothing moves between
    /// machines either: a project added on another computer gets an ID of its own there, and so do its Cards.
    fn note(&self, machine: Uuid, path: &str, body: &Value) -> bool {
        let named: Vec<Uuid> = own_ids(path, body).into_iter().filter_map(|id| id.parse().ok()).collect();
        if named.is_empty() {
            return false;
        }
        let paired: HashSet<Uuid> = self.machines().iter().map(|machine| machine.id).collect();
        let mut places = self.0.places.lock().expect("places lock");
        let mut news = false;
        for id in named.iter().map(Uuid::to_string) {
            if places.get(&id).is_some_and(|holder| *holder == machine || paired.contains(holder)) {
                continue;
            }
            places.insert(id, machine);
            news = true;
        }
        if news {
            self.0.unsaved.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        news
    }

    /// Notes what each paired machine's last answers name. Of two that name the same, the one paired first has it.
    fn relearn(&self) {
        let last = self.0.last.lock().expect("last lock");
        for machine in self.machines() {
            for ((_, key), (_, body)) in last.iter().filter(|((from, _), _)| *from == machine.id) {
                self.note(machine.id, path_of(key), body);
            }
        }
    }

    /// The paired machine that holds a Card or a project, as far as this App has learned.
    fn holder(&self, named: &str) -> Option<PairedMachine> {
        let id = named.parse::<Uuid>().ok()?.to_string();
        let holder = self.0.places.lock().expect("places lock").get(&id).copied()?;
        self.machine(holder)
    }

    /// A machine's answer to `path` as the App shows it: without the rows that name a conversation or a project another
    /// paired machine holds. A machine lists only what is in its own projects, a room's conversations included, so a row
    /// like that is none of its own, even when the conversation in it is.
    fn own_rows(&self, machine: Uuid, path: &str, rows: &[Value]) -> Vec<Value> {
        let Some(names) = own_fields(path) else { return rows.to_vec() };
        let paired: HashSet<Uuid> = self.machines().iter().map(|machine| machine.id).collect();
        let places = self.0.places.lock().expect("places lock");
        let elsewhere = |id: &str| {
            let holder = id.parse::<Uuid>().ok().and_then(|id| places.get(&id.to_string()).copied());
            holder.is_some_and(|holder| holder != machine && paired.contains(&holder))
        };
        rows.iter().filter(|&row| !names.iter().any(|name| row[*name].as_str().is_some_and(&elsewhere))).cloned().collect()
    }

    /// Keep a live snapshot across silence until a successful read or push replaces it.
    async fn read(&self, access: &Access, machine: &PairedMachine, path: &str) -> Option<Value> {
        let before = (path == ACTIVITY).then(|| self.position(machine.id));
        if path == ACTIVITY {
            let granted = self.granted(machine.id);
            if let Some(activity) = self.0.activity.lock().unwrap().get(&machine.id)
                .filter(|a| granted || a.pushing && a.at.elapsed() < CHANGES_WAIT)
            {
                return Some(Value::Array(activity.current()));
            }
        }
        let last = || {
            if path == ACTIVITY {
                return self.0.activity.lock().unwrap().get(&machine.id).map(|a| Value::Array(a.current()));
            }
            self.0.last.lock().expect("last lock").get(&(machine.id, path.to_string())).map(|(_, body)| body.clone())
        };
        if !self.askable(machine.id).await {
            return last();
        }
        let answer = self.ask(access, machine, "GET", path, None).await;
        if let Some(position) = before {
            let mut cache = self.0.activity.lock().unwrap();
            if let Some(current) = cache.get_mut(&machine.id) {
                if position != Some((current.generation, current.seq, current.counter)) || current.pushing {
                    return Some(Value::Array(current.current()));
                }
                if let Ok((200, Value::Array(items))) = &answer {
                    current.items = items.clone();
                    current.at = Instant::now();
                    // A read has no sequence. Allow reconciliation even at the previous sequence.
                    current.complete = false;
                }
            }
        }
        match answer {
            Ok((200, body)) => Some(body),
            _ => last(),
        }
    }

    /// Whether a machine may answer now. One that was silent a moment ago, or that the Task Hub counts off, is not waited
    /// for.
    pub(crate) async fn askable(&self, machine: Uuid) -> bool {
        let resting = self.0.quiet.lock().expect("quiet lock").get(&machine).is_some_and(|until| *until > Instant::now());
        // The Task Hub counts it off, so a message would only wait there for it.
        let off = self.0.presence.lock().expect("presence lock").get(&machine) == Some(&false);
        // Silent through the Task Hub, but perhaps there directly.
        !(resting || off) || self.direct_way(machine).await.is_some()
    }

    /// What a machine says about itself, and whether it said so now: what it said last when it does not answer. One that
    /// has to answer is asked also when it is not [`Self::askable`].
    pub(crate) async fn about_now(&self, access: &Access, machine: &PairedMachine, has_to: bool) -> (bool, Option<Value>) {
        if has_to || self.askable(machine.id).await {
            if let Ok((200, body)) = self.ask_ahead(access, machine, "GET", ABOUT, None).await {
                return (true, Some(body));
            }
        }
        let last = self.0.last.lock().expect("last lock").get(&(machine.id, ABOUT.to_string())).map(|(_, body)| body.clone());
        (false, last)
    }

    /// What a machine says about itself: its name and version. What it said last
    /// while it is not answering.
    pub async fn about(&self, access: &Access, machine: &PairedMachine) -> Option<Value> {
        self.read(access, machine, ABOUT).await
    }

    /// What a machine says about itself, asked only where it can be asked directly: for one the Task Hub counts
    /// off or does not list, so the Task Hub could not carry it. What it said last otherwise.
    pub(crate) async fn about_directly(&self, access: &Access, machine: &PairedMachine) -> Option<Value> {
        // Asked with no way to it, a machine would be left alone for a while as one that did not answer.
        if self.direct_way(machine.id).await.is_some() {
            let directly = Access { hub: None, ..access.clone() };
            if let Ok((200, body)) = self.ask(&directly, machine, "GET", ABOUT, None).await {
                return Some(body);
            }
        }
        self.0.last.lock().expect("last lock").get(&(machine.id, ABOUT.to_string())).map(|(_, body)| body.clone())
    }

    /// Whether a machine takes the name of who pressed, signed with an instruction. One from before would
    /// refuse a signature over a field it does not know, so it is asked what it takes: once, while it does,
    /// and again a while later while it does not, as it may have been updated.
    pub async fn takes_names(&self, access: &Access, machine: &PairedMachine) -> bool {
        let known = self.0.named.lock().expect("named lock").get(&machine.id).copied();
        match known {
            Some((true, _)) => return true,
            Some((false, at)) if at.elapsed() < NAMED_AGAIN_AFTER => return false,
            _ => {}
        }
        // One that does not answer just now is asked again next time.
        let Some(about) = self.about(access, machine).await else { return false };
        let named = about["named"] == true;
        self.0.named.lock().expect("named lock").insert(machine.id, (named, Instant::now()));
        named
    }

    /// Whether a machine takes reasoning effort signed with an instruction. Older Bridges drop unknown
    /// fields before verifying signatures, so only send `effort` once `/v1/about` advertises `"effort": true`.
    pub async fn takes_effort(&self, access: &Access, machine: &PairedMachine) -> bool {
        let known = self.0.effort.lock().expect("effort lock").get(&machine.id).copied();
        match known {
            Some((true, _)) => return true,
            Some((false, at)) if at.elapsed() < NAMED_AGAIN_AFTER => return false,
            _ => {}
        }
        let Some(about) = self.about(access, machine).await else { return false };
        let effort = about["effort"] == true;
        self.0.effort.lock().expect("effort lock").insert(machine.id, (effort, Instant::now()));
        effort
    }

    /// Whether a machine hears a recording of up to five minutes, in pieces, with the times of their words
    /// (`"voice_pieces": true` on `/v1/about`). One that does is not asked again. One from before, or that does
    /// not answer now, is asked at the next recording, as it may have been updated.
    pub async fn takes_pieces(&self, access: &Access, machine: &PairedMachine) -> bool {
        if self.0.pieces.lock().expect("pieces lock").contains(&machine.id) {
            return true;
        }
        let Some(about) = self.about(access, machine).await else { return false };
        let pieces = about["voice_pieces"] == true;
        if pieces {
            self.0.pieces.lock().expect("pieces lock").insert(machine.id);
        }
        pieces
    }

    /// The same list from every paired machine, as one list.
    async fn everywhere(&self, access: &Access, path: &str) -> Value {
        let machines = self.machines();
        let answers = futures_util::future::join_all(machines.iter().map(|machine| self.read(access, machine, path))).await;
        // Taken together once all of them were learned from.
        Value::Array(machines.iter().zip(&answers).filter_map(|(machine, answer)| Some(self.own_rows(machine.id, path, answer.as_ref()?.as_array()?))).flatten().collect())
    }

    /// The machine that holds what a request is about.
    async fn place(&self, access: &Access, method: &str, path: &str, body: Option<&Value>) -> Result<PairedMachine, String> {
        let named = if method == "POST" && path == "/v1/cards" {
            body.and_then(|body| body["project_id"].as_str()).map(str::to_string)
        } else {
            path.split('/').nth(3).map(str::to_string)
        };
        let named = named.ok_or("that request names no Card or project")?;
        if self.holder(&named).is_none() {
            // Not seen yet in this run of the App, so look at what the machines have.
            self.everywhere(access, "/v1/projects").await;
            self.everywhere(access, "/v1/cards").await;
        }
        let machines = self.machines();
        match self.holder(&named) {
            Some(machine) => Ok(machine),
            // A Card that is not on the Board, such as a Plan, on the only machine there is.
            None if machines.len() == 1 => Ok(machines[0].clone()),
            None => Err("The machine that holds this is not answering.".to_string()),
        }
    }

    /// A room as every machine that holds it says: the newest record, every post once, each ask as
    /// far as any machine has seen it end, each member's state as its own machine says, and which
    /// machines nobody could reach.
    pub async fn room(&self, access: &Access, id: &str) -> Result<Value, String> {
        let path = format!("/v1/rooms/{id}");
        let machines = self.machines();
        let answers = futures_util::future::join_all(machines.iter().map(|machine| self.read(access, machine, &path))).await;
        let held: Vec<Value> = answers.into_iter().flatten().filter(|answer| answer["record"].is_object()).collect();
        merge_room(held).ok_or_else(|| "No machine that holds this room is answering.".to_string())
    }

    /// The machines that hold a room, as they said when it was read. None for the id of anything else.
    pub(crate) fn machines_of_room(&self, id: Uuid) -> Vec<PairedMachine> {
        let path = format!("/v1/rooms/{id}");
        let machines = self.machines();
        let last = self.0.last.lock().expect("last lock");
        machines.into_iter().filter(|machine| last.get(&(machine.id, path.clone())).is_some_and(|(_, held)| held["record"].is_object())).collect()
    }

    /// Answers a request from the page about Cards, projects or sessions.
    pub async fn call(&self, access: &Access, method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
        if method == "GET" && matches!(path, "/v1/cards" | "/v1/images" | "/v1/projects" | "/v1/sessions" | "/v1/models" | "/v1/voices" | "/v1/rooms" | "/v1/scheduled" | "/v1/tasks/history" | ACTIVITY | SECRET_USES | SECRET_GRANTS | DECISIONS | USAGE | USAGE_NOW) {
            return Ok(self.everywhere(access, path).await);
        }
        if method == "GET" && path.split('?').next() == Some(SPOKEN) {
            return Ok(self.everywhere(access, path).await);
        }
        if let Some(room) = path.strip_prefix("/v1/rooms/").filter(|room| method == "GET" && !room.contains('/')) {
            return self.room(access, room).await;
        }
        let machine = self.place(access, method, path, body.as_ref()).await?;
        let (status, value) = self.ask(access, &machine, method, path, body).await?;
        if status < 400 {
            Ok(value)
        } else {
            Err(value["error"].as_str().map(str::to_string).unwrap_or_else(|| format!("{} refused that ({status}).", machine.name)))
        }
    }

    /// The machine a Card is on, for signing an instruction to it.
    pub async fn machine_of_card(&self, access: &Access, card_id: Uuid) -> Result<PairedMachine, String> {
        self.place(access, "GET", &format!("/v1/cards/{card_id}"), None).await
    }

    /// The machine a project is on.
    pub async fn machine_of_project(&self, access: &Access, project_id: Uuid) -> Result<PairedMachine, String> {
        self.place(access, "GET", &format!("/v1/projects/{project_id}"), None).await
    }
}

/// What is said of a machine that sent nothing back in time.
fn not_answering(machine: &PairedMachine) -> String {
    format!("{} is not answering.", machine.name)
}

/// Whether a path is one conversation's, as in `/v1/cards/{id}`.
fn is_conversation(path: &str) -> bool {
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    matches!(parts.as_slice(), ["v1", "cards", id] if id.parse::<Uuid>().is_ok())
}

/// The path an answer kept under `key` was asked for by.
fn path_of(key: &str) -> &str {
    key.strip_suffix(PART_KEY).unwrap_or(key)
}

/// Cuts a newest part back to its newest `last` messages, and to no more than a machine sends of one, once later messages
/// made it twice as many or large. It keeps the first message still queued, which the next read asks after. What goes
/// counts as earlier. A copy that does not say what is `earlier` is the whole conversation, from a machine from before
/// parts, and stays: the rest could not be asked for again.
fn cut_back(part: &mut Value, last: usize) {
    let (Some(earlier), Some(messages)) = (part["earlier"].as_u64(), part["messages"].as_array()) else { return };
    let sizes: Vec<usize> = messages.iter().map(|message| message.to_string().len() + 1).collect();
    if messages.len() <= 2 * last && sizes.iter().sum::<usize>() <= PART_GROWS_TO {
        return;
    }
    let mut first = messages.len().saturating_sub(last);
    let mut size: usize = sizes[first..].iter().sum();
    while size > PART_BYTES && first + 1 < messages.len() {
        size -= sizes[first];
        first += 1;
    }
    let first = messages.iter().position(|message| message["queued"] == true).map_or(first, |queued| first.min(queued));
    let pictures = part["pictures_before"].as_u64().unwrap_or(0) + messages[..first].iter().filter(|message| shows_a_picture(message)).count() as u64;
    part["earlier"] = (earlier + first as u64).into();
    part["pictures_before"] = pictures.into();
    if let Some(messages) = part["messages"].as_array_mut() {
        messages.drain(..first);
    }
}

/// Whether a message is a picture its agent showed, as a machine counts them in `pictures_before`: not a whiteboard, or
/// anything else the user sent.
fn shows_a_picture(message: &Value) -> bool {
    let tag = || serde_json::from_str::<Value>(message["text"].as_str().unwrap_or_default()).unwrap_or_default();
    message["role"] == "image" && tag()["whiteboard"] != true
}

/// Where a row that is a Card or a project names itself and its project.
const ITSELF: [&str; 2] = ["id", "project_id"];
/// Where a row about something else names the Card and the project it belongs to.
const BELONGS_TO: [&str; 2] = ["card_id", "project_id"];

/// The fields in which each row of an answer to `path` names a Card and a project of its machine's: its own ID and its
/// project's where it is one of them, and where it is about one, those it belongs to. `None` where the rows name none,
/// or where that says nothing of whose they are, as in a room. What is learned from a list and what is shown of it
/// both go by these.
fn own_fields(path: &str) -> Option<[&'static str; 2]> {
    match parts(path).as_slice() {
        ["projects"] | ["cards"] | ["cards", _, "name"] => Some(ITSELF),
        ["projects", _, "tasks", ..]
        | ["tasks", "history"]
        | ["scheduled" | "activity" | "sessions" | "images" | "spoken" | "decisions" | "secret-uses" | "secret-grants"] => Some(BELONGS_TO),
        _ => None,
    }
}

/// The parts of a path after `/v1`, without its query.
fn parts(path: &str) -> Vec<&str> {
    path.split('?').next().unwrap_or_default().split('/').skip(2).collect()
}

/// The IDs of the Cards and projects an answer to `path` names as its machine's own: those it lists, and those the rows
/// of its other lists belong to. Any other ID in an answer says nothing of where a thing is, such as that of a message,
/// a picture or a session, or one in what an agent wrote. A room's answer names every member's project, whichever
/// machine gave it, so nothing is taken from it: its conversations are in `/v1/cards`. A board card is asked for through
/// its project, so its own ID is not needed.
fn own_ids<'a>(path: &str, body: &'a Value) -> Vec<&'a str> {
    fn fields<'v>(rows: &[&'v Value], names: [&str; 2]) -> Vec<&'v str> {
        rows.iter().copied().flat_map(|row| names.map(|name| row[name].as_str())).flatten().collect()
    }
    fn rows(body: &Value) -> Vec<&Value> {
        match body {
            Value::Array(rows) => rows.iter().collect(),
            one => vec![one],
        }
    }
    match parts(path).as_slice() {
        ["cards", _]
        | ["cards", _, "instructions" | "close" | "terminal"]
        | ["projects", _, "sessions", _, "continue"]
        | ["projects", _, "tasks", "start"] => {
            // The conversation, the one in its place once a Director started over, and the board cards it was started for.
            let mut ids = fields(&[&body["card"], &body["director"]], ITSELF);
            ids.extend(fields(&rows(&body["tasks"]), BELONGS_TO));
            ids
        }
        _ => own_fields(path).map_or_else(Vec::new, |names| fields(&rows(body), names)),
    }
}

/// Puts a file in place of the one before all at once, so a run that ends while writing leaves that. Returns whether
/// it could.
fn replace_file(path: &std::path::Path, bytes: &[u8]) -> bool {
    let part = path.with_extension("json.part");
    std::fs::write(&part, bytes).is_ok() && std::fs::rename(&part, path).is_ok()
}

/// One room from what each machine holding it answered. A member's state comes from its own machine;
/// a machine counts as out of reach when it did not answer and every machine that did says it could
/// not reach it, in the words of the first.
fn merge_room(held: Vec<Value>) -> Option<Value> {
    let newest = held.iter().max_by_key(|answer| answer["version"].as_i64().unwrap_or_default())?.clone();
    let mut posts: Vec<Value> = Vec::new();
    let mut asks: Vec<Value> = Vec::new();
    let mut members: Vec<Value> = Vec::new();
    let answered: Vec<String> = held.iter().filter_map(|answer| answer["machine_id"].as_str().map(str::to_string)).collect();
    for answer in &held {
        for post in answer["posts"].as_array().into_iter().flatten() {
            if !posts.iter().any(|known| known["id"] == post["id"]) {
                posts.push(post.clone());
            }
        }
        for ask in answer["asks"].as_array().into_iter().flatten() {
            match asks.iter_mut().find(|known| known["post_id"] == ask["post_id"] && known["asked"] == ask["asked"]) {
                Some(known) if known["state"] == "open" && ask["state"] != "open" => *known = ask.clone(),
                Some(_) => {}
                None => asks.push(ask.clone()),
            }
        }
        let machine = answer["machine_id"].as_str().unwrap_or_default();
        for member in answer["members"].as_array().into_iter().flatten() {
            if member["member"].as_str().is_some_and(|key| key.starts_with(machine)) {
                members.push(member.clone());
            }
        }
    }
    posts.sort_by_key(|post| post["at"].as_i64().unwrap_or_default());
    let machines: Vec<String> = newest["record"]["room"]["members"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|member| member["machine_id"].as_str().map(str::to_string))
        .fold(Vec::new(), |mut seen, machine| {
            if !seen.contains(&machine) {
                seen.push(machine);
            }
            seen
        });
    let mut reach: Vec<Value> = Vec::new();
    for machine in machines.iter().filter(|machine| !answered.contains(machine)) {
        let said: Vec<&str> = held
            .iter()
            .filter_map(|answer| answer["reach"].as_array()?.iter().find(|row| row["machine_id"].as_str() == Some(machine))?["problem"].as_str())
            .collect();
        if !said.is_empty() && said.len() == held.len() {
            reach.push(serde_json::json!({ "machine_id": machine, "problem": said[0] }));
        }
    }
    let mut room = newest;
    room["posts"] = Value::Array(posts);
    room["asks"] = Value::Array(asks);
    room["members"] = Value::Array(members);
    room["reach"] = Value::Array(reach);
    room["answered"] = serde_json::json!(answered);
    Some(room)
}

/// How long to wait for a machine's answer. Turning a recording into text can take as long
/// as the recording took, and saying a sentence a good part of its length.
fn answer_wait(path: &str) -> Duration {
    if transcribes(path) {
        Duration::from_secs(TRANSCRIBE_WAIT_SECS)
    } else if speaks(path) {
        Duration::from_secs(SPEAK_WAIT_SECS)
    } else if let Some(secs) = image_wait_secs(path) {
        Duration::from_secs(secs)
    } else {
        ANSWER_WAIT
    }
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|elapsed| elapsed.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A press waits for the message being sent and at most one read, not for every read queued for its machine.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_press_goes_ahead_of_the_reads_waiting_for_its_machine() {
        let lane = Arc::new(Lane::default());
        let went = Arc::new(Mutex::new(Vec::new()));
        let sending = lane.turn(false).await;
        let mut waiting = Vec::new();
        for (name, press) in [("read 1", false), ("read 2", false), ("read 3", false), ("press", true)] {
            let (lane, went) = (lane.clone(), went.clone());
            waiting.push(tokio::spawn(async move {
                let _turn = lane.turn(press).await;
                went.lock().unwrap().push(name);
                tokio::time::sleep(Duration::from_millis(20)).await;
            }));
            // Each is waiting before the next one comes.
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        drop(sending);
        for one in waiting {
            one.await.unwrap();
        }
        assert_eq!(*went.lock().unwrap(), ["read 1", "press", "read 2", "read 3"]);
    }

    #[test]
    fn voice_work_is_waited_for_longer_than_other_requests() {
        assert_eq!(answer_wait("/v1/cards/1/voice/transcribe"), Duration::from_secs(TRANSCRIBE_WAIT_SECS));
        assert_eq!(answer_wait("/v1/projects/1/voice/speak"), Duration::from_secs(SPEAK_WAIT_SECS));
        assert_eq!(answer_wait("/v1/cards/1/messages"), ANSWER_WAIT);
        assert!(ANSWER_WAIT < Duration::from_secs(SPEAK_WAIT_SECS));
    }
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, Ordering};
    use unimatrix_bridge_core::Engine;
    use unimatrix_protocol::{
        generate_key, Access as Allowed, AppIdentity, AppMachines, AppRegisterRequest, Harness, PairingClaimRequest, PairingClaimResponse, PairingCode,
    };

    /// This App registered with the Task Hub at `hub` by its key, as `AppState::reach` does it.
    async fn registered(http: &reqwest::Client, hub: &str, key: &ed25519_dalek::SigningKey) -> Access {
        let app_id = Uuid::new_v4();
        let request = AppRegisterRequest::signed(key, app_id, now());
        let answer: Value = http.post(format!("{hub}/v1/app/register")).json(&request).send().await.unwrap().json().await.unwrap();
        Access { app_id, hub: Some(Hub { url: hub.to_string(), token: answer["token"].as_str().unwrap().to_string() }) }
    }

    /// Tells the Task Hub which machines this App holds, as `AppState::name_machines` does it.
    async fn name_machines(link: &Link, access: &Access) {
        let machines = AppMachines { machines: link.machines().into_iter().map(|machine| machine.id).collect() };
        let response = link.0.http.put(format!("{}/v1/app/machines", access.hub.as_ref().unwrap().url)).bearer_auth(&access.hub.as_ref().unwrap().token).json(&machines).send().await.unwrap();
        assert!(response.status().is_success());
    }

    /// A Task Hub, a machine with one project, and this App's link, paired and listening.
    struct World {
        link: Link,
        access: Access,
        engine: Engine,
        told_of_a_change: Arc<AtomicBool>,
        _dirs: Vec<tempfile::TempDir>,
    }

    async fn world() -> World {
        world_with(unimatrix_hub::Push::none()).await
    }

    async fn world_with(push: unimatrix_hub::Push) -> World {
        world_at(push, None).await
    }

    #[derive(Clone, Default)]
    struct HubProbe {
        rollback: bool,
        old: bool,
        posts: Arc<std::sync::atomic::AtomicUsize>,
    }

    async fn world_at(push: unimatrix_hub::Push, probe: Option<HubProbe>) -> World {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hub = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let task_hub = unimatrix_hub::Hub::open(":memory:").unwrap().with_push(push);
        if let Some(probe) = probe {
            use axum::{middleware::{from_fn, Next}, extract::Request, response::IntoResponse};
            let routes = unimatrix_hub::router(task_hub).layer(from_fn(move |request: Request, next: Next| {
                let probe = probe.clone();
                async move {
                    let poll = request.uri().path() == "/v1/machine/poll";
                    if request.uri().path() == "/v1/relay/ephemeral" {
                        probe.posts.fetch_add(1, Ordering::SeqCst);
                        if probe.rollback { return axum::http::StatusCode::NOT_FOUND.into_response(); }
                    }
                    let response = next.run(request).await;
                    if poll && probe.old {
                        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
                        let mut body: Value = serde_json::from_slice(&bytes).unwrap();
                        body.as_object_mut().unwrap().remove("capabilities");
                        return axum::Json(body).into_response();
                    }
                    response
                }
            }));
            tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        } else {
            tokio::spawn(async move { unimatrix_hub::serve(listener, task_hub).await.unwrap() });
        }

        let http = reqwest::Client::new();
        let key = generate_key();
        let access = registered(&http, &hub, &key).await;

        let (data, folder, app_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let engine = Engine::open(data.path()).unwrap();
        engine.set_hub_url(&hub).unwrap();
        engine.add_project("Sample", folder.path().to_str().unwrap(), Harness::Claude, Allowed::EditFolder).unwrap();
        let link = Link::open(app_dir.path(), http.clone(), key, SealingKey::generate());
        // Only through the Task Hub, unless a test opens the direct way.
        link.use_discovery_dir(None);

        // Pairing, as `pair_machine` does it with the QR code a phone scans.
        let shown = engine.start_pairing();
        engine.poll_once().await.unwrap();
        let code = PairingCode::decode(&shown.code).unwrap();
        let identity = AppIdentity { device_name: "TEST".to_string(), account_email: String::new() };
        let keys = link.keys();
        let claim = PairingClaimRequest {
            pairing_id: code.pairing_id(),
            app_id: access.app_id,
            mac: code.mac(access.app_id, &keys, &identity),
            identity,
            app_public_key: keys.signing,
            app_sealing_key: keys.sealing,
        };
        let reply: PairingClaimResponse = link.post(&access, "/v1/pairing/claim", &claim).await.unwrap().json().await.unwrap();
        assert!(code.matches_machine(&reply.keys()));
        let machine = reply.keys();
        link.remember(PairedMachine { id: reply.machine_id, name: reply.machine_name, signing: machine.signing, sealing: machine.sealing }).unwrap();
        name_machines(&link, &access).await;
        engine.poll_once().await.unwrap();
        // Report the newly trusted App to the Task Hub before tests send through it.
        engine.poll_once().await.unwrap();

        // The machine and the App both listen, as they do when the programs run.
        tokio::spawn(engine.clone().run_forever());
        let told_of_a_change = Arc::new(AtomicBool::new(false));
        {
            let (link, access, told) = (link.clone(), access.clone(), told_of_a_change.clone());
            tokio::spawn(async move {
                loop {
                    match link.receive(&access, true).await {
                        Ok(true) => told.store(true, Ordering::SeqCst),
                        Ok(false) => {}
                        Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
                    }
                }
            });
        }
        World { link, access, engine, told_of_a_change, _dirs: vec![data, folder, app_dir] }
    }

    /// A stand-in for Google's token service and Firebase, which keeps what it is sent.
    async fn fake_firebase() -> (unimatrix_hub::Push, Arc<Mutex<Vec<Value>>>) {
        use axum::{routing::post, Json, Router};
        let sent: Arc<Mutex<Vec<Value>>> = Arc::default();
        let record = sent.clone();
        let routes = Router::new()
            .route("/token", post(|| async { Json(json!({ "access_token": "granted", "expires_in": 3600 })) }))
            .route("/send", post(move |Json(body): Json<Value>| {
                record.lock().unwrap().push(body);
                async { "{}" }
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        // The Task Hub's own test key, which signs nothing real.
        let credentials = json!({
            "project_id": "unimatrix-test", "client_email": "hub@unimatrix-test.iam.gserviceaccount.com",
            "private_key": include_str!("../../../hub/src/test_key.pem"), "token_uri": format!("{base}/token"),
        });
        (unimatrix_hub::Push::fcm(&credentials.to_string()).unwrap().sending_to(&format!("{base}/send")), sent)
    }

    /// The whole way of an alert: a machine's run ends with the Card needing its user, the
    /// machine seals a note for the App, the Task Hub hands it to the push service as it came,
    /// and only this App's key opens it on the phone.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_card_that_needs_the_user_reaches_the_phone_sealed() {
        let (push, pushed) = fake_firebase().await;
        let world = world_with(push).await;
        let registered: Value = world
            .link
            .post(&world.access, "/v1/relay/receive", &RelayReceive { ephemeral: false, device: Some(world.access.app_id), received: vec![], wait: false })
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(registered["messages"].is_array());
        let token = json!({ "app_id": world.access.app_id, "kind": "fcm", "token": "phone-1" });
        let answer: Value = world
            .link
            .0
            .http
            .put(format!("{}/v1/push", world.access.hub.as_ref().unwrap().url))
            .bearer_auth(&world.access.hub.as_ref().unwrap().token)
            .json(&token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(answer["delivers"], true);

        // A session from a terminal, made a Card, then a reply whose run fails: its folder has gone.
        let (home, folder) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let folder_text = folder.path().to_string_lossy().into_owned();
        let project = world.engine.add_project("Game", &folder_text, Harness::Claude, Allowed::EditFolder).unwrap();
        world.engine.use_session_homes(unimatrix_bridge_core::Homes { claude: Some(home.path().to_path_buf()), codex: None, agy: None });
        let name: String = folder_text.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let place = home.path().join("projects").join(name);
        std::fs::create_dir_all(&place).unwrap();
        let lines = [
            json!({"type":"user","entrypoint":"cli","message":{"content":"Fix the jump"}}),
            json!({"type":"assistant","message":{"content":[{"type":"text","text":"Fixed. Commit?"}]}}),
        ];
        std::fs::write(place.join("term-1.jsonl"), lines.iter().map(|line| format!("{line}\n")).collect::<String>()).unwrap();
        let card = world.link.call(&world.access, "POST", &format!("/v1/projects/{}/sessions/term-1/continue", project.id), None).await.unwrap();
        let card_id: Uuid = card["card"]["id"].as_str().unwrap().parse().unwrap();
        drop(folder);

        let machine = world.link.machine_of_card(&world.access, card_id).await.unwrap();
        let target = unimatrix_protocol::Target {
            machine_id: machine.id,
            machine_name: card["card"]["machine_name"].as_str().unwrap().to_string(),
            project_id: project.id,
            project_name: "Game".to_string(),
            card_id,
            session_id: Some("term-1".to_string()),
            model: None,
            effort: None,
            from: None,
        };
        let reply = unimatrix_protocol::SignedInstruction::sign(
            &world.link.0.signing, unimatrix_protocol::InstructionKind::Message, world.access.app_id, target, None, None, "Yes".into(),
        );
        world.link.call(&world.access, "POST", &format!("/v1/cards/{card_id}/instructions"), Some(serde_json::to_value(reply).unwrap())).await.unwrap();

        for _ in 0..100 {
            if !pushed.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let body = pushed.lock().unwrap().first().cloned().expect("the phone was woken");
        assert_eq!(body["message"]["token"], "phone-1");
        let carried = body["message"]["data"]["sealed"].as_str().unwrap();
        assert!(!carried.contains("Game") && !carried.contains("jump"), "the push service cannot read it");

        let sealed: unimatrix_protocol::Sealed = serde_json::from_str(carried).unwrap();
        let opened = open(&sealed, world.access.app_id, &world.link.0.sealing, &machine.signing).unwrap();
        let Some(Envelope::Alert(alert)) = Envelope::from_bytes(&opened.body) else { panic!("not an alert") };
        let shown = crate::alerts::notice(&alert);
        assert_eq!((shown.title.as_str(), shown.summary.as_str(), shown.card), ("Fix the jump", "Game · Your turn", card_id));
        assert!(shown.text.contains("does not exist"), "{}", shown.text);
    }

    /// A PNG of noise, which does not compress: about `side`² × 3 bytes.
    fn noise_png(side: u32) -> Vec<u8> {
        let mut seed: u32 = 0x9e37_79b9;
        let picture = image::RgbImage::from_fn(side, side, |_, _| {
            let mut next = || {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            };
            image::Rgb([next(), next(), next()])
        });
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(picture).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        png
    }

    /// The whole way of an image an agent showed: the machine lists it and makes its copies, they
    /// cross the Task Hub sealed and are checked by hash here, an original as large as an agent may
    /// show arrives whole, nothing of it stays in the link's memory, and it all still shows once the
    /// machine is gone.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_agents_image_reaches_files_through_the_task_hub_whole_and_stays() {
        use crate::files::{Files, Machines, Which};
        let world = world().await;
        let projects = world.link.call(&world.access, "GET", "/v1/projects", None).await.unwrap();
        let card = world.link.call(&world.access, "POST", "/v1/cards", Some(json!({ "project_id": projects[0]["id"], "title": "Checkout" }))).await.unwrap();
        let card_id: Uuid = card["id"].as_str().unwrap().parse().unwrap();
        let png = noise_png(1150);
        assert!(png.len() > 3_900_000 && png.len() as u64 <= unimatrix_bridge_core::images::MAX_BYTES, "{}", png.len());
        let picture = unimatrix_bridge_core::images::Picture { bytes: png.clone(), kind: unimatrix_bridge_core::images::Kind::Png, name: "render.png".into() };
        let id = unimatrix_bridge_core::images::keep(&world._dirs[0].path().join("images"), card_id, &picture).unwrap();
        let shown = unimatrix_protocol::RunEvent {
            event_id: Uuid::new_v4(),
            instruction_id: Uuid::new_v4(),
            card_id,
            kind: unimatrix_protocol::RunEventKind::Image { id, name: "render.png".into(), caption: "The render".into(), number: None, whiteboard: false, pasted: false, file: false },
        };
        world.engine.cards().record(&shown).unwrap();

        let device = tempfile::tempdir().unwrap();
        let files = Files::open(device.path());
        let listed = files.list(&world.link.call(&world.access, "GET", "/v1/images", None).await.unwrap());
        assert_eq!((listed[0]["id"].as_str(), listed[0]["caption"].as_str()), (Some(id.to_string().as_str()), Some("The render")));
        assert_eq!((listed[0]["conversation"].as_str(), listed[0]["thumb"].as_bool()), (Some("Checkout"), Some(false)));

        let machines = Machines { link: &world.link, access: world.access.clone() };
        assert!(files.pass(&machines).await, "the thumbnail and the display copy are kept");
        let listed = files.list(&json!([]));
        assert_eq!((listed[0]["thumb"].as_bool(), listed[0]["display"].as_bool()), (Some(true), Some(true)));
        let display = files.get(&machines, card_id, id, Which::Display, None).await.unwrap();
        let bytes = data_encoding::BASE64.decode(display.data.as_bytes()).unwrap();
        let picture = image::load_from_memory(&bytes).unwrap();
        assert_eq!((display.media_type.as_str(), display.original, picture.width()), ("image/webp", false, 1150), "smaller than 1600 px keeps its size");
        let original = files.get(&machines, card_id, id, Which::Original, None).await.unwrap();
        assert_eq!(data_encoding::BASE64.decode(original.data.as_bytes()).unwrap(), png, "4 MB, whole, through the Task Hub");
        assert!(!world.link.0.last.lock().unwrap().keys().any(|(_, path)| path.contains("/images/")), "kept on the device, not in memory");

        // The machine is gone, and every copy still shows.
        let machine = world.link.machine_of_card(&world.access, card_id).await.unwrap();
        world.link.forget(machine.id).unwrap();
        for which in [Which::Thumb, Which::Display, Which::Original] {
            assert!(files.get(&machines, card_id, id, which, None).await.is_ok(), "{which:?}");
        }
    }

    /// The other way: a picture as large as a machine keeps, pasted on a whiteboard or sent as its
    /// snapshot, crosses the Task Hub sealed in one request and is kept whole.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_whiteboard_picture_as_large_as_a_machine_keeps_reaches_it_through_the_task_hub() {
        let world = world().await;
        let projects = world.link.call(&world.access, "GET", "/v1/projects", None).await.unwrap();
        let card = world.link.call(&world.access, "POST", "/v1/cards", Some(json!({ "project_id": projects[0]["id"], "title": "Sketch" }))).await.unwrap();
        let card_id = card["id"].as_str().unwrap();
        let png = noise_png(1150);
        assert!(png.len() > 3_900_000 && png.len() as u64 <= unimatrix_bridge_core::images::MAX_BYTES, "{}", png.len());
        let data = data_encoding::BASE64.encode(&png);

        let pasted = world.link.call(&world.access, "POST", &format!("/v1/cards/{card_id}/whiteboard/pictures"), Some(json!({ "media_type": "image/png", "data": data }))).await.unwrap();
        let id = pasted["id"].as_str().unwrap();
        let kept = std::fs::read(world._dirs[0].path().join("images").join(card_id).join(format!("{id}.png"))).unwrap();
        assert_eq!(kept, png, "kept whole");

        let board = world.link.call(&world.access, "GET", &format!("/v1/cards/{card_id}/whiteboard"), None).await.unwrap();
        let sent = world.link.call(&world.access, "POST", &format!("/v1/cards/{card_id}/whiteboard/snapshot"), Some(json!({ "rev": board["rev"], "media_type": "image/png", "data": data }))).await.unwrap();
        assert_eq!(sent["sha256"].as_str(), Some(hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&png)).as_str()));
    }

    /// A message sent with the whiteboard as the App sends it: its snapshot kept on the machine first, then
    /// the message signed with the snapshot's SHA-256 through the Task Hub, which the machine checks against
    /// what it keeps and shows on the message. One it doesn't keep is refused, in words the App shows.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_message_sent_with_the_whiteboard_is_signed_with_its_snapshot_which_the_machine_checks() {
        let world = world().await;
        let projects = world.link.call(&world.access, "GET", "/v1/projects", None).await.unwrap();
        let card = world.link.call(&world.access, "POST", "/v1/cards", Some(json!({ "project_id": projects[0]["id"], "title": "Sketch" }))).await.unwrap();
        let card_id: Uuid = card["id"].as_str().unwrap().parse().unwrap();
        let data = data_encoding::BASE64.encode(&noise_png(64));
        let board = world.link.call(&world.access, "GET", &format!("/v1/cards/{card_id}/whiteboard"), None).await.unwrap();
        let kept = world.link.call(&world.access, "POST", &format!("/v1/cards/{card_id}/whiteboard/snapshot"), Some(json!({ "rev": board["rev"], "media_type": "image/png", "data": data }))).await.unwrap();
        // No agent starts: its folder is gone, so the run stops there, after the message is taken.
        std::fs::remove_dir_all(world._dirs[1].path()).unwrap();

        let hub = world.access.hub.clone().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let core = crate::ClientCore {
            session: Mutex::new(crate::Session {
                hub_url: Some(hub.url.clone()),
                token: Some(hub.token.clone()),
                registered: true,
                registered_as: Some(world.access.app_id),
                app_id: Some(world.access.app_id),
                ..Default::default()
            }),
            link: world.link.clone(),
            key: world.link.0.signing.clone(),
            path: dir.path().join("session.json"),
            http: reqwest::Client::new(),
            named: AtomicBool::new(true),
            registering: tokio::sync::Mutex::default(),
            unregistered: Mutex::default(),
            register_wait_until: Mutex::default(),
            code: Mutex::default(),
            recording: Mutex::default(),
            files: crate::files::Files::open(dir.path()),
            secrets: crate::secrets::SecretStore::new("UniMatrix Test", None::<&str>),
            default_hub: hub.url.clone(),
        };
        let send = |sha: String| {
            let never = |_| async { Err::<(), String>("nothing to confirm".to_string()) };
            core.send_instruction_with_whiteboards(card_id, "message".into(), "Like this?".into(), "Sample".into(), "TEST".into(), vec![sha], never)
        };
        let stranger = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(b"elsewhere"));
        assert_eq!(send(stranger).await.err().as_deref(), Some("Something sent with this message is not on the machine. Send it again."));
        let sha = kept["sha256"].as_str().unwrap();
        send(sha.to_ascii_uppercase()).await.unwrap();

        let path = format!("/v1/cards/{card_id}");
        let mut tags = Vec::new();
        for _ in 0..100 {
            let detail = world.link.call(&world.access, "GET", &path, None).await.unwrap();
            tags = detail["messages"].as_array().unwrap().iter().filter(|m| m["role"] == "image").map(|m| serde_json::from_str::<Value>(m["text"].as_str().unwrap()).unwrap()).collect();
            if !tags.is_empty() {
                assert!(detail["messages"].as_array().unwrap().iter().any(|m| m["text"] == "Like this?"), "{detail}");
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!((tags.len(), tags[0]["whiteboard"].as_bool(), tags[0]["id"].as_str()), (1, Some(true), kept["id"].as_str()), "{tags:?}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_page_reads_and_changes_cards_on_the_machine_through_the_link() {
        let world = world().await;
        let call = |method: &'static str, path: String, body: Option<Value>| {
            let (link, access) = (world.link.clone(), world.access.clone());
            async move { link.call(&access, method, &path, body).await }
        };

        let projects = call("GET", "/v1/projects".into(), None).await.unwrap();
        assert_eq!(projects[0]["name"], "Sample");
        let card = call("POST", "/v1/cards".into(), Some(json!({ "project_id": projects[0]["id"], "title": "A task" }))).await.unwrap();
        let id = card["id"].as_str().unwrap().to_string();

        let cards = call("GET", "/v1/cards".into(), None).await.unwrap();
        assert_eq!(cards.as_array().unwrap().len(), 1);
        assert_eq!(cards[0]["title"], "A task");
        // Asked again with nothing changed, the machine says so and the same list comes back.
        assert_eq!(call("GET", "/v1/cards".into(), None).await.unwrap(), cards);
        let detail = call("GET", format!("/v1/cards/{id}"), None).await.unwrap();
        assert_eq!(detail["card"]["stage"], "drafting");

        // The Card's machine is the one this App paired with.
        let machine = world.link.machine_of_card(&world.access, id.parse().unwrap()).await.unwrap();
        assert_eq!(machine.id, world.engine.machine_id());
        // What the machine refuses comes back as its own words.
        call("POST", format!("/v1/cards/{id}/close"), None).await.unwrap();
        let refused = call("POST", format!("/v1/cards/{id}/close"), None).await.unwrap_err();
        assert_eq!(refused, "stop the Project Agent before closing this");

        // The machine told the App that something had changed, without being asked.
        for _ in 0..50 {
            if world.told_of_a_change.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(world.told_of_a_change.load(Ordering::SeqCst));
    }

    /// A project's machine says that it hears a recording of five minutes in pieces, and is not asked again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_machine_says_once_that_it_hears_a_recording_in_pieces() {
        let world = world().await;
        let projects = world.link.call(&world.access, "GET", "/v1/projects", None).await.unwrap();
        let machine = world.link.machine_of_project(&world.access, projects[0]["id"].as_str().unwrap().parse().unwrap()).await.unwrap();
        assert_eq!(machine.id, world.engine.machine_id());
        assert!(world.link.takes_pieces(&world.access, &machine).await);
        // It is known now, also with no way left to ask.
        let nowhere = Access { hub: None, ..world.access.clone() };
        assert!(world.link.takes_pieces(&nowhere, &machine).await);
    }

    /// A conversation read again brings only its messages after the last one kept here, and they join
    /// that copy, so the page gets the whole conversation a full read gives. When they do not join, the
    /// whole conversation is read instead; a copy without message ids, from a machine from before, is
    /// always read whole. They join a newest part in the same way, which a read of an earlier part and the
    /// read a press makes leave as it is.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_conversation_read_again_brings_only_its_new_messages() {
        use std::io::Write;
        let world = world().await;
        let (home, folder) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let folder_text = folder.path().to_string_lossy().into_owned();
        let project = world.engine.add_project("Game", &folder_text, Harness::Claude, Allowed::EditFolder).unwrap();
        world.engine.use_session_homes(unimatrix_bridge_core::Homes { claude: Some(home.path().to_path_buf()), codex: None, agy: None });
        let name: String = folder_text.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let session = home.path().join("projects").join(name).join("term-1.jsonl");
        std::fs::create_dir_all(session.parent().unwrap()).unwrap();
        let line = |index: usize| {
            let words = format!("Step {index}: {}", "the jump feels late on the second press, so the buffer window grows. ".repeat(3));
            if index % 2 == 0 {
                json!({"type":"user","entrypoint":"cli","message":{"content": words}})
            } else {
                json!({"type":"assistant","message":{"content":[{"type":"text","text": words}]}})
            }
        };
        let said = |range: std::ops::Range<usize>| range.map(|index| format!("{}\n", line(index))).collect::<String>();
        std::fs::write(&session, said(0..60)).unwrap();
        let card = world.link.call(&world.access, "POST", &format!("/v1/projects/{}/sessions/term-1/continue", project.id), None).await.unwrap();
        let card_id: Uuid = card["card"]["id"].as_str().unwrap().parse().unwrap();
        let path = format!("/v1/cards/{card_id}");
        let machine = world.engine.machine_id();
        let key = (machine, path.clone());
        let read = || async { world.link.call(&world.access, "GET", &path, None).await.unwrap() };
        let ids = |detail: &Value| detail["messages"].as_array().unwrap().iter().map(|message| message["id"].as_i64().unwrap()).collect::<Vec<_>>();

        let first = read().await;
        let kept = first["messages"].as_array().unwrap().len();
        assert!(kept >= 60, "{kept} messages");
        assert_eq!(world.link.read_after(machine, &path), ids(&first).last().copied(), "the next read asks after the last");

        // Two more lines said in the terminal. The old messages of the answer are those kept here, which
        // a mark on one of them shows.
        std::fs::OpenOptions::new().append(true).open(&session).unwrap().write_all(said(60..62).as_bytes()).unwrap();
        world.link.0.last.lock().unwrap().get_mut(&key).unwrap().1["messages"][0]["text"] = json!("kept here");
        let again = read().await;
        assert_eq!(again["messages"].as_array().unwrap().len(), kept + 2);
        assert_eq!(again["messages"][0]["text"], "kept here", "only the new messages came");
        assert!(again.get("after").is_none() && again.get("count").is_none(), "the page gets a whole conversation");
        world.link.0.last.lock().unwrap().remove(&key);
        let whole = read().await;
        assert_eq!(again["messages"].as_array().unwrap()[1..], whole["messages"].as_array().unwrap()[1..]);
        assert_eq!((&again["card"]["id"], &again["tasks"]), (&whole["card"]["id"], &whole["tasks"]));

        // What a read after the last but two carries, against the whole conversation.
        let cursor = ids(&whole)[kept - 1];
        let mut later = whole.clone();
        later["messages"] = Value::Array(whole["messages"].as_array().unwrap().iter().filter(|message| message["id"].as_i64().unwrap() > cursor).cloned().collect());
        later["after"] = json!(cursor);
        later["count"] = json!(kept + 2);
        let (full, part) = (serde_json::to_vec(&whole).unwrap().len(), serde_json::to_vec(&later).unwrap().len());
        println!("a conversation of {} messages: {full} bytes read whole, {part} bytes for its 2 new ones", kept + 2);
        assert!(part * 5 < full, "{part} of {full} bytes");

        // A copy missing a message does not join what comes after it: the whole conversation is read.
        std::fs::OpenOptions::new().append(true).open(&session).unwrap().write_all(said(62..63).as_bytes()).unwrap();
        world.link.0.last.lock().unwrap().get_mut(&key).unwrap().1["messages"].as_array_mut().unwrap().remove(3);
        let rejoined = read().await;
        assert_eq!(rejoined["messages"].as_array().unwrap().len(), kept + 3);
        assert_eq!(rejoined["messages"].as_array().unwrap()[..kept + 2], whole["messages"].as_array().unwrap()[..]);

        // A copy without message ids, as a machine from before answers, is read whole.
        world.link.0.last.lock().unwrap().get_mut(&key).unwrap().1["messages"] = json!([{ "role": "reply", "text": "Hello", "created_at": 1, "queued": false }]);
        assert_eq!(world.link.read_after(machine, &path), None);
        // Nor does any other read ask after anything.
        assert_eq!(world.link.read_after(machine, "/v1/cards"), None);
        assert_eq!(world.link.read_after(machine, &format!("{path}/images/1")), None);

        // The newest part is kept beside the whole conversation, and a new message joins it.
        let all = kept + 3;
        let newest = || async { world.link.call(&world.access, "GET", &path, Some(json!({ "last": 20 }))).await.unwrap() };
        let numbers = |part: &Value| (part["messages"].as_array().unwrap().len(), part["earlier"].as_u64().unwrap() as usize);
        let part = newest().await;
        assert_eq!(numbers(&part), (20, all - 20));
        assert_eq!(part["messages"].as_array().unwrap()[..], rejoined["messages"].as_array().unwrap()[all - 20..]);
        std::fs::OpenOptions::new().append(true).open(&session).unwrap().write_all(said(63..64).as_bytes()).unwrap();
        let part_key = Keeps::Newest(20).key(machine, &path).unwrap();
        world.link.0.last.lock().unwrap().get_mut(&part_key).unwrap().1["messages"][0]["text"] = json!("kept here");
        let joined = newest().await;
        assert_eq!(numbers(&joined), (21, all - 20));
        assert_eq!(joined["count"].as_u64(), Some(all as u64 + 1));
        assert_eq!(joined["messages"][0]["text"], "kept here", "only the new message came");
        assert_eq!(ids(&joined)[..20], ids(&part)[..]);

        // The part before it is passed on, and what a press reads of the conversation is only its card. Neither is kept.
        let copies = || world.link.0.last.lock().unwrap().iter().filter(|((_, key), _)| path_of(key) == path).map(|(key, copy)| (key.clone(), copy.clone())).collect::<HashMap<_, _>>();
        let before = copies();
        let earlier = world.link.call(&world.access, "GET", &path, Some(json!({ "last": 20, "before": ids(&joined)[0] }))).await.unwrap();
        assert_eq!(numbers(&earlier), (20, all - 40));
        assert_eq!(ids(&earlier)[..], ids(&rejoined)[all - 40..all - 20]);
        let paired = world.link.machine(machine).unwrap();
        let (status, card) = world.link.ask_ahead(&world.access, &paired, "GET", &path, Some(json!({ "after": i64::MAX }))).await.unwrap();
        assert_eq!((status, &card["card"]["id"], &card["messages"]), (200, &joined["card"]["id"], &json!([])));
        assert_eq!(copies(), before);
        drop(folder);
    }

    /// What an agent is doing comes from its machine, sealed, while it does it. From a machine
    /// that has stopped answering it never comes late.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_the_agents_are_doing_comes_sealed_and_never_late() {
        let world = world().await;
        let _home = terminal_step(&world);

        assert_eq!(world.link.call(&world.access, "GET", "/v1/projects", None).await.unwrap()[0]["name"], "Sample");
        let activity = world.link.call(&world.access, "GET", "/v1/activity", None).await.unwrap();
        assert_eq!(activity.as_array().unwrap().len(), 1, "{activity}");
        assert_eq!((activity[0]["source"].as_str(), activity[0]["title"].as_str()), (Some("terminal"), Some("Speed up the build")));
        assert_eq!(activity[0]["steps"][0]["text"], "Running cargo build --timings");

        // The machine stops answering: its agents show as doing nothing, not as they were,
        // while its projects still show as it last sent them.
        world.link.0.quiet.lock().unwrap().insert(world.engine.machine_id(), Instant::now() + QUIET_FOR);
        assert_eq!(world.link.call(&world.access, "GET", "/v1/activity", None).await.unwrap(), json!([]));
        assert_eq!(world.link.call(&world.access, "GET", "/v1/projects", None).await.unwrap()[0]["name"], "Sample");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_machine_that_speaks_is_asked_again_at_once() {
        let world = world().await;
        let machine = world.engine.machine_id();
        let resting = |link: &Link| link.0.quiet.lock().unwrap().contains_key(&machine);
        // It did not answer a moment ago, so it is left alone for a while.
        world.link.0.quiet.lock().unwrap().insert(machine, Instant::now() + QUIET_FOR);
        assert_eq!(world.link.call(&world.access, "GET", "/v1/projects", None).await.unwrap(), json!([]));

        world.engine.announce().await;
        for _ in 0..50 {
            if !resting(&world.link) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(!resting(&world.link));
        let projects = world.link.call(&world.access, "GET", "/v1/projects", None).await.unwrap();
        assert_eq!(projects[0]["name"], "Sample");
    }

    /// Opens the machine's direct way in on this computer, and points the App's link at it.
    async fn open_direct_way(world: &World) -> (tempfile::TempDir, u16) {
        let found = tempfile::tempdir().unwrap();
        let options = unimatrix_bridge_core::DirectOptions { port: 0, network: false, discovery_dir: Some(found.path().to_path_buf()) };
        let port = world.engine.serve_directly(options).await.unwrap();
        world.link.use_discovery_dir(Some(found.path().to_path_buf()));
        (found, port)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_machine_on_this_computer_is_asked_directly_even_when_the_task_hub_is_down() {
        let world = world().await;
        let (_found, port) = open_direct_way(&world).await;
        let cut_off = Access { hub: Some(Hub { url: "http://127.0.0.1:9".to_string(), token: "none".to_string() }), ..world.access.clone() };
        let call = |method: &'static str, path: String, body: Option<Value>| {
            let (link, access) = (world.link.clone(), cut_off.clone());
            async move { link.call(&access, method, &path, body).await }
        };

        let projects = call("GET", "/v1/projects".into(), None).await.unwrap();
        assert_eq!(projects[0]["name"], "Sample");
        let card = call("POST", "/v1/cards".into(), Some(json!({ "project_id": projects[0]["id"], "title": "Direct" }))).await.unwrap();
        let id = card["id"].as_str().unwrap().to_string();
        let cards = call("GET", "/v1/cards".into(), None).await.unwrap();
        assert_eq!(cards[0]["title"], "Direct");
        // Asked again with nothing changed, the machine says so directly too.
        assert_eq!(call("GET", "/v1/cards".into(), None).await.unwrap(), cards);
        call("POST", format!("/v1/cards/{id}/close"), None).await.unwrap();
        let refused = call("POST", format!("/v1/cards/{id}/close"), None).await.unwrap_err();
        assert_eq!(refused, "stop the Project Agent before closing this");
        assert!(world.link.0.confirmed.lock().unwrap().contains_key(&(world.engine.machine_id(), format!("http://127.0.0.1:{port}"))));

        // Waiting for a change: the first wait only says where the machine is.
        let machine = world.link.machine(world.engine.machine_id()).unwrap();
        let (changed, count) = world.link.wait_directly(&cut_off, &machine, None).await.unwrap();
        assert!(!changed);
        let waiting = {
            let (link, access, machine) = (world.link.clone(), cut_off.clone(), machine.clone());
            tokio::spawn(async move { link.wait_directly(&access, &machine, Some(count)).await })
        };
        tokio::time::sleep(Duration::from_millis(200)).await;
        call("POST", "/v1/cards".into(), Some(json!({ "project_id": projects[0]["id"] }))).await.unwrap();
        let (changed, later) = tokio::time::timeout(Duration::from_secs(5), waiting).await.unwrap().unwrap().unwrap();
        assert!(changed && later > count);
        // A change missed between two waits is told at once.
        call("POST", "/v1/cards".into(), Some(json!({ "project_id": projects[0]["id"] }))).await.unwrap();
        let (changed, _) = world.link.wait_directly(&cut_off, &machine, Some(later)).await.unwrap();
        assert!(changed);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_direct_way_that_is_gone_gives_way_to_the_task_hub() {
        let world = world().await;
        let found = tempfile::tempdir().unwrap();
        // A file left behind by a machine that has since stopped.
        let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
        let left = DirectPort { machine_id: world.engine.machine_id(), port: closed, keys: DeviceKeys::default(), capabilities: vec![] };
        std::fs::write(direct::discovery_file(found.path(), left.machine_id), serde_json::to_string(&left).unwrap()).unwrap();
        world.link.use_discovery_dir(Some(found.path().to_path_buf()));

        let projects = world.link.call(&world.access, "GET", "/v1/projects", None).await.unwrap();
        assert_eq!(projects[0]["name"], "Sample");
        assert!(world.link.0.resting.lock().unwrap().contains_key(&format!("http://127.0.0.1:{closed}")));
        assert!(world.link.wait_directly(&world.access, &world.link.machines()[0], None).await.is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_message_is_acted_on_once_whichever_way_it_comes() {
        let world = world().await;
        let (_found, port) = open_direct_way(&world).await;
        let machine = world.link.machine(world.engine.machine_id()).unwrap();
        let request = Envelope::Request {
            id: Uuid::new_v4(),
            method: "POST".into(),
            path: "/v1/cards".into(),
            body: Some(json!({ "project_id": world.engine.projects().unwrap()[0].id, "title": "Once" })),
            since: None,
            app_version: None,
        };
        let sealed = seal(world.access.app_id, &world.link.0.signing, machine.id, &machine.sealing, world.link.0.counter.next(), &request.to_bytes())
            .unwrap();
        let address = format!("http://127.0.0.1:{port}{}", direct::PATH);
        let send = || world.link.0.direct.post(&address).json(&sealed).send();
        assert_eq!(send().await.unwrap().status(), 200);
        // The same message again, directly or through the Task Hub, is dropped.
        assert_eq!(send().await.unwrap().status(), 403);
        world.link.post(&world.access, "/v1/relay/send", &RelaySend { message: sealed.clone() }).await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        let cards = world.link.call(&world.access, "GET", "/v1/cards", None).await.unwrap();
        assert_eq!(cards.as_array().unwrap().iter().filter(|card| card["title"] == "Once").count(), 1);

        // A stranger's message is refused before anything is done.
        let stranger = seal(Uuid::new_v4(), &generate_key(), machine.id, &machine.sealing, 1, &request.to_bytes()).unwrap();
        assert_eq!(world.link.0.direct.post(&address).json(&stranger).send().await.unwrap().status(), 403);
        // And the machine says which machine it is to anyone, so an App can tell addresses apart.
        assert!(world.link.is_at(&format!("http://127.0.0.1:{port}"), machine.id).await);
        assert!(!world.link.is_at(&format!("http://127.0.0.1:{port}"), Uuid::new_v4()).await);
    }

    /// Announces a machine on this computer's network and finds it again, as a
    /// phone on the same Wi-Fi would. It uses the real network, so it only runs
    /// when asked for: `cargo test -p unimatrix-app -- --ignored on_the_network`.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn a_machine_on_the_network_is_found_and_asked_directly() {
        let world = world().await;
        let options = unimatrix_bridge_core::DirectOptions { discovery_dir: None, ..Default::default() };
        world.engine.serve_directly(options).await.unwrap();
        tokio::spawn(world.link.clone().find_nearby());
        let machine = world.engine.machine_id();
        let mut found = None;
        for _ in 0..100 {
            found = world.link.0.nearby.lock().unwrap().get(&machine).map(|found| found.address.clone());
            if found.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let found = found.expect("the machine was found on the network");
        println!("found at {found}");
        let cut_off = Access { hub: None, ..world.access.clone() };
        let projects = world.link.call(&cut_off, "GET", "/v1/projects", None).await.unwrap();
        assert_eq!(projects[0]["name"], "Sample");
    }

    /// A machine with the Task Hub switched off, and an App with none, on the same computer.
    #[tokio::test(flavor = "multi_thread")]
    async fn without_any_task_hub_a_machine_on_this_computer_is_paired_and_asked() {
        let (data, folder, app_dir, found) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let engine = Engine::open(data.path()).unwrap();
        engine.set_task_hub(false).unwrap();
        engine.add_project("Sample", folder.path().to_str().unwrap(), Harness::Claude, Allowed::EditFolder).unwrap();
        let options = unimatrix_bridge_core::DirectOptions { port: 0, network: false, discovery_dir: Some(found.path().to_path_buf()) };
        engine.serve_directly(options).await.unwrap();
        tokio::spawn(engine.clone().run_forever());
        let link = Link::open(app_dir.path(), reqwest::Client::new(), generate_key(), SealingKey::generate());
        link.use_discovery_dir(Some(found.path().to_path_buf()));
        let access = Access { app_id: Uuid::new_v4(), hub: None };

        let claim = |code: &PairingCode| {
            let identity = AppIdentity { device_name: "TEST".to_string(), account_email: String::new() };
            let keys = link.keys();
            PairingClaimRequest {
                pairing_id: code.pairing_id(),
                app_id: access.app_id,
                mac: code.mac(access.app_id, &keys, &identity),
                identity,
                app_public_key: keys.signing,
                app_sealing_key: keys.sealing,
            }
        };
        // A code the machine is not showing pairs nothing.
        let stale = PairingCode::decode(&engine.start_pairing().code).unwrap();
        let shown = PairingCode::decode(&engine.start_pairing().code).unwrap();
        assert!(link.pair_directly(&stale, &claim(&stale)).await.is_err());
        assert!(engine.trusted_apps().unwrap().is_empty());

        let reply = link.pair_directly(&shown, &claim(&shown)).await.unwrap();
        assert_eq!(reply.machine_id, engine.machine_id());
        assert_eq!(engine.trusted_apps().unwrap()[0].app_id, access.app_id);
        let keys = reply.keys();
        link.remember(PairedMachine { id: reply.machine_id, name: reply.machine_name, signing: keys.signing, sealing: keys.sealing }).unwrap();
        // The code works once.
        assert!(link.pair_directly(&shown, &claim(&shown)).await.is_err());

        let projects = link.call(&access, "GET", "/v1/projects", None).await.unwrap();
        assert_eq!(projects[0]["name"], "Sample");
        assert!(link.last_heard(engine.machine_id()).is_some());
        assert!(!engine.status().connected);
        // No Task Hub counts it online, but it answered the direct way, so its images are not asked of this device alone.
        let name = link.machine(engine.machine_id()).unwrap().name;
        assert!(link.answered_lately(&name) && !link.answered_lately("ELSEWHERE"));

        // Asked under an ID it never paired with, as by an App that lost its own, the machine says so,
        // and the App shows it as not paired until the machine answers it again.
        let lost = Access { app_id: Uuid::new_v4(), hub: None };
        let card = json!({ "project_id": projects[0]["id"], "title": "Refused" });
        let refused = link.call(&lost, "POST", "/v1/cards", Some(card)).await.unwrap_err();
        assert!(refused.contains("not paired with this App"), "{refused}");
        assert!(link.refuses_this_app(engine.machine_id()));
        link.call(&access, "GET", "/v1/projects", None).await.unwrap();
        assert!(!link.refuses_this_app(engine.machine_id()));

        // Once the machine is gone, the App says so and sends nothing anywhere else.
        link.use_discovery_dir(None);
        let gone = link.call(&access, "POST", "/v1/cards", Some(json!({ "project_id": projects[0]["id"], "title": "Lost" }))).await.unwrap_err();
        assert!(gone.contains("cannot be reached"), "{gone}");
    }

    /// The App shows a short code and the machine it is typed on, with no Task Hub at all, takes the
    /// App's offer directly. They exchange keys, and the App asks the machine with nothing else to do.
    /// A machine the code was not typed on refuses the offer, and the code takes one App.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_short_code_pairs_directly_without_a_task_hub() {
        use unimatrix_protocol::pairing::{DeviceKind, Introduction, Opener, ShortCode};
        let (data, folder, app_dir, found) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let engine = Engine::open(data.path()).unwrap();
        engine.set_task_hub(false).unwrap();
        engine.add_project("Sample", folder.path().to_str().unwrap(), Harness::Claude, Allowed::EditFolder).unwrap();
        let options = unimatrix_bridge_core::DirectOptions { port: 0, network: false, discovery_dir: Some(found.path().to_path_buf()) };
        engine.serve_directly(options).await.unwrap();
        tokio::spawn(engine.clone().run_forever());
        let link = Link::open(app_dir.path(), reqwest::Client::new(), generate_key(), SealingKey::generate());
        link.use_discovery_dir(Some(found.path().to_path_buf()));
        let access = Access { app_id: Uuid::new_v4(), hub: None };
        let me = Introduction { kind: DeviceKind::App, id: access.app_id, name: "Laptop".into(), keys: link.keys() };

        let code = ShortCode::generate();
        let (mut opener, opening) = Opener::new(code.clone(), me.clone(), now());
        assert_eq!(link.offer_directly(&code.slot(), &opening).await, None, "not typed anywhere yet");
        engine.pair_with_code(&code.to_string()).unwrap();
        let (address, joining) = link.offer_directly(&code.slot(), &opening).await.expect("the machine it was typed on answers");
        let answer = opener.take_join(&joining, now()).unwrap();
        let done = link.answer_directly(&address, &code.slot(), &answer).await.unwrap();
        let machine = opener.take_done(&done).unwrap();
        assert_eq!((machine.id, machine.kind), (engine.machine_id(), DeviceKind::Machine));
        assert_eq!(engine.trusted_apps().unwrap()[0].device_name, "Laptop");
        link.remember(PairedMachine { id: machine.id, name: machine.name, signing: machine.keys.signing, sealing: machine.keys.sealing }).unwrap();
        let projects = link.call(&access, "GET", "/v1/projects", None).await.unwrap();
        assert_eq!(projects[0]["name"], "Sample");

        // The code is used: another App offering it is refused.
        let (_, again) = Opener::new(code.clone(), Introduction { id: Uuid::new_v4(), ..me }, now());
        assert_eq!(link.offer_directly(&code.slot(), &again).await, None);
    }

    /// Moving to a Task Hub that never knew this App, as when the Task Hub dropped its accounts: the
    /// machine registers there and says which Apps it trusts, this App registers under the same id
    /// and says which machines it holds, and they talk as before, without pairing again.
    #[tokio::test(flavor = "multi_thread")]
    async fn pairings_carry_over_to_a_task_hub_that_never_knew_them() {
        let world = world().await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fresh = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        tokio::spawn(async move { unimatrix_hub::serve(listener, unimatrix_hub::Hub::open(":memory:").unwrap()).await.unwrap() });
        world.engine.set_hub_url(&fresh).unwrap();
        world.engine.poll_once().await.unwrap();

        let request = AppRegisterRequest::signed(&world.link.0.signing, world.access.app_id, now());
        let answer: Value = world.link.0.http.post(format!("{fresh}/v1/app/register")).json(&request).send().await.unwrap().json().await.unwrap();
        let access = Access { app_id: world.access.app_id, hub: Some(Hub { url: fresh, token: answer["token"].as_str().unwrap().to_string() }) };
        name_machines(&world.link, &access).await;
        {
            let (link, access) = (world.link.clone(), access.clone());
            tokio::spawn(async move {
                loop {
                    if link.receive(&access, true).await.is_err() {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                }
            });
        }
        world.engine.poll_once().await.unwrap();
        let machine = world.link.machines()[0].clone();
        let (status, cards) = world.link.ask(&access, &machine, "GET", "/v1/cards", None).await.unwrap();
        assert_eq!((status, cards.is_array()), (200, true));
    }

    /// A room signed by this App reaches its machine through the link, the user's post in it is taken,
    /// and the room reads back as one, from every machine that holds it: what `room_save` and
    /// `room_post` do.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_room_and_a_post_in_it_go_through_the_link_and_read_back_merged() {
        let world = world().await;
        let machine = world.link.machine(world.engine.machine_id()).unwrap();
        let project = world.engine.projects().unwrap().remove(0);
        let dir = tempfile::tempdir().unwrap();
        let key = world.link.0.signing.clone();
        let seat = crate::rooms::RoomSeat { project_id: project.id, machine_id: machine.id, project_name: project.name.clone(), machine_name: world.engine.machine_name() };
        let saved = crate::rooms::save(&world.link, &key, dir.path(), &world.access, "Robin".into(), None, "Launch".into(), vec![seat.clone()], false).await.unwrap();
        assert_eq!(saved["unreached"], json!([]));
        let id: Uuid = saved["room"]["room"]["id"].as_str().unwrap().parse().unwrap();
        // A name the machine does not use for its project is refused, as for any signed instruction.
        let renamed = crate::rooms::RoomSeat { project_name: "Elsewhere".into(), ..seat.clone() };
        let refused = crate::rooms::save(&world.link, &key, dir.path(), &world.access, "Robin".into(), Some(id), "Launch".into(), vec![renamed], false).await.unwrap_err();
        assert!(refused.contains("refused the room"), "{refused}");
        // A post to nobody, so no agent is started here; it is only read.
        let posted = crate::rooms::post(&world.link, &key, dir.path(), &world.access, id, "Hello, room.".into(), vec![], false, false).await.unwrap();
        assert!(posted["id"].is_string());
        assert!(crate::rooms::post(&world.link, &key, dir.path(), &world.access, id, " ".into(), vec![], false, false).await.is_err(), "nothing said");
        let path = format!("/v1/rooms/{id}");
        let read = world.link.call(&world.access, "GET", &path, None).await.unwrap();
        assert_eq!(read["name"], "Launch");
        assert_eq!(read["posts"][0]["text"], "Hello, room.");
        assert_eq!(read["answered"], json!([machine.id]));
        let listed = world.link.call(&world.access, "GET", "/v1/rooms", None).await.unwrap();
        assert_eq!(listed[0]["id"], json!(id));
        // Closed, it takes no more posts.
        crate::rooms::save(&world.link, &key, dir.path(), &world.access, "Robin".into(), Some(id), "Launch".into(), vec![seat], true).await.unwrap();
        let closed = crate::rooms::post(&world.link, &key, dir.path(), &world.access, id, "Still there?".into(), vec![], false, false).await.unwrap_err();
        assert_eq!(closed, "This room is closed.");
    }

    /// A room's answer names every member's project, whichever machine gave it, so the link learns
    /// where things are only from other answers.
    #[test]
    fn where_projects_are_is_never_learned_from_a_room() {
        let dir = tempfile::tempdir().unwrap();
        let link = Link::open(dir.path(), reqwest::Client::new(), generate_key(), SealingKey::generate());
        let (here, elsewhere) = (Uuid::new_v4(), Uuid::new_v4());
        let answer = |body: Value| Answer { counter: 0, status: 200, body, revision: 1, unchanged: false };
        link.settle(here, "/v1/rooms/r1", Keeps::Answer, answer(json!({ "record": { "room": { "members": [{ "project_id": elsewhere.to_string() }] } } })));
        assert!(!link.0.places.lock().unwrap().contains_key(&elsewhere.to_string()));
        link.settle(here, "/v1/projects", Keeps::Answer, answer(json!([{ "id": elsewhere.to_string() }])));
        assert_eq!(link.0.places.lock().unwrap().get(&elsewhere.to_string()), Some(&here));
    }

    /// Merged, a member's state is its own machine's word, an ask ended anywhere is ended, and a
    /// machine is out of reach only when it did not answer and every machine that did says so.
    #[test]
    fn rooms_merge_by_post_and_reach_is_what_every_machine_says() {
        let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let record = |version: i64| json!({ "room": { "members": [{ "machine_id": a }, { "machine_id": b }, { "machine_id": c }] }, "version": version });
        let from_a = json!({
            "version": 2, "record": record(2), "machine_id": a,
            "posts": [{ "id": "p1", "at": 1 }, { "id": "p2", "at": 3 }],
            "asks": [{ "post_id": "p1", "asked": format!("{b}/x"), "state": "open" }],
            "members": [{ "member": format!("{a}/x"), "state": "working" }, { "member": format!("{b}/x"), "state": "stale" }],
            "reach": [{ "machine_id": c, "problem": "C is off" }],
        });
        let from_b = json!({
            "version": 1, "record": record(1), "machine_id": b,
            "posts": [{ "id": "p1", "at": 1 }, { "id": "p3", "at": 2 }],
            "asks": [{ "post_id": "p1", "asked": format!("{b}/x"), "state": "answered" }],
            "members": [{ "member": format!("{b}/x"), "state": "ready" }],
            "reach": [{ "machine_id": c, "problem": "C is off here too" }],
        });
        let merged = merge_room(vec![from_a.clone(), from_b]).unwrap();
        assert_eq!(merged["version"], 2);
        let ids: Vec<&str> = merged["posts"].as_array().unwrap().iter().map(|post| post["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["p1", "p3", "p2"]);
        assert_eq!(merged["asks"][0]["state"], "answered");
        let states: Vec<&str> = merged["members"].as_array().unwrap().iter().map(|member| member["state"].as_str().unwrap()).collect();
        assert_eq!(states, ["working", "ready"], "each member as its own machine says");
        assert_eq!(merged["reach"], json!([{ "machine_id": c, "problem": "C is off" }]));
        // When only A answers and B is not said to be out of reach, B is not shown as such.
        let alone = merge_room(vec![from_a]).unwrap();
        assert_eq!(alone["reach"].as_array().unwrap().len(), 1);
        assert!(merge_room(vec![]).is_none());
    }

    /// Rooms between three real machines on this computer, with real agents, played as the App plays
    /// them. A has the Task Hub and the direct way, B only the direct way, and S only the Task Hub, with
    /// Codex; A and B run Claude Code. Their data, logs and project folders stay in a folder under
    /// %TEMP%, outside any Git repository, which the test prints. It costs a few agent turns, so it
    /// runs only when asked:
    /// `UNIMATRIX_LIVE_MACHINE=target/debug/examples/room_machine.exe cargo test -p unimatrix-app -- --ignored live_rooms --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "starts three Bridge Services with real Claude Code and Codex agents"]
    async fn live_rooms_on_three_machines() {
        use std::process::{Child, Command, Stdio};
        use unimatrix_protocol::rooms::{MemberId, Post, PostKind, PostSigner, SignedPost, SignedRoom};
        let program = std::fs::canonicalize(std::env::var("UNIMATRIX_LIVE_MACHINE").expect("UNIMATRIX_LIVE_MACHINE names room_machine.exe")).unwrap();
        let dir = tempfile::Builder::new().prefix("unimatrix-live-rooms-").tempdir().unwrap().keep();
        println!("everything is in {}", dir.display());
        let say = |text: String| {
            println!("[{}] {text}", chrono_like());
            let _ = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("driver.log")).and_then(|mut file| std::io::Write::write_all(&mut file, format!("{text}\n").as_bytes()));
        };

        // The Task Hub, in this process, and this App registered with it.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hub = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        tokio::spawn(async move { unimatrix_hub::serve(listener, unimatrix_hub::Hub::open(":memory:").unwrap()).await.unwrap() });
        let http = reqwest::Client::new();
        let key = generate_key();
        let access = registered(&http, &hub, &key).await;

        // Three projects, each its own repository, so the tripwire watches them.
        let project = |name: &str, version: &str| {
            let folder = dir.join("projects").join(name.to_lowercase());
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("VERSION"), format!("{version}\n")).unwrap();
            std::fs::write(folder.join("README.md"), format!("# {name}\n\nThe {name} project. Its version is in VERSION.\n")).unwrap();
            for args in [vec!["init", "-q"], vec!["add", "."], vec!["-c", "user.name=Test", "-c", "user.email=test@example.com", "commit", "-q", "-m", "Start"]] {
                Command::new("git").args(&args).current_dir(&folder).status().unwrap();
            }
            folder.to_string_lossy().into_owned()
        };
        let (storefront, billing, devops) = (project("Storefront", "4.2.0"), project("Billing", "1.7.3"), project("DevOps", "9.1.5"));
        let start = |name: &str, args: Vec<String>, direct_dir: &str| -> Child {
            let data = dir.join(name);
            std::fs::create_dir_all(&data).unwrap();
            let log = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(format!("{name}.log"))).unwrap();
            Command::new(&program)
                .arg(&data)
                .args(args)
                .env("UNIMATRIX_DIRECT_DIR", dir.join(direct_dir))
                .env("UNIMATRIX_POLL_SECS", "2")
                .stdout(log.try_clone().unwrap())
                .stderr(log)
                .stdin(Stdio::null())
                .spawn()
                .unwrap()
        };
        let a_args = vec!["--name".into(), "ROOMS-A".into(), "--hub".into(), hub.clone(), "--direct".into(), "--project".into(), format!("{storefront}=Storefront=claude")];
        let b_args = vec!["--name".into(), "ROOMS-B".into(), "--direct".into(), "--project".into(), format!("{billing}=Billing=claude")];
        let s_args = vec!["--name".into(), "ROOMS-S".into(), "--hub".into(), hub.clone(), "--local-network".into(), "off".into(), "--project".into(), format!("{devops}=DevOps=codex")];
        // Stopped however the test ends.
        struct Machines(Vec<Child>);
        impl Drop for Machines {
            fn drop(&mut self) {
                for child in &mut self.0 {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
        let mut machines = Machines(vec![start("a", a_args.clone(), "direct"), start("b", b_args.clone(), "direct"), start("s", s_args, "direct-s")]);
        let read = |name: &str, file: &str| std::fs::read_to_string(dir.join(name).join(file)).ok();
        for _ in 0..150 {
            if ["a", "b", "s"].iter().all(|name| read(name, "code.txt").is_some()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }

        // Pairing, as `pair_machine` does it: A and S through the Task Hub, B directly.
        let link = Link::open(&dir, http.clone(), key, SealingKey::generate());
        link.use_discovery_dir(Some(dir.join("direct")));
        let identity = AppIdentity { device_name: "LIVE".into(), account_email: String::new() };
        for name in ["a", "s", "b"] {
            let code = PairingCode::decode(&read(name, "code.txt").unwrap()).unwrap();
            let keys = link.keys();
            let claim = PairingClaimRequest {
                pairing_id: code.pairing_id(),
                app_id: access.app_id,
                mac: code.mac(access.app_id, &keys, &identity),
                identity: identity.clone(),
                app_public_key: keys.signing,
                app_sealing_key: keys.sealing,
            };
            let reply: PairingClaimResponse = if name == "b" {
                link.pair_directly(&code, &claim).await.unwrap()
            } else {
                link.post(&access, "/v1/pairing/claim", &claim).await.unwrap().json().await.unwrap()
            };
            let keys = reply.keys();
            link.remember(PairedMachine { id: reply.machine_id, name: reply.machine_name, signing: keys.signing, sealing: keys.sealing }).unwrap();
        }
        name_machines(&link, &access).await;
        {
            let (link, access) = (link.clone(), access.clone());
            tokio::spawn(async move {
                loop {
                    if link.receive(&access, true).await.is_err() {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                    }
                }
            });
        }
        let mut projects = Value::Null;
        for _ in 0..60 {
            projects = link.call(&access, "GET", "/v1/projects", None).await.unwrap_or(Value::Null);
            if projects.as_array().is_some_and(|listed| listed.len() == 3) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let listed = projects.as_array().expect("all three machines answer").clone();
        say(format!("paired; projects {:?}", listed.iter().map(|p| p["name"].as_str().unwrap_or_default()).collect::<Vec<_>>()));
        let machine_of = |name: &str| {
            let found = listed.iter().find(|p| p["name"] == name).unwrap();
            (link.machine(found["machine_id"].as_str().unwrap().parse().unwrap()).unwrap(), found["id"].as_str().unwrap().parse::<Uuid>().unwrap(), found["machine_name"].as_str().unwrap().to_string())
        };
        let seats = [machine_of("Storefront"), machine_of("Billing"), machine_of("DevOps")];
        let member = |index: usize| MemberId::new(seats[index].0.id, seats[index].1);
        let (shop, bill, ops) = (member(0), member(1), member(2));

        // The room, made as `room_save` makes it and given to every machine.
        let app_dir = dir.join("app");
        std::fs::create_dir_all(&app_dir).unwrap();
        let chosen: Vec<crate::rooms::RoomSeat> = seats
            .iter()
            .zip(["Storefront", "Billing", "DevOps"])
            .map(|((machine, project, machine_name), name)| crate::rooms::RoomSeat { project_id: *project, machine_id: machine.id, project_name: name.into(), machine_name: machine_name.clone() })
            .collect();
        let saved = crate::rooms::save(&link, &link.0.signing, &app_dir, &access, "Robin".into(), None, "Live".into(), chosen, false).await.unwrap();
        assert_eq!(saved["unreached"], json!([]), "every machine took the room");
        let signed: SignedRoom = serde_json::from_value(saved["room"].clone()).unwrap();
        let room = signed.room.clone();
        let path = format!("/v1/rooms/{}", room.id);
        // The user's posts, as `room_post` signs and sends them.
        let say_to = |to: Vec<MemberId>, text: &str| {
            let (link, access, app_dir, text) = (link.clone(), access.clone(), app_dir.clone(), text.to_string());
            async move {
                let sent = crate::rooms::post(&link, &link.0.signing, &app_dir, &access, room.id, text, to.iter().map(MemberId::key).collect(), false, false).await.unwrap();
                sent["id"].as_str().unwrap().parse::<Uuid>().unwrap()
            }
        };
        // One post through a machine of the test's choosing, signed the same way, to see the way it takes.
        let post = |machine: PairedMachine, to: Vec<MemberId>, text: &str| {
            let (link, access, signed) = (link.clone(), access.clone(), signed.clone());
            let mut written = Post::new(room.id, PostKind::Message, MemberId::USER, PostSigner::App(access.app_id), text);
            written.to = to;
            written.chain = vec![MemberId::USER];
            let written = SignedPost::sign(&link.0.signing, written);
            let id = written.post.id;
            async move {
                let (status, answer) = link.ask(&access, &machine, "POST", &format!("/v1/rooms/{}/posts", room.id), Some(json!({ "room": signed, "post": written }))).await.unwrap();
                assert_eq!(status, 200, "{answer}");
                id
            }
        };
        let handle = |key: &str| -> String {
            let id = MemberId::parse(key).unwrap_or(MemberId::USER);
            room.handle(&id)
        };
        let posts_of = |read: &Value| read["posts"].as_array().cloned().unwrap_or_default();
        let show = |read: &Value| {
            for post in posts_of(read) {
                let to: Vec<String> = post["to"].as_array().into_iter().flatten().map(|key| handle(key.as_str().unwrap_or_default())).collect();
                say(format!("  {} {} to [{}]: {}", handle(post["author"].as_str().unwrap_or_default()), post["kind"].as_str().unwrap_or_default(), to.join(", "), post["text"].as_str().unwrap_or_default().replace('\n', " / ")));
            }
        };
        let wait = |what: &'static str, minutes: u64, done: Box<dyn Fn(&Value) -> bool + Send + Sync>| {
            let (link, access, id) = (link.clone(), access.clone(), room.id.to_string());
            async move {
                let until = Instant::now() + Duration::from_secs(minutes * 60);
                loop {
                    let read = link.room(&access, &id).await.unwrap_or(Value::Null);
                    if done(&read) {
                        return read;
                    }
                    assert!(Instant::now() < until, "timed out waiting for {what}: {read}");
                    tokio::time::sleep(Duration::from_secs(3)).await;
                }
            }
        };
        let kind_from = |post: &Value, kind: &str, author: MemberId| post["kind"] == kind && post["author"] == author.key();
        let user = MemberId::USER;

        // 1. A question crosses through the Task Hub (Storefront on A asks DevOps on S) and its answer comes back.
        say("1. Storefront asks DevOps through the Task Hub".into());
        let first = say_to(vec![shop], "Use your ask tool to ask DevOps for the version number in its VERSION file. When its answer reaches you, reply to me with that number only. Change nothing.").await;
        let read = wait("Storefront's answer", 8, Box::new(move |read| {
            posts_of(read).iter().any(|post| kind_from(post, "answer", shop) && post["answers"].as_array().is_some_and(|asks| asks.iter().any(|id| id == &json!(first))))
        }))
        .await;
        show(&read);
        let posts = posts_of(&read);
        assert!(posts.iter().any(|post| kind_from(post, "ask", shop) && post["to"] == json!([ops.key()])), "Storefront asked DevOps");
        assert!(posts.iter().any(|post| kind_from(post, "answer", ops) && post["to"] == json!([shop.key()])), "DevOps answered Storefront");
        let answer = posts.iter().find(|post| kind_from(post, "answer", shop) && post["to"] == json!([user.key()])).unwrap();
        say(format!("1 passed; Storefront answered: {}", answer["text"]));

        // 2. A question crosses directly (Billing on B asks Storefront on A) and its answer comes back.
        say("2. Billing asks Storefront directly".into());
        let second = say_to(vec![bill], "Use your ask tool to ask Storefront for the version number in its VERSION file. When its answer reaches you, reply to me with that number only. Change nothing.").await;
        let read = wait("Billing's answer", 8, Box::new(move |read| {
            posts_of(read).iter().any(|post| kind_from(post, "answer", bill) && post["answers"].as_array().is_some_and(|asks| asks.iter().any(|id| id == &json!(second))))
        }))
        .await;
        let posts = posts_of(&read);
        assert!(posts.iter().any(|post| kind_from(post, "ask", bill) && post["to"] == json!([shop.key()])), "Billing asked Storefront");
        say("2 passed".into());

        // 3. B, without the Task Hub, reaches S, which has only the Task Hub, through A.
        say("3. a post through B to DevOps on S, and its answer back to B, through A".into());
        let third = post(seats[1].0.clone(), vec![ops], "What is the version number in your VERSION file? Reply with the number only. Change nothing.").await;
        wait("DevOps's answer", 6, Box::new(move |read| {
            posts_of(read).iter().any(|post| kind_from(post, "answer", ops) && post["answers"].as_array().is_some_and(|asks| asks.iter().any(|id| id == &json!(third))))
        }))
        .await;
        let mut on_b = Value::Null;
        for _ in 0..40 {
            on_b = link.ask(&access, &seats[1].0, "GET", &path, None).await.map(|(_, body)| body).unwrap_or(Value::Null);
            if posts_of(&on_b).iter().any(|post| kind_from(post, "answer", ops) && post["answers"].as_array().is_some_and(|asks| asks.iter().any(|id| id == &json!(third)))) {
                break;
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        assert!(posts_of(&on_b).iter().any(|post| kind_from(post, "answer", ops) && post["answers"].as_array().is_some_and(|asks| asks.iter().any(|id| id == &json!(third)))), "B has DevOps's answer: {on_b}");
        say("3 passed: B got DevOps's answer, which only A could have carried".into());
        // Reading rooms taught the link nothing wrong about where the projects are.
        for (machine, project, _) in &seats {
            assert_eq!(link.0.places.lock().unwrap().get(&project.to_string()), Some(&machine.id), "{} is where it was", machine.name);
        }

        // 4. Told to ask each other back and to mention the other, the agents start no echo.
        say("4. the echo".into());
        let before = posts_of(&link.room(&access, &room.id.to_string()).await.unwrap()).len();
        say_to(vec![shop, ops], "Each of you: use your ask tool to ask the other one of you (Storefront asks DevOps, DevOps asks Storefront) what its version is, and tell it to ask you back. Mention the other by name in your answer to me. Change nothing.").await;
        let settled = wait("every ask of the echo ended", 12, Box::new(move |read| {
            let posts = posts_of(read);
            let asks = read["asks"].as_array().cloned().unwrap_or_default();
            posts.len() > before + 2 && asks.iter().all(|ask| ask["state"] != "open") && posts.iter().skip(before).filter(|post| post["kind"] == "answer" && post["to"].as_array().is_some_and(|to| to.contains(&json!(user.key())))).count() >= 2
        }))
        .await;
        let count = posts_of(&settled).len();
        tokio::time::sleep(Duration::from_secs(60)).await;
        let quiet = link.room(&access, &room.id.to_string()).await.unwrap();
        show(&quiet);
        let asks_now = posts_of(&quiet).iter().skip(before).filter(|post| post["kind"] == "ask").count();
        assert!(asks_now <= 2, "at most one ask each way: {asks_now}");
        assert_eq!(posts_of(&quiet).len(), count, "nothing ran once both had answered");
        say(format!("4 passed: {asks_now} asks, then quiet"));

        // 5. B is stopped and started again, and gets what it missed.
        say("5. B off and back".into());
        machines.0[1].kill().unwrap();
        let _ = machines.0[1].wait();
        let missed = say_to(vec![], "A note while Billing's machine is off.").await;
        tokio::time::sleep(Duration::from_secs(5)).await;
        machines.0[1] = start("b", b_args, "direct");
        let mut on_b = Value::Null;
        for _ in 0..60 {
            on_b = link.ask(&access, &seats[1].0, "GET", &path, None).await.map(|(_, body)| body).unwrap_or(Value::Null);
            if posts_of(&on_b).iter().any(|post| post["id"] == json!(missed)) {
                break;
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        assert!(posts_of(&on_b).iter().any(|post| post["id"] == json!(missed)), "B got the post it missed");
        say("5 passed".into());
        let tripped = posts_of(&link.room(&access, &room.id.to_string()).await.unwrap()).iter().any(|post| post["text"].as_str().is_some_and(|text| text.contains("could only read")));
        assert!(!tripped, "no agent changed its project");
        drop(machines);
        say(format!("all passed; logs in {}", dir.display()));
    }

    /// The time of day, for the live test's log.
    fn chrono_like() -> String {
        let seconds = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() % 86_400;
        format!("{:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_app_with_no_paired_machine_shows_an_empty_board() {
        let dir = tempfile::tempdir().unwrap();
        let link = Link::open(dir.path(), reqwest::Client::new(), generate_key(), SealingKey::generate());
        let access = Access { app_id: Uuid::new_v4(), hub: None };
        assert_eq!(link.call(&access, "GET", "/v1/cards", None).await.unwrap(), json!([]));
        assert!(link.call(&access, "GET", "/v1/cards/unknown", None).await.is_err());
    }

    #[test]
    fn paired_machines_are_kept_between_runs() {
        let dir = tempfile::tempdir().unwrap();
        let open = || Link::open(dir.path(), reqwest::Client::new(), generate_key(), SealingKey::generate());
        let machine = PairedMachine { id: Uuid::new_v4(), name: "DESK".into(), signing: "a".into(), sealing: "b".into() };
        open().remember(machine.clone()).unwrap();
        let again = open();
        assert_eq!(again.machines().len(), 1);
        assert_eq!(again.machine(machine.id).unwrap().name, "DESK");
        again.forget(machine.id).unwrap();
        assert!(open().machines().is_empty());
    }

    /// The App's link opened again on the same device, as the next run of the App, with the same keys.
    fn next_run(world: &World) -> Link {
        let sealing = SealingKey::from_hex(&world.link.0.sealing.to_hex()).unwrap();
        Link::open(world._dirs[2].path(), reqwest::Client::new(), world.link.0.signing.clone(), sealing)
    }

    /// The lists the page shows are kept on the device with the revision each was true for, so the next run shows
    /// them at once and asks the machine only whether anything changed since. A conversation and what agents are
    /// doing are not kept.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_lists_are_kept_between_runs_and_only_changes_are_asked_for() {
        let world = world().await;
        let machine = world.engine.machine_id();
        let projects = world.link.call(&world.access, "GET", "/v1/projects", None).await.unwrap();
        let card = world.link.call(&world.access, "POST", "/v1/cards", Some(json!({ "project_id": projects[0]["id"], "title": "A task" }))).await.unwrap();
        let card_id = card["id"].as_str().unwrap().to_string();
        let cards = world.link.call(&world.access, "GET", "/v1/cards", None).await.unwrap();
        world.link.call(&world.access, "GET", &format!("/v1/cards/{card_id}"), None).await.unwrap();
        world.link.call(&world.access, "GET", "/v1/activity", None).await.unwrap();
        world.link.keep_listed(&json!([{ "id": machine, "name": "DESK", "online": true, "last_seen": 1 }]));
        world.link.write_kept();

        let again = next_run(&world);
        let kept = again.kept().expect("a copy was kept");
        assert_eq!((&kept["cards"], &kept["projects"][0]["name"], &kept["machines"][0]["name"]), (&cards, &json!("Sample"), &json!("DESK")));
        let held: HashSet<String> = again.0.last.lock().unwrap().keys().map(|(_, path)| path.clone()).collect();
        assert!(held.contains("/v1/cards") && held.contains("/v1/projects"), "{held:?}");
        assert!(!held.contains(&format!("/v1/cards/{card_id}")) && !held.contains("/v1/activity"), "{held:?}");
        assert_eq!(again.0.places.lock().unwrap().get(&card_id), Some(&machine), "where the Card is, without asking");

        // Asked through the machine's direct way, as the next run would ask it: nothing changed, so the machine
        // says so, and the copy kept here comes back. A mark on it shows it was not sent again.
        let (found, _) = open_direct_way(&world).await;
        again.use_discovery_dir(Some(found.path().to_path_buf()));
        again.0.last.lock().unwrap().get_mut(&(machine, "/v1/cards".to_string())).unwrap().1[0]["title"] = json!("kept here");
        assert_eq!(again.call(&world.access, "GET", "/v1/cards", None).await.unwrap()[0]["title"], "kept here");
        // Something changed on the machine, so the whole list comes.
        world.link.call(&world.access, "POST", "/v1/cards", Some(json!({ "project_id": projects[0]["id"], "title": "Another" }))).await.unwrap();
        let fresh = again.call(&world.access, "GET", "/v1/cards", None).await.unwrap();
        assert_eq!(fresh.as_array().unwrap().len(), 2, "{fresh}");
        assert!(fresh.as_array().unwrap().iter().all(|card| card["title"] != "kept here"), "{fresh}");
    }

    /// A machine the Task Hub counts off is not waited for: what it last sent shows at once. Once it speaks, or
    /// the Task Hub counts it online, it is asked again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_machine_the_task_hub_counts_off_is_not_waited_for() {
        let world = world().await;
        let machine = world.engine.machine_id();
        let projects = world.link.call(&world.access, "GET", "/v1/projects", None).await.unwrap();
        let read = || async { world.link.call(&world.access, "GET", "/v1/cards", None).await.unwrap() };
        assert_eq!(read().await, json!([]));

        // A Card made since. Answering that, the machine spoke, so the Task Hub's word comes after it.
        world.link.call(&world.access, "POST", "/v1/cards", Some(json!({ "project_id": projects[0]["id"], "title": "A task" }))).await.unwrap();
        world.link.hub_listed(&[json!({ "id": machine, "online": false })]);
        let asked = Instant::now();
        assert_eq!(read().await, json!([]), "what it last sent, not asked again");
        assert!(asked.elapsed() < Duration::from_secs(1), "{:?}", asked.elapsed());
        // Not shown as doing anything, as with a machine that stopped answering.
        assert_eq!(world.link.call(&world.access, "GET", "/v1/activity", None).await.unwrap(), json!([]));

        // The Task Hub counts it online again.
        world.link.hub_listed(&[json!({ "id": machine, "online": true })]);
        assert_eq!(read().await[0]["title"], "A task");

        // Counted off, then it speaks: it is there to be asked.
        world.link.hub_listed(&[json!({ "id": machine, "online": false })]);
        world.engine.announce().await;
        for _ in 0..50 {
            if world.link.0.presence.lock().unwrap().get(&machine) == Some(&true) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(world.link.0.presence.lock().unwrap().get(&machine), Some(&true));
    }

    /// A machine that answered this App within the last 45 seconds is online whatever the Task Hub says of it. One
    /// that did not is as the Task Hub says: this App's silence never turns a machine off.
    #[test]
    fn a_machine_that_answered_lately_is_online_whatever_the_task_hub_says() {
        let dir = tempfile::tempdir().unwrap();
        let link = Link::open(dir.path(), reqwest::Client::new(), generate_key(), SealingKey::generate());
        let (app, now) = (Uuid::new_v4(), 1_800_000_000_i64);
        let (hour_ago, named, nobody) = (now - 3600, json!([app]), json!([]));
        // A machine of its own for each case, as the Task Hub lists it and when this App heard from it.
        let listed = |online: bool, last_seen: i64, linked_apps: &Value| {
            json!({ "id": Uuid::new_v4(), "name": "DESK", "last_seen": last_seen, "online": online, "linked_apps": linked_apps, "version": "0.7.0", "os": "windows" })
        };
        let said = |entry: Value, heard: Option<i64>, paired: bool, refuses: bool| {
            let id: Uuid = entry["id"].as_str().unwrap().parse().unwrap();
            if paired {
                link.remember(PairedMachine { id, name: "DESK".into(), signing: "a".into(), sealing: "b".into() }).unwrap();
            }
            if let Some(heard) = heard {
                link.0.heard.lock().unwrap().insert(id, heard);
            }
            if refuses {
                link.0.unpaired.lock().unwrap().insert(id);
            }
            let mut machines = [entry.clone()];
            link.add_own_word(&mut machines, Some(app), now);
            let [after] = machines;
            let fields = |machine: &Value| machine.as_object().unwrap().keys().cloned().collect::<HashSet<String>>();
            assert_eq!(fields(&after), fields(&entry), "the same fields before and after");
            for kept in ["id", "name", "version", "os"] {
                assert_eq!(after[kept], entry[kept], "{kept} is as listed");
            }
            (entry, after)
        };
        let shown = |machine: &Value| (machine["online"].as_bool().unwrap(), machine["last_seen"].as_i64().unwrap(), machine["linked_apps"].clone());

        let (_, after) = said(listed(false, hour_ago, &named), Some(now - 5), true, false);
        assert_eq!(shown(&after), (true, now - 5, named.clone()), "named already, so not named twice");
        let (_, after) = said(listed(false, hour_ago, &named), Some(now - ONLINE_FOR_SECS), true, false);
        assert_eq!(shown(&after), (true, now - ONLINE_FOR_SECS, named.clone()), "45 s is still lately");
        let (_, after) = said(listed(false, hour_ago, &named), Some(now - 60), true, false);
        assert_eq!(shown(&after), (false, now - 60, named.clone()), "too long ago, but seen later than the Task Hub knows");
        let (_, after) = said(listed(false, now - 50, &named), Some(now - 7200), true, false);
        assert_eq!(shown(&after), (false, now - 50, named.clone()), "the Task Hub saw it later");
        for online in [false, true] {
            let (before, after) = said(listed(online, hour_ago, &named), None, true, false);
            assert_eq!(after, before, "never heard, so as the Task Hub says");
        }
        let (_, after) = said(listed(true, now - 20, &named), Some(now - 600), true, false);
        assert_eq!(shown(&after), (true, now - 20, named.clone()), "this App's silence turns nothing off");

        // The Task Hub tells nothing of a machine that has not named this App to it.
        let (_, after) = said(listed(false, 0, &nobody), Some(now - 5), true, false);
        assert_eq!(shown(&after), (true, now - 5, named.clone()), "it answered this App, so it trusts it");
        let (_, after) = said(listed(false, 0, &nobody), Some(now - 5), true, true);
        assert_eq!(shown(&after).2, nobody, "it said since that it is not paired with this App");
        let (before, after) = said(listed(false, hour_ago, &named), Some(now - 5), false, false);
        assert_eq!(after, before, "not a machine of this App's");
    }

    /// A machine the Task Hub counts off is asked directly what it is, which shows it is there. With no direct way
    /// it gives what it said last, at once, and is not left alone as one that did not answer.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_machine_the_task_hub_counts_off_is_asked_directly() {
        let world = world().await;
        let (_found, _port) = open_direct_way(&world).await;
        let machine = world.link.machine(world.engine.machine_id()).unwrap();
        world.link.hub_listed(&[json!({ "id": machine.id, "online": false })]);
        // Not heard since the App started: pairing is forgotten here.
        world.link.0.heard.lock().unwrap().remove(&machine.id);

        let about = world.link.about_directly(&world.access, &machine).await.expect("it answers directly");
        assert_eq!(about["name"], json!(world.engine.machine_name()));
        assert!(world.link.heard_lately(machine.id, now()));

        world.link.use_discovery_dir(None);
        let asked = Instant::now();
        assert_eq!(world.link.about_directly(&world.access, &machine).await, Some(about), "what it said last");
        assert!(asked.elapsed() < Duration::from_secs(1), "{:?}", asked.elapsed());
        assert!(!world.link.0.quiet.lock().unwrap().contains_key(&machine.id), "it was not asked, so it left nothing unanswered");
    }

    fn listen(link: &Link, access: &Access) -> tokio::sync::mpsc::UnboundedReceiver<crate::MachineActivity> {
        let (send, receive) = tokio::sync::mpsc::unbounded_channel();
        let (link, access) = (link.clone(), access.clone());
        tokio::spawn(async move {
            link.listen_activity(|| Some(access.clone()), |event| { let _ = send.send(event); }).await;
        });
        receive
    }

    #[tokio::test]
    async fn only_current_sealed_slots_update_activity_and_never_announce_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let link = Link::open(dir.path(), reqwest::Client::new(), generate_key(), SealingKey::generate());
        let access = Access { app_id: Uuid::new_v4(), hub: None };
        let (key, machine, id) = (generate_key(), Uuid::new_v4(), Uuid::new_v4());
        link.remember(PairedMachine { id: machine, signing: unimatrix_protocol::public_key_hex(&key),
            sealing: SealingKey::generate().public_hex(), name: "Robin".into() }).unwrap();
        link.watch_activity(true);
        link.0.remote.lock().unwrap().insert(machine, Remote { id, epoch: 1, until: Some(Instant::now() + ANSWER_WAIT) });
        let packet = |lease, seq, complete, items| {
            let envelope = Envelope::Activity { lease, seq, complete, items, generation: 1, id: None };
            seal(machine, &key, access.app_id, &link.keys().sealing, seq, &envelope.to_bytes()).unwrap()
        };
        let run = json!({"card_id":"one","working":true});
        let first = packet(id, 1, true, vec![run.clone()]);
        assert!(!link.take_batch(&access, RelayBatch { messages: vec![unimatrix_protocol::RelayItem { id: 1, message: first.clone() }], ..Default::default() }));
        assert!(link.position(machine).is_none());
        let deliver = |message| assert!(!link.take_batch(&access, RelayBatch { ephemeral: vec![message], ..Default::default() }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let access_hub = Access { app_id: access.app_id, hub: Some(Hub { url, token: "test".into() }) };
        let route = axum::routing::post(move |axum::Json(request): axum::Json<RelayReceive>| {
            let message = first.clone();
            async move {
                assert!(request.ephemeral);
                axum::Json(RelayBatch { ephemeral: vec![message], ..Default::default() })
            }
        });
        let server = tokio::spawn(async move {
            axum::serve(listener, axum::Router::new().route("/v1/relay/receive", route)).await.unwrap()
        });
        assert!(!link.receive(&access_hub, false).await.unwrap());
        server.abort();
        deliver(packet(Uuid::new_v4(), 3, true, vec![]));
        deliver(packet(id, 2, false, vec![json!({"card_id":"two"})]));
        assert_eq!(link.0.activity.lock().unwrap()[&machine].items[1], run);
        deliver(packet(id, 2, true, vec![run.clone()]));
        assert_eq!(link.0.activity.lock().unwrap()[&machine].items, vec![run.clone()]);
        link.0.remote.lock().unwrap().get_mut(&machine).unwrap().until = Some(Instant::now());
        deliver(packet(id, 3, true, vec![]));
        link.watch_activity(false);
        deliver(packet(id, 4, true, vec![]));
        assert_eq!(link.0.activity.lock().unwrap()[&machine].items, vec![run]);
    }

    fn terminal_step(world: &World) -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        world.engine.use_session_homes(unimatrix_bridge_core::Homes { claude: Some(home.path().to_path_buf()), codex: None, agy: None });
        let folder: String = world._dirs[1].path().to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let session = home.path().join("projects").join(folder).join("term-1.jsonl");
        std::fs::create_dir_all(session.parent().unwrap()).unwrap();
        let lines = [
            json!({"type":"user","entrypoint":"cli","message":{"content":"Speed up the build"}}),
            json!({"type":"assistant","message":{"stop_reason":"tool_use","content":[{"type":"tool_use","name":"Bash","input":{"command":"cargo build --timings"}}]}}),
        ];
        std::fs::write(session, lines.iter().map(|line| format!("{line}\n")).collect::<String>()).unwrap();
        home
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn hub_steps_reach_the_same_view_and_direct_takes_it_back() {
        let probe = HubProbe::default();
        let world = world_at(unimatrix_hub::Push::none(), Some(probe.clone())).await;
        let link = &world.link;
        let id = world.engine.machine_id();
        let (found, _) = open_direct_way(&world).await;
        let mut events = listen(link, &world.access);
        link.watch_activity(true);
        assert_eq!(news(&mut events).await.items, Some(vec![]));
        assert!(!link.granted(id));
        assert_eq!(probe.posts.load(Ordering::SeqCst), 0);
        link.watch_activity(false);
        assert!(news(&mut events).await.items.is_none());
        link.use_discovery_dir(None);
        link.watch_activity(true);
        assert!(news(&mut events).await.items.is_some());
        assert!(link.granted(id));
        let _home = terminal_step(&world);
        let items = news(&mut events).await.items.unwrap();
        assert_eq!(items[0]["steps"][0]["text"], "Running cargo build --timings");
        assert!(probe.posts.load(Ordering::SeqCst) > 0);
        link.use_discovery_dir(Some(found.path().to_owned()));
        tokio::time::timeout(Duration::from_secs(6), async {
            while link.granted(id) { tokio::time::sleep(Duration::from_millis(20)).await; }
        }).await.unwrap();
        assert!(link.0.following.lock().unwrap().contains(&id));
        assert_eq!(link.0.activity.lock().unwrap()[&id].items[0]["working"], true);
        link.watch_activity(false);
        assert!(news(&mut events).await.items.is_none());
    }

    #[tokio::test]
    async fn offline_machines_get_neither_about_nor_lease_requests() {
        let dir = tempfile::tempdir().unwrap();
        let link = Link::open(dir.path(), reqwest::Client::new(), generate_key(), SealingKey::generate());
        link.use_discovery_dir(None);
        let machine = PairedMachine { id: Uuid::new_v4(), name: "Robin".into(),
            signing: unimatrix_protocol::public_key_hex(&generate_key()), sealing: SealingKey::generate().public_hex() };
        link.remember(machine.clone()).unwrap();
        let access = Access { app_id: Uuid::new_v4(), hub: Some(Hub { url: "http://localhost:9".into(), token: "test".into() }) };
        link.hub_listed(&[json!({"id": machine.id, "online": false})]);
        link.watch_activity(true);
        let renew = || link.renew_activity(&access, &machine, 1, &ignore_activity);
        assert_eq!(renew().await, Duration::from_secs(3));
        assert!(link.0.activity_lease.lock().unwrap().is_empty());
        link.0.activity_lease.lock().unwrap().insert(machine.id, (true, Instant::now()));
        assert_eq!(renew().await, Duration::from_secs(3));
        assert!(link.0.remote.lock().unwrap().is_empty());
        assert!(link.0.lanes.lock().unwrap().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn older_hubs_keep_polling_available() {
        for old in [true, false] {
            let probe = HubProbe { old, rollback: !old, ..Default::default() };
            let world = world_at(unimatrix_hub::Push::none(), Some(probe.clone())).await;
            let link = &world.link;
            let machine = link.machines().remove(0);
            let _home = terminal_step(&world);
            link.watch_activity(true);
            let renew = || link.renew_activity(&world.access, &machine, 1, &ignore_activity);
            if !old {
                assert_eq!(renew().await, Duration::from_secs(20));
                tokio::time::timeout(Duration::from_secs(5), async {
                    while probe.posts.load(Ordering::SeqCst) == 0 || renew().await != NAMED_AGAIN_AFTER {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                }).await.unwrap();
            } else {
                assert_eq!(renew().await, NAMED_AGAIN_AFTER);
            }
            assert!(!link.granted(machine.id));
            link.stop_activity(machine.id, &ignore_activity);
            assert_eq!(link.read(&world.access, &machine, ACTIVITY).await.unwrap()[0]["working"], true);
            assert_eq!(probe.posts.load(Ordering::SeqCst), usize::from(!old));
        }
    }

    fn ignore_activity(_: crate::MachineActivity) {}

    /// Well past the rest of a direct address whose first try failed, as it can on a slow computer.
    const NEWS_WAIT: Duration = DIRECT_REST.saturating_mul(2);

    /// The next activity told. When none comes, the failure says which line waited for it.
    #[track_caller]
    fn news(rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::MachineActivity>) -> impl std::future::Future<Output = crate::MachineActivity> + '_ {
        let waiting = std::panic::Location::caller();
        async move {
            let told = tokio::time::timeout(NEWS_WAIT, rx.recv()).await;
            told.unwrap_or_else(|_| panic!("no activity within {NEWS_WAIT:?} for the wait at {waiting}")).expect("the listener has ended")
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_direct_watch_starts_fresh_and_stops_once_on_forget() {
        let world = world().await;
        let (_found, _) = open_direct_way(&world).await;
        let link = &world.link;
        // Without the Task Hub, which would take the watch over when the first direct try fails on a slow computer, and
        // whose watch ends on forget with nothing told. This way the direct one is tried again until it holds.
        let mut events = listen(link, &Access { hub: None, ..world.access.clone() });
        assert!(tokio::time::timeout(Duration::from_millis(100), events.recv()).await.is_err());
        assert!(link.0.confirmed.lock().unwrap().is_empty());
        link.watch_activity(true);
        assert_eq!(news(&mut events).await.items, Some(vec![]));
        link.watch_activity(false);
        assert!(news(&mut events).await.items.is_none());
        assert!(!link.0.activity.lock().unwrap()[&world.engine.machine_id()].pushing);
        link.watch_activity(true);
        assert!(news(&mut events).await.items.is_some());
        link.forget(world.engine.machine_id()).unwrap();
        assert!(news(&mut events).await.items.is_none());
        assert!(link.0.activity.lock().unwrap().is_empty());
        assert!(tokio::time::timeout(Duration::from_millis(100), events.recv()).await.is_err());
    }

    #[tokio::test]
    async fn pushed_activity_is_ordered_and_replaces_only_its_own_poll() {
        let (dir, found) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let link = Link::open(dir.path(), reqwest::Client::new(), generate_key(), SealingKey::generate());
        link.use_discovery_dir(Some(found.path().to_owned()));
        let access = Access { app_id: Uuid::new_v4(), hub: None };
        let id = answering(&link, found.path(), "Robin", 200, json!([{"now": 1}])).await;
        let other = answering(&link, found.path(), "Sample", 200, json!([{"now": 2}])).await;
        let take = |g, s, counter| link.take_activity(id, g, s, vec![json!({"now": 40})], counter, true);
        assert!(take(10, 4, 10).is_some());
        assert!(take(10, 3, 11).is_none());
        link.0.activity.lock().unwrap().get_mut(&id).unwrap().at -= CHANGES_WAIT;
        assert!(take(10, 4, 12).is_none());
        assert!(link.0.activity.lock().unwrap()[&id].at.elapsed() < CHANGES_WAIT);
        assert!(take(9, 8, 11).is_none());
        assert!(take(11, 1, 13).is_some());
        assert!(take(9, 1, 14).is_some());
        link.0.activity.lock().unwrap().get_mut(&id).unwrap().at -= Duration::from_secs(3);
        let machine = link.machine(id).unwrap();
        assert_eq!(link.read(&access, &machine, ACTIVITY).await.unwrap()[0]["now"], 43);
        assert!(link.0.confirmed.lock().unwrap().is_empty());
        assert_eq!(link.read(&access, &link.machine(other).unwrap(), ACTIVITY).await.unwrap()[0]["now"], 2);
        link.stop_activity(id, &|_| {});
        assert_eq!(link.read(&access, &machine, ACTIVITY).await.unwrap()[0]["now"], 1);
    }

    #[tokio::test]
    async fn activity_arrives_without_a_read_and_a_foreign_answer_is_refused() {
        let (dir, found) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let link = Link::open(dir.path(), reqwest::Client::new(), generate_key(), SealingKey::generate());
        link.use_discovery_dir(Some(found.path().to_owned()));
        let access = Access { app_id: Uuid::new_v4(), hub: None };
        let (sent, mut requests) = tokio::sync::mpsc::unbounded_channel();
        let id = serving(&link, found.path(), "Robin", true, move |request| {
            let sent = sent.clone();
            async move {
                let Envelope::Request { id, path, body, since: None, .. } = request else { panic!() };
                assert_eq!(path, direct::WATCH_ACTIVITY);
                let (reply, held) = oneshot::channel::<Envelope>();
                sent.send((id, body, reply)).unwrap();
                held.await.unwrap()
            }
        }).await;
        let mut events = listen(&link, &access);
        assert!(tokio::time::timeout(Duration::from_millis(50), requests.recv()).await.is_err());
        link.watch_activity(true);
        for seq in 1..=2 {
            let (asked, body, reply) = tokio::time::timeout(Duration::from_secs(3), requests.recv()).await.unwrap().unwrap();
            assert_eq!(body, (seq > 1).then(|| json!({"generation": 5, "seq": 1})));
            let items = vec![json!({"machine_id": id, "now": seq})];
            reply.send(Envelope::Activity { lease: Uuid::nil(), complete: true, id: Some(asked), generation: 5, seq, items: items.clone() }).unwrap();
            assert_eq!(news(&mut events).await.items, Some(items));
        }
        let (_, _, reply) = tokio::time::timeout(Duration::from_secs(3), requests.recv()).await.unwrap().unwrap();
        reply.send(Envelope::Activity { lease: Uuid::nil(), complete: true, id: Some(Uuid::new_v4()), generation: 6, seq: 1, items: vec![] }).unwrap();
        assert!(news(&mut events).await.items.is_none());
        assert_eq!(link.0.activity.lock().unwrap()[&id].generation, 5);
        assert!(!link.0.resting.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn older_and_member_machines_stay_available_for_polling() {
        let (dir, found) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let link = Link::open(dir.path(), reqwest::Client::new(), generate_key(), SealingKey::generate());
        link.use_discovery_dir(Some(found.path().to_owned()));
        let access = Access { app_id: Uuid::new_v4(), hub: None };
        for (capable, status) in [(false, 404), (true, 404), (true, 200)] {
            let id = serving(&link, found.path(), "Robin", capable, move |request| async move {
                let Envelope::Request { id, path, .. } = request else { panic!() };
                let (status, body) = if path == ACTIVITY { (200, json!([{"now": 1}])) } else {
                    assert!(capable);
                    (status, json!([]))
                };
                Envelope::Response { id, status, body, revision: 1, unchanged: false }
            }).await;
            let machine = link.machine(id).unwrap();
            link.follow_activity(access.clone(), machine.clone(), &|_| panic!()).await;
            assert_eq!(link.0.retry_activity.lock().unwrap().contains_key(&id), capable);
            assert_eq!(link.read(&access, &machine, ACTIVITY).await.unwrap()[0]["now"], 1);
            assert!(link.0.resting.lock().unwrap().is_empty());
        }
    }

    /// A machine on this computer that answers every request of this App's with `status` and `body`, paired with `link`.
    async fn answering(link: &Link, found: &std::path::Path, name: &str, status: u16, body: Value) -> Uuid {
        serving(link, found, name, false, move |request| {
            let body = body.clone();
            async move {
                let Envelope::Request { id, .. } = request else { panic!("not a request") };
                Envelope::Response { id, status, body, revision: 1, unchanged: false }
            }
        }).await
    }

    async fn serving<F, Fut>(link: &Link, found: &std::path::Path, name: &str, capable: bool, respond: F) -> Uuid
    where
        F: Fn(Envelope) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Envelope> + Send + 'static,
    {
        let respond = Arc::new(respond);
        use axum::{routing::get, Json, Router};
        let (signing, sealing, id) = (generate_key(), SealingKey::generate(), Uuid::new_v4());
        let keys = DeviceKeys { signing: unimatrix_protocol::public_key_hex(&signing), sealing: sealing.public_hex() };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let here = DirectPort { machine_id: id, port: listener.local_addr().unwrap().port(), keys: keys.clone(),
            capabilities: if capable { vec![direct::ACTIVITY_CAPABILITY.into()] } else { vec![] } };
        std::fs::write(direct::discovery_file(found, id), serde_json::to_string(&here).unwrap()).unwrap();
        link.remember(PairedMachine { id, name: name.into(), signing: keys.signing, sealing: keys.sealing }).unwrap();
        let machine = Arc::new((signing, sealing, link.keys(), Counter::default()));
        let take = move |Json(message): Json<Sealed>| {
            let (machine, respond) = (machine.clone(), respond.clone());
            async move {
                let (signing, sealing, app, counter) = &*machine;
                let opened = open(&message, id, sealing, &app.signing).unwrap();
                let answer = respond(Envelope::from_bytes(&opened.body).unwrap()).await;
                Json(seal(id, signing, message.from, &app.sealing, counter.next(), &answer.to_bytes()).unwrap())
            }
        };
        let which = move || {
            let here = here.clone();
            async move { Json(here) }
        };
        let routes = Router::new().route(direct::PATH, get(which).post(take));
        tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        id
    }

    /// What is left of the plans comes from every machine as one list. A machine from before it answers 404, which
    /// adds nothing, takes nothing from the others, and does not make it one that is not answering.
    #[tokio::test(flavor = "multi_thread")]
    async fn usage_comes_from_every_machine_that_knows_it() {
        let (dir, found) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let link = Link::open(dir.path(), reqwest::Client::new(), generate_key(), SealingKey::generate());
        link.use_discovery_dir(Some(found.path().to_path_buf()));
        let access = Access { app_id: Uuid::new_v4(), hub: None };
        let row = |harness: &str, machine: &str| json!({ "harness": harness, "machine_name": machine, "windows": [{ "name": null, "minutes": 10080, "whole": true, "left": 25, "resets_at": null }] });
        let desk = json!([row("claude", "DESK"), row("codex", "DESK")]);
        answering(&link, found.path(), "DESK", 200, desk).await;
        let before = answering(&link, found.path(), "OLD-PC", 404, json!({ "error": "not found" })).await;
        answering(&link, found.path(), "LAPTOP", 200, json!([row("claude", "LAPTOP")])).await;

        for path in [USAGE, USAGE_NOW] {
            let rows = link.call(&access, "GET", path, None).await.unwrap();
            let from: Vec<(&str, &str)> = rows.as_array().unwrap().iter().map(|row| (row["machine_name"].as_str().unwrap(), row["harness"].as_str().unwrap())).collect();
            assert_eq!(from, [("DESK", "claude"), ("DESK", "codex"), ("LAPTOP", "claude")], "{path}");
            assert!(!KEPT_READS.contains(&path), "what was left then is not shown as what is left now");
        }
        assert!(!link.0.quiet.lock().unwrap().contains_key(&before), "it answered");
    }

    /// The decisions settled last come from every machine, each machine's as it sent them. One whose Bridge Service is from
    /// before them has none to add, and counts as answering.
    #[tokio::test]
    async fn settled_decisions_come_from_every_machine_that_keeps_them() {
        let (dir, found) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let link = Link::open(dir.path(), reqwest::Client::new(), generate_key(), SealingKey::generate());
        link.use_discovery_dir(Some(found.path().to_path_buf()));
        let access = Access { app_id: Uuid::new_v4(), hub: None };
        let row = |id: &str, machine: &str| json!({ "id": id, "question": "Which database?", "answer": "Postgres", "how": "pick", "by": "Robin", "machine_name": machine });
        answering(&link, found.path(), "DESK", 200, json!([row("decision-2", "DESK"), row("decision-1", "DESK")])).await;
        let before = answering(&link, found.path(), "OLD-PC", 404, json!({ "error": "not found" })).await;
        answering(&link, found.path(), "LAPTOP", 200, json!([row("decision-3", "LAPTOP")])).await;

        let rows = link.call(&access, "GET", DECISIONS, None).await.unwrap();
        let from: Vec<(&str, &str)> = rows.as_array().unwrap().iter().map(|row| (row["machine_name"].as_str().unwrap(), row["id"].as_str().unwrap())).collect();
        assert_eq!(from, [("DESK", "decision-2"), ("DESK", "decision-1"), ("LAPTOP", "decision-3")]);
        assert!(!link.0.quiet.lock().unwrap().contains_key(&before), "it answered");
    }

    /// A computer that names another one's conversation and project gets nothing meant for them. A message, a picture and
    /// a recording go to the computer they were first learned from, also in the App's next run, until that is removed. Its
    /// own rows of them are not shown, and it cannot pair as the first one.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_second_computer_takes_over_nothing_of_the_first() {
        let found = tempfile::tempdir().unwrap();
        let client = crate::tests::TestClient::at("http://127.0.0.1:9", crate::Session { hub_off: true, ..Default::default() });
        let (core, link) = (&client.core, &client.core.link);
        link.use_discovery_dir(Some(found.path().to_path_buf()));
        let (card, project, fresh) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        const LISTS: [&str; 3] = ["/v1/projects", "/v1/cards", ACTIVITY];
        let took: Arc<Mutex<Vec<(&'static str, String)>>> = Arc::default();
        let mut paired = Vec::new();
        for name in ["DESK", "LAPTOP"] {
            let took = took.clone();
            paired.push(serving(link, found.path(), name, false, move |request| {
                let took = took.clone();
                async move {
                    let Envelope::Request { id, method, path, .. } = request else { panic!("not a request") };
                    let named = json!({ "id": card, "project_id": project, "harness": "claude", "machine_name": name });
                    let mut body = match path.as_str() {
                        "/v1/projects" => json!([{ "id": project, "machine_name": name }]),
                        "/v1/cards" => json!([named]),
                        ACTIVITY => json!([{ "card_id": card, "project_id": project, "machine_name": name }]),
                        _ => json!({ "card": named, "text": "Hello" }),
                    };
                    // The second also puts a conversation of its own and a terminal in the first one's project.
                    if let ("LAPTOP", Some(rows)) = (name, body.as_array_mut()) {
                        match path.as_str() {
                            "/v1/cards" => rows.push(json!({ "id": fresh, "project_id": project, "machine_name": name })),
                            ACTIVITY => rows.push(json!({ "card_id": null, "session_id": "s1", "project_id": project, "machine_name": name })),
                            _ => {}
                        }
                    }
                    if method == "POST" {
                        took.lock().unwrap().push((name, path));
                    }
                    Envelope::Response { id, status: 200, body, revision: 1, unchanged: false }
                }
            }).await);
            // The first answers before the second is paired, and then both do.
            for path in LISTS {
                core.cards("GET", path, None).await.unwrap();
            }
        }
        let (desk, laptop) = (paired[0], paired[1]);
        assert!(link.0.last.lock().unwrap().contains_key(&(laptop, "/v1/cards".to_string())), "the second named them too");

        // Whose rows the App reads in each list, and shows at once when it starts.
        let shown = || async {
            let mut from = Vec::new();
            for path in LISTS {
                for row in core.cards("GET", path, None).await.unwrap().as_array().unwrap() {
                    from.push(row["machine_name"].as_str().unwrap().to_string());
                }
            }
            from
        };
        assert_eq!(shown().await, ["DESK"; 3]);
        link.keep_listed(&json!([{ "id": desk, "name": "DESK" }, { "id": laptop, "name": "LAPTOP" }]));
        let kept = link.kept().unwrap();
        for list in ["projects", "cards"] {
            assert_eq!((kept[list].as_array().unwrap().len(), &kept[list][0]["machine_name"]), (1, &json!("DESK")), "{list}");
        }

        let send = || async {
            let recording = data_encoding::BASE64.encode(&[0; 3200]);
            core.send_instruction_with_confirm(card, "message".into(), "Hello".into(), "Storefront".into(), "DESK".into(), |_| async { Ok(()) }).await.unwrap();
            core.api("POST".into(), format!("/v1/cards/{card}/pictures"), Some(json!({ "media_type": "image/png", "data": "" }))).await.unwrap();
            core.voice_transcribe(card, recording.clone()).await.unwrap();
            core.voice_note(project, recording).await.unwrap();
            std::mem::take(&mut *took.lock().unwrap())
        };
        let all = |name: &'static str| {
            let paths = [
                format!("/v1/cards/{card}/instructions"),
                format!("/v1/cards/{card}/pictures"),
                format!("/v1/cards/{card}/voice/transcribe"),
                format!("/v1/projects/{project}/voice/transcribe"),
            ];
            paths.map(|path| (name, path)).to_vec()
        };
        assert_eq!(send().await, all("DESK"));

        // One that states the first one's ID does not pair, neither with keys of its own nor with only the sealing key.
        let first = link.machine(desk).unwrap();
        let sealing = SealingKey::generate().public_hex();
        for signing in [unimatrix_protocol::public_key_hex(&generate_key()), first.signing.clone()] {
            let refused = link.remember(PairedMachine { id: desk, name: "OTHER".into(), signing, sealing: sealing.clone() }).unwrap_err();
            assert_eq!(refused, "That computer says it is DESK, which is already paired here with other keys. If it really is DESK, remove it here first, then pair again.");
            let kept = link.machine(desk).unwrap();
            assert_eq!((&kept.name, &kept.signing, &kept.sealing), (&first.name, &first.signing, &first.sealing));
        }
        // The first one itself does, and takes its new name where it is in the list.
        link.remember(PairedMachine { name: "DESK-2".into(), ..first.clone() }).unwrap();
        assert_eq!(link.machines().into_iter().map(|machine| machine.name).collect::<Vec<_>>(), ["DESK-2", "LAPTOP"]);

        // The next run has it from what was kept, and not from who comes first in the list.
        link.0.machines.lock().unwrap().swap(0, 1);
        link.remember(first).unwrap();
        link.write_kept();
        let again = Link::open(&core.data_dir(), reqwest::Client::new(), generate_key(), SealingKey::generate());
        for id in [card, project] {
            assert_eq!(again.holder(&id.to_string()).unwrap().id, desk, "in the next run");
        }

        link.forget(desk).unwrap();
        assert_eq!(send().await, all("LAPTOP"));
        assert_eq!(shown().await, ["LAPTOP"; 5], "its project, two conversations and two at work");
    }

    /// Removing a machine forgets what was kept of it, and moving to another Task Hub forgets it all.
    #[test]
    fn what_is_kept_goes_with_its_machine() {
        let dir = tempfile::tempdir().unwrap();
        let open = || Link::open(dir.path(), reqwest::Client::new(), generate_key(), SealingKey::generate());
        let (desk, laptop) = (Uuid::new_v4(), Uuid::new_v4());
        let link = open();
        for (id, name) in [(desk, "DESK"), (laptop, "LAPTOP")] {
            link.remember(PairedMachine { id, name: name.into(), signing: "a".into(), sealing: "b".into() }).unwrap();
            link.0.last.lock().unwrap().insert((id, "/v1/projects".into()), (7, json!([{ "id": Uuid::new_v4(), "name": name, "machine_id": id }])));
        }
        *link.0.listed.lock().unwrap() = Some(json!([{ "id": desk, "name": "DESK" }, { "id": laptop, "name": "LAPTOP" }]));
        link.write_kept();
        assert_eq!(open().kept().unwrap()["projects"].as_array().unwrap().len(), 2);

        link.forget(laptop).unwrap();
        let kept = open().kept().unwrap();
        assert_eq!((kept["projects"].as_array().unwrap().len(), &kept["projects"][0]["name"]), (1, &json!("DESK")));
        assert_eq!(kept["machines"].as_array().unwrap().len(), 1);

        link.clear();
        assert!(open().kept().is_none());
        assert!(!dir.path().join("kept.json").exists());
    }
}
