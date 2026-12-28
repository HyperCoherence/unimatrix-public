//! The images agents sent, kept on this device, so Files lists them and they open while their
//! machine is off. Each copy is kept under its SHA-256 (`<hash>.<ext>`), checked against the hash
//! the machine sent when it arrives and again whenever it is read. The machine keeps the original,
//! so a copy that is missing, cleaned out or damaged is fetched again.
//!
//! What a machine sends is measured in `docs/image-delivery.md`: a thumbnail of a few KB, a display
//! copy of about 120 KB, and the original only when asked for. Thumbnails stay. Display copies and
//! originals stay a week after they arrived or were last opened, under `CAP_BYTES` in all.

use data_encoding::BASE64;
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use crate::link::{Access, Link, PairedMachine};
use uuid::Uuid;

/// How long a copy a machine said it does not have is not asked for again.
const MISSING_SECS: i64 = 24 * 60 * 60;
/// How long a display copy or an original stays after it arrived or was last opened.
pub const KEEP_SECS: i64 = 7 * 24 * 60 * 60;
/// The most display copies and originals may take. The busiest week measured came to 21 MB.
pub const CAP_BYTES: u64 = 100 * 1000 * 1000;
/// No copy is larger: a machine sends originals of 4 MB at most.
const MAX_BYTES: usize = 8 * 1024 * 1024;
const TYPES: [(&str, &str); 4] = [("image/png", "png"), ("image/jpeg", "jpg"), ("image/gif", "gif"), ("image/webp", "webp")];

/// Which copy of an image.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Which {
    Thumb,
    Display,
    Original,
}

impl Which {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "thumb" => Some(Which::Thumb),
            "display" => Some(Which::Display),
            "original" => Some(Which::Original),
            _ => None,
        }
    }

    fn path(self, card: Uuid, id: Uuid) -> String {
        match self {
            Which::Thumb => format!("/v1/cards/{card}/images/{id}/thumb"),
            Which::Display => format!("/v1/cards/{card}/images/{id}/display"),
            Which::Original => format!("/v1/cards/{card}/images/{id}"),
        }
    }
}

/// A copy on this device.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct Held {
    sha256: String,
    media_type: String,
    bytes: u64,
}

impl Held {
    fn file(&self) -> String {
        let extension = TYPES.iter().find(|(media, _)| *media == self.media_type).map_or("bin", |(_, extension)| *extension);
        format!("{}.{extension}", self.sha256)
    }
}

/// What the page says of an image it has: enough to list it, should the machine never list it.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct About {
    #[serde(default)]
    pub project_name: String,
    #[serde(default)]
    pub conversation: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub caption: String,
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Entry {
    id: Uuid,
    card_id: Uuid,
    project_name: String,
    machine_name: String,
    conversation: String,
    name: String,
    caption: String,
    created_at: i64,
    /// When it arrived, or was last opened.
    used_at: i64,
    #[serde(default)]
    held: BTreeMap<Which, Held>,
    /// The machine said the display copy is the original itself.
    #[serde(default)]
    display_is_original: bool,
    /// Its display copy was cleaned out, so only opening it fetches it again.
    #[serde(default)]
    cleaned: bool,
    /// Copies the machine said it does not have, and when. They are not asked for again for a day,
    /// by when its Bridge may have been updated to make them.
    #[serde(default)]
    missing: BTreeMap<Which, i64>,
}

#[derive(Default, Serialize, Deserialize)]
struct Index {
    entries: BTreeMap<Uuid, Entry>,
}

/// What asking a machine for a copy came to.
pub enum Fetched {
    Found(Value),
    /// It answered that it has no such copy.
    Missing,
    /// It did not answer, with why, for the user.
    Silent(String),
}

/// Where copies come from: the machines, or a stand-in in the tests.
pub trait Source: Send + Sync {
    fn fetch(&self, card: Uuid, path: String) -> BoxFuture<'_, Fetched>;
}

/// Where images, and text files that were sent, come from: the machine that holds the conversation, or for a room's id,
/// any of the room's machines that has it.
pub struct Machines<'a> {
    pub link: &'a Link,
    pub access: Access,
}

impl Source for Machines<'_> {
    fn fetch(&self, card: Uuid, path: String) -> BoxFuture<'_, Fetched> {
        Box::pin(async move {
            let holders = self.link.machines_of_room(card);
            if !holders.is_empty() {
                return self.ask_in_turn(&holders, &path).await;
            }
            match self.link.machine_of_card(&self.access, card).await {
                Ok(machine) => self.ask(&machine, &path).await,
                Err(why) => Fetched::Silent(why),
            }
        })
    }
}

impl Machines<'_> {
    async fn ask(&self, machine: &PairedMachine, path: &str) -> Fetched {
        match self.link.ask(&self.access, machine, "GET", path, None).await {
            Ok((200, body)) => Fetched::Found(body),
            Ok((404, _)) => Fetched::Missing,
            Ok((status, body)) => {
                Fetched::Silent(body["error"].as_str().map(str::to_string).unwrap_or_else(|| format!("{} refused that ({status}).", machine.name)))
            }
            Err(why) => Fetched::Silent(why),
        }
    }

    /// A room's picture or file, from the first of its machines that has it. One that was off when it was sent may not.
    async fn ask_in_turn(&self, holders: &[PairedMachine], path: &str) -> Fetched {
        let mut silent = None;
        for machine in holders {
            let found = if self.link.askable(machine.id).await {
                self.ask(machine, path).await
            } else {
                Fetched::Silent(format!("{} is not answering.", machine.name))
            };
            match found {
                Fetched::Found(body) => return Fetched::Found(body),
                Fetched::Missing => {}
                Fetched::Silent(why) => silent = silent.or(Some(why)),
            }
        }
        silent.map_or(Fetched::Missing, Fetched::Silent)
    }
}

/// A machine this App knows is off: what this device keeps opens, and anything else says so at once
/// rather than after the wait for an answer that cannot come.
pub struct Off(pub String);

impl Source for Off {
    fn fetch(&self, _card: Uuid, _path: String) -> BoxFuture<'_, Fetched> {
        Box::pin(async move { Fetched::Silent(format!("{} is off.", self.0)) })
    }
}

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct Files {
    dir: PathBuf,
    index: Mutex<()>,
    passing: AtomicBool,
    now: Clock,
    cap: u64,
}

/// A copy as the page shows it.
#[derive(Debug, Serialize, PartialEq)]
pub struct Shown {
    pub media_type: String,
    pub data: String,
    /// It is the original itself.
    pub original: bool,
}

impl Files {
    pub fn open(dir: &Path) -> Self {
        Self::with_clock(dir, Arc::new(crate::now))
    }

    pub fn with_clock(dir: &Path, now: Clock) -> Self {
        // Not `files`: on Android the App's data folder is the package's, whose `files` is Android's own.
        let dir = dir.join("received");
        let _ = std::fs::create_dir_all(&dir);
        // What a write cut off by the App being stopped left behind. Nothing writes before this.
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().contains(".part-") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        Self { dir, index: Mutex::new(()), passing: AtomicBool::new(false), now, cap: CAP_BYTES }
    }

    fn read(&self) -> Index {
        std::fs::read_to_string(self.dir.join("files.json")).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
    }

    fn write(&self, index: &Index) {
        if let Ok(text) = serde_json::to_vec(index) {
            write_whole(&self.dir.join("files.json"), &text);
        }
    }

    /// Changes the index, one change at a time.
    fn change<T>(&self, change: impl FnOnce(&mut Index) -> T) -> T {
        let _one = self.index.lock().expect("files lock");
        let mut index = self.read();
        let out = change(&mut index);
        self.write(&index);
        out
    }

    /// Takes in what the machines list, and gives every image this device knows, newest first.
    pub fn list(&self, listed: &Value) -> Value {
        let index = self.change(|index| {
            for item in listed.as_array().into_iter().flatten() {
                let (Some(id), Some(card_id)) = (uuid(&item["id"]), uuid(&item["card_id"])) else { continue };
                let text = |name: &str| item[name].as_str().unwrap_or_default().to_string();
                let created_at = item["created_at"].as_i64().unwrap_or_default();
                let entry = index.entries.entry(id).or_insert_with(|| Entry {
                    id,
                    card_id,
                    project_name: String::new(),
                    machine_name: String::new(),
                    conversation: String::new(),
                    name: String::new(),
                    caption: String::new(),
                    created_at,
                    used_at: created_at,
                    held: BTreeMap::new(),
                    display_is_original: false,
                    cleaned: false,
                    missing: BTreeMap::new(),
                });
                // A conversation's title can change; what is kept of the image does not.
                (entry.project_name, entry.machine_name, entry.conversation) = (text("project_name"), text("machine_name"), text("conversation"));
                (entry.name, entry.caption) = (text("name"), text("caption"));
            }
            index.entries.values().cloned().collect::<Vec<_>>()
        });
        let mut entries = index;
        entries.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));
        Value::Array(
            entries
                .iter()
                .map(|entry| {
                    json!({
                        "id": entry.id, "card_id": entry.card_id, "project_name": entry.project_name,
                        "machine_name": entry.machine_name, "conversation": entry.conversation, "name": entry.name,
                        "caption": entry.caption, "created_at": entry.created_at,
                        "thumb": entry.held.contains_key(&Which::Thumb), "display": entry.held.contains_key(&Which::Display),
                        "display_is_original": entry.display_is_original,
                    })
                })
                .collect(),
        )
    }

    /// A copy for the page to show, from this device if it is kept here and whole, else from its
    /// machine. Opening a display copy or an original counts as using it. A machine from before
    /// thumbnails has none, so the original stands in.
    pub async fn get(&self, source: &dyn Source, card: Uuid, id: Uuid, which: Which, about: Option<About>) -> Result<Shown, String> {
        if let Some(about) = about {
            self.note(card, id, about);
        }
        let mut which = if self.missing(id, which) { Which::Original } else { which };
        loop {
            if let Some((held, original)) = self.whole(id, which) {
                if which != Which::Thumb {
                    self.touch(id);
                }
                return Ok(shown(&held, std::fs::read(self.dir.join(held.file())).unwrap_or_default(), original));
            }
            match self.fetch(source, card, id, which).await? {
                Some(shown) => {
                    if which != Which::Thumb {
                        self.touch(id);
                    }
                    return Ok(shown);
                }
                None if which != Which::Original => {
                    self.mark_missing(id, which);
                    which = Which::Original;
                }
                None => return Err("That image is no longer on its machine.".to_string()),
            }
        }
    }

    /// Whether the machine said lately that it has no such copy.
    fn missing(&self, id: Uuid, which: Which) -> bool {
        let now = (self.now)();
        self.read().entries.get(&id).and_then(|entry| entry.missing.get(&which).copied()).is_some_and(|at| now - at < MISSING_SECS)
    }

    fn mark_missing(&self, id: Uuid, which: Which) {
        let now = (self.now)();
        self.change(|index| index.entries.get_mut(&id).map(|entry| entry.missing.insert(which, now)));
    }

    /// Records an image the page has, unless it is known already.
    fn note(&self, card: Uuid, id: Uuid, about: About) {
        self.change(|index| {
            index.entries.entry(id).or_insert_with(|| Entry {
                id,
                card_id: card,
                project_name: about.project_name,
                machine_name: String::new(),
                conversation: about.conversation,
                name: about.name,
                caption: about.caption,
                created_at: about.created_at,
                used_at: about.created_at,
                held: BTreeMap::new(),
                display_is_original: false,
                cleaned: false,
                missing: BTreeMap::new(),
            });
        });
    }

    fn touch(&self, id: Uuid) {
        let now = (self.now)();
        self.change(|index| {
            if let Some(entry) = index.entries.get_mut(&id) {
                entry.used_at = entry.used_at.max(now);
                entry.cleaned = false;
            }
        });
    }

    /// A kept copy whose file is there and matches its hash. One that does not is dropped.
    fn whole(&self, id: Uuid, which: Which) -> Option<(Held, bool)> {
        let index = self.read();
        let entry = index.entries.get(&id)?;
        let held = entry.held.get(&which)?.clone();
        let original = which == Which::Original || (which == Which::Display && entry.display_is_original);
        match std::fs::read(self.dir.join(held.file())) {
            Ok(bytes) if sha256(&bytes) == held.sha256 => Some((held, original)),
            _ => {
                self.change(|index| index.entries.get_mut(&id).map(|entry| entry.held.remove(&which)));
                self.forget_unused(&held);
                None
            }
        }
    }

    /// Whether a copy is kept here at its full size. Its hash is checked when it is read.
    fn present(&self, id: Uuid, which: Which) -> bool {
        let index = self.read();
        let Some(held) = index.entries.get(&id).and_then(|entry| entry.held.get(&which)) else { return false };
        std::fs::metadata(self.dir.join(held.file())).is_ok_and(|file| file.len() == held.bytes)
    }

    /// Asks the machine for a copy and keeps it. None when the machine has no such copy.
    async fn fetch(&self, source: &dyn Source, card: Uuid, id: Uuid, which: Which) -> Result<Option<Shown>, String> {
        let body = match source.fetch(card, which.path(card, id)).await {
            Fetched::Found(body) => body,
            Fetched::Missing => return Ok(None),
            Fetched::Silent(why) => return Err(why),
        };
        let (held, bytes, original) = arrived(&body)?;
        // One the index doesn't know, such as a picture the user sent with a message, is only shown: kept here, no
        // clean-up would find it.
        if self.read().entries.contains_key(&id) {
            write_whole(&self.dir.join(held.file()), &bytes);
            self.change(|index| {
                if let Some(entry) = index.entries.get_mut(&id) {
                    entry.held.insert(which, held.clone());
                    entry.missing.remove(&which);
                    if which == Which::Display {
                        entry.display_is_original = original;
                    }
                }
            });
        }
        Ok(Some(shown(&held, bytes, original)))
    }

    /// Cleans out what is old or over the cap, then keeps what is missing: every thumbnail, and the
    /// display copy of every image from the last week. One fetch at a time; a machine that does not
    /// answer is left until the next pass, and a copy it does not have is not asked for again. Says
    /// whether anything changed. A pass already under way is not joined.
    pub async fn pass(&self, source: &dyn Source) -> bool {
        if self.passing.swap(true, Ordering::SeqCst) {
            return false;
        }
        let mut changed = self.clean();
        let now = (self.now)();
        let mut entries: Vec<Entry> = self.read().entries.into_values().collect();
        entries.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        let mut silent: HashSet<String> = HashSet::new();
        for entry in entries {
            for which in [Which::Thumb, Which::Display] {
                let wanted = which == Which::Thumb || (now - entry.used_at < KEEP_SECS && !entry.cleaned);
                if !wanted || silent.contains(&entry.machine_name) || self.missing(entry.id, which) || self.present(entry.id, which) {
                    continue;
                }
                match self.fetch(source, entry.card_id, entry.id, which).await {
                    Ok(Some(_)) => changed = true,
                    // Never the original instead: that is for a tap.
                    Ok(None) => self.mark_missing(entry.id, which),
                    // A machine that does not answer is left alone until the next pass. One the App
                    // knows no name for is left for this image only.
                    Err(_) => {
                        if !entry.machine_name.is_empty() {
                            silent.insert(entry.machine_name.clone());
                        }
                        break;
                    }
                }
            }
        }
        // What was kept may have gone over the cap.
        changed |= self.clean();
        self.passing.store(false, Ordering::SeqCst);
        changed
    }

    /// Drops display copies and originals not used for a week, then the least recently used ones
    /// beyond the cap. Thumbnails stay.
    fn clean(&self) -> bool {
        let now = (self.now)();
        let dropped = self.change(|index| {
            let mut dropped = Vec::new();
            for entry in index.entries.values_mut() {
                if now - entry.used_at >= KEEP_SECS {
                    for which in [Which::Display, Which::Original] {
                        if let Some(held) = entry.held.remove(&which) {
                            dropped.push(held);
                            entry.cleaned = true;
                        }
                    }
                }
            }
            let mut big: Vec<(i64, Uuid, Which, u64)> = index
                .entries
                .values()
                .flat_map(|entry| entry.held.iter().filter(|(which, _)| **which != Which::Thumb).map(|(which, held)| (entry.used_at, entry.id, *which, held.bytes)))
                .collect();
            big.sort();
            let mut total: u64 = big.iter().map(|(.., bytes)| bytes).sum();
            for (_, id, which, bytes) in big {
                if total <= self.cap {
                    break;
                }
                if let Some(entry) = index.entries.get_mut(&id) {
                    if let Some(held) = entry.held.remove(&which) {
                        dropped.push(held);
                        entry.cleaned = true;
                    }
                }
                total -= bytes;
            }
            dropped
        });
        for held in &dropped {
            self.forget_unused(held);
        }
        !dropped.is_empty()
    }

    /// Deletes a copy's file unless another image holds the same bytes.
    fn forget_unused(&self, held: &Held) {
        let index = self.read();
        if !index.entries.values().any(|entry| entry.held.values().any(|other| other.sha256 == held.sha256)) {
            let _ = std::fs::remove_file(self.dir.join(held.file()));
        }
    }

    /// The bytes of every copy kept here.
    #[cfg(test)]
    pub fn bytes_on_disk(&self) -> u64 {
        std::fs::read_dir(&self.dir)
            .map(|entries| entries.flatten().filter(|e| e.file_name() != "files.json").filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum())
            .unwrap_or_default()
    }
}

/// A copy as it arrived, checked: a known type, not too large, and matching the hash the machine
/// sent. A machine from before hashes sends none, so the hash is taken here.
fn arrived(body: &Value) -> Result<(Held, Vec<u8>, bool), String> {
    let damaged = || "That image arrived damaged. It is fetched again next time.".to_string();
    let media_type = body["media_type"].as_str().filter(|media| TYPES.iter().any(|(known, _)| known == media)).ok_or("That image could not be shown.")?;
    let bytes = BASE64.decode(body["data"].as_str().ok_or_else(damaged)?.as_bytes()).map_err(|_| damaged())?;
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Err(damaged());
    }
    let hash = sha256(&bytes);
    if body["sha256"].as_str().is_some_and(|sent| !sent.eq_ignore_ascii_case(&hash)) {
        return Err(damaged());
    }
    let original = body["original"].as_bool().unwrap_or(true);
    Ok((Held { sha256: hash, media_type: media_type.to_string(), bytes: bytes.len() as u64 }, bytes, original))
}

fn shown(held: &Held, bytes: Vec<u8>, original: bool) -> Shown {
    Shown { media_type: held.media_type.clone(), data: BASE64.encode(&bytes), original }
}

fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn uuid(value: &Value) -> Option<Uuid> {
    value.as_str()?.parse().ok()
}

/// Written whole or not at all, so a reader never finds half a file.
fn write_whole(path: &Path, bytes: &[u8]) {
    let part = path.with_extension(format!("part-{}", Uuid::new_v4()));
    if std::fs::write(&part, bytes).and_then(|()| std::fs::rename(&part, path)).is_err() {
        let _ = std::fs::remove_file(&part);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::HashMap,
        sync::atomic::AtomicI64,
    };

    const DAY: i64 = 24 * 60 * 60;
    const T0: i64 = 1_800_000_000;

    /// Machines as the tests want them: each path answers with a copy, says it has none, or nothing.
    #[derive(Default)]
    struct Stand {
        copies: Mutex<HashMap<String, Vec<u8>>>,
        /// Answers with a hash that does not match, as a copy damaged on its way would.
        damaged: AtomicBool,
        silent: AtomicBool,
        /// Answers as a Bridge from before hashes and copies did: the type and the bytes only.
        before_hashes: AtomicBool,
        asked: Mutex<Vec<String>>,
    }

    impl Stand {
        fn has(&self, path: String, bytes: &[u8]) {
            self.copies.lock().unwrap().insert(path, bytes.to_vec());
        }

        fn asked_for(&self, path: &str) -> usize {
            self.asked.lock().unwrap().iter().filter(|asked| *asked == path).count()
        }
    }

    impl Source for Stand {
        fn fetch(&self, _card: Uuid, path: String) -> BoxFuture<'_, Fetched> {
            Box::pin(async move {
                self.asked.lock().unwrap().push(path.clone());
                if self.silent.load(Ordering::SeqCst) {
                    return Fetched::Silent("DESK is not answering.".into());
                }
                match self.copies.lock().unwrap().get(&path) {
                    Some(bytes) if self.before_hashes.load(Ordering::SeqCst) => Fetched::Found(json!({ "media_type": "image/png", "data": BASE64.encode(bytes) })),
                    Some(bytes) => {
                        let hash = if self.damaged.load(Ordering::SeqCst) { sha256(b"something else") } else { sha256(bytes) };
                        Fetched::Found(json!({ "media_type": "image/webp", "data": BASE64.encode(bytes), "sha256": hash, "original": !(path.ends_with("/thumb") || path.ends_with("/display")) }))
                    }
                    None => Fetched::Missing,
                }
            })
        }
    }

    struct World {
        _dir: tempfile::TempDir,
        files: Files,
        clock: Arc<AtomicI64>,
        stand: Stand,
        card: Uuid,
    }

    impl World {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let clock = Arc::new(AtomicI64::new(T0));
            let time = clock.clone();
            let files = Files::with_clock(dir.path(), Arc::new(move || time.load(Ordering::SeqCst)));
            Self { _dir: dir, files, clock, stand: Stand::default(), card: Uuid::new_v4() }
        }

        /// An image the machine lists, with a thumbnail and a display copy of these sizes.
        fn image(&self, created_at: i64, machine: &str, thumb: usize, display: usize) -> (Uuid, Value) {
            let id = Uuid::new_v4();
            self.stand.has(Which::Thumb.path(self.card, id), &vec![1; thumb]);
            self.stand.has(Which::Display.path(self.card, id), &picture(id, display));
            self.stand.has(Which::Original.path(self.card, id), &vec![3; display * 8]);
            let listed = json!({ "id": id, "card_id": self.card, "project_name": "Storefront", "machine_name": machine,
                "conversation": "Checkout", "name": "cart.png", "caption": "The cart", "created_at": created_at });
            (id, listed)
        }

        fn later(&self, seconds: i64) {
            self.clock.fetch_add(seconds, Ordering::SeqCst);
        }

        async fn get(&self, id: Uuid, which: Which) -> Result<Shown, String> {
            self.files.get(&self.stand, self.card, id, which, None).await
        }

        fn kept(&self, id: Uuid) -> Vec<Which> {
            self.files.read().entries.get(&id).map(|entry| entry.held.keys().copied().collect()).unwrap_or_default()
        }
    }

    /// Bytes no other image has, so no two share a file.
    fn picture(id: Uuid, size: usize) -> Vec<u8> {
        id.as_bytes().iter().copied().cycle().take(size).collect()
    }

    fn bytes(shown: &Shown) -> Vec<u8> {
        BASE64.decode(shown.data.as_bytes()).unwrap()
    }

    #[tokio::test]
    async fn an_image_fetched_once_is_shown_after_its_machine_is_gone() {
        let world = World::new();
        let (id, listed) = world.image(T0, "DESK", 100, 5_000);
        world.files.list(&json!([listed]));
        let first = world.get(id, Which::Display).await.unwrap();
        world.stand.silent.store(true, Ordering::SeqCst);
        let again = world.get(id, Which::Display).await.unwrap();
        assert_eq!((bytes(&again), again.media_type.as_str()), (bytes(&first), "image/webp"));
        assert_eq!(world.stand.asked_for(&Which::Display.path(world.card, id)), 1);
        // Listed still, from this device, though no machine lists it now.
        let listed = world.files.list(&json!([]));
        assert_eq!((listed[0]["id"].as_str(), listed[0]["display"].as_bool()), (Some(id.to_string().as_str()), Some(true)));
    }

    #[tokio::test]
    async fn a_copy_whose_hash_is_wrong_is_never_kept_and_one_changed_on_disk_is_fetched_again() {
        let world = World::new();
        let (id, listed) = world.image(T0, "DESK", 100, 5_000);
        world.files.list(&json!([listed]));
        world.stand.damaged.store(true, Ordering::SeqCst);
        assert!(world.get(id, Which::Display).await.unwrap_err().contains("damaged"));
        assert_eq!((world.kept(id), world.files.bytes_on_disk()), (vec![], 0));

        world.stand.damaged.store(false, Ordering::SeqCst);
        let good = bytes(&world.get(id, Which::Display).await.unwrap());
        let held = world.files.read().entries[&id].held[&Which::Display].clone();
        std::fs::write(world.files.dir.join(held.file()), b"changed on disk").unwrap();
        assert_eq!(bytes(&world.get(id, Which::Display).await.unwrap()), good);
        assert_eq!(world.stand.asked_for(&Which::Display.path(world.card, id)), 3, "damaged, whole, and again after the change");
    }

    #[tokio::test]
    async fn every_copy_is_named_by_its_hash_and_a_repeated_image_is_kept_once() {
        let world = World::new();
        let (first, a) = world.image(T0, "DESK", 100, 5_000);
        let (second, b) = world.image(T0, "DESK", 100, 6_000);
        world.files.list(&json!([a, b]));
        assert!(world.files.pass(&world.stand).await);
        let names: Vec<String> = std::fs::read_dir(&world.files.dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        for name in names.iter().filter(|name| *name != "files.json") {
            let (hash, extension) = name.split_once('.').unwrap();
            assert!(hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) && extension == "webp", "{name}");
        }
        // Both thumbnails are the same bytes, so one file holds them.
        assert_eq!(names.len(), 1 + 1 + 2, "{names:?}");
        assert_eq!((world.kept(first), world.kept(second)), (vec![Which::Thumb, Which::Display], vec![Which::Thumb, Which::Display]));
        assert_eq!(Which::parse("poster"), None);
    }

    #[tokio::test]
    async fn after_eight_days_only_thumbnails_stay_and_opening_one_brings_it_back_for_a_week() {
        let world = World::new();
        let images: Vec<(Uuid, Value)> = (0..3).map(|n| world.image(T0 + n, "DESK", 1_000, 50_000)).collect();
        world.files.list(&Value::Array(images.iter().map(|(_, listed)| listed.clone()).collect()));
        assert!(world.files.pass(&world.stand).await);
        let full = world.files.bytes_on_disk();
        assert!(full >= 150_000, "{full}");

        world.later(8 * DAY);
        assert!(world.files.pass(&world.stand).await, "cleaning is a change");
        assert_eq!(world.files.bytes_on_disk(), 1_000, "the three thumbnails, which are the same bytes, stay");
        assert!(images.iter().all(|(id, _)| world.kept(*id) == vec![Which::Thumb]));
        // Old, so the pass leaves its display copy to a tap.
        assert!(!world.files.pass(&world.stand).await);

        let (opened, _) = images[0];
        world.get(opened, Which::Display).await.unwrap();
        world.later(6 * DAY);
        world.files.pass(&world.stand).await;
        assert_eq!(world.kept(opened), vec![Which::Thumb, Which::Display], "used six days ago");
        world.later(2 * DAY);
        world.files.pass(&world.stand).await;
        assert_eq!(world.kept(opened), vec![Which::Thumb]);
    }

    #[tokio::test]
    async fn beyond_the_cap_the_least_recently_used_go_first() {
        let mut world = World::new();
        world.files.cap = 120_000;
        let images: Vec<(Uuid, Value)> = (0..3).map(|n| world.image(T0 + n * 60, "DESK", 100, 50_000)).collect();
        world.files.list(&Value::Array(images.iter().map(|(_, listed)| listed.clone()).collect()));
        world.later(3 * 60);
        assert!(world.files.pass(&world.stand).await);
        let kept: Vec<bool> = images.iter().map(|(id, _)| world.kept(*id).contains(&Which::Display)).collect();
        assert_eq!(kept, [false, true, true], "the oldest went");
        // What was cleaned out comes back only when it is opened, so passes do not fetch it over and over.
        assert!(!world.files.pass(&world.stand).await);
        assert_eq!(world.stand.asked_for(&Which::Display.path(world.card, images[0].0)), 1);
        world.get(images[0].0, Which::Display).await.unwrap();
        world.files.pass(&world.stand).await;
        let kept: Vec<bool> = images.iter().map(|(id, _)| world.kept(*id).contains(&Which::Display)).collect();
        assert_eq!(kept, [true, false, true], "opened, it is the most recently used");
    }

    #[tokio::test]
    async fn a_missing_thumbnail_is_the_original_on_a_tap_but_never_in_the_pass_and_is_asked_for_again_a_day_later() {
        let world = World::new();
        // A machine from before thumbnails and display copies.
        let id = Uuid::new_v4();
        world.stand.has(Which::Original.path(world.card, id), b"the original");
        world.files.list(&json!([{ "id": id, "card_id": world.card, "machine_name": "OLD", "created_at": T0 }]));
        assert!(!world.files.pass(&world.stand).await);
        assert_eq!(world.stand.asked_for(&Which::Original.path(world.card, id)), 0, "the pass never fetches an original");
        let thumb = world.get(id, Which::Thumb).await.unwrap();
        assert_eq!((bytes(&thumb), thumb.original), (b"the original".to_vec(), true));
        assert_eq!(world.stand.asked_for(&Which::Thumb.path(world.card, id)), 1, "the pass's answer is remembered for a day");
        world.later(DAY);
        world.files.pass(&world.stand).await;
        assert_eq!(world.stand.asked_for(&Which::Thumb.path(world.card, id)), 2);
    }

    #[tokio::test]
    async fn a_bridge_from_before_copies_and_hashes_shows_its_original_kept_by_the_hash_taken_here() {
        let world = World::new();
        world.stand.before_hashes.store(true, Ordering::SeqCst);
        // It answers its copies' paths with 404, which is Missing, and the original with the type and the bytes only.
        let id = Uuid::new_v4();
        world.stand.has(Which::Original.path(world.card, id), b"an older original");
        let about = About { project_name: "Storefront".into(), conversation: "Checkout".into(), name: "cart.png".into(), caption: String::new(), created_at: T0 };
        let shown = world.files.get(&world.stand, world.card, id, Which::Display, Some(about)).await.unwrap();
        assert_eq!((bytes(&shown), shown.media_type.as_str(), shown.original), (b"an older original".to_vec(), "image/png", true));
        let held = world.files.read().entries[&id].held[&Which::Original].clone();
        assert_eq!((held.sha256.as_str(), held.file()), (sha256(b"an older original").as_str(), format!("{}.png", sha256(b"an older original"))));
        // Again from this device, and the pass never asks for the original.
        world.files.get(&world.stand, world.card, id, Which::Display, None).await.unwrap();
        world.files.pass(&world.stand).await;
        assert_eq!(world.stand.asked_for(&Which::Original.path(world.card, id)), 1);
        assert_eq!(world.stand.asked_for(&Which::Display.path(world.card, id)), 1);
    }

    #[tokio::test]
    async fn a_machine_that_does_not_answer_is_left_until_the_next_pass() {
        let world = World::new();
        let (a, first) = world.image(T0, "DESK", 100, 1_000);
        let (b, second) = world.image(T0 + 1, "DESK", 100, 2_000);
        world.files.list(&json!([first, second]));
        world.stand.silent.store(true, Ordering::SeqCst);
        assert!(!world.files.pass(&world.stand).await);
        assert_eq!(world.stand.asked.lock().unwrap().len(), 1, "one question, then it is left alone");
        world.stand.silent.store(false, Ordering::SeqCst);
        assert!(world.files.pass(&world.stand).await);
        assert_eq!((world.kept(a).len(), world.kept(b).len()), (2, 2));
    }

    #[tokio::test]
    async fn an_image_seen_in_a_conversation_lists_even_when_its_machine_lists_none() {
        let world = World::new();
        let id = Uuid::new_v4();
        world.stand.has(Which::Thumb.path(world.card, id), b"thumb");
        let about = About { project_name: "Storefront".into(), conversation: "Checkout".into(), name: "cart.png".into(), caption: "The cart".into(), created_at: T0 };
        world.files.get(&world.stand, world.card, id, Which::Thumb, Some(about)).await.unwrap();
        let listed = world.files.list(&json!([]));
        assert_eq!((listed[0]["name"].as_str(), listed[0]["caption"].as_str(), listed[0]["thumb"].as_bool()), (Some("cart.png"), Some("The cart"), Some(true)));
    }

    #[tokio::test]
    async fn with_its_machine_off_an_image_opens_from_this_device_and_the_rest_says_so_at_once() {
        let world = World::new();
        let (id, listed) = world.image(T0, "DESK", 100, 1_000);
        world.files.list(&json!([listed]));
        world.get(id, Which::Display).await.unwrap();
        let off = Off("DESK".into());
        assert_eq!(bytes(&world.files.get(&off, world.card, id, Which::Display, None).await.unwrap()), picture(id, 1_000));
        assert_eq!(world.files.get(&off, world.card, id, Which::Original, None).await, Err("DESK is off.".to_string()));
    }

    #[tokio::test]
    async fn a_write_cut_off_halfway_leaves_the_index_as_it_was() {
        let world = World::new();
        let (id, listed) = world.image(T0, "DESK", 100, 1_000);
        world.files.list(&json!([listed]));
        world.get(id, Which::Display).await.unwrap();
        // What a write that stopped halfway leaves: a part file, never a half index, and it goes the next time the App opens.
        std::fs::write(world.files.dir.join("files.part-0"), b"{\"entries\":{\"").unwrap();
        std::fs::write(world.files.dir.join(format!("{}.part-1", "ab".repeat(32))), b"half a picture").unwrap();
        let again = Files::with_clock(world._dir.path(), Arc::new(|| T0));
        assert_eq!(again.read().entries[&id].held.len(), 1);
        let left: Vec<String> = std::fs::read_dir(&again.dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(left.iter().all(|name| !name.contains(".part-")), "{left:?}");
        assert_eq!(bytes(&again.get(&world.stand, world.card, id, Which::Display, None).await.unwrap()), picture(id, 1_000));
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(64))]
        /// Whatever happens to the files on this device, what is shown is what the machine sent.
        #[test]
        fn what_is_shown_is_always_what_the_machine_sent(steps in proptest::collection::vec((0..3usize, 0..3usize, 0..5u8, 0..4096usize), 1..40)) {
            let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
            runtime.block_on(async {
                let world = World::new();
                let images: Vec<(Uuid, Value)> = (0..3).map(|n| world.image(T0 + n as i64, "DESK", 64 + n * 7, 900 + n * 300)).collect();
                world.files.list(&Value::Array(images.iter().map(|(_, listed)| listed.clone()).collect()));
                let sent = |id: Uuid, which: Which| world.stand.copies.lock().unwrap()[&which.path(world.card, id)].clone();
                for (image, copy, action, at) in steps {
                    let id = images[image].0;
                    let which = [Which::Thumb, Which::Display, Which::Original][copy];
                    let file = world.files.read().entries[&id].held.get(&which).map(|held| world.files.dir.join(held.file()));
                    match (action, file) {
                        (0, Some(file)) => {
                            let mut bytes = std::fs::read(&file).unwrap_or_default();
                            if !bytes.is_empty() { let at = at % bytes.len(); bytes[at] ^= 0x5a; }
                            std::fs::write(&file, bytes).unwrap();
                        }
                        (1, Some(file)) => {
                            let bytes = std::fs::read(&file).unwrap_or_default();
                            std::fs::write(&file, &bytes[..at.min(bytes.len().saturating_sub(1))]).unwrap();
                        }
                        (2, Some(file)) => { let _ = std::fs::remove_file(file); }
                        (3, _) => { world.files.pass(&world.stand).await; }
                        _ => {
                            let shown = world.get(id, which).await.unwrap();
                            assert_eq!(bytes(&shown), sent(id, which));
                        }
                    }
                }
                for (id, _) in &images {
                    for which in [Which::Thumb, Which::Display, Which::Original] {
                        assert_eq!(bytes(&world.get(*id, which).await.unwrap()), sent(*id, which));
                    }
                }
            });
        }
    }
}