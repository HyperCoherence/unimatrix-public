//! A conversation's whiteboard, kept on the machine with its conversation: what the user draws, writes and
//! pastes in the App, and what the agent draws back with its whiteboard tools. Every picture an agent shows in
//! a conversation goes on its board too, numbered in order, and the conversation names it by that number.
//!
//! A board has pages, each a list of pieces, and one revision that rises with every change to any of them. One
//! page is in front: the agent looks at it and draws on it unless it names another, and the pictures it shows land
//! there. A person brings a page to the front by starting it, drawing on it or sending it; an agent never does.
//! An App sends what it changed as operations, which this machine checks one by one and applies in order: the last
//! change to a piece wins.
//! When the user sends the board with a message, the App first keeps a snapshot of it here, and signs the
//! snapshot's SHA-256 with the message. The agent sees that snapshot, and the pieces as text, with
//! `whiteboard_look`, which also opens one picture of the board, with the marks at it drawn on it here. See
//! docs/whiteboard.md.

use super::{now, Engine};
use crate::images::{self, Drawn, Kind, Picture, Stroke};
use anyhow::{anyhow, bail, Context, Result};
use data_encoding::BASE64;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use unimatrix_protocol::{sha256_hex, RunEventKind, Who};
use uuid::Uuid;

/// The most pieces one page holds.
pub(crate) const MAX_PIECES: usize = 2_000;
/// The most pages one board has.
const MAX_PAGES: u32 = 200;
/// The most operations one change sends.
const MAX_OPS: usize = 500;
const MAX_TEXT_CHARS: usize = 4_000;
const MAX_CAPTION_CHARS: usize = 300;
/// An agent's drawing as SVG, at most this long.
pub(crate) const MAX_SVG_BYTES: usize = 256 * 1024;
/// The most points one stroke has.
const MAX_POINTS: usize = 5_000;
/// What one page holds stays under this, what was taken off it included.
const MAX_BOARD_BYTES: usize = 6 * 1024 * 1024;
/// The snapshots a message may still name, newest last.
const KEPT_SNAPSHOTS: usize = 20;
/// The pieces last taken off a page, kept so an undo puts one back as it was: as many as a page holds, so a whole
/// page cleared comes back.
const KEPT_REMOVED: usize = MAX_PIECES;
/// How far from the middle anything may be.
const FAR: f64 = 1.0e6;
/// The most pieces `whiteboard_look` lists beside the pictures, which it lists all.
const LISTED: usize = 200;
/// The most pictures one row of choices has.
const MAX_CHOICES: usize = 8;
/// A picture is put on a board at most this large, keeping its shape.
const PICTURE_SIDE: f64 = 320.0;
const GAP: f64 = 40.0;
/// The most pictures shown one after another in one row.
const ROW: usize = 4;
/// The words a picture's caption is drawn at, under it.
const CAPTION: f64 = 26.0;
const TEXT_SIZE: f64 = 22.0;
/// How far around a picture a mark is still at it: so many units of the board, or this part of the picture's long side where
/// that is more. As `WB_AROUND` in `app/ui/whiteboard.js`, so the agent is told of every mark that goes along with it there.
const AROUND: f64 = 20.0;
const AROUND_PART: f64 = 1.0 / 16.0;
/// How wide a stroke is drawn when its piece does not say.
const STROKE: f64 = 3.0;
/// The colour of everything an agent draws, and of a person's piece that names none.
const VIOLET: [u8; 3] = [0x7b, 0x5c, 0xff];
const INK: [u8; 3] = [0x1d, 0x1d, 0x1f];

const KINDS: [&str; 8] = ["ink", "line", "arrow", "box", "ellipse", "text", "picture", "svg"];

/// The name of each tool, as agents call them.
pub(crate) const LOOK: &str = "whiteboard_look";
pub(crate) const EDIT: &str = "whiteboard_edit";
pub(crate) const CHOICES: &str = "whiteboard_choices";

/// Whether a tool is one of the whiteboard's.
pub(crate) fn is_tool(name: &str) -> bool {
    matches!(name, LOOK | EDIT | CHOICES)
}

/// A board as one of its pages shows it. Its file holds the page in front, and every other page is put by in a
/// file of its own ([`PutBy`]). A file from before there were pages is page 1 of 1.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub(crate) struct Board {
    /// Rises with every change to any page.
    pub(crate) rev: u64,
    /// Which page this is, from 1 in the order they were made.
    #[serde(default = "first_page")]
    pub(crate) page: u32,
    /// How many pages the board has.
    #[serde(default = "first_page")]
    pub(crate) pages: u32,
    /// The page in front: the one its file holds.
    #[serde(skip)]
    pub(crate) front: u32,
    /// The page's pieces, the topmost last.
    pub(crate) pieces: Vec<Value>,
    /// The last number given to a picture on any page.
    #[serde(default)]
    pub(crate) numbered: u32,
    /// The snapshots of any page sent with messages, newest last.
    #[serde(default)]
    pub(crate) snapshots: Vec<Snapshot>,
    /// The pieces last taken off the page, newest last: one put back with its id is the same piece again, the
    /// agent's still, with its number.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) removed: Vec<Value>,
    /// The board's revision when the page's pieces last changed.
    #[serde(default)]
    pub(crate) drawn: u64,
}

fn first_page() -> u32 {
    1
}

impl Default for Board {
    fn default() -> Self {
        Self { rev: 0, page: 1, pages: 1, front: 1, pieces: Vec::new(), numbered: 0, snapshots: Vec::new(), removed: Vec::new(), drawn: 0 }
    }
}

impl Board {
    /// The page a request names, or the one in front when it names none. One that does not exist is refused.
    fn known(&self, page: Option<u32>) -> Result<u32> {
        match page {
            Some(page) if page == 0 || page > self.pages => bail!("The whiteboard has no page {page}."),
            Some(page) => Ok(page),
            None => Ok(self.front),
        }
    }

    /// Makes the page small enough to keep: the pieces taken off longest ago go first, so what is off the page never
    /// makes it full.
    fn fit(&mut self) -> Result<()> {
        let pieces = serde_json::to_vec(&self.pieces)?.len();
        let room = MAX_BOARD_BYTES.checked_sub(pieces).ok_or_else(|| anyhow!("The whiteboard is full. Take something off it first."))?;
        let (mut held, mut bytes) = (0, 0);
        for piece in self.removed.iter().rev() {
            bytes += serde_json::to_vec(piece)?.len() + 1;
            if bytes > room {
                break;
            }
            held += 1;
        }
        let extra = self.removed.len() - held;
        self.removed.drain(..extra);
        Ok(())
    }
}

/// A page that is not in front, as it is kept in a file of its own.
#[derive(Serialize, Deserialize)]
struct PutBy {
    pieces: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    removed: Vec<Value>,
    #[serde(default)]
    drawn: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub(crate) id: Uuid,
    pub(crate) sha256: String,
    /// The board's revision it shows.
    pub(crate) rev: u64,
    pub(crate) at: i64,
    /// The page it shows.
    #[serde(default = "first_page")]
    pub(crate) page: u32,
}

/// Who changes a board: the person in the App, or the conversation's agent. A person's change brings its page to the
/// front; an agent's never does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum By {
    You,
    Agent,
}

impl By {
    fn as_str(self) -> &'static str {
        match self {
            By::You => "you",
            By::Agent => "agent",
        }
    }
}

/// Every conversation's board: a file with the page in front, and one for every other page. One lock, so an App's
/// change and an agent's never cross.
pub(crate) struct Whiteboards {
    root: PathBuf,
    lock: Mutex<()>,
}

impl Whiteboards {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self { root, lock: Mutex::new(()) }
    }

    fn path(&self, card: Uuid) -> PathBuf {
        self.root.join(format!("{card}.json"))
    }

    /// Where a page that is not in front is put by. One left there from before its page came to the front is never
    /// read: the board's own file says which page that is.
    fn page_path(&self, card: Uuid, page: u32) -> PathBuf {
        self.root.join(format!("{card}.{page}.json"))
    }

    fn load(&self, card: Uuid) -> Option<Board> {
        let text = std::fs::read(self.path(card)).ok()?;
        let mut board: Board = serde_json::from_slice(&text).ok()?;
        board.front = board.page;
        Some(board)
    }

    /// Writes a page whole to a new file, then renames that over the old one.
    fn write(&self, path: &Path, kept: &impl Serialize) -> Result<()> {
        let bytes = serde_json::to_vec(kept)?;
        std::fs::create_dir_all(&self.root)?;
        let fresh = path.with_extension(format!("json.{}", Uuid::new_v4().simple()));
        std::fs::write(&fresh, bytes)?;
        std::fs::rename(&fresh, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&fresh);
        })?;
        Ok(())
    }

    /// A page of the board, the one in front when none is named. The board is made the first time with the pictures
    /// `made` gives, numbered in order.
    pub(crate) fn read(&self, card: Uuid, page: Option<u32>, made: impl FnOnce() -> Vec<Value>) -> Result<Board> {
        let _held = self.lock.lock().expect("whiteboards lock");
        let front = self.read_held(card, made)?;
        match page {
            Some(page) if page != front.page => self.open(card, &front, Some(page)),
            _ => Ok(front),
        }
    }

    /// The page in front, the board made first if it is new.
    fn read_held(&self, card: Uuid, made: impl FnOnce() -> Vec<Value>) -> Result<Board> {
        if let Some(board) = self.load(card) {
            return Ok(board);
        }
        let pieces = made();
        let numbered = pieces.iter().filter_map(|piece| piece["number"].as_u64()).max().unwrap_or(0) as u32;
        let mut board = Board { rev: 1, pieces, numbered, drawn: 1, ..Board::default() };
        board.fit()?;
        self.write(&self.path(card), &board)?;
        Ok(board)
    }

    /// A page of the board whose page in front is `front`. One put by that cannot be read is an error, never a blank
    /// page.
    fn open(&self, card: Uuid, front: &Board, page: Option<u32>) -> Result<Board> {
        let page = front.known(page)?;
        if page == front.page {
            return Ok(front.clone());
        }
        let unread = || format!("Page {page} of the whiteboard could not be read.");
        let text = std::fs::read(self.page_path(card, page)).with_context(unread)?;
        let kept = serde_json::from_slice::<PutBy>(&text).with_context(unread)?;
        Ok(Board {
            rev: front.rev,
            page,
            pages: front.pages,
            front: front.page,
            pieces: kept.pieces,
            numbered: front.numbered,
            snapshots: front.snapshots.clone(),
            removed: kept.removed,
            drawn: kept.drawn,
        })
    }

    /// The page the picture with this number is on, or the one in front when it is on none.
    pub(crate) fn holding(&self, card: Uuid, number: u64) -> Result<Board> {
        self.holding_named(card, &Named::Number(number))
    }

    /// The page the picture named so is on, or the one in front when it is on none.
    fn holding_named(&self, card: Uuid, named: &Named) -> Result<Board> {
        let _held = self.lock.lock().expect("whiteboards lock");
        let front = self.read_held(card, Vec::new)?;
        let holds = |board: &Board| board.pieces.iter().any(|piece| named.is(piece));
        if holds(&front) {
            return Ok(front);
        }
        // One page that cannot be read does not hide a picture on another.
        let mut unread = None;
        for page in (1..=front.pages).rev().filter(|page| *page != front.page) {
            match self.open(card, &front, Some(page)) {
                Ok(board) if holds(&board) => return Ok(board),
                Ok(_) => {}
                Err(error) => unread = Some(error),
            }
        }
        match unread {
            Some(error) => Err(error),
            None => Ok(front),
        }
    }

    /// Changes a page, the one in front when none is named, and keeps it with a higher revision. The board is made
    /// first if it is new. A person's change brings the page to the front. Nothing is kept when `change` fails.
    pub(crate) fn change<R>(
        &self,
        card: Uuid,
        page: Option<u32>,
        by: By,
        made: impl FnOnce() -> Vec<Value>,
        change: impl FnOnce(&mut Board) -> Result<R>,
    ) -> Result<(Board, R)> {
        let _held = self.lock.lock().expect("whiteboards lock");
        let front = self.read_held(card, made)?;
        let mut board = self.open(card, &front, page)?;
        let before = board.pieces.clone();
        let done = change(&mut board)?;
        board.rev += 1;
        if board.pieces != before {
            board.drawn = board.rev;
        }
        board.fit()?;
        let board = self.keep(card, front, board, by == By::You)?;
        Ok((board, done))
    }

    /// Starts a blank page and brings it to the front: the last one when that is blank still, else a page after it.
    pub(crate) fn new_page(&self, card: Uuid, made: impl FnOnce() -> Vec<Value>) -> Result<Board> {
        let _held = self.lock.lock().expect("whiteboards lock");
        let front = self.read_held(card, made)?;
        let mut board = self.open(card, &front, Some(front.pages))?;
        if !board.pieces.is_empty() {
            if board.pages >= MAX_PAGES {
                bail!("The whiteboard has {MAX_PAGES} pages, as many as it can have. Clear one and draw there.");
            }
            let page = board.pages + 1;
            board = Board { page, pages: page, pieces: Vec::new(), removed: Vec::new(), drawn: 0, ..board };
        }
        board.rev += 1;
        self.keep(card, front, board, true)
    }

    /// Keeps a page that changed. `front` is the page in front until now, whose place it takes with `to_front`.
    fn keep(&self, card: Uuid, mut front: Board, mut board: Board, to_front: bool) -> Result<Board> {
        if board.page == front.page {
            self.write(&self.path(card), &board)?;
        } else if to_front {
            // The page that leaves the front is put by first. Were it to stop in between, the board's own file still
            // holds that page in front, and the copy put by is not read.
            let place = self.page_path(card, front.page);
            self.write(&place, &PutBy { pieces: front.pieces, removed: front.removed, drawn: front.drawn })?;
            board.front = board.page;
            self.write(&self.path(card), &board)?;
        } else {
            // The board's own file first, so a picture's number is never given twice.
            front.rev = board.rev;
            front.numbered = board.numbered;
            front.snapshots = board.snapshots.clone();
            self.write(&self.path(card), &front)?;
            let kept = PutBy { pieces: board.pieces.clone(), removed: board.removed.clone(), drawn: board.drawn };
            self.write(&self.page_path(card, board.page), &kept)?;
        }
        Ok(board)
    }

    /// The snapshot with this hash, if it is one of the last sent on this conversation's board.
    pub(crate) fn snapshot(&self, card: Uuid, sha256: &str) -> Option<Snapshot> {
        let _held = self.lock.lock().expect("whiteboards lock");
        self.load(card)?.snapshots.into_iter().rev().find(|snapshot| snapshot.sha256.eq_ignore_ascii_case(sha256))
    }

    /// The page the snapshot with this hash shows, when the board has more than one to tell apart.
    pub(crate) fn page_sent(&self, card: Uuid, sha256: &str) -> Option<u32> {
        let _held = self.lock.lock().expect("whiteboards lock");
        let board = self.load(card).filter(|board| board.pages > 1)?;
        board.snapshots.into_iter().rev().find(|snapshot| snapshot.sha256.eq_ignore_ascii_case(sha256)).map(|snapshot| snapshot.page)
    }
}

// ---------------------------------------------------------------------------
// Pieces
// ---------------------------------------------------------------------------

fn number(value: &Value, name: &str) -> Result<f64> {
    let found = value[name].as_f64().ok_or_else(|| anyhow!("A piece needs a number for {name}."))?;
    if !found.is_finite() || found.abs() > FAR {
        bail!("{name} is too far out.");
    }
    Ok((found * 10.0).round() / 10.0)
}

fn words(value: &Value, name: &str, most: usize) -> Option<String> {
    value[name].as_str().map(|text| text.chars().take(most).collect::<String>())
}

fn points(value: &Value, exactly: Option<usize>) -> Result<Vec<Value>> {
    let list = value["points"].as_array().ok_or_else(|| anyhow!("A stroke needs its points."))?;
    if list.is_empty() || list.len() > MAX_POINTS || exactly.is_some_and(|count| list.len() != count) {
        bail!("A stroke has the wrong number of points.");
    }
    list.iter()
        .map(|point| {
            let pair = point.as_array().filter(|pair| (2..=3).contains(&pair.len())).ok_or_else(|| anyhow!("A point is [x, y]."))?;
            let mut out = Vec::new();
            for (index, part) in pair.iter().enumerate() {
                let value = part.as_f64().filter(|value| value.is_finite() && value.abs() <= FAR).ok_or_else(|| anyhow!("A point is out of reach."))?;
                // The third is the pen's pressure, 0 to 1.
                out.push(json!(if index == 2 { value.clamp(0.0, 1.0) } else { (value * 10.0).round() / 10.0 }));
            }
            Ok(Value::Array(out))
        })
        .collect()
}

fn piece_id(value: &Value) -> Result<String> {
    let id = value["id"].as_str().unwrap_or_default();
    if id.is_empty() || id.len() > 64 || !id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.')) {
        bail!("A piece needs a short id of letters, digits and dashes.");
    }
    Ok(id.to_string())
}

/// A piece as it may be kept: only the fields its kind has, each checked. A piece that is on the board already
/// keeps its kind, who made it, and a picture's image, number and choice. The agent changes only its own.
pub(crate) fn clean(piece: &Value, was: Option<&Value>, by: By, kept: impl Fn(Uuid) -> bool) -> Result<Value> {
    let id = piece_id(piece)?;
    let kind = match was {
        Some(was) => was["kind"].as_str().unwrap_or_default().to_string(),
        None => piece["kind"].as_str().unwrap_or_default().to_string(),
    };
    if !KINDS.contains(&kind.as_str()) {
        bail!("A piece is one of {}.", KINDS.join(", "));
    }
    let owner = match was {
        Some(was) if was["by"] == "agent" => By::Agent,
        Some(_) => By::You,
        None => by,
    };
    if by == By::Agent && owner == By::You {
        bail!("{id} was drawn by the person, not by you. Draw beside it instead.");
    }
    let mut out = Map::new();
    out.insert("id".into(), json!(id));
    out.insert("kind".into(), json!(kind));
    out.insert("by".into(), json!(owner.as_str()));
    if let Some(color) = piece["color"].as_str().filter(|color| color.len() <= 9 && color.starts_with('#') && color[1..].chars().all(|c| c.is_ascii_hexdigit())) {
        out.insert("color".into(), json!(color));
    }
    if let Some(size) = piece["size"].as_f64().filter(|size| size.is_finite()) {
        out.insert("size".into(), json!(size.clamp(0.5, 200.0)));
    }
    match kind.as_str() {
        "ink" => {
            out.insert("points".into(), Value::Array(points(piece, None)?));
        }
        "line" | "arrow" => {
            out.insert("points".into(), Value::Array(points(piece, Some(2))?));
        }
        _ => {
            for name in ["x", "y", "w", "h"] {
                out.insert(name.into(), json!(number(piece, name)?));
            }
        }
    }
    match kind.as_str() {
        "text" => {
            let text = words(piece, "text", MAX_TEXT_CHARS).filter(|text| !text.trim().is_empty()).ok_or_else(|| anyhow!("Text needs words."))?;
            out.insert("text".into(), json!(text));
        }
        "picture" => {
            let image = match was {
                Some(was) => was["image"].clone(),
                None => {
                    let id = piece["image"].as_str().and_then(|id| id.parse::<Uuid>().ok()).ok_or_else(|| anyhow!("A picture needs the id it was kept under."))?;
                    if !kept(id) {
                        bail!("That picture is not kept with this conversation.");
                    }
                    json!(id)
                }
            };
            out.insert("image".into(), image);
            if let Some(caption) = words(piece, "caption", MAX_CAPTION_CHARS).filter(|caption| !caption.trim().is_empty()) {
                out.insert("caption".into(), json!(caption));
            }
            if let Some(was) = was {
                for name in ["number", "choice"] {
                    if !was[name].is_null() {
                        out.insert(name.into(), was[name].clone());
                    }
                }
            }
        }
        "svg" => {
            let svg = match (was, by) {
                (Some(was), By::You) => was["svg"].as_str().unwrap_or_default().to_string(),
                (_, By::You) => bail!("Only an agent draws in SVG."),
                (_, By::Agent) => piece["svg"].as_str().unwrap_or_default().trim().to_string(),
            };
            if !svg.starts_with("<svg") && !svg.starts_with("<?xml") {
                bail!("An SVG drawing starts with <svg.");
            }
            if svg.len() > MAX_SVG_BYTES {
                bail!("An SVG drawing is at most 256 KB.");
            }
            out.insert("svg".into(), json!(svg));
        }
        _ => {}
    }
    Ok(Value::Object(out))
}

/// Applies an App's or an agent's operations in order: `{"op": "put", "piece": {...}}` adds a piece or
/// replaces the one with its id, and `{"op": "remove", "id": "..."}` takes one off. Any refused refuses all.
pub(crate) fn apply(board: &mut Board, ops: &[Value], by: By, kept: impl Fn(Uuid) -> bool) -> Result<()> {
    if ops.len() > MAX_OPS {
        bail!("That is too many changes at once.");
    }
    for op in ops {
        match op["op"].as_str() {
            Some("put") => {
                let id = piece_id(&op["piece"])?;
                let at = board.pieces.iter().position(|piece| piece["id"] == id.as_str());
                // A piece taken off and put back, as an undo does, is the one it was.
                let gone = match at {
                    Some(_) => None,
                    None => board.removed.iter().rposition(|piece| piece["id"] == id.as_str()),
                };
                let was = at.map(|at| &board.pieces[at]).or(gone.map(|gone| &board.removed[gone]));
                let piece = clean(&op["piece"], was, by, &kept)?;
                match at {
                    Some(at) => board.pieces[at] = piece,
                    None if board.pieces.len() >= MAX_PIECES => bail!("The whiteboard is full. Take something off it first."),
                    None => {
                        if let Some(gone) = gone {
                            board.removed.remove(gone);
                        }
                        board.pieces.push(piece)
                    }
                }
            }
            Some("remove") => {
                let id = op["id"].as_str().unwrap_or_default();
                let Some(at) = board.pieces.iter().position(|piece| piece["id"] == id) else { continue };
                if by == By::Agent && board.pieces[at]["by"] != "agent" {
                    bail!("{id} was drawn by the person, not by you. Leave it on the board.");
                }
                board.removed.push(board.pieces.remove(at));
                let extra = board.removed.len().saturating_sub(KEPT_REMOVED);
                board.removed.drain(..extra);
            }
            _ => bail!("A change is a put or a remove."),
        }
    }
    Ok(())
}

/// Where a piece is: left, top, width and height.
pub(crate) fn bounds(piece: &Value) -> (f64, f64, f64, f64) {
    if let Some(list) = piece["points"].as_array() {
        let xs: Vec<f64> = list.iter().filter_map(|point| point[0].as_f64()).collect();
        let ys: Vec<f64> = list.iter().filter_map(|point| point[1].as_f64()).collect();
        let (left, top) = (xs.iter().copied().fold(f64::INFINITY, f64::min), ys.iter().copied().fold(f64::INFINITY, f64::min));
        let (right, bottom) = (xs.iter().copied().fold(f64::NEG_INFINITY, f64::max), ys.iter().copied().fold(f64::NEG_INFINITY, f64::max));
        if !left.is_finite() {
            return (0.0, 0.0, 0.0, 0.0);
        }
        return (left, top, right - left, bottom - top);
    }
    let field = |name: &str| piece[name].as_f64().unwrap_or_default();
    let (x, y, w, h) = (field("x"), field("y"), field("w"), field("h"));
    let caption = if piece["kind"] == "picture" && piece["caption"].is_string() { CAPTION } else { 0.0 };
    (x.min(x + w), y.min(y + h), w.abs(), h.abs() + caption)
}

/// Everything on the board together, or None when it is empty.
fn extent(pieces: &[Value]) -> Option<(f64, f64, f64, f64)> {
    let boxes: Vec<_> = pieces.iter().map(bounds).collect();
    if boxes.is_empty() {
        return None;
    }
    let left = boxes.iter().map(|b| b.0).fold(f64::INFINITY, f64::min);
    let top = boxes.iter().map(|b| b.1).fold(f64::INFINITY, f64::min);
    let right = boxes.iter().map(|b| b.0 + b.2).fold(f64::NEG_INFINITY, f64::max);
    let bottom = boxes.iter().map(|b| b.1 + b.3).fold(f64::NEG_INFINITY, f64::max);
    Some((left, top, right - left, bottom - top))
}

/// A picture's size on the board: its shape, its long side at most [`PICTURE_SIDE`].
fn picture_size(dimensions: Option<(u32, u32)>) -> (f64, f64) {
    match dimensions {
        Some((w, h)) if w > 0 && h > 0 => {
            let scale = PICTURE_SIDE / f64::from(w.max(h));
            ((f64::from(w) * scale).round(), (f64::from(h) * scale).round())
        }
        _ => (PICTURE_SIDE, 200.0),
    }
}

/// The pictures an agent showed in a conversation before its board was made, numbered in order, in rows of four.
pub(crate) fn backfilled(shown: &[(Uuid, String, Option<(u32, u32)>)]) -> Vec<Value> {
    shown
        .iter()
        .enumerate()
        .map(|(index, (image, caption, dimensions))| {
            let (w, h) = picture_size(*dimensions);
            let (column, row) = (index % ROW, index / ROW);
            let mut piece = json!({
                "id": format!("picture-{image}"), "kind": "picture", "by": "agent", "image": image, "number": index + 1,
                "x": column as f64 * (PICTURE_SIDE + GAP), "y": row as f64 * (PICTURE_SIDE + GAP + CAPTION), "w": w, "h": h,
            });
            if !caption.trim().is_empty() {
                piece["caption"] = json!(caption.chars().take(MAX_CAPTION_CHARS).collect::<String>());
            }
            piece
        })
        .collect()
}

/// Whether a piece is a picture an agent showed.
fn agents_picture(piece: &Value) -> bool {
    piece["kind"] == "picture" && piece["by"] == "agent"
}

/// Puts a picture the agent showed on the board as the next number: in a row beside the picture it showed last,
/// when that is the last thing on the board, else under everything. After four in a row the next starts a row under
/// them, at their left. Where something lies there already, such as a picture a person made larger, it goes under
/// everything too. Gives its number.
pub(crate) fn place_picture(board: &mut Board, image: Uuid, caption: &str, dimensions: Option<(u32, u32)>, choice: bool) -> Result<u32> {
    if board.pieces.len() >= MAX_PIECES {
        bail!("The whiteboard is full.");
    }
    let (w, h) = picture_size(dimensions);
    let tall = if caption.trim().is_empty() { h } else { h + CAPTION };
    let last = board.pieces.last().filter(|piece| agents_picture(piece));
    let beside = last.map(|last| {
        let (x, y, w, _) = bounds(last);
        // The left edge of each picture shown one after another in the last one's row.
        let row: Vec<f64> = board.pieces.iter().rev().take_while(|piece| agents_picture(piece)).map(bounds).filter(|other| (other.1 - y).abs() < 1.0).map(|other| other.0).collect();
        if row.len() < ROW {
            (x + w + GAP, y)
        } else {
            (row.into_iter().fold(x, f64::min), y + PICTURE_SIDE + GAP + CAPTION)
        }
    });
    let free = beside.filter(|(x, y)| {
        let around = (x - GAP / 2.0, y - GAP / 2.0, w + GAP, tall + GAP);
        !board.pieces.iter().any(|piece| touch(around, bounds(piece)))
    });
    let (x, y) = match (free, extent(&board.pieces)) {
        (Some(place), _) => place,
        (None, Some((left, top, _, height))) => (left, top + height + GAP * 1.5),
        (None, None) => (0.0, 0.0),
    };
    board.numbered += 1;
    let mut piece = json!({
        "id": format!("picture-{image}"), "kind": "picture", "by": "agent", "image": image, "number": board.numbered,
        "x": x, "y": y, "w": w, "h": h,
    });
    if !caption.trim().is_empty() {
        piece["caption"] = json!(caption.chars().take(MAX_CAPTION_CHARS).collect::<String>());
    }
    if choice {
        piece["choice"] = json!(true);
    }
    board.pieces.push(piece);
    Ok(board.numbered)
}

/// A picture as it is named to an agent: its number, or its id when it has none, as one a person pasted.
fn picture_name(picture: &Value) -> String {
    match picture["number"].as_u64() {
        Some(number) => number.to_string(),
        None => picture["id"].as_str().unwrap_or_default().to_string(),
    }
}

/// The pictures each piece is a mark at, by their places in `pieces`. A mark is any piece but a picture that comes after
/// the picture, so it lies over it, and touches it, its caption, or the board around them, as far as [`AROUND`] or
/// [`AROUND_PART`] of the picture's long side reaches: a line or an arrow with either end, everything else with its
/// [`bounds`]. Which marks are at a picture is decided here alone.
fn marked(pieces: &[Value]) -> Vec<Vec<usize>> {
    let mut pictures: Vec<(usize, (f64, f64, f64, f64))> = Vec::new();
    let mut at = Vec::new();
    for (place, piece) in pieces.iter().enumerate() {
        let (x, y, w, h) = bounds(piece);
        if piece["kind"] == "picture" {
            // The picture's own sides, without the caption that `bounds` adds.
            let side = |name: &str| piece[name].as_f64().unwrap_or_default().abs();
            let reach = AROUND.max(side("w").max(side("h")) * AROUND_PART);
            pictures.push((place, (x - reach, y - reach, w + 2.0 * reach, h + 2.0 * reach)));
            at.push(Vec::new());
            continue;
        }
        let parts: Vec<(f64, f64, f64, f64)> = match piece["kind"].as_str() {
            Some("line" | "arrow") => path(piece).into_iter().map(|(x, y)| (x, y, 0.0, 0.0)).collect(),
            _ => vec![(x, y, w, h)],
        };
        at.push(pictures.iter().filter(|(_, around)| parts.iter().any(|part| touch(*part, *around))).map(|(place, _)| *place).collect());
    }
    at
}

/// Whether two boxes, each left, top, width and height, have a point in common.
fn touch(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> bool {
    a.0 <= b.0 + b.2 && b.0 <= a.0 + a.2 && a.1 <= b.1 + b.3 && b.1 <= a.1 + a.3
}

/// The points of a stroke, a line or an arrow.
fn path(piece: &Value) -> Vec<(f64, f64)> {
    let part = |point: &Value, index: usize| point[index].as_f64().unwrap_or_default();
    piece["points"].as_array().into_iter().flatten().map(|point| (part(point, 0), part(point, 1))).collect()
}

/// A piece as an agent reads it: where it is and what it says. `at` names the pictures it is a mark at.
fn piece_line(piece: &Value, at: &[String]) -> String {
    let (x, y, w, h) = bounds(piece);
    let who = if piece["by"] == "agent" { "yours" } else { "theirs" };
    let mut line = format!("- {} {} ({who}) at x {:.0}, y {:.0}, {:.0} by {:.0}", piece["id"].as_str().unwrap_or_default(), piece["kind"].as_str().unwrap_or_default(), x, y, w, h);
    if piece["kind"] == "arrow" || piece["kind"] == "line" {
        if let [from, to] = path(piece)[..] {
            line.push_str(&format!(" from {:.0},{:.0} to {:.0},{:.0}", from.0, from.1, to.0, to.1));
        }
    }
    if !at.is_empty() {
        line.push_str(&format!(", at {}", at.join(" and ")));
    }
    if let Some(number) = piece["number"].as_u64() {
        line.push_str(&format!(", picture {number}"));
    }
    if piece["choice"] == true {
        line.push_str(", one of a choice");
    }
    if let Some(text) = piece["text"].as_str().or(piece["caption"].as_str()) {
        let text: String = text.chars().take(300).collect();
        line.push_str(&format!(": \"{}\"", text.replace('\n', " / ")));
    }
    line
}

/// A page as an agent reads it: one line per piece, with where it is and what it says, and the picture a mark is at.
/// Every picture is listed, and the last [`LISTED`] of the rest: each pen stroke is a piece.
pub(crate) fn describe(board: &Board) -> String {
    if board.pieces.is_empty() {
        let empty = if board.pages > 1 { "This page is empty." } else { "The whiteboard is empty." };
        return empty.to_string();
    }
    let mut lines = vec![format!(
        "{} pieces. x grows to the right and y downwards; \"you\" drew those marked yours, the person the rest.",
        board.pieces.len()
    )];
    let more = board.pieces.iter().filter(|piece| piece["kind"] != "picture").count().saturating_sub(LISTED);
    let mut passed = 0;
    for (piece, at) in board.pieces.iter().zip(marked(&board.pieces)) {
        if piece["kind"] != "picture" && passed < more {
            passed += 1;
            continue;
        }
        let at: Vec<String> = at
            .into_iter()
            .map(|place| &board.pieces[place])
            .map(|picture| if picture["number"].is_u64() { format!("picture {}", picture_name(picture)) } else { picture_name(picture) })
            .collect();
        lines.push(piece_line(piece, &at));
    }
    if more > 0 {
        lines.push(format!("…and {more} more, drawn earlier."));
    }
    lines.join("\n")
}

// ---------------------------------------------------------------------------
// One picture, with the marks at it
// ---------------------------------------------------------------------------

/// A picture of the board as an agent names it.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Named {
    Number(u64),
    /// The piece's id. A picture a person pasted has no number.
    Id(String),
}

impl Named {
    fn is(&self, piece: &Value) -> bool {
        piece["kind"] == "picture"
            && match self {
                Named::Number(number) => piece["number"].as_u64() == Some(*number),
                Named::Id(id) => piece["id"] == id.as_str(),
            }
    }
}

impl std::fmt::Display for Named {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Named::Number(number) => write!(f, "{number}"),
            Named::Id(id) => f.write_str(id),
        }
    }
}

/// The way from the board to the pixels of a picture on it, as large as it is sent.
struct Onto {
    /// The picture's corner on the board.
    left: f64,
    top: f64,
    /// Pixels to one unit of the board, across and down.
    across: f64,
    down: f64,
    /// The picture's long side, in pixels.
    long: f64,
}

impl Onto {
    fn new(picture: &Value, (width, height): (u32, u32)) -> Self {
        // Without the caption that `bounds` adds under it.
        let (left, top, w, _) = bounds(picture);
        let h = picture["h"].as_f64().unwrap_or_default().abs();
        // Places are kept to a tenth. A picture with no width or height has no scale.
        Self { left, top, across: f64::from(width) / w.max(0.1), down: f64::from(height) / h.max(0.1), long: f64::from(width.max(height)) }
    }

    fn scale(&self) -> f64 {
        (self.across + self.down) / 2.0
    }

    fn place(&self, x: f64, y: f64) -> (f64, f64) {
        ((x - self.left) * self.across, (y - self.top) * self.down)
    }

    /// A mark with its places, its size and the width of its stroke in the picture's pixels.
    fn mark(&self, mark: &Value) -> Value {
        let mut on = mark.clone();
        if mark["points"].is_array() {
            on["points"] = path(mark).into_iter().map(|(x, y)| self.place(x, y)).map(|(x, y)| json!([x, y])).collect();
        } else {
            let (x, y, w, h) = bounds(mark);
            let (x, y) = self.place(x, y);
            for (name, value) in [("x", x), ("y", y), ("w", w * self.across), ("h", h * self.down)] {
                on[name] = json!(value);
            }
        }
        on["size"] = json!(mark["size"].as_f64().unwrap_or(STROKE) * self.scale());
        on
    }

    /// What is drawn of a mark that [`Self::mark`] gave, in the shape `drawPiece` in `app/ui/whiteboard.js` gives it.
    /// Nothing of words or an SVG drawing, which can't be drawn here.
    fn strokes(&self, mark: &Value) -> Vec<Stroke> {
        use std::f64::consts::{FRAC_PI_2, TAU};
        let size = mark["size"].as_f64().unwrap_or(STROKE);
        let (x, y, w, h) = bounds(mark);
        let paths = match mark["kind"].as_str().unwrap_or_default() {
            "ink" => vec![smooth(&path(mark))],
            "line" => vec![path(mark)],
            "arrow" => {
                let [from, to] = path(mark)[..] else { return Vec::new() };
                let angle = (to.1 - from.1).atan2(to.0 - from.0);
                let head = 10.0 * self.scale() + size * 2.0;
                let barb = |turn: f64| (to.0 - head * (angle + turn).cos(), to.1 - head * (angle + turn).sin());
                vec![vec![from, to], vec![barb(-0.45), to, barb(0.45)]]
            }
            "box" => {
                let round = (10.0 * self.scale()).min(w / 4.0).min(h / 4.0);
                let (right, bottom) = (x + w - round, y + h - round);
                // Its corners from the one at the top right, clockwise, each a quarter of a circle.
                let corners = [(right, y + round), (right, bottom), (x + round, bottom), (x + round, y + round)];
                let mut path: Vec<(f64, f64)> = Vec::new();
                for (turn, (middle_x, middle_y)) in corners.into_iter().enumerate() {
                    for step in 0..=8 {
                        let angle = (turn as f64 - 1.0 + f64::from(step) / 8.0) * FRAC_PI_2;
                        path.push((middle_x + round * angle.cos(), middle_y + round * angle.sin()));
                    }
                }
                path.push(path[0]);
                vec![path]
            }
            "ellipse" => {
                let around = |step: i32| TAU * f64::from(step) / 96.0;
                vec![(0..=96).map(around).map(|angle| (x + w / 2.0 * (1.0 + angle.cos()), y + h / 2.0 * (1.0 + angle.sin()))).collect()]
            }
            _ => Vec::new(),
        };
        // Wide enough to see, and thin enough to read what is under it.
        let width = size.min(self.long / 200.0).max(3.0);
        let color = colour(mark);
        paths.into_iter().map(|path| Stroke { path, width, color }).collect()
    }
}

/// A pen stroke's line as the App draws it: a curve from each middle between two points to the next, bent towards the
/// point between them.
fn smooth(points: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let Some(mut from) = points.first().copied() else { return Vec::new() };
    let mut path = vec![from];
    for pair in points.windows(2).skip(1) {
        let (bend, next) = (pair[0], pair[1]);
        let to = ((bend.0 + next.0) / 2.0, (bend.1 + next.1) / 2.0);
        let length = (bend.0 - from.0).hypot(bend.1 - from.1) + (to.0 - bend.0).hypot(to.1 - bend.1);
        let steps = (length / 4.0).ceil().clamp(1.0, 16.0) as i32;
        for step in 1..=steps {
            let t = f64::from(step) / f64::from(steps);
            let along = |from: f64, bend: f64, to: f64| (1.0 - t) * (1.0 - t) * from + 2.0 * (1.0 - t) * t * bend + t * t * to;
            path.push((along(from.0, bend.0, to.0), along(from.1, bend.1, to.1)));
        }
        from = to;
    }
    if points.len() > 1 {
        path.extend(points.last());
    }
    path
}

/// The colour a piece is drawn in, as `pieceColour` in `app/ui/whiteboard.js` has it: the agent's always violet.
fn colour(piece: &Value) -> [u8; 3] {
    if piece["by"] == "agent" {
        return VIOLET;
    }
    let digits: Vec<u8> = piece["color"].as_str().unwrap_or_default().chars().filter_map(|c| c.to_digit(16)).map(|digit| digit as u8).collect();
    match digits[..] {
        [r, g, b] | [r, g, b, _] => [r * 17, g * 17, b * 17],
        [r, s, g, h, b, c] | [r, s, g, h, b, c, _, _] => [r * 16 + s, g * 16 + h, b * 16 + c],
        _ => INK,
    }
}

/// The marks at a picture as its agent reads them: a line for each, and one for all the pen strokes together.
fn list_marks(marks: &[Value]) -> String {
    let (ink, others): (Vec<Value>, Vec<Value>) = marks.iter().cloned().partition(|mark| mark["kind"] == "ink");
    let mut lines = Vec::new();
    if let Some((x, y, w, h)) = extent(&ink) {
        let who = match ink.iter().filter(|mark| mark["by"] == "agent").count() {
            0 => "theirs".to_string(),
            yours if yours == ink.len() => "yours".to_string(),
            yours => format!("{yours} yours, the rest theirs"),
        };
        let strokes = if ink.len() == 1 { "stroke" } else { "strokes" };
        lines.push(format!("- {} pen {strokes} ({who}) at x {x:.0}, y {y:.0}, {w:.0} by {h:.0}", ink.len()));
    }
    lines.extend(others.iter().map(|mark| piece_line(mark, &[])));
    lines.join("\n")
}

/// A kept picture as its agent is sent it, with the marks at it drawn on it, and what the agent is told of its size and
/// of the marks. They are drawn and listed from the same places, in the pixels of what is sent.
fn opened(bytes: Vec<u8>, kind: Kind, picture: &Value, marks: &[Value]) -> (Vec<u8>, Kind, String) {
    let kept = images::shown_size(&bytes);
    let onto = |size: (u32, u32)| {
        let onto = Onto::new(picture, size);
        let on: Vec<Value> = marks.iter().map(|mark| onto.mark(mark)).collect();
        let strokes: Vec<Stroke> = on.iter().flat_map(|mark| onto.strokes(mark)).collect();
        (on, strokes)
    };
    let drawn = kept.map(|kept| {
        let size = images::fitted(kept);
        let (on, strokes) = onto(size);
        (size, on, images::drawn_on(&bytes, size, &strokes))
    });
    let (bytes, kind, size, on, readable) = match drawn {
        Some((size, on, Drawn::Made(made, kind))) => (made, kind, Some(size), on, true),
        Some((size, on, Drawn::Kept)) => (bytes, kind, Some(size), on, true),
        // The kept file goes, so its own pixels count.
        Some((_, _, Drawn::Unreadable)) | None => (bytes, kind, kept, kept.map_or_else(|| marks.to_vec(), |kept| onto(kept).0), false),
    };
    let mut said = String::new();
    if let (Some(size), Some(kept)) = (size, kept) {
        said.push_str(&format!(" It is {} by {} pixels", size.0, size.1));
        if size != kept {
            said.push_str(&format!(", made smaller from {} by {}", kept.0, kept.1));
        }
        said.push('.');
    }
    if marks.is_empty() {
        said.push_str(" There are no marks on it.");
        return (bytes, kind, said);
    }
    said.push_str(match readable {
        true => "\n\nThe marks at it are drawn on it, but words, SVG drawings and a mark beside it are only in this list.",
        false => "\n\nIt can't be drawn on here, so the marks at it are only listed.",
    });
    match size {
        Some(_) => said.push_str(" x and y are pixels of this picture"),
        None => {
            let (x, y, w, _) = bounds(picture);
            said.push_str(&format!(" x and y are the whiteboard's, where this picture is at x {x:.0}, y {y:.0}, {w:.0} by {:.0}", picture["h"].as_f64().unwrap_or_default().abs()));
        }
    }
    said.push_str("; you drew those marked yours, the person the rest.\n");
    said.push_str(&list_marks(&on));
    (bytes, kind, said)
}

// ---------------------------------------------------------------------------
// What an agent draws
// ---------------------------------------------------------------------------

/// A point named by an agent: `[x, y]`, or a piece's id, which is the middle of that piece.
fn anchor(board: &Board, value: &Value) -> Result<(f64, f64, Option<(f64, f64, f64, f64)>)> {
    if let Some(id) = value.as_str() {
        let piece = board.pieces.iter().find(|piece| piece["id"] == id).ok_or_else(|| anyhow!("There is no piece {id} on the whiteboard."))?;
        let (x, y, w, h) = bounds(piece);
        return Ok((x + w / 2.0, y + h / 2.0, Some((x, y, w, h))));
    }
    match value.as_array().map(Vec::as_slice) {
        Some([x, y]) => {
            let (x, y) = (x.as_f64().unwrap_or(f64::NAN), y.as_f64().unwrap_or(f64::NAN));
            if !x.is_finite() || !y.is_finite() || x.abs() > FAR || y.abs() > FAR {
                bail!("A point is [x, y].");
            }
            Ok((x, y, None))
        }
        _ => bail!("from and to are [x, y] or a piece's id."),
    }
}

/// Where a line from `(x, y)` towards `(tx, ty)` leaves a box, a little outside it.
fn edge(x: f64, y: f64, tx: f64, ty: f64, (left, top, w, h): (f64, f64, f64, f64)) -> (f64, f64) {
    let (dx, dy) = (tx - x, ty - y);
    let length = (dx * dx + dy * dy).sqrt();
    if length < 1.0 {
        return (x, y);
    }
    let (half_w, half_h) = (w / 2.0 + 10.0, h / 2.0 + 10.0);
    let scale = [if dx.abs() > 1e-9 { half_w / dx.abs() } else { f64::INFINITY }, if dy.abs() > 1e-9 { half_h / dy.abs() } else { f64::INFINITY }]
        .into_iter()
        .fold(f64::INFINITY, f64::min)
        .min(1.0);
    let _ = (left, top);
    (x + dx * scale, y + dy * scale)
}

/// The size words are drawn at, and how much room they take.
fn text_box(text: &str, size: f64) -> (f64, f64) {
    let lines: Vec<&str> = text.split('\n').collect();
    let longest = lines.iter().map(|line| line.chars().count()).max().unwrap_or(0) as f64;
    ((longest * size * 0.56).max(size), lines.len() as f64 * size * 1.3)
}

/// The operations one piece an agent adds makes, with its id. `under` and `beside` place it by another piece,
/// and without a place it goes under everything.
pub(crate) fn agent_piece(board: &Board, asked: &Value) -> Result<Value> {
    let kind = asked["kind"].as_str().unwrap_or_default();
    let id = format!("a{}", &Uuid::new_v4().simple().to_string()[..10]);
    let size = asked["size"].as_f64();
    let mut piece = json!({ "id": id, "kind": kind });
    if let Some(size) = size {
        piece["size"] = json!(size);
    }
    // How big it is, before where it goes.
    let (w, h) = match kind {
        "text" => {
            let text = asked["text"].as_str().unwrap_or_default();
            piece["text"] = json!(text);
            text_box(text, size.unwrap_or(TEXT_SIZE))
        }
        "box" | "ellipse" | "svg" => (asked["w"].as_f64().unwrap_or(240.0), asked["h"].as_f64().unwrap_or(160.0)),
        "arrow" | "line" => {
            let from = anchor(board, &asked["from"])?;
            let to = anchor(board, &asked["to"])?;
            let start = from.2.map_or((from.0, from.1), |frame| edge(from.0, from.1, to.0, to.1, frame));
            let end = to.2.map_or((to.0, to.1), |frame| edge(to.0, to.1, from.0, from.1, frame));
            piece["points"] = json!([[start.0, start.1], [end.0, end.1]]);
            return Ok(piece);
        }
        "ink" => {
            piece["points"] = asked["points"].clone();
            return Ok(piece);
        }
        _ => bail!("Add text, arrow, line, box, ellipse, ink or svg. A picture is shown with path."),
    };
    if kind == "svg" {
        piece["svg"] = asked["svg"].clone();
    }
    let placed = |name: &str| -> Result<Option<(f64, f64, f64, f64)>> {
        match asked[name].as_str() {
            Some(id) => Ok(Some(board.pieces.iter().find(|piece| piece["id"] == id).map(bounds).ok_or_else(|| anyhow!("There is no piece {id} on the whiteboard."))?)),
            None => Ok(None),
        }
    };
    let (x, y) = match (asked["x"].as_f64(), asked["y"].as_f64(), placed("under")?, placed("beside")?) {
        (Some(x), Some(y), _, _) => (x, y),
        (_, _, Some((x, y, _, height)), _) => (x, y + height + 16.0),
        (_, _, _, Some((x, y, width, _))) => (x + width + 24.0, y),
        _ => match extent(&board.pieces) {
            Some((left, top, _, height)) => (left, top + height + GAP),
            None => (0.0, 0.0),
        },
    };
    piece["x"] = json!(x);
    piece["y"] = json!(y);
    piece["w"] = json!(w);
    piece["h"] = json!(h);
    Ok(piece)
}

/// A change an agent asks for to one of its pieces: the fields it names, on the piece as it is.
fn agent_change(board: &Board, asked: &Value) -> Result<Value> {
    let id = asked["id"].as_str().unwrap_or_default();
    let mut piece = board.pieces.iter().find(|piece| piece["id"] == id).cloned().ok_or_else(|| anyhow!("There is no piece {id} on the whiteboard."))?;
    for name in ["text", "caption", "x", "y", "w", "h", "svg", "size"] {
        if !asked[name].is_null() {
            piece[name] = asked[name].clone();
        }
    }
    if let (Some(dx), Some(dy)) = (asked["dx"].as_f64(), asked["dy"].as_f64()) {
        if let Some(list) = piece["points"].as_array_mut() {
            for point in list {
                point[0] = json!(point[0].as_f64().unwrap_or_default() + dx);
                point[1] = json!(point[1].as_f64().unwrap_or_default() + dy);
            }
        } else {
            piece["x"] = json!(piece["x"].as_f64().unwrap_or_default() + dx);
            piece["y"] = json!(piece["y"].as_f64().unwrap_or_default() + dy);
        }
    }
    if piece["kind"] == "text" && asked["text"].is_string() {
        let (w, h) = text_box(piece["text"].as_str().unwrap_or_default(), piece["size"].as_f64().unwrap_or(TEXT_SIZE));
        piece["w"] = json!(w);
        piece["h"] = json!(h);
    }
    Ok(piece)
}

// ---------------------------------------------------------------------------
// The tools
// ---------------------------------------------------------------------------

/// The whiteboard's tools, as an MCP server lists them. An agent in a terminal names its working folder, which
/// its conversation is found by.
pub(crate) fn tools(who: &Who, terminal: bool) -> Vec<Value> {
    let mut tools = conversation_tools(who);
    if terminal {
        for tool in &mut tools {
            let description = tool["description"].as_str().unwrap_or_default().replace("this conversation's whiteboard", "the whiteboard of this session's conversation in UniMatrix");
            tool["description"] = json!(description);
            let schema = &mut tool["inputSchema"];
            schema["properties"]["folder"] = json!({ "type": "string", "description": "Your working folder, as an absolute path." });
            let mut required = schema["required"].as_array().cloned().unwrap_or_default();
            required.push(json!("folder"));
            schema["required"] = Value::Array(required);
        }
    }
    tools
}

fn conversation_tools(who: &Who) -> Vec<Value> {
    let person = who.call();
    let them = if who.name().is_some() { who.call().to_string() } else { "them".to_string() };
    let page = json!({ "type": "integer", "description": "A page's number. Without it, the page in front." });
    vec![
        json!({
            "name": LOOK,
            "description": format!(
                "Look at this conversation's whiteboard: the picture of it {person} last sent, and every piece on it now as text, \
                 with its id, who drew it and where it is. With `picture`, one picture of the board instead, by its number or its id in \
                 that list, sharp and with the marks drawn on it. Call it when {person} sends you the whiteboard, and before you draw on it."
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "page": page,
                    "picture": { "type": "string", "description": "A picture's number, such as \"3\", or its id in the list, whichever page it is on." },
                },
                "additionalProperties": false,
            },
        }),
        json!({
            "name": EDIT,
            "description": format!(
                "Draw on this conversation's whiteboard, which {person} sees in the UniMatrix App, to show an idea or answer a sketch. \
                 What you draw is violet. `add` puts pieces on: text, arrow or line (from and to are [x, y] or a piece's id), box, ellipse, \
                 ink (points), svg (a whole SVG drawing, x, y, w, h), or a picture from an image file (path, caption), which is numbered. \
                 Place a piece with x and y, or `under` or `beside` another piece's id; without either it goes under everything. \
                 `change` moves (dx, dy) or rewords your own pieces by id, and `remove` takes your own off. Leave {them}'s pieces as they are."
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "add": { "type": "array", "items": { "type": "object", "properties": {
                        "kind": { "type": "string", "enum": ["text", "arrow", "line", "box", "ellipse", "ink", "svg", "picture"] },
                        "text": { "type": "string" }, "x": { "type": "number" }, "y": { "type": "number" }, "w": { "type": "number" }, "h": { "type": "number" },
                        "under": { "type": "string", "description": "A piece's id to put this under." },
                        "beside": { "type": "string", "description": "A piece's id to put this to the right of." },
                        "from": { "description": "[x, y] or a piece's id" }, "to": { "description": "[x, y] or a piece's id" },
                        "points": { "type": "array", "items": { "type": "array", "items": { "type": "number" } } },
                        "svg": { "type": "string" }, "path": { "type": "string", "description": "An image file to put on the board, relative to the project folder." },
                        "caption": { "type": "string" }, "size": { "type": "number" },
                    }, "required": ["kind"] } },
                    "change": { "type": "array", "items": { "type": "object", "properties": {
                        "id": { "type": "string" }, "text": { "type": "string" }, "caption": { "type": "string" },
                        "x": { "type": "number" }, "y": { "type": "number" }, "dx": { "type": "number" }, "dy": { "type": "number" },
                    }, "required": ["id"] } },
                    "remove": { "type": "array", "items": { "type": "string" } },
                    "page": page,
                },
                "additionalProperties": false,
            },
        }),
        json!({
            "name": CHOICES,
            "description": format!(
                "Put a few options on this conversation's whiteboard in a row for {person} to choose from, such as concepts or mockups: \
                 each an image file with a short caption, numbered. {} taps one to see it large and presses Pick, which reaches you as a \
                 message such as \"Picked 2: Photo on top\". Ask which one in your reply.",
                who.title()
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "A few words over the row." },
                    "pictures": { "type": "array", "minItems": 2, "maxItems": MAX_CHOICES, "items": { "type": "object", "properties": {
                        "path": { "type": "string" }, "caption": { "type": "string" },
                    }, "required": ["path", "caption"] } },
                    "page": page,
                },
                "required": ["pictures"],
                "additionalProperties": false,
            },
        }),
    ]
}

/// What a tool call answers: whether it worked, and what the agent gets, as MCP content.
pub(crate) struct Answer {
    pub(crate) done: bool,
    pub(crate) content: Vec<Value>,
}

impl Answer {
    pub(crate) fn text(done: bool, text: impl Into<String>) -> Self {
        Self { done, content: vec![json!({ "type": "text", "text": text.into() })] }
    }

    /// A call that could not be answered, and why, for the agent.
    pub(crate) fn refusal(why: impl Into<String>) -> Self {
        Self::text(false, why)
    }

    /// The answer as an MCP tool result.
    pub(crate) fn result(&self) -> Value {
        json!({ "content": self.content, "isError": !self.done })
    }
}

// ---------------------------------------------------------------------------
// The machine's side
// ---------------------------------------------------------------------------

/// What a picture an App sends in is, checked: its bytes, and what kind of image they are.
pub(crate) fn uploaded(body: Option<&Value>) -> Result<Picture> {
    let data = body.and_then(|body| body["data"].as_str()).ok_or_else(|| anyhow!("Send the picture's data."))?;
    if data.len() > images::MAX_BYTES as usize / 3 * 4 + 8 {
        bail!("That picture is larger than 4 MB.");
    }
    let bytes = BASE64.decode(data.as_bytes()).map_err(|_| anyhow!("That picture could not be read."))?;
    if bytes.len() as u64 > images::MAX_BYTES {
        bail!("That picture is larger than 4 MB.");
    }
    let kind = images::Kind::of(&bytes).ok_or_else(|| anyhow!("That is not a PNG, JPEG, GIF or WebP picture."))?;
    Ok(Picture { bytes, kind, name: format!("whiteboard.{}", kind.extension()) })
}

pub(crate) fn refused(status: u16, why: impl std::fmt::Display) -> (u16, Value) {
    (status, json!({ "error": why.to_string() }))
}

/// The page a request or a tool's call names, or None. Some agents write a whole number as 2.0.
pub(crate) fn page_in(asked: &Value) -> Result<Option<u32>> {
    let page = &asked["page"];
    if page.is_null() {
        return Ok(None);
    }
    match page.as_f64().filter(|page| page.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(page)) {
        Some(page) => Ok(Some(page as u32)),
        None => bail!("A page is its number, such as 2."),
    }
}

/// The picture a call names, or None. Digits are its number, written as text or as a number, and anything else is its id.
fn picture_in(asked: &Value) -> Result<Option<Named>> {
    let picture = &asked["picture"];
    if let Some(text) = picture.as_str().map(str::trim) {
        let number = text.parse::<u64>().ok().filter(|_| text.bytes().all(|byte| byte.is_ascii_digit()));
        return Ok(match number {
            Some(number) => Some(Named::Number(number)),
            // Some agents fill in what they leave out with nothing.
            None if text.is_empty() => None,
            None => Some(Named::Id(text.to_string())),
        });
    }
    if picture.is_null() {
        return Ok(None);
    }
    match picture.as_f64().filter(|number| number.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(number)) {
        Some(number) => Ok(Some(Named::Number(number as u64))),
        None => bail!("A picture is its number, such as \"3\", or its id in the list."),
    }
}

impl Engine {
    /// Whether a conversation has a whiteboard: every one but a room's, a Director's too.
    pub(crate) fn has_whiteboard(&self, card: Uuid) -> bool {
        self.cards.room_of_card(card).ok().flatten().is_none()
    }

    /// The turn a conversation's agent is in, which what it shows is told under, or none while it runs nowhere.
    pub(crate) fn turn_of(&self, card: Uuid) -> Uuid {
        self.conversations.lock().expect("conversations lock").get(&card).map_or(Uuid::nil(), |live| live.instruction)
    }

    /// A conversation that may have a board: on this machine, and out of rooms. What it is, without its messages, or why
    /// not.
    async fn whiteboard_card(&self, card: &str) -> Result<(Uuid, Value), (u16, Value)> {
        let Ok(id) = card.parse::<Uuid>() else { return Err(refused(404, "There is no such conversation.")) };
        let (status, detail) = self.without_messages(id).await;
        if status != 200 {
            return Err((status, detail));
        }
        if !detail["card"]["room_id"].is_null() {
            return Err(refused(409, "Rooms have no whiteboard."));
        }
        Ok((id, detail))
    }

    /// A conversation whose board may be drawn on, as [`Self::whiteboard_card`] finds it. The board of a Director that a
    /// newer conversation replaced is kept as it is.
    async fn whiteboard_to_draw_on(&self, card: &str) -> Result<Uuid, (u16, Value)> {
        let (id, detail) = self.whiteboard_card(card).await?;
        if detail["card"]["replaced"] == true {
            return Err(refused(409, unimatrix_cards::DIRECTOR_REPLACED));
        }
        Ok(id)
    }

    /// The pictures shown in a conversation so far, oldest first, for a board made now. A board sent with a
    /// message is not one of them.
    fn shown_before(&self, card: Uuid) -> Vec<Value> {
        let tags = self.cards.pictures_of(card).unwrap_or_else(|error| {
            tracing::error!("could not read the pictures shown in a conversation: {error:#}");
            Vec::new()
        });
        let shown: Vec<(Uuid, String, Option<(u32, u32)>)> = tags
            .iter()
            .filter(|tag| tag["whiteboard"] != true)
            .filter_map(|tag| {
                let id = tag["id"].as_str()?.parse::<Uuid>().ok()?;
                let caption = tag["caption"].as_str().filter(|caption| !caption.is_empty()).or(tag["name"].as_str()).unwrap_or_default().to_string();
                Some((id, caption, images::dimensions(&self.images, card, id)))
            })
            .collect();
        backfilled(&shown)
    }

    /// A page as an App reads it, with where it is among the board's pages.
    fn page_view(board: &Board) -> Value {
        json!({ "rev": board.rev, "page": board.page, "pages": board.pages, "front": board.front, "pieces": board.pieces })
    }

    /// `GET /v1/cards/{card}/whiteboard`: the page in front, or the one `page` names, or the one that holds the
    /// picture numbered `picture`. With `{"since": rev}` in the body, only the revision when nothing changed.
    pub(crate) async fn whiteboard_get(&self, card: &str, body: Option<&Value>) -> (u16, Value) {
        let (id, _) = match self.whiteboard_card(card).await {
            Ok(found) => found,
            Err(refusal) => return refusal,
        };
        let page = match body.map_or(Ok(None), page_in) {
            Ok(page) => page,
            Err(error) => return refused(400, error),
        };
        let front = match self.whiteboards.read(id, None, || self.shown_before(id)) {
            Ok(front) => front,
            Err(error) => return refused(500, error),
        };
        let page = match front.known(page) {
            Ok(page) => page,
            Err(error) => return refused(404, error),
        };
        let found = if let Some(number) = body.and_then(|body| body["picture"].as_u64()) {
            self.whiteboards.holding(id, number)
        } else if body.and_then(|body| body["since"].as_u64()) == Some(front.rev) {
            // Asked every moment a board is on screen: the page in front alone tells that nothing changed on any.
            return (200, json!({ "rev": front.rev }));
        } else if page == front.page {
            Ok(front)
        } else {
            self.whiteboards.read(id, Some(page), Vec::new)
        };
        match found {
            Ok(board) => (200, Self::page_view(&board)),
            Err(error) => refused(500, error),
        }
    }

    /// `POST /v1/cards/{card}/whiteboard` with `{"page", "ops": [...]}`, what an App changed on a page, in order, or
    /// with `{"new": true}` for a blank page. Answers the page it ends on, which is in front then.
    pub(crate) async fn whiteboard_post(&self, card: &str, body: Option<&Value>) -> (u16, Value) {
        let id = match self.whiteboard_to_draw_on(card).await {
            Ok(id) => id,
            Err(refusal) => return refusal,
        };
        let page = match body.map_or(Ok(None), page_in) {
            Ok(page) => page,
            Err(error) => return refused(400, error),
        };
        let made = || self.shown_before(id);
        let changed = if body.is_some_and(|body| body["new"] == true) {
            self.whiteboards.new_page(id, made)
        } else {
            let ops = body.and_then(|body| body["ops"].as_array()).cloned().unwrap_or_default();
            let root = self.images.clone();
            self.whiteboards.change(id, page, By::You, made, |board| apply(board, &ops, By::You, |image| images::is_kept(&root, id, image))).map(|(board, ())| board)
        };
        match changed {
            Ok(board) => (200, Self::page_view(&board)),
            Err(error) => refused(409, error),
        }
    }

    /// `POST /v1/cards/{card}/whiteboard/pictures` or `…/snapshot` with `{"media_type", "data"}`: a picture put
    /// on the board, or a page as it goes with a message, kept with the conversation. A snapshot brings its page to
    /// the front, and answers with its SHA-256, which the message is signed with, and where the pages stand.
    pub(crate) async fn whiteboard_upload(&self, card: &str, part: &str, body: Option<&Value>) -> (u16, Value) {
        let id = match self.whiteboard_to_draw_on(card).await {
            Ok(id) => id,
            Err(refusal) => return refusal,
        };
        let picture = match uploaded(body) {
            Ok(picture) => picture,
            Err(error) => return refused(400, error),
        };
        let page = match body.map_or(Ok(None), page_in) {
            Ok(page) => page,
            Err(error) => return refused(400, error),
        };
        let root = self.images.clone();
        let sha256 = sha256_hex(&picture.bytes);
        let kept = {
            let root = root.clone();
            tokio::task::spawn_blocking(move || images::keep(&root, id, &picture)).await
        };
        let image = match kept {
            Ok(Ok(image)) => image,
            _ => return refused(500, "That picture could not be kept on this machine."),
        };
        tokio::task::spawn_blocking(move || images::prepare(&root, id, image));
        if part == "pictures" {
            return (200, json!({ "id": image }));
        }
        let rev = body.and_then(|body| body["rev"].as_u64());
        let noted = self.whiteboards.change(id, page, By::You, || self.shown_before(id), |board| {
            board.snapshots.push(Snapshot { id: image, sha256: sha256.clone(), rev: rev.unwrap_or(board.rev), at: now(), page: board.page });
            let extra = board.snapshots.len().saturating_sub(KEPT_SNAPSHOTS);
            board.snapshots.drain(..extra);
            Ok(())
        });
        match noted {
            Ok((board, ())) => (200, json!({ "id": image, "sha256": sha256, "rev": board.rev, "page": board.page, "pages": board.pages, "front": board.front })),
            Err(error) => refused(409, error),
        }
    }

    /// Puts a picture the agent showed on the page in front of its conversation's board, as the next number. None
    /// when it could not be, such as in a room.
    pub(crate) async fn whiteboard_shown(&self, card: Uuid, image: Uuid, caption: &str, choice: bool) -> Option<u32> {
        self.whiteboard_card(&card.to_string()).await.ok()?;
        let dimensions = images::dimensions(&self.images, card, image);
        let placed = self.whiteboards.change(card, None, By::Agent, || self.shown_before(card), |board| place_picture(board, image, caption, dimensions, choice));
        match placed {
            Ok((_, number)) => Some(number),
            Err(error) => {
                tracing::warn!("could not put a picture on a whiteboard: {error:#}");
                None
            }
        }
    }

    /// Whether a conversation's agent shows only pictures from inside its folder for now, as with `show_image`: its project
    /// is shared with other people, and it has no approval to work. The Bridge Service knows of none for a session in a
    /// terminal either.
    fn shows_only_its_folder(&self, card: Uuid) -> bool {
        let approved = self.conversations.lock().expect("conversations lock").get(&card).is_some_and(|live| live.approved);
        !approved && self.cards.project_of_card(card).ok().flatten().is_none_or(|project| self.shared(project))
    }

    /// Answers a call to one of the whiteboard's tools from the agent of conversation `card`, which reads pictures
    /// from `folder`. `instruction` is the turn it is in, which a picture it shows is told under.
    pub(crate) async fn whiteboard_tool(&self, card: Uuid, folder: &str, instruction: Uuid, name: &str, arguments: &Value, who: &Who) -> Answer {
        if let Err((_, why)) = self.whiteboard_card(&card.to_string()).await {
            return Answer::text(false, why["error"].as_str().unwrap_or("This conversation has no whiteboard.").to_string());
        }
        let answer = match name {
            LOOK => self.whiteboard_look(card, arguments, who).await,
            EDIT => self.whiteboard_edit(card, folder, instruction, arguments).await,
            CHOICES => self.whiteboard_choices(card, folder, instruction, arguments, who).await,
            _ => Err(anyhow!("There is no tool {name}.")),
        };
        let answer = answer.unwrap_or_else(|error| Answer::text(false, format!("{error:#}")));
        if name != LOOK && answer.done {
            self.changed.notify_one();
        }
        answer
    }

    async fn whiteboard_look(&self, card: Uuid, arguments: &Value, who: &Who) -> Result<Answer> {
        if let Some(named) = picture_in(arguments)? {
            return self.whiteboard_picture(card, &named).await;
        }
        let board = self.whiteboards.read(card, page_in(arguments)?, || self.shown_before(card))?;
        let several = board.pages > 1;
        let mut content = Vec::new();
        let mut said = match several {
            true if board.page == board.front => format!("This is page {} of {}, the one in front. ", board.page, board.pages),
            true => format!("This is page {} of {}. Page {} is the one in front. ", board.page, board.pages, board.front),
            false => String::new(),
        };
        match board.snapshots.iter().rev().find(|snapshot| snapshot.page == board.page) {
            Some(snapshot) => match images::kept(&self.images, card, snapshot.id) {
                Some((bytes, kind)) => {
                    let ago = (now() - snapshot.at).max(0);
                    let shown = if several { "this page" } else { "the whiteboard" };
                    said.push_str(&format!("The picture is {shown} as {} last sent it, {} ago.", who.call(), spoken_age(ago)));
                    if snapshot.rev < board.drawn {
                        said.push_str(" It has changed since: the list of pieces below is how it is now.");
                    }
                    content.push(json!({ "type": "image", "data": BASE64.encode(&bytes), "mimeType": kind.media_type() }));
                }
                None => said.push_str("The picture last sent is no longer on this machine."),
            },
            None if several => said.push_str("There is no picture of this page, only its pieces."),
            None => said.push_str(&format!("{} has not sent the whiteboard yet, so there is no picture of it: only its pieces.", who.title())),
        }
        // Such as when the person sent one page and started another before the agent looked.
        if let Some(last) = board.snapshots.last().filter(|last| last.page != board.page) {
            said.push_str(&format!(" {} last sent page {}.", who.title(), last.page));
        }
        said.push_str("\n\n");
        if board.pieces.iter().any(|piece| piece["kind"] == "picture") {
            said.push_str(&format!("A picture on it is too small to read here: call {LOOK} with picture, its number or its id below, to see it sharp with the marks drawn on it.\n\n"));
        }
        said.push_str(&describe(&board));
        content.insert(0, json!({ "type": "text", "text": said }));
        Ok(Answer { done: true, content })
    }

    /// One picture of the board, whichever page it is on, for its agent to read: the kept picture with the marks at it now.
    async fn whiteboard_picture(&self, card: Uuid, named: &Named) -> Result<Answer> {
        // A new board is made with the pictures shown so far first. Looking for one would make it empty.
        self.whiteboards.read(card, None, || self.shown_before(card))?;
        let board = self.whiteboards.holding_named(card, named)?;
        let place = board.pieces.iter().position(|piece| named.is(piece)).ok_or_else(|| anyhow!("There is no picture {named} on the whiteboard."))?;
        let picture = board.pieces[place].clone();
        let marks: Vec<Value> = board.pieces.iter().zip(marked(&board.pieces)).filter(|(_, at)| at.contains(&place)).map(|(piece, _)| piece.clone()).collect();
        let mut said = format!("Picture {}", picture_name(&picture));
        if let Some(caption) = picture["caption"].as_str() {
            said.push_str(&format!(", \"{}\"", caption.replace('\n', " / ")));
        }
        if board.pages > 1 {
            said.push_str(&format!(", on page {} of {}", board.page, board.pages));
        }
        said.push_str(", as it is on the whiteboard now, not as last sent.");
        let root = self.images.clone();
        let sent = tokio::task::spawn_blocking(move || {
            let image = picture["image"].as_str()?.parse::<Uuid>().ok()?;
            let (bytes, kind) = images::kept(&root, card, image)?;
            Some(opened(bytes, kind, &picture, &marks))
        })
        .await
        .map_err(|_| anyhow!("Picture {named} could not be opened."))?;
        let (bytes, kind, told) = sent.ok_or_else(|| anyhow!("Picture {named} is no longer on this machine."))?;
        said.push_str(&told);
        let image = json!({ "type": "image", "data": BASE64.encode(&bytes), "mimeType": kind.media_type() });
        Ok(Answer { done: true, content: vec![json!({ "type": "text", "text": said }), image] })
    }

    async fn whiteboard_edit(&self, card: Uuid, folder: &str, instruction: Uuid, arguments: &Value) -> Result<Answer> {
        let adds = arguments["add"].as_array().cloned().unwrap_or_default();
        let changes = arguments["change"].as_array().cloned().unwrap_or_default();
        let removes = arguments["remove"].as_array().cloned().unwrap_or_default();
        if adds.is_empty() && changes.is_empty() && removes.is_empty() {
            bail!("Say what to add, change or remove.");
        }
        let page = page_in(arguments)?;
        // Pictures are kept first, read from the project's folder as show_image reads them.
        let held = self.shows_only_its_folder(card);
        let mut pictures = Vec::new();
        for asked in adds.iter().filter(|asked| asked["kind"] == "picture" || asked["path"].is_string()) {
            let path = asked["path"].as_str().unwrap_or_default().to_string();
            let caption = self.vault.hide(asked["caption"].as_str().unwrap_or_default());
            let picture = images::read(Path::new(folder), &path, held)?;
            pictures.push((picture, caption));
        }
        let shown = self.keep_shown(card, pictures).await?;
        let root = self.images.clone();
        let mut numbers = Vec::new();
        let hide = |value: &Value| -> Value {
            let mut value = value.clone();
            for name in ["text", "caption", "svg"] {
                if let Some(text) = value[name].as_str() {
                    value[name] = json!(self.vault.hide(text));
                }
            }
            value
        };
        let (board, added) = self.whiteboards.change(card, page, By::Agent, || self.shown_before(card), |board| {
            let mut added = Vec::new();
            for one in &shown {
                numbers.push((one, place_picture(board, one.image, &one.caption, one.dimensions, false)?));
                added.push(format!("picture {}", board.numbered));
            }
            for asked in adds.iter().filter(|asked| asked["kind"] != "picture" && !asked["path"].is_string()) {
                let piece = agent_piece(board, &hide(asked))?;
                added.push(format!("{} ({})", piece["id"].as_str().unwrap_or_default(), piece["kind"].as_str().unwrap_or_default()));
                apply(board, &[json!({ "op": "put", "piece": piece })], By::Agent, |image| images::is_kept(&root, card, image))?;
            }
            for asked in &changes {
                let piece = agent_change(board, &hide(asked))?;
                apply(board, &[json!({ "op": "put", "piece": piece })], By::Agent, |image| images::is_kept(&root, card, image))?;
            }
            let removed: Vec<Value> = removes.iter().map(|id| json!({ "op": "remove", "id": id })).collect();
            apply(board, &removed, By::Agent, |image| images::is_kept(&root, card, image))?;
            Ok(added)
        })?;
        for (one, number) in numbers {
            self.tell_shown(instruction, card, one, number);
        }
        let mut said = String::from("Done.");
        if !added.is_empty() {
            said.push_str(&format!(" Added {}.", added.join(", ")));
        }
        if !changes.is_empty() {
            said.push_str(&format!(" Changed {}.", changes.len()));
        }
        if !removes.is_empty() {
            said.push_str(&format!(" Removed {}.", removes.len()));
        }
        said.push_str(&match board.pages {
            1 => format!(" The whiteboard has {} pieces.", board.pieces.len()),
            _ => format!(" Page {} has {} pieces.", board.page, board.pieces.len()),
        });
        Ok(Answer::text(true, said))
    }

    async fn whiteboard_choices(&self, card: Uuid, folder: &str, instruction: Uuid, arguments: &Value, who: &Who) -> Result<Answer> {
        let asked = arguments["pictures"].as_array().cloned().unwrap_or_default();
        if asked.len() < 2 || asked.len() > MAX_CHOICES {
            bail!("Give 2 to {MAX_CHOICES} pictures to choose from.");
        }
        let page = page_in(arguments)?;
        let held = self.shows_only_its_folder(card);
        let mut pictures = Vec::new();
        for one in &asked {
            let picture = images::read(Path::new(folder), one["path"].as_str().unwrap_or_default(), held)?;
            pictures.push((picture, self.vault.hide(one["caption"].as_str().unwrap_or_default())));
        }
        let shown = self.keep_shown(card, pictures).await?;
        let title = arguments["title"].as_str().map(|title| self.vault.hide(title)).filter(|title| !title.trim().is_empty());
        let (_, numbers) = self.whiteboards.change(card, page, By::Agent, || self.shown_before(card), |board| {
            // A row of its own, under everything, with its title over it.
            let top = extent(&board.pieces).map_or(0.0, |(_, top, _, height)| top + height + GAP * 1.5);
            let left = extent(&board.pieces).map_or(0.0, |(left, ..)| left);
            let mut row_top = top;
            if let Some(title) = &title {
                let (w, h) = text_box(title, TEXT_SIZE);
                board.pieces.push(json!({ "id": format!("a{}", &Uuid::new_v4().simple().to_string()[..10]), "kind": "text", "by": "agent", "text": title, "x": left, "y": top, "w": w, "h": h }));
                row_top = top + h + 18.0;
            }
            let mut numbers = Vec::new();
            for (index, one) in shown.iter().enumerate() {
                let (w, h) = picture_size(one.dimensions);
                board.numbered += 1;
                let mut piece = json!({
                    "id": format!("picture-{}", one.image), "kind": "picture", "by": "agent", "image": one.image, "number": board.numbered, "choice": true,
                    "x": left + index as f64 * (PICTURE_SIDE + GAP), "y": row_top, "w": w, "h": h,
                });
                if !one.caption.trim().is_empty() {
                    piece["caption"] = json!(one.caption.chars().take(MAX_CAPTION_CHARS).collect::<String>());
                }
                if board.pieces.len() >= MAX_PIECES {
                    bail!("The whiteboard is full.");
                }
                board.pieces.push(piece);
                numbers.push((one, board.numbered));
            }
            Ok(numbers)
        })?;
        for (one, number) in &numbers {
            self.tell_shown(instruction, card, one, *number);
        }
        let listed: Vec<String> = numbers.iter().map(|(_, number)| number.to_string()).collect();
        Ok(Answer::text(
            true,
            format!(
                "Put {} choices on the whiteboard as {}. Ask {} which one in your reply: their Pick reaches you as a message such as \"Picked {}: {}\".",
                numbers.len(),
                listed.join(", "),
                who.call(),
                numbers[0].1,
                numbers[0].0.caption
            ),
        ))
    }

    /// Keeps pictures an agent puts on its board with the conversation, as `show_image` does, with their size.
    async fn keep_shown(&self, card: Uuid, pictures: Vec<(Picture, String)>) -> Result<Vec<Shown>> {
        let root = self.images.clone();
        tokio::task::spawn_blocking(move || {
            pictures
                .into_iter()
                .map(|(picture, caption)| {
                    let image = images::keep(&root, card, &picture)?;
                    images::prepare(&root, card, image);
                    Ok(Shown { image, name: picture.name, caption, dimensions: images::dimensions(&root, card, image) })
                })
                .collect::<Result<Vec<_>>>()
        })
        .await
        .map_err(|_| anyhow!("The pictures could not be kept."))?
    }

    /// The conversation shows a picture put on the board as its number, as one shown with `show_image` is,
    /// and Files lists it by its file's name.
    fn tell_shown(&self, instruction: Uuid, card: Uuid, shown: &Shown, number: u32) {
        let Shown { image, name, caption, .. } = shown;
        self.emit(instruction, card, RunEventKind::Image { id: *image, name: name.clone(), caption: caption.clone(), number: Some(number), whiteboard: false, pasted: false, file: false });
    }
}

/// A picture an agent put on its board, kept with the conversation.
struct Shown {
    image: Uuid,
    /// Its file's name, as Files lists it.
    name: String,
    caption: String,
    dimensions: Option<(u32, u32)>,
}

/// A message as its agent gets it when the whiteboard went with it: a line saying so, before the App's note that
/// the person listens or spoke, which stays last, so the agent still answers aloud. `page` is the page that went,
/// when the board has several: by the time the agent looks, another may be in front.
pub(crate) fn with_board(text: &str, page: Option<u32>) -> String {
    let line = match page {
        Some(page) => format!("(Page {page} of the whiteboard went with this message: call {LOOK} with page {page} to see it.)"),
        None => format!("(The whiteboard went with this message: call {LOOK} to see it.)"),
    };
    before_the_note(text, &line)
}

/// A message with a line of the Bridge Service's own after the words, before the App's note that the person listens or
/// spoke.
pub(crate) fn before_the_note(text: &str, line: &str) -> String {
    let text = text.trim();
    let (words, note) = [unimatrix_protocol::LISTENING_NOTE, unimatrix_protocol::TRANSCRIBED_NOTE]
        .into_iter()
        .find_map(|note| text.strip_suffix(note).map(|words| (words.trim_end(), Some(note))))
        .unwrap_or((text, None));
    [words, line, note.unwrap_or_default()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n\n")
}

/// "a minute", "5 minutes", "2 hours": how long ago, roughly.
fn spoken_age(seconds: i64) -> String {
    match seconds {
        0..=59 => "moments".to_string(),
        60..=119 => "a minute".to_string(),
        120..=3599 => format!("{} minutes", seconds / 60),
        3600..=7199 => "an hour".to_string(),
        _ => format!("{} hours", seconds / 3600),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: Uuid) -> bool {
        false
    }

    fn ink(id: &str) -> Value {
        json!({ "id": id, "kind": "ink", "by": "you", "color": "#0a6de6", "size": 3, "points": [[0, 0], [10, 5.04], [20, 10]] })
    }

    #[test]
    fn an_app_puts_moves_and_removes_its_pieces_in_order() {
        let mut board = Board::default();
        apply(&mut board, &[json!({ "op": "put", "piece": ink("a") }), json!({ "op": "put", "piece": { "id": "t", "kind": "text", "text": "Hi", "x": 1, "y": 2, "w": 20, "h": 28 } })], By::You, none).unwrap();
        assert_eq!(board.pieces.len(), 2);
        assert_eq!(board.pieces[0]["points"][1], json!([10.0, 5.0]), "points are kept to a tenth");
        apply(&mut board, &[json!({ "op": "put", "piece": { "id": "t", "kind": "text", "text": "Hello", "x": 5, "y": 2, "w": 20, "h": 28 } }), json!({ "op": "remove", "id": "a" })], By::You, none).unwrap();
        assert_eq!(board.pieces.len(), 1);
        assert_eq!((board.pieces[0]["text"].as_str(), board.pieces[0]["x"].as_f64()), (Some("Hello"), Some(5.0)));
    }

    #[test]
    fn a_refused_change_changes_nothing_and_unknown_fields_are_dropped() {
        let whiteboards = Whiteboards::new(tempfile::tempdir().unwrap().keep());
        let card = Uuid::new_v4();
        whiteboards.change(card, None, By::You, Vec::new, |board| apply(board, &[json!({ "op": "put", "piece": { "id": "b", "kind": "box", "x": 0, "y": 0, "w": 9, "h": 9, "local": "x", "onclick": "y" } })], By::You, none)).unwrap();
        let bad = whiteboards.change(card, None, By::You, Vec::new, |board| apply(board, &[json!({ "op": "put", "piece": ink("c") }), json!({ "op": "put", "piece": { "id": "d", "kind": "script" } })], By::You, none));
        assert!(bad.is_err());
        let board = whiteboards.read(card, None, Vec::new).unwrap();
        assert_eq!(board.pieces.len(), 1, "the good op before a bad one is not kept either");
        assert_eq!(board.rev, 2);
        assert!(board.pieces[0].get("local").is_none() && board.pieces[0].get("onclick").is_none());
    }

    #[test]
    fn nobody_but_the_agent_draws_violet_or_in_svg_and_the_agent_leaves_the_persons_pieces_alone() {
        let mut board = Board::default();
        let mut piece = ink("a");
        piece["by"] = json!("agent");
        apply(&mut board, &[json!({ "op": "put", "piece": piece })], By::You, none).unwrap();
        assert_eq!(board.pieces[0]["by"], "you", "an App cannot say the agent drew it");
        assert!(apply(&mut board, &[json!({ "op": "put", "piece": { "id": "s", "kind": "svg", "svg": "<svg/>", "x": 0, "y": 0, "w": 9, "h": 9 } })], By::You, none).is_err());
        assert!(apply(&mut board, &[json!({ "op": "remove", "id": "a" })], By::Agent, none).is_err());
        assert!(apply(&mut board, &[json!({ "op": "put", "piece": ink("a") })], By::Agent, none).is_err());
        apply(&mut board, &[json!({ "op": "put", "piece": { "id": "s", "kind": "svg", "svg": "<svg/>", "x": 0, "y": 0, "w": 9, "h": 9 } })], By::Agent, none).unwrap();
        // The person may move the agent's drawing, which stays the agent's and keeps what it drew.
        apply(&mut board, &[json!({ "op": "put", "piece": { "id": "s", "kind": "svg", "svg": "<svg><script/></svg>", "x": 50, "y": 0, "w": 9, "h": 9 } })], By::You, none).unwrap();
        let svg = board.pieces.iter().find(|piece| piece["id"] == "s").unwrap();
        assert_eq!((svg["by"].as_str(), svg["svg"].as_str(), svg["x"].as_f64()), (Some("agent"), Some("<svg/>"), Some(50.0)));
    }

    #[test]
    fn a_picture_names_one_kept_with_its_conversation_and_keeps_its_number() {
        let kept = Uuid::new_v4();
        let mut board = Board::default();
        let other = json!({ "op": "put", "piece": { "id": "p", "kind": "picture", "image": Uuid::new_v4(), "x": 0, "y": 0, "w": 9, "h": 9 } });
        assert!(apply(&mut board, &[other], By::You, |image| image == kept).is_err());
        let number = place_picture(&mut board, kept, "Concept", Some((640, 400)), true).unwrap();
        assert_eq!((number, board.pieces[0]["w"].as_f64(), board.pieces[0]["h"].as_f64()), (1, Some(320.0), Some(200.0)));
        let moved = json!({ "op": "put", "piece": { "id": board.pieces[0]["id"], "kind": "picture", "image": Uuid::new_v4(), "number": 9, "x": 40, "y": 0, "w": 320, "h": 200, "caption": "Mine now" } });
        apply(&mut board, &[moved], By::You, |_| true).unwrap();
        let picture = &board.pieces[0];
        assert_eq!((picture["number"].as_u64(), picture["choice"].as_bool(), picture["image"].as_str()), (Some(1), Some(true), Some(kept.to_string().as_str())));
        // The next goes beside it, as the next number.
        let next = place_picture(&mut board, Uuid::new_v4(), "", None, false).unwrap();
        assert_eq!((next, board.pieces[1]["x"].as_f64(), board.pieces[1]["y"].as_f64()), (2, Some(40.0 + 320.0 + GAP), Some(0.0)));
    }

    #[test]
    fn pictures_shown_before_the_board_are_numbered_in_order() {
        let shown = [(Uuid::new_v4(), "First".to_string(), Some((960, 600))), (Uuid::new_v4(), String::new(), None)];
        let pieces = backfilled(&shown);
        assert_eq!(pieces.iter().map(|piece| piece["number"].as_u64().unwrap()).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(pieces[0]["caption"], "First");
        assert!(pieces[1].get("caption").is_none());
        let whiteboards = Whiteboards::new(tempfile::tempdir().unwrap().keep());
        let card = Uuid::new_v4();
        let board = whiteboards.read(card, None, || pieces.clone()).unwrap();
        assert_eq!((board.numbered, board.rev), (2, 1));
        // Made once: the second read does not make it again.
        assert_eq!(whiteboards.read(card, None, || panic!("made twice")).unwrap(), board);
    }

    #[test]
    fn an_agent_writes_under_and_points_from_one_piece_to_another() {
        let mut board = Board::default();
        apply(&mut board, &[json!({ "op": "put", "piece": { "id": "b", "kind": "box", "x": 0, "y": 0, "w": 100, "h": 50 } })], By::You, none).unwrap();
        let note = agent_piece(&board, &json!({ "kind": "text", "text": "Make this bigger", "under": "b" })).unwrap();
        assert_eq!((note["x"].as_f64(), note["y"].as_f64()), (Some(0.0), Some(66.0)));
        apply(&mut board, &[json!({ "op": "put", "piece": note.clone() })], By::Agent, none).unwrap();
        let arrow = agent_piece(&board, &json!({ "kind": "arrow", "from": [300, 25], "to": "b" })).unwrap();
        let end = &arrow["points"][1];
        assert!(end[0].as_f64().unwrap() > 100.0 && end[0].as_f64().unwrap() < 115.0, "it stops at the box's edge: {arrow}");
        assert!(agent_piece(&board, &json!({ "kind": "arrow", "from": [0, 0], "to": "nothing" })).is_err());
        assert!(describe(&board).contains("\"Make this bigger\""));
    }

    /// What the App sends, in the shapes `app/ui/whiteboard.js` makes them: a stroke, a box dragged up and to the left
    /// and set right, words, an arrow, the agent's picture moved and recoloured, then erased and put back by undo.
    #[test]
    fn what_the_app_sends_is_kept_as_drawn_and_undo_brings_back_the_agents_picture() {
        let picture = Uuid::new_v4();
        let mut board = Board::default();
        place_picture(&mut board, picture, "Concept", Some((640, 400)), true).unwrap();
        let shown = board.pieces[0].clone();
        let ops = json!([
            { "op": "put", "piece": { "id": "2f1c9a4e-0d6b-4c55-9a1e-6b0f2d7c8e31", "kind": "ink", "by": "you", "color": "#1d1d1f", "size": 3, "points": [[12.5, 40], [13.1, 41.7], [20, 52.3]] } },
            { "op": "put", "piece": { "id": "b0x", "kind": "box", "by": "you", "color": "#0a6de6", "size": 3, "x": 100, "y": 80, "w": 240, "h": 144 } },
            { "op": "put", "piece": { "id": "t3xt", "kind": "text", "by": "you", "color": "#e0352b", "size": 22, "text": "Delivery date here\nand here", "x": 110, "y": 240, "w": 196.6, "h": 57.2 } },
            { "op": "put", "piece": { "id": "arr0w", "kind": "arrow", "by": "you", "color": "#1b9a4b", "size": 3, "points": [[400, 300], [340, 230]] } },
            { "op": "put", "piece": { "local": "local:1", "onclick": "x", "id": "b0x", "kind": "box", "by": "you", "color": "#0a6de6", "size": 3, "x": 90, "y": 70, "w": 240, "h": 144 } },
        ]);
        apply(&mut board, ops.as_array().unwrap(), By::You, |_| false).unwrap();
        assert_eq!(board.pieces.len(), 5);
        assert_eq!(board.pieces.iter().find(|piece| piece["id"] == "b0x").unwrap()["x"], 90.0);
        assert!(board.pieces.iter().all(|piece| piece.get("local").is_none() && piece.get("onclick").is_none()));
        // The agent's picture moved and recoloured by the person: still the agent's, with its number and choice.
        let mut moved = shown.clone();
        moved["x"] = json!(500);
        moved["color"] = json!("#e0352b");
        moved["by"] = json!("you");
        apply(&mut board, &[json!({ "op": "put", "piece": moved })], By::You, |_| true).unwrap();
        // Erased, then put back as the App held it before: the same piece again.
        apply(&mut board, &[json!({ "op": "remove", "id": shown["id"] })], By::You, |_| true).unwrap();
        assert_eq!(board.pieces.len(), 4);
        let mut held = shown.clone();
        held["x"] = json!(500);
        apply(&mut board, &[json!({ "op": "put", "piece": held })], By::You, |_| true).unwrap();
        let back = board.pieces.iter().find(|piece| piece["id"] == shown["id"]).unwrap();
        assert_eq!((back["by"].as_str(), back["number"].as_u64(), back["choice"].as_bool(), back["x"].as_f64()), (Some("agent"), Some(1), Some(true), Some(500.0)));
        assert!(board.removed.is_empty());
        // An agent's SVG drawing erased and put back is the agent's again, and the agent's own still.
        let mut svg = json!({ "id": "s", "kind": "svg", "svg": "<svg/>", "x": 0, "y": 0, "w": 9, "h": 9 });
        apply(&mut board, &[json!({ "op": "put", "piece": svg.clone() })], By::Agent, none).unwrap();
        apply(&mut board, &[json!({ "op": "remove", "id": "s" })], By::You, none).unwrap();
        svg["by"] = json!("agent");
        apply(&mut board, &[json!({ "op": "put", "piece": svg })], By::You, none).unwrap();
        assert_eq!(board.pieces.iter().find(|piece| piece["id"] == "s").unwrap()["by"], "agent");
    }

    #[test]
    fn the_line_about_a_board_sent_goes_before_the_note_that_the_person_listens() {
        use unimatrix_protocol::{is_listening, LISTENING_NOTE, TRANSCRIBED_NOTE};
        let line = "(The whiteboard went with this message: call whiteboard_look to see it.)";
        assert_eq!(with_board("Make it bigger", None), format!("Make it bigger\n\n{line}"));
        for note in [LISTENING_NOTE, TRANSCRIBED_NOTE] {
            let sent = with_board(&format!("Make it bigger\n\n{note}"), None);
            assert_eq!(sent, format!("Make it bigger\n\n{line}\n\n{note}"));
            let told = Who::named(Some("Robin")).said(&sent);
            assert!(is_listening(&told), "{told}");
            assert!(told.starts_with("Robin said: Make it bigger\n\n(The whiteboard went"), "{told}");
        }
        // With several pages the line names the one that went, since another may be in front by the time it is read.
        let line = "(Page 2 of the whiteboard went with this message: call whiteboard_look with page 2 to see it.)";
        assert_eq!(with_board(&format!("Make it bigger\n\n{LISTENING_NOTE}"), Some(2)), format!("Make it bigger\n\n{line}\n\n{LISTENING_NOTE}"));
    }

    #[test]
    fn snapshots_are_found_by_hash_and_only_the_last_are_kept() {
        let whiteboards = Whiteboards::new(tempfile::tempdir().unwrap().keep());
        let card = Uuid::new_v4();
        for index in 0..KEPT_SNAPSHOTS + 3 {
            whiteboards
                .change(card, None, By::You, Vec::new, |board| {
                    board.snapshots.push(Snapshot { id: Uuid::new_v4(), sha256: format!("{index:064x}"), rev: board.rev, at: 0, page: board.page });
                    let extra = board.snapshots.len().saturating_sub(KEPT_SNAPSHOTS);
                    board.snapshots.drain(..extra);
                    Ok(())
                })
                .unwrap();
        }
        assert!(whiteboards.snapshot(card, &format!("{:064x}", 0)).is_none());
        let last = format!("{:064X}", KEPT_SNAPSHOTS + 2);
        assert!(whiteboards.snapshot(card, &last).is_some());
        assert!(whiteboards.snapshot(Uuid::new_v4(), &format!("{:064x}", 5)).is_none());
        // One of an earlier page is found still, and which page it shows is told only once there are several.
        assert_eq!(whiteboards.page_sent(card, &last), None);
        put(&whiteboards, card, None, By::You, &[ink("a")]);
        whiteboards.new_page(card, Vec::new).unwrap();
        assert_eq!(whiteboards.snapshot(card, &last).map(|snapshot| snapshot.page), Some(1));
        assert_eq!(whiteboards.page_sent(card, &last), Some(1));
    }

    /// Puts pieces on a page, as an App or an agent does.
    fn put(whiteboards: &Whiteboards, card: Uuid, page: Option<u32>, by: By, pieces: &[Value]) -> Board {
        let ops: Vec<Value> = pieces.iter().map(|piece| json!({ "op": "put", "piece": piece })).collect();
        whiteboards.change(card, page, by, Vec::new, |board| apply(board, &ops, by, none)).unwrap().0
    }

    /// Shows a picture on the page in front, as an agent does, and gives its number.
    fn show(whiteboards: &Whiteboards, card: Uuid) -> u32 {
        whiteboards.change(card, None, By::Agent, Vec::new, |board| place_picture(board, Uuid::new_v4(), "", Some((640, 400)), false)).unwrap().1
    }

    /// Where a page is among the board's, as `(page, pages, front)`.
    fn place(board: &Board) -> (u32, u32, u32) {
        (board.page, board.pages, board.front)
    }

    #[test]
    fn a_board_from_before_there_were_pages_is_page_1_of_1_with_everything_kept() {
        let root = tempfile::tempdir().unwrap().keep();
        let card = Uuid::new_v4();
        let old = r##"{"rev":7,"pieces":[
            {"id":"s1","kind":"ink","by":"you","color":"#0a6de6","size":3.0,"points":[[0.0,0.0],[10.0,5.0]]},
            {"id":"picture-5f0c2b7e-52f1-4c3e-9d4b-0f6a1c2d3e4f","kind":"picture","by":"agent","image":"5f0c2b7e-52f1-4c3e-9d4b-0f6a1c2d3e4f","number":4,"caption":"The cart","x":0.0,"y":60.0,"w":320.0,"h":200.0}
            ],"numbered":4,
            "snapshots":[{"id":"0b8f6f0e-7c0a-4a43-8a55-3c5f7a9b1d2e","sha256":"abababababababababababababababababababababababababababababababab","rev":6,"at":1765900000}],
            "removed":[{"id":"a1","kind":"text","by":"agent","text":"Bigger","x":0.0,"y":0.0,"w":80.0,"h":28.6}]}"##;
        std::fs::write(root.join(format!("{card}.json")), old).unwrap();
        let whiteboards = Whiteboards::new(root);
        let board = whiteboards.read(card, None, || panic!("made anew")).unwrap();
        assert_eq!((place(&board), board.rev, board.numbered, board.drawn), ((1, 1, 1), 7, 4, 0));
        assert_eq!((board.pieces.len(), board.removed.len(), board.snapshots.len(), board.snapshots[0].page), (2, 1, 1, 1));
        // And so it stays once it is written again, as a file that says which page it holds.
        let (changed, ()) = whiteboards.change(card, None, By::You, || panic!("made anew"), |board| apply(board, &[json!({ "op": "put", "piece": ink("s2") })], By::You, none)).unwrap();
        let again = whiteboards.read(card, Some(1), || panic!("made anew")).unwrap();
        assert_eq!(again, changed);
        assert_eq!((place(&again), again.rev, again.numbered, again.drawn), ((1, 1, 1), 8, 4, 8));
        assert_eq!((again.pieces.len(), &again.pieces[..2], &again.removed, &again.snapshots), (3, &board.pieces[..], &board.removed, &board.snapshots));
    }

    #[test]
    fn a_new_page_is_blank_numbers_run_on_and_the_earlier_page_is_whole_when_the_store_is_opened_again() {
        let root = tempfile::tempdir().unwrap().keep();
        let card = Uuid::new_v4();
        let whiteboards = Whiteboards::new(root.clone());
        put(&whiteboards, card, None, By::You, &[ink("a")]);
        assert_eq!(show(&whiteboards, card), 1);
        let first = whiteboards.read(card, None, Vec::new).unwrap();
        let new = whiteboards.new_page(card, Vec::new).unwrap();
        assert_eq!((place(&new), new.pieces.len(), new.numbered), ((2, 2, 2), 0, 1));
        assert!(new.rev > first.rev, "an App that asks with the revision before is told");
        // A blank last page is used, not followed by another.
        assert_eq!(place(&whiteboards.new_page(card, Vec::new).unwrap()), (2, 2, 2));
        assert_eq!(show(&whiteboards, card), 2, "no number is given twice");
        let second = whiteboards.read(card, None, Vec::new).unwrap();

        let opened = Whiteboards::new(root.clone());
        let earlier = opened.read(card, Some(1), Vec::new).unwrap();
        assert_eq!((place(&earlier), &earlier.pieces, earlier.drawn), ((1, 2, 2), &first.pieces, first.drawn));
        assert_eq!(opened.read(card, None, Vec::new).unwrap(), second);
        // The page a picture is on, and the one in front for a picture on none.
        assert_eq!(opened.holding(card, 1).unwrap().page, 1);
        assert_eq!(opened.holding(card, 2).unwrap().page, 2);
        assert_eq!(opened.holding(card, 9).unwrap(), second);
        // New from an earlier page brings a blank last one to the front, wherever the front was.
        assert_eq!(place(&opened.new_page(card, Vec::new).unwrap()), (3, 3, 3));
        assert_eq!(place(&put(&opened, card, Some(1), By::You, &[ink("b")])), (1, 3, 1));
        assert_eq!(place(&opened.new_page(card, Vec::new).unwrap()), (3, 3, 3));
        assert_eq!(opened.read(card, Some(1), Vec::new).unwrap().pieces.len(), 3);
        assert_eq!(opened.read(card, Some(2), Vec::new).unwrap().pieces, second.pieces);

        // A page put by that cannot be read is an error, never a blank page, and no other page minds.
        std::fs::write(root.join(format!("{card}.1.json")), "{").unwrap();
        assert_eq!(opened.read(card, Some(1), Vec::new).unwrap_err().to_string(), "Page 1 of the whiteboard could not be read.");
        assert!(opened.change(card, Some(1), By::You, Vec::new, |_| Ok(())).is_err());
        assert_eq!(opened.holding(card, 2).unwrap().page, 2, "a picture on another page is found still");
        // What is put by for the page in front is never read: the board's own file wins.
        std::fs::write(root.join(format!("{card}.3.json")), "{").unwrap();
        assert_eq!(place(&opened.read(card, Some(3), Vec::new).unwrap()), (3, 3, 3));
    }

    #[test]
    fn only_a_person_brings_a_page_to_the_front_and_a_page_that_does_not_exist_changes_nothing() {
        let whiteboards = Whiteboards::new(tempfile::tempdir().unwrap().keep());
        let card = Uuid::new_v4();
        put(&whiteboards, card, None, By::You, &[ink("a")]);
        whiteboards.new_page(card, Vec::new).unwrap();
        put(&whiteboards, card, None, By::You, &[ink("b")]);
        // The agent draws on page 1 and shows a picture there, and page 2 stays in front.
        let note = json!({ "id": "n", "kind": "text", "text": "Bigger", "x": 0, "y": 40, "w": 80, "h": 28 });
        assert_eq!(place(&put(&whiteboards, card, Some(1), By::Agent, &[note])), (1, 2, 2));
        let (drawn, number) = whiteboards.change(card, Some(1), By::Agent, Vec::new, |board| place_picture(board, Uuid::new_v4(), "", None, false)).unwrap();
        assert_eq!((place(&drawn), number, drawn.drawn), ((1, 2, 2), 1, drawn.rev));
        let front = whiteboards.read(card, None, Vec::new).unwrap();
        assert_eq!((front.page, front.pieces.len(), front.numbered, front.rev), (2, 1, 1, drawn.rev), "its revision and the last number are the whole board's");
        assert!(front.drawn < front.rev, "its own pieces did not change");
        assert_eq!(whiteboards.read(card, Some(1), Vec::new).unwrap(), drawn);
        // Pages that do not exist.
        for page in [0, 3] {
            let bad = whiteboards.change(card, Some(page), By::You, Vec::new, |board| apply(board, &[json!({ "op": "put", "piece": ink("c") })], By::You, none));
            assert_eq!(bad.unwrap_err().to_string(), format!("The whiteboard has no page {page}."));
            assert!(whiteboards.read(card, Some(page), Vec::new).is_err());
        }
        // A refused change to an earlier page leaves it, and the front, as they were.
        assert!(whiteboards.change(card, Some(1), By::You, Vec::new, |board| apply(board, &[json!({ "op": "remove", "id": "a" }), json!({ "op": "erase" })], By::You, none)).is_err());
        assert_eq!(whiteboards.read(card, None, Vec::new).unwrap(), front);
        assert_eq!(whiteboards.read(card, Some(1), Vec::new).unwrap(), drawn);
        // The person draws there: it comes to the front, with the other put by whole.
        let turned = put(&whiteboards, card, Some(1), By::You, &[ink("c")]);
        assert_eq!((place(&turned), turned.pieces.len()), ((1, 2, 1), 4));
        assert_eq!(whiteboards.read(card, None, Vec::new).unwrap(), turned);
        let second = whiteboards.read(card, Some(2), Vec::new).unwrap();
        assert_eq!((place(&second), &second.pieces, second.drawn), ((2, 2, 1), &front.pieces, front.drawn));
    }

    #[test]
    fn a_board_has_so_many_pages_and_no_more() {
        let whiteboards = Whiteboards::new(tempfile::tempdir().unwrap().keep());
        let card = Uuid::new_v4();
        for page in 1..MAX_PAGES {
            put(&whiteboards, card, None, By::You, &[ink("a")]);
            assert_eq!(whiteboards.new_page(card, Vec::new).unwrap().page, page + 1);
        }
        put(&whiteboards, card, None, By::You, &[ink("a")]);
        assert!(whiteboards.new_page(card, Vec::new).unwrap_err().to_string().starts_with("The whiteboard has 200 pages"));
        assert_eq!(place(&whiteboards.read(card, None, Vec::new).unwrap()), (MAX_PAGES, MAX_PAGES, MAX_PAGES));
    }

    /// Clear, as the App sends it: every piece taken off, the topmost first, in as many changes as a page this full
    /// needs, and Undo, which puts them back the other way around.
    #[test]
    fn a_page_of_600_pieces_cleared_and_undone_is_the_page_it_was() {
        let whiteboards = Whiteboards::new(tempfile::tempdir().unwrap().keep());
        let card = Uuid::new_v4();
        let strokes: Vec<Value> = (0..598).map(|index| ink(&format!("s{index}"))).collect();
        put(&whiteboards, card, None, By::You, &strokes[..300]);
        show(&whiteboards, card);
        put(&whiteboards, card, None, By::Agent, &[json!({ "id": "d", "kind": "svg", "svg": "<svg/>", "x": 0, "y": 400, "w": 90, "h": 90 })]);
        let before = put(&whiteboards, card, None, By::You, &strokes[300..]);
        assert_eq!(before.pieces.len(), 600);
        let change = |ops: Vec<Value>| {
            for some in ops.chunks(MAX_OPS) {
                whiteboards.change(card, None, By::You, Vec::new, |board| apply(board, some, By::You, none)).unwrap();
            }
            whiteboards.read(card, None, Vec::new).unwrap()
        };
        let cleared = change(before.pieces.iter().rev().map(|piece| json!({ "op": "remove", "id": piece["id"] })).collect());
        assert_eq!((cleared.pieces.len(), cleared.removed.len()), (0, 600));
        let undone = change(before.pieces.iter().map(|piece| json!({ "op": "put", "piece": piece })).collect());
        assert_eq!(undone.pieces, before.pieces, "in the same order, each whose it was, with its number");
        assert!(undone.removed.is_empty());
        assert_eq!(show(&whiteboards, card), 2);
    }

    #[test]
    fn what_was_taken_off_never_makes_a_page_full() {
        let whiteboards = Whiteboards::new(tempfile::tempdir().unwrap().keep());
        let card = Uuid::new_v4();
        let drawing = |id: usize| json!({ "id": format!("d{id}"), "kind": "svg", "svg": format!("<svg>{}</svg>", "x".repeat(250 * 1024)), "x": 0, "y": 0, "w": 9, "h": 9 });
        put(&whiteboards, card, None, By::Agent, &(0..20).map(drawing).collect::<Vec<_>>());
        let clear: Vec<Value> = (0..20).rev().map(|id| json!({ "op": "remove", "id": format!("d{id}") })).collect();
        let (cleared, ()) = whiteboards.change(card, None, By::You, Vec::new, |board| apply(board, &clear, By::You, none)).unwrap();
        assert_eq!((cleared.pieces.len(), cleared.removed.len()), (0, 20));
        // Near 5 MB was taken off. As much again goes on, and what was taken off longest ago makes room for it.
        let full = put(&whiteboards, card, None, By::Agent, &(20..40).map(drawing).collect::<Vec<_>>());
        assert_eq!(full.pieces.len(), 20);
        assert!(!full.removed.is_empty() && full.removed.len() < 20, "{}", full.removed.len());
        assert_eq!(full.removed.last().unwrap()["id"], "d0", "the last taken off is kept longest");
        // Full is full of what is on it.
        let more: Vec<Value> = (40..50).map(|id| json!({ "op": "put", "piece": drawing(id) })).collect();
        let refused = whiteboards.change(card, None, By::Agent, Vec::new, |board| apply(board, &more, By::Agent, none)).unwrap_err();
        assert_eq!(refused.to_string(), "The whiteboard is full. Take something off it first.");
        assert_eq!(whiteboards.read(card, None, Vec::new).unwrap(), full);
        // Another page has its own room.
        whiteboards.new_page(card, Vec::new).unwrap();
        assert_eq!(whiteboards.change(card, None, By::Agent, Vec::new, |board| apply(board, &more, By::Agent, none)).unwrap().0.pieces.len(), 10);
    }

    #[test]
    fn every_tool_takes_a_page_and_still_says_whose_whiteboard_it_is() {
        let robin = Who::named(Some("Robin"));
        for terminal in [false, true] {
            let tools = tools(&robin, terminal);
            assert_eq!(tools.len(), 3);
            for tool in tools {
                let (schema, described) = (&tool["inputSchema"], tool["description"].as_str().unwrap());
                assert_eq!((schema["properties"]["page"]["type"].as_str(), schema["additionalProperties"].as_bool()), (Some("integer"), Some(false)), "{tool}");
                let whose = if terminal { "the whiteboard of this session's conversation in UniMatrix" } else { "this conversation's whiteboard" };
                assert!(described.contains(whose), "{described}");
            }
        }
        assert_eq!(page_in(&json!({})).unwrap(), None);
        assert_eq!(page_in(&json!({ "page": 2 })).unwrap(), Some(2));
        assert_eq!(page_in(&json!({ "page": 2.0 })).unwrap(), Some(2), "as some agents write a whole number");
        assert!([json!("2"), json!(1.5), json!(-1)].iter().all(|page| page_in(&json!({ "page": page })).is_err()));
    }

    /// Two pictures side by side, the second pasted by the person, so without a number: what is drawn around, at or under
    /// each is a mark at that one, and what lies under a picture is at none.
    #[test]
    fn a_mark_is_at_the_picture_it_touches_and_a_picture_after_250_strokes_is_listed_still() {
        let picture = |id: &str, x: u32| json!({ "id": id, "kind": "picture", "by": "you", "image": Uuid::new_v4(), "x": x, "y": 0, "w": 320, "h": 200 });
        let mut first = picture("p1", 0);
        first["number"] = json!(1);
        let mut board = Board {
            pieces: vec![
                json!({ "id": "under", "kind": "box", "by": "you", "x": 10, "y": 10, "w": 50, "h": 50 }),
                first,
                picture("p2", 360),
                json!({ "id": "circle", "kind": "ink", "by": "you", "points": [[160, -10], [330, 100], [160, 210], [-10, 100], [160, -10]] }),
                json!({ "id": "points", "kind": "arrow", "by": "agent", "points": [[520, 500], [520, 205]] }),
                json!({ "id": "words", "kind": "text", "by": "you", "text": "Bolder", "x": 0, "y": 210, "w": 74, "h": 28 }),
            ],
            ..Board::default()
        };
        let at: Vec<Vec<usize>> = vec![vec![], vec![], vec![], vec![1], vec![2], vec![1]];
        assert_eq!(marked(&board.pieces), at);
        // One made larger reaches further, a sixteenth of its long side without its caption: here 100.
        let large = json!({ "id": "large", "kind": "picture", "by": "you", "image": Uuid::new_v4(), "caption": "Larger", "x": 2000, "y": 0, "w": 1600, "h": 1600 });
        let beside = |x: u32| json!({ "id": "beside", "kind": "box", "by": "you", "x": x, "y": 500, "w": 50, "h": 50 });
        let at: Vec<Vec<usize>> = vec![vec![], vec![0], vec![]];
        assert_eq!(marked(&[large, beside(1850), beside(1849)]), at);
        let said = describe(&board);
        let lines: Vec<&str> = said.lines().skip(1).collect();
        assert_eq!(
            lines,
            [
                "- under box (theirs) at x 10, y 10, 50 by 50",
                "- p1 picture (theirs) at x 0, y 0, 320 by 200, picture 1",
                "- p2 picture (theirs) at x 360, y 0, 320 by 200",
                "- circle ink (theirs) at x -10, y -10, 340 by 220, at picture 1",
                "- points arrow (yours) at x 520, y 205, 0 by 295 from 520,500 to 520,205, at p2",
                "- words text (theirs) at x 0, y 210, 74 by 28, at picture 1: \"Bolder\"",
            ]
        );

        // Every picture is listed, and of the rest the last 200, in the board's order.
        board.pieces.extend((0..250).map(|index| ink(&format!("s{index}"))));
        board.pieces.push(picture("late", 720));
        let said = describe(&board);
        let ids: Vec<&str> = said.lines().filter_map(|line| line.strip_prefix("- ")?.split(' ').next()).collect();
        assert_eq!((ids.len(), &ids[..3], &ids[201..]), (203, &["p1", "p2", "s50"][..], &["s249", "late"][..]));
        assert!(said.ends_with("\n…and 54 more, drawn earlier."), "{said}");
    }

    #[test]
    fn pictures_shown_one_after_another_go_in_rows_of_four() {
        let mut board = Board::default();
        for _ in 0..9 {
            place_picture(&mut board, Uuid::new_v4(), "Shown", Some((640, 400)), false).unwrap();
        }
        let at = |board: &Board, index: usize| (board.pieces[index]["x"].as_f64().unwrap(), board.pieces[index]["y"].as_f64().unwrap());
        let (right, down) = (PICTURE_SIDE + GAP, PICTURE_SIDE + GAP + CAPTION);
        for index in 0..9 {
            assert_eq!(at(&board, index), ((index % 4) as f64 * right, (index / 4) as f64 * down), "picture {}", index + 1);
        }
        // Under something else a row starts where that starts, and its second row at the same edge.
        let mut board = Board::default();
        apply(&mut board, &[json!({ "op": "put", "piece": { "id": "b", "kind": "box", "x": 100, "y": 0, "w": 90, "h": 40 } })], By::You, none).unwrap();
        for _ in 0..5 {
            place_picture(&mut board, Uuid::new_v4(), "", Some((640, 400)), false).unwrap();
        }
        assert_eq!((at(&board, 1), at(&board, 5)), ((100.0, 100.0), (100.0, 100.0 + down)));
    }

    /// Whichever of four pictures a person made three times as large, as the App sends it, the next ones shown lie clear of
    /// every other piece.
    #[test]
    fn a_picture_shown_after_one_was_enlarged_touches_no_other_piece() {
        for enlarged in 0..4 {
            for shown in enlarged + 1..=4 {
                let mut board = Board::default();
                for _ in 0..shown {
                    place_picture(&mut board, Uuid::new_v4(), "Shown", Some((640, 400)), false).unwrap();
                }
                let mut piece = board.pieces[enlarged].clone();
                piece["w"] = json!(960);
                piece["h"] = json!(600);
                apply(&mut board, &[json!({ "op": "put", "piece": piece })], By::You, |_| true).unwrap();
                for _ in 0..6 {
                    let number = place_picture(&mut board, Uuid::new_v4(), "Shown", Some((640, 400)), false).unwrap();
                    let (next, others) = board.pieces.split_last().unwrap();
                    assert!(others.iter().all(|other| !touch(bounds(next), bounds(other))), "picture {number}, after picture {} of {shown} was enlarged: {next}", enlarged + 1);
                }
            }
        }
    }
}
