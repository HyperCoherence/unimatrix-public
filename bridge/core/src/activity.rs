//! Whole activity snapshots, independent of the Card revision.
use super::*;
use sessions::effort::{self, Files, HelperLevels, Sidecars, TurnFile};
use tokio::{sync::oneshot, task::{self, JoinSet}};
use tokio::time::{self, Instant as Tick};

const INTERVAL: Duration = Duration::from_millis(200);
const GRACE: Duration = Duration::from_secs(5);
const FINAL_READ: Duration = Duration::from_millis(200);

#[derive(Default, Clone)]
pub(super) struct Snapshot {
    pub(super) seq: i64,
    pub(super) items: Vec<Value>,
}

struct Session {
    stamp: (u64, SystemTime),
    doing: Option<Arc<sessions::Now>>,
    helper_efforts: HelperSearch,
    seen: bool,
}

/// Each helper gets its own four chances, even when others start or finish between looks.
const DELAYS: [u64; 4] = [1, 2, 4, 8];

#[derive(Default)]
struct HelperSearch {
    levels: HelperLevels,
    pending: HashMap<String, (Tick, usize)>,
    sidecars: Sidecars,
}

struct Lookup {
    ids: Vec<String>,
    sidecars: Sidecars,
    found: HelperLevels,
}

impl Lookup {
    fn read(mut self, files: &Files) -> Self {
        self.found = effort::helpers(files, &self.ids, now(), &mut self.sidecars);
        self
    }
}

impl HelperSearch {
    fn track(&mut self, helpers: &[(String, String)], at: Tick) {
        let active = |id: &String| helpers.iter().any(|(other, _)| id == other);
        self.levels.retain(|id, _| active(id));
        self.pending.retain(|id, _| active(id));
        for (id, _) in helpers {
            if self.levels.contains_key(id) { continue; }
            if !harness::valid_session_id(id) {
                self.levels.insert(id.clone(), None);
            } else {
                self.pending.entry(id.clone()).or_insert((at + Duration::from_secs(DELAYS[0]), 0));
            }
        }
    }

    fn next(&self) -> Option<Tick> {
        self.pending.values().map(|(at, _)| *at).min()
    }

    fn due(&mut self, at: Tick) -> Option<Lookup> {
        let ids: Vec<_> = self.pending.iter().filter(|(_, (due, _))| *due <= at).map(|(id, _)| id.clone()).collect();
        if ids.is_empty() { return None; }
        Some(Lookup { ids, sidecars: std::mem::take(&mut self.sidecars), found: HelperLevels::new() })
    }

    fn finish(&mut self, mut lookup: Lookup, at: Tick) {
        self.sidecars = lookup.sidecars;
        for id in lookup.ids {
            // A helper can have finished while the read was in flight.
            let Some((_, attempt)) = self.pending.remove(&id) else { continue };
            if let Some(level) = lookup.found.remove(&id) {
                self.levels.insert(id, level);
            } else if let Some(&delay) = DELAYS.get(attempt + 1) {
                self.pending.insert(id, (at + Duration::from_secs(delay), attempt + 1));
            } else {
                self.levels.insert(id, None);
            }
        }
    }
}

pub(super) struct ActivityFeed {
    pub(super) generation: i64,
    pub(super) latest: watch::Sender<Snapshot>,
    pub(super) lease: watch::Sender<Tick>,
    pub(super) turn: Notify,
    dirty: Notify,
    publishing: Mutex<()>,
    pub(super) scanning: Mutex<()>,
    files: Mutex<HashMap<PathBuf, Session>>,
    /// The Codex files the last scan found. Only whoever holds `scanning` uses it.
    codex: Mutex<sessions::CodexFiles>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_helper_without_a_file_stops_being_looked_for() {
        let home = tempfile::tempdir().unwrap();
        let files = Files::Codex { home: home.path().to_owned(), since: now() };
        let mut search = HelperSearch::default();
        let helpers = vec![("missing".into(), "Check menus".into()), ("/root/read_ui".into(), "Check prices".into())];
        let mut at = Tick::now();
        search.track(&helpers, at);
        assert_eq!(search.levels["/root/read_ui"], None);
        for delay in [1, 2, 4, 8] {
            assert!(search.due(at).is_none());
            at += Duration::from_secs(delay);
            let lookup = search.due(at).unwrap();
            assert_eq!(lookup.ids, ["missing"]);
            search.finish(lookup.read(&files), at);
            search.track(&helpers, at);
        }
        assert_eq!(search.levels["missing"], None);
        assert!(search.next().is_none());
        assert!(search.due(at + Duration::from_secs(60)).is_none());
    }
}

impl Default for ActivityFeed {
    fn default() -> Self {
        Self {
            generation: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64,
            latest: watch::channel(Snapshot::default()).0,
            lease: watch::channel(Tick::now()).0,
            turn: Notify::new(),
            dirty: Notify::new(),
            publishing: Mutex::default(),
            scanning: Mutex::default(),
            files: Mutex::default(),
            codex: Mutex::default(),
        }
    }
}

impl ActivityFeed {
    pub(super) fn renew(&self, hold: Duration) {
        let until = Tick::now() + hold + GRACE;
        self.lease.send_if_modified(|end| {
            if *end >= until { return false; }
            *end = until;
            true
        });
    }

    pub(super) fn session(&self, harness: Harness, path: &Path, folder: &str) -> Option<Arc<sessions::Now>> {
        let meta = path.metadata().ok()?;
        let stamp = (meta.len(), meta.modified().ok()?);
        let mut files = self.files.lock().expect("session cache");
        if let Some(entry) = files.get_mut(path).filter(|entry| entry.stamp == stamp) {
            entry.seen = true;
            return entry.doing.clone();
        }
        let doing = sessions::now(harness, path, folder).map(Arc::new);
        let helper_efforts = files.remove(path).filter(|entry| {
            entry.doing.as_ref().and_then(|last| last.turn_started) == doing.as_ref().and_then(|now| now.turn_started)
        }).map(|entry| entry.helper_efforts).unwrap_or_default();
        files.insert(path.to_owned(), Session { stamp, doing: doing.clone(), helper_efforts, seen: true });
        doing
    }

    /// A helper can write its first reply without the terminal's own file changing.
    pub(super) fn terminal_efforts(
        &self, homes: &Homes, harness: Harness, path: &Path, helpers: &[(String, String)],
    ) -> HelperLevels {
        let mut files = self.files.lock().expect("session cache");
        let Some(entry) = files.get_mut(path) else { return HashMap::new() };
        let search = &mut entry.helper_efforts;
        let at = Tick::now();
        search.track(helpers, at);
        if let Some(lookup) = search.due(at) {
            let lookup = match (harness, &homes.codex) {
                (Harness::Claude, _) => lookup.read(&Files::Claude(path.to_owned())),
                (Harness::Codex, Some(home)) => {
                    let since = entry.doing.as_ref().and_then(|doing| doing.turn_started).unwrap_or_else(now);
                    lookup.read(&Files::Codex { home: home.clone(), since })
                }
                _ => lookup,
            };
            search.finish(lookup, Tick::now());
        }
        search.levels.clone()
    }
}

/// Owned by one conversation's event loop. Workers only return data. Replacing a set drops
/// its receiver, so even a blocking read that finishes after the next Working cannot report.
#[derive(Default)]
pub(super) struct Efforts {
    files: Option<Files>,
    agent: JoinSet<Option<String>>,
    finish: Option<oneshot::Sender<()>>,
    helpers: HelperSearch,
    reading: JoinSet<Lookup>,
}

impl Efforts {
    pub(super) fn start(&mut self, engine: &Engine, card: Uuid, new_session: bool) {
        self.heard_agent();
        self.reading = JoinSet::new();
        self.files = None;
        let Ok(Some(session)) = engine.cards.session_of(card) else { return };
        let Ok(Some(project)) = engine.store.project(session.project_id) else { return };
        let harness = session.harness.unwrap_or(project.harness);
        let at = now();
        let folder = engine.work_folder(&project, card);
        let Some(files) = Files::for_run(engine.homes(), harness, &folder, &session.session_id, at) else { return };
        self.files = Some(files.clone());
        let (finish, mut ending) = oneshot::channel();
        self.finish = Some(finish);
        let start = task::spawn_blocking(move || TurnFile::start(files, session.session_id, new_session, at));
        self.agent.spawn(async move {
            let mut file = start.await.ok()??;
            loop {
                let last = tokio::select! {
                    ended = &mut ending => { ended.ok()?; true }
                    _ = time::sleep(ACTIVITY_FRESH) => false,
                };
                let (next, level) = task::spawn_blocking(move || {
                    let level = file.read(now());
                    (file, level)
                }).await.ok()?;
                if last || level.is_some() { return level.flatten(); }
                file = next;
            }
        });
    }

    /// What the program says on its stream takes precedence over any file read.
    pub(super) fn heard_agent(&mut self) {
        self.finish = None;
        self.agent = JoinSet::new();
    }

    pub(super) fn track(&mut self, helpers: &[(String, String)]) -> HelperLevels {
        self.helpers.track(helpers, Tick::now());
        self.helpers.levels.clone()
    }

    /// Polled alongside agent events. A timer only starts a read, it never waits for one.
    pub(super) async fn next(&mut self, engine: &Engine, card: Uuid, generation: Uuid) {
        let due = self.helpers.next().filter(|_| self.files.is_some() && self.reading.is_empty());
        tokio::select! {
            Some(result) = self.agent.join_next() => {
                self.finish = None;
                if let Ok(Some(level)) = result {
                    engine.file_effort(card, generation, level);
                }
            }
            Some(result) = self.reading.join_next() => {
                if let Ok(lookup) = result {
                    self.helpers.finish(lookup, Tick::now());
                    let conversations = engine.conversations.lock().expect("conversations lock");
                    if conversations.get(&card).is_some_and(|live| live.generation == generation) {
                        engine.edit_run(card, |run| run.helper_efforts = self.helpers.levels.clone());
                    }
                }
            }
            _ = time::sleep_until(due.unwrap_or_else(Tick::now)), if due.is_some() => {
                if let (Some(files), Some(lookup)) = (self.files.clone(), self.helpers.due(Tick::now())) {
                    self.reading.spawn_blocking(move || lookup.read(&files));
                }
            }
            else => std::future::pending().await,
        }
    }

    /// A short turn may end before the first look. Only the agent gets a final, bounded read.
    pub(super) async fn end(&mut self, engine: &Engine, card: Uuid, generation: Uuid, paused: bool) {
        if let Some(finish) = self.finish.take() {
            let _ = finish.send(());
            if let Ok(Some(Ok(Some(level)))) = time::timeout(FINAL_READ, self.agent.join_next()).await {
                engine.file_effort(card, generation, level);
            }
        }
        self.heard_agent();
        if !paused { *self = Self::default(); }
    }
}

impl Engine {
    fn file_effort(&self, card: Uuid, generation: Uuid, level: String) {
        let conversations = self.conversations.lock().expect("conversations lock");
        if conversations.get(&card).is_some_and(|live| live.generation == generation) {
            self.report_effort(card, Some(level));
        }
    }

    pub(super) fn edit_run(&self, card: Uuid, edit: impl FnOnce(&mut LiveRun)) {
        if let Some(run) = self.live.lock().expect("live lock").get_mut(&card) {
            edit(run);
            self.feed.dirty.notify_one();
        }
    }

    pub(super) fn remember_effort(&self, card: Uuid, level: Option<&str>) {
        if self.cards.set_last_effort(card, level).unwrap_or(false) {
            self.changed.notify_one();
        }
    }

    pub(super) fn report_effort(&self, card: Uuid, level: Option<String>) {
        let level = level.map(|name| self.vault.hide(&name));
        self.remember_effort(card, level.as_deref());
        self.edit_run(card, |run| run.effort = level);
    }

    // Only the scanner touches the files. A concurrent look uses the preceding scan.
    pub(super) fn terminals_for(&self, freshness: Duration) -> Vec<Value> {
        let scan = self.feed.scanning.try_lock();
        {
            let cached = self.activity.lock().expect("activity lock");
            if let Some((at, items)) = cached.as_ref() {
                if scan.is_err() || at.elapsed() < freshness { return items.clone(); }
            } else if scan.is_err() {
                return Vec::new();
            }
        }
        let items = self.look_at_terminals(&mut self.feed.codex.lock().expect("codex files"));
        self.feed.files.lock().expect("session cache").retain(|_, entry| std::mem::take(&mut entry.seen));
        *self.activity.lock().expect("activity lock") = Some((Instant::now(), items.clone()));
        self.feed.dirty.notify_one();
        items
    }

    pub(super) async fn publish_activity(&self, first_look: bool) -> bool {
        let engine = self.clone();
        tokio::task::spawn_blocking(move || {
            // Only a first request may need to read files itself. The teller always
            // has the separate scanner and must be free to publish during a scan.
            if first_look { engine.terminals_for(GRACE); }
            let _guard = engine.feed.publishing.lock().expect("publisher");
            // Another scan may have finished while this look waited.
            let terminals = engine.activity.lock().expect("activity lock").as_ref().map(|(_, rows)| rows.clone()).unwrap_or_default();
            let items = engine.compose_activity(terminals);
            engine.feed.latest.send_if_modified(|last| {
                if last.items.len() == items.len() && last.items.iter().zip(&items).all(|(old, new)| {
                    old.as_object().unwrap().len() == new.as_object().unwrap().len()
                        && old.as_object().unwrap().iter().all(|(key, value)| key == "now" || new.get(key) == Some(value))
                }) { return false; }
                last.seq += 1;
                last.items = items;
                true
            })
        }).await.unwrap_or(false)
    }

    pub(super) async fn tell_activity(&self) {
        let mut changes = self.changed.count.subscribe();
        let mut lease = self.feed.lease.subscribe();
        let mut next = Tick::now();
        loop {
            let until = *lease.borrow_and_update();
            if until <= Tick::now() {
                let _ = lease.changed().await;
                continue;
            }
            let urgent = tokio::select! {
                biased;
                _ = self.feed.turn.notified() => true,
                _ = self.feed.dirty.notified() => false,
                _ = changes.changed() => false,
                _ = lease.changed() => continue,
                _ = time::sleep_until(until) => continue,
            };
            // Turn boundaries bypass the throttle, including during an ordinary wait.
            let urgent = if !urgent && next > Tick::now() {
                tokio::select! {
                    _ = self.feed.turn.notified() => true,
                    _ = time::sleep_until(next) => false,
                }
            } else {
                urgent
            };
            if *lease.borrow() <= Tick::now() { continue; }
            let start = Tick::now();
            if self.publish_activity(false).await { next = if urgent { start } else { start + INTERVAL }; }
        }
    }

    pub(super) async fn scan_activity(&self) {
        let mut lease = self.feed.lease.subscribe();
        loop {
            if *lease.borrow_and_update() <= Tick::now() {
                let _ = lease.changed().await;
                continue;
            }
            time::sleep(ACTIVITY_FRESH).await;
            if *lease.borrow() <= Tick::now() { continue; }
            let engine = self.clone();
            let _ = tokio::task::spawn_blocking(move || engine.terminals_for(ACTIVITY_FRESH)).await;
        }
    }

    pub(crate) async fn watch_activity(&self, asked: Asked, wait: Duration) -> Envelope {
        if !matches!(self.grant(asked.app), Grant::Owner) { return self.respond(asked).await; }
        let _watch = self.leases.direct(asked.app);
        self.feed.renew(wait);
        let mut latest = self.feed.latest.subscribe();
        let position = asked.body.as_ref().filter(|v| v["generation"] == self.feed.generation)
            .and_then(|v| v["seq"].as_i64());
        let unchanged = if let Some(seq) = position {
            time::timeout(wait, latest.wait_for(|s| s.seq != seq)).await.is_err()
        } else {
            self.publish_activity(true).await;
            false
        };
        if !matches!(self.grant(asked.app), Grant::Owner) { return self.respond(asked).await; }
        if unchanged {
            return Envelope::Response { id: asked.id, status: 200, body: Value::Null, revision: *self.changed.count.borrow() as i64, unchanged: true };
        }
        let Snapshot { seq, mut items } = latest.borrow().clone();
        let at = json!(now());
        for item in &mut items { item["now"] = at.clone(); }
        Envelope::Activity { lease: Uuid::nil(), complete: true, id: Some(asked.id), generation: self.feed.generation, seq, items }
    }
}
