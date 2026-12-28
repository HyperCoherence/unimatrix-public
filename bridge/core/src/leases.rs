//! One sender per interested owner. The feed itself is the pending buffer.
use super::*;
use tokio::time::{self, Instant as Tick};
use unimatrix_protocol::{EphemeralSent, MAX_EPHEMERAL_PLAIN};

const LIFE: Duration = Duration::from_secs(45);
const ACTIVITY_BACKOFF_CAP: Duration = Duration::from_secs(30);

pub(super) fn activity_backoff(retry_after: Option<Duration>, backoff: Duration, remaining: Duration) -> (Duration, Duration) {
    let wait = retry_after.unwrap_or(backoff).min(ACTIVITY_BACKOFF_CAP).min(remaining);
    let next = backoff.saturating_mul(2).min(ACTIVITY_BACKOFF_CAP);
    (wait, next)
}

#[derive(Default)]
pub(super) struct Leases {
    state: Mutex<State>,
    direct: Mutex<HashMap<Uuid, (usize, Tick)>>,
}

#[derive(Default)]
struct State {
    hub: Option<String>,
    polls: u64,
    apps: HashMap<Uuid, watch::Sender<Lease>>,
}

#[derive(Clone, Copy)]
struct Lease {
    id: Uuid,
    until: Tick,
    poll: u64,
}

pub(super) struct DirectWatch<'a>(&'a Leases, Uuid);

impl Drop for DirectWatch<'_> {
    fn drop(&mut self) {
        let mut direct = self.0.direct.lock().unwrap();
        let (open, end) = direct.get_mut(&self.1).unwrap();
        *open -= 1;
        *end = Tick::now() + Duration::from_secs(2);
    }
}

impl Leases {
    pub(super) fn direct(&self, app: Uuid) -> DirectWatch<'_> {
        let mut direct = self.direct.lock().unwrap();
        direct.retain(|_, (open, end)| *open > 0 || *end > Tick::now());
        direct.entry(app).or_insert((0, Tick::now())).0 += 1;
        DirectWatch(self, app)
    }

    fn held(&self, app: Uuid) -> bool {
        self.direct.lock().unwrap().get(&app).is_some_and(|(open, end)| *open > 0 || *end > Tick::now())
    }

    pub(super) fn check_in(&self, hub: Option<String>) {
        let mut state = self.state.lock().unwrap();
        if state.hub != hub { state.apps.clear(); }
        state.hub = hub;
        state.polls += 1;
        for tx in state.apps.values() { tx.send_modify(|l| l.poll = state.polls); }
    }

    fn refused(&self, app: Uuid, id: Uuid, unpaired: bool) {
        let mut state = self.state.lock().unwrap();
        if !state.apps.get(&app).is_some_and(|tx| tx.borrow().id == id) { return; }
        if unpaired {
            state.apps.remove(&app);
        } else {
            state.hub = None;
            state.apps.clear();
        }
    }
}

impl Engine {
    pub(super) async fn activity_lease(&self, app: Uuid, body: Value) -> (u16, Value) {
        let denied = (200, json!({"granted":false}));
        if !matches!(self.grant(app), Grant::Owner) { return (403, json!({"error":"owner only"})); }
        let Some(id) = body["id"].as_str().and_then(|v| Uuid::parse_str(v).ok()) else {
            return (400, json!({"error":"missing lease id"}));
        };
        {
            let mut state = self.leases.state.lock().unwrap();
            if body["end"] == true {
                if state.apps.get(&app).is_some_and(|tx| tx.borrow().id == id) { state.apps.remove(&app); }
                return denied;
            }
            if state.hub.is_none() { return denied; }
            let lease = Lease { id, until: Tick::now() + LIFE, poll: state.polls };
            if let Some(tx) = state.apps.get(&app) {
                tx.send_replace(lease);
            } else {
                let (tx, rx) = watch::channel(lease);
                state.apps.insert(app, tx);
                let engine = self.clone();
                let feed = self.feed.latest.subscribe();
                tokio::spawn(async move { engine.send_activity(app, rx, feed).await });
            }
        }
        self.feed.renew(LIFE);
        self.publish_activity(true).await;
        if !self.store.trusted_app(app).ok().flatten().is_some_and(|a| a.owner) {
            self.leases.refused(app, id, true);
            return (403, json!({"error":"owner only"}));
        }
        let activity::Snapshot { seq, mut items } = self.feed.latest.borrow().clone();
        for item in &mut items { item["now"] = json!(now()); }
        (200, json!({"granted":true,"seconds":LIFE.as_secs(),
            "snapshot":{"generation":self.feed.generation,"seq":seq,"items":items}}))
    }

    async fn send_activity(&self, app: Uuid, mut control: watch::Receiver<Lease>, mut feed: watch::Receiver<activity::Snapshot>) {
        let mut limit = MAX_EPHEMERAL_PLAIN;
        let mut paused = None;
        let mut unauthorized = None;
        let mut pending = false;
        let mut backoff = Duration::from_secs(1);
        loop {
            let lease = *control.borrow_and_update();
            if control.has_changed().is_err() { return; }
            if lease.until <= Tick::now() {
                let mut state = self.leases.state.lock().unwrap();
                if matches!(control.has_changed(), Ok(true)) { continue; }
                if control.has_changed().is_ok() { state.apps.remove(&app); }
                return;
            }
            let ready = paused != Some(lease.until) && unauthorized != Some(lease.poll);
            if !pending || !ready {
                tokio::select! {
                    _ = time::sleep_until(lease.until) => continue,
                    result = control.changed() => { if result.is_err() { return; } continue; }
                    _ = feed.changed(), if ready => { pending = true; continue; }
                }
            }
            if self.leases.held(app) {
                time::sleep(Duration::from_millis(200)).await;
                continue;
            }
            let Some(owner) = self.store.trusted_app(app).ok().flatten().filter(|a| a.owner) else {
                self.leases.refused(app, lease.id, true);
                continue;
            };
            let Ok(Some((url, token))) = self.link() else {
                unauthorized = Some(lease.poll);
                continue;
            };
            if self.leases.state.lock().unwrap().hub.as_ref() != Some(&url) {
                self.leases.refused(app, lease.id, true);
                return;
            }
            let mut snapshot = feed.borrow_and_update().clone();
            for item in &mut snapshot.items { item["now"] = json!(now()); }
            let packet = packet(lease.id, self.feed.generation, snapshot, limit);
            pending = false;
            if control.has_changed().unwrap_or(true) || self.leases.held(app) || lease.until <= Tick::now() {
                pending = true;
                continue;
            }
            let Ok(message) = self.seal_for(&owner, &packet) else { continue };
            let response = self.client.post(format!("{url}/v1/relay/ephemeral")).bearer_auth(token)
                .timeout(Duration::from_secs(3)).json(&RelaySend { message }).send().await;
            if control.has_changed().is_err() { return; }
            let mut wait = Duration::from_secs(1);
            if let Ok(response) = response {
                match response.status().as_u16() {
                    200 => {
                        backoff = Duration::from_secs(1);
                        if let Ok(sent) = response.json::<EphemeralSent>().await {
                            if !sent.kept { paused = Some(lease.until); }
                            continue;
                        }
                    }
                    404 => {
                        let unpaired = response.json::<Value>().await.ok().is_some_and(|v| v.get("error").is_some());
                        self.leases.refused(app, lease.id, unpaired);
                        continue;
                    }
                    401 => { unauthorized = Some(lease.poll); pending = true; continue; }
                    413 => {
                        if limit == MAX_EPHEMERAL_PLAIN { tracing::warn!("Task Hub refused the live update size"); }
                        if limit <= 512 { paused = Some(lease.until); continue; }
                        limit /= 2;
                    }
                    429 | 503 => {
                        let remaining = lease.until.saturating_duration_since(Tick::now());
                        let (delay, next) = activity_backoff(retry_after(response.headers()), backoff, remaining);
                        wait = delay;
                        backoff = next;
                    }
                    _ => {}
                }
            }
            pending = true;
            if !wait.is_zero() {
                let sleep = time::sleep(wait);
                tokio::pin!(sleep);
                loop {
                    tokio::select! {
                        _ = &mut sleep => break,
                        result = control.changed() => if result.is_err() { return; },
                    }
                }
            }
        }
    }
}

fn packet(lease: Uuid, generation: i64, snapshot: activity::Snapshot, limit: usize) -> Envelope {
    let mut packet = Envelope::Activity { id: None, lease, generation, seq: snapshot.seq, complete: true, items: snapshot.items };
    for keep in [3, 1] {
        if packet.to_bytes().len() <= limit { return packet; }
        let Envelope::Activity { items, complete, .. } = &mut packet else { unreachable!() };
        // A renewal can restore omitted steps even if the sequence is unchanged.
        *complete = false;
        for item in items {
            if let Some(steps) = item["steps"].as_array_mut() {
                steps.drain(..steps.len().saturating_sub(keep));
            }
        }
    }
    if packet.to_bytes().len() > limit {
        let Envelope::Activity { items, complete, .. } = &mut packet else { unreachable!() };
        *complete = false;
        items.sort_by_key(|item| std::cmp::Reverse(item["steps"][0]["at"].as_i64().or(item["started_at"].as_i64())));
        let header = Envelope::Activity { id: None, lease, generation, seq: snapshot.seq, complete: false, items: vec![] };
        let mut left = limit.saturating_sub(header.to_bytes().len());
        let count = items.iter().take_while(|item| {
            let bytes = serde_json::to_vec(item).unwrap().len() + 1;
            if bytes > left { return false; }
            left -= bytes;
            true
        }).count();
        items.truncate(count);
    }
    packet
}

#[cfg(test)]
impl Leases {
    pub(super) fn active(&self, app: Uuid) -> bool {
        self.state.lock().unwrap().apps.contains_key(&app)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_updates_keep_the_most_recent_runs_and_fit() {
        let items = (0..100).map(|n| json!({"steps":[{"at":0},{"at":n,"text":"x".repeat(900)}]})).collect();
        let update = packet(Uuid::new_v4(), 3, activity::Snapshot { seq: 4, items }, MAX_EPHEMERAL_PLAIN);
        assert!(update.to_bytes().len() <= MAX_EPHEMERAL_PLAIN);
        let Envelope::Activity { complete: false, items, .. } = update else { panic!() };
        assert_eq!(items[0]["steps"][0]["at"], 99);
    }

    #[tokio::test]
    async fn rollback_disables_the_route_but_an_unpaired_app_only_loses_its_lease() {
        let leases = Leases::default();
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        leases.check_in(Some("hub".into()));
        let mut receivers = vec![];
        for id in [a, b] {
            let (tx, rx) = watch::channel(Lease { id, until: Tick::now() + LIFE, poll: 0 });
            leases.state.lock().unwrap().apps.insert(id, tx);
            receivers.push(rx);
        }
        leases.refused(a, a, true);
        assert!(!leases.active(a) && leases.active(b));
        leases.refused(b, b, false);
        assert!(leases.state.lock().unwrap().hub.is_none());
        assert!(!leases.active(b));
        leases.check_in(Some("hub".into()));
        assert!(leases.state.lock().unwrap().hub.is_some());
    }
}
