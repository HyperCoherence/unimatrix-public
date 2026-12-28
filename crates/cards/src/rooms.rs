//! Rooms, as one machine keeps them: the latest record of each room it is in, every post it has
//! taken in, who asked whom and how each ask stands, what it still has to hand to other machines,
//! and how far each of its agents has read.
//!
//! The rules of asking are here too, as plain functions over what is kept ([`may_ask`],
//! [`refuses`], [`turn_end`]), so the engine only applies them. Nothing in here checks a signature:
//! the engine does that before it hands anything over.

use super::*;
use unimatrix_protocol::{
    picture_id,
    rooms::{Ending, MemberId, Post, PostKind, PostSigner, SignedPost, SignedRoom},
};

pub(crate) fn create_tables(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS rooms (
             id TEXT PRIMARY KEY, version INTEGER NOT NULL, name TEXT NOT NULL, closed INTEGER NOT NULL DEFAULT 0,
             record TEXT NOT NULL, member INTEGER NOT NULL DEFAULT 1, updated_at INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS room_posts (
             id TEXT PRIMARY KEY, room_id TEXT NOT NULL, kind TEXT NOT NULL, author TEXT NOT NULL,
             to_list TEXT NOT NULL, text TEXT NOT NULL, transcribed INTEGER NOT NULL DEFAULT 0,
             chain TEXT NOT NULL DEFAULT '[]', answers TEXT NOT NULL DEFAULT '[]', ending TEXT,
             signer TEXT NOT NULL, signed TEXT NOT NULL, at INTEGER NOT NULL, received_at INTEGER NOT NULL,
             origin TEXT NOT NULL DEFAULT '');
         CREATE INDEX IF NOT EXISTS room_posts_by_room ON room_posts (room_id);
         -- One row per member a post asks: open until an answer or an ending from that member closes it.
         -- `delivered` once the asked agent has been given it, `reported` once the asker has been told how it ended.
         CREATE TABLE IF NOT EXISTS room_asks (
             post_id TEXT NOT NULL, asked TEXT NOT NULL, room_id TEXT NOT NULL, asker TEXT NOT NULL,
             chain TEXT NOT NULL, state TEXT NOT NULL DEFAULT 'open', delivered INTEGER NOT NULL DEFAULT 0,
             reported INTEGER NOT NULL DEFAULT 0, ended_by TEXT, created_at INTEGER NOT NULL, ended_at INTEGER,
             PRIMARY KEY (post_id, asked));
         CREATE INDEX IF NOT EXISTS room_asks_by_room ON room_asks (room_id, state);
         -- The conversation outside any room that asked, for an ask its agent made with its ask tool there: the
         -- answer goes back to that conversation, not to the asker's conversation in the room.
         CREATE TABLE IF NOT EXISTS room_ask_cards (post_id TEXT PRIMARY KEY, card_id TEXT NOT NULL);
         -- What this machine still has to hand another: a post's id, or a record as room@version.
         CREATE TABLE IF NOT EXISTS room_outbox (
             item TEXT NOT NULL, machine_id TEXT NOT NULL, room_id TEXT NOT NULL, created_at INTEGER NOT NULL,
             tried_at INTEGER, hub_at INTEGER, way TEXT, problem TEXT, PRIMARY KEY (item, machine_id));
         -- How far each agent here has read a room: the last post it was given, by its rowid.
         CREATE TABLE IF NOT EXISTS room_seen (
             room_id TEXT NOT NULL, member TEXT NOT NULL, seen INTEGER NOT NULL, PRIMARY KEY (room_id, member));
         -- Why this machine could not reach another of a room's machines, in a few words.
         CREATE TABLE IF NOT EXISTS room_reach (
             room_id TEXT NOT NULL, machine_id TEXT NOT NULL, problem TEXT NOT NULL, at INTEGER NOT NULL,
             PRIMARY KEY (room_id, machine_id));",
    )?;
    // The room a conversation belongs to: one per agent per room, which every ask carries on.
    add_column(db, "cards", "room_id", "TEXT")?;
    // Who wrote a post shown in a conversation.
    add_column(db, "messages", "author", "TEXT")?;
    // The open conversation an ask outside rooms targets, if any: the question goes there rather than a room card.
    add_column(db, "room_ask_cards", "asked_card", "TEXT")?;
    // The newest ask there was when the asked agent was given one, by its rowid: whatever it asked since comes after that.
    if !has_column(db, "room_asks", "given_after")? {
        // Before this was kept, answers were dropped: an ask outside rooms that was given and is still open has none coming,
        // and the next final text of the agent asked, whatever it is about, would go out as its answer. It is let go, and
        // nobody is told. The column comes last, so an update cut short in between does this again.
        db.execute(
            "UPDATE room_asks SET state = 'failed', ended_at = ?1, reported = 1
             WHERE state = 'open' AND delivered = 1 AND post_id IN (SELECT post_id FROM room_ask_cards)",
            [now()],
        )?;
        add_column(db, "room_asks", "given_after", "INTEGER")?;
    }
    db.execute("CREATE INDEX IF NOT EXISTS room_ask_cards_by_asked ON room_ask_cards (asked_card)", [])?;
    Ok(())
}

/// How an ask stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AskState {
    Open,
    Answered,
    Failed,
    Stopped,
    Refused,
}

impl AskState {
    pub fn as_str(self) -> &'static str {
        match self {
            AskState::Open => "open",
            AskState::Answered => "answered",
            AskState::Failed => "failed",
            AskState::Stopped => "stopped",
            AskState::Refused => "refused",
        }
    }

    fn parse(text: &str) -> Self {
        match text {
            "answered" => AskState::Answered,
            "failed" => AskState::Failed,
            "stopped" => AskState::Stopped,
            "refused" => AskState::Refused,
            _ => AskState::Open,
        }
    }

    pub fn of(ending: Ending) -> Self {
        match ending {
            Ending::Failed => AskState::Failed,
            Ending::Stopped => AskState::Stopped,
            Ending::Refused => AskState::Refused,
        }
    }
}

/// One member asked by one post.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomAsk {
    /// Its place among all asks this machine keeps, in the order they were made.
    pub rowid: i64,
    pub post_id: Uuid,
    pub room_id: Uuid,
    pub asker: MemberId,
    pub asked: MemberId,
    /// Who asked whom, from the user's post to the asker.
    pub chain: Vec<MemberId>,
    pub state: AskState,
    pub delivered: bool,
    pub reported: bool,
    pub created_at: i64,
    /// The newest ask there was when the asked agent was last given it, by its `rowid`. None on one it was never given, or
    /// was given before this was kept.
    pub given_after: Option<i64>,
    pub ended_at: Option<i64>,
    pub ended_by: Option<Uuid>,
    /// The conversation outside any room that asked, if one did: its answer goes back there. Such an ask
    /// is no business of the asker's own conversation in the room.
    pub asker_card: Option<Uuid>,
    /// The open conversation outside any room that was asked directly, if one was: the question goes there
    /// rather than to a hidden room conversation.
    pub asked_card: Option<Uuid>,
}

impl RoomAsk {
    /// Whether a conversation outside any room asked it, rather than the asker's conversation in the room.
    pub fn from_outside(&self) -> bool {
        self.asker_card.is_some()
    }

    /// Whether the ask targets an open conversation outside any room directly.
    pub fn to_outside(&self) -> bool {
        self.asked_card.is_some()
    }

    /// Whether the asked agent's next final text answers it, for one put to a conversation outside any room. `own` are the
    /// questions of that conversation's own still open: one it asked since it was given this one may be for its answer,
    /// so that answer waits. One from before holds nothing. Told by the order they were made in, as times are whole seconds.
    pub fn answered_next(&self, own: &[RoomAsk]) -> bool {
        self.delivered && !own.iter().any(|one| self.given_after.is_some_and(|given| one.rowid > given))
    }
}

/// An open conversation outside any room: one addressable project agent on this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenAgent {
    pub id: Uuid,
    pub project_id: Uuid,
    pub project_name: String,
    pub number: Option<i64>,
    pub name: Option<String>,
    pub title: String,
    pub harness: Option<Harness>,
    pub stage: Stage,
    pub spawned_by: Option<Uuid>,
    /// Its project's Director: the one that leads its work, keeps the project's notes and answers for it.
    pub director: bool,
    /// Started by a Director, its `spawned_by` being a Director's conversation: it goes by `Project Agent`.
    pub director_agent: bool,
}

impl OpenAgent {
    /// What this agent is called on screen: `Project Director` for a Director, its custom name, else its
    /// project's name (`Project Agent` for one a Director started) with `#n` while the project has more than
    /// one open agent.
    pub fn label(&self, project_count: usize) -> String {
        self.named(self.number.filter(|_| project_count > 1))
    }

    /// An unambiguous handle for tools and follow-ups: its custom name, else `Project #n` (or `Project`), and
    /// `Project Agent #n` for one a Director started.
    pub fn numbered_label(&self) -> String {
        self.named(self.number)
    }

    fn named(&self, number: Option<i64>) -> String {
        if self.director {
            return format!("{} Director", self.project_name);
        }
        if let Some(name) = self.name.as_deref().filter(|s| !s.trim().is_empty()) {
            return name.to_string();
        }
        let base = if self.director_agent { agent_name(&self.project_name) } else { self.project_name.clone() };
        match number {
            Some(number) => format!("{base} #{number}"),
            None => base,
        }
    }
}

/// What an agent a Director started in `project` is called: `Project Agent`, or the project's name alone when it
/// already ends in the word "Agent".
fn agent_name(project: &str) -> String {
    match project.split_whitespace().last() {
        Some(word) if word.eq_ignore_ascii_case("agent") => project.to_string(),
        _ => format!("{project} Agent"),
    }
}

/// A post as this machine keeps it: its place in the room, the post, and which machine handed it over.
#[derive(Clone, Debug)]
pub struct StoredPost {
    pub rowid: i64,
    pub signed: SignedPost,
    /// The machine it came from, or none when it was written here or handed over by an App.
    pub origin: Option<Uuid>,
    pub received_at: i64,
}

impl StoredPost {
    pub fn post(&self) -> &Post {
        &self.signed.post
    }
}

/// What an agent's final text is, when its turn ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnEnd {
    /// Read by everyone, answering nobody: its own asks are still open, or nobody asked it.
    Note,
    /// The answer to those who asked it, and only to them.
    Answer { to: Vec<MemberId>, answers: Vec<Uuid> },
}

/// What a turn's final text is: a note while the agent's own asks are open, else its answer to
/// every member whose ask to it is open.
pub fn turn_end(outgoing_open: &[RoomAsk], incoming_open: &[RoomAsk]) -> TurnEnd {
    if !outgoing_open.is_empty() || incoming_open.is_empty() {
        return TurnEnd::Note;
    }
    let mut to: Vec<MemberId> = Vec::new();
    for ask in incoming_open {
        if !to.contains(&ask.asker) {
            to.push(ask.asker);
        }
    }
    TurnEnd::Answer { to, answers: incoming_open.iter().map(|ask| ask.post_id).collect() }
}

/// Why `asker` may not ask `asked` now, or the chain its ask carries. `incoming_open` are the asks
/// to the asker still open. An ask may not go to anyone waiting on the asker's answer, in any of the
/// chains it answers. One pair may have several asks open at a time.
pub fn may_ask(asker: MemberId, asked: MemberId, incoming_open: &[RoomAsk]) -> Result<Vec<MemberId>, Refusal> {
    if asked == asker {
        return Err(Refusal::Yourself);
    }
    if asked.is_user() {
        return Err(Refusal::User);
    }
    if incoming_open.iter().any(|ask| ask.chain.contains(&asked) || ask.asker == asked) {
        return Err(Refusal::Waiting(asked));
    }
    let mut chain: Vec<MemberId> = Vec::new();
    for ask in incoming_open {
        for id in &ask.chain {
            if !chain.contains(id) {
                chain.push(*id);
            }
        }
    }
    if chain.is_empty() {
        // Not asked by anyone, such as in a turn the user started in the conversation itself.
        chain.push(MemberId::USER);
    }
    chain.retain(|id| *id != asker);
    chain.push(asker);
    Ok(chain)
}

/// Why an ask was not sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Yourself,
    User,
    /// This member waits on the asker's answer, so the ask would circle back.
    Waiting(MemberId),
}

/// Whether the machine of `ask`'s asked member refuses it on arrival: the asked member is in its
/// chain, or waits itself on someone in the chain. Two agents who asked each other at the same
/// moment keep the ask with the lower id, so exactly one of them is refused.
pub fn refuses(ask: &Post, asked: MemberId, asked_outgoing_open: &[RoomAsk]) -> bool {
    if ask.chain.contains(&asked) || ask.author == asked {
        return true;
    }
    asked_outgoing_open.iter().any(|mine| {
        if !ask.chain.contains(&mine.asked) {
            return false;
        }
        let mutual = mine.asked == ask.author;
        !mutual || ask.id > mine.post_id
    })
}

fn ids_json(ids: &[MemberId]) -> String {
    serde_json::to_string(&ids.iter().map(MemberId::key).collect::<Vec<_>>()).expect("ids serialise")
}

fn ids_from(text: &str) -> Vec<MemberId> {
    serde_json::from_str::<Vec<String>>(text).unwrap_or_default().iter().filter_map(|key| MemberId::parse(key)).collect()
}

fn ask_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RoomAsk> {
    let text = |index: usize| -> rusqlite::Result<String> { row.get(index) };
    Ok(RoomAsk {
        post_id: text(0)?.parse().unwrap_or_default(),
        room_id: text(1)?.parse().unwrap_or_default(),
        asker: MemberId::parse(&text(2)?).unwrap_or(MemberId::USER),
        asked: MemberId::parse(&text(3)?).unwrap_or(MemberId::USER),
        chain: ids_from(&text(4)?),
        state: AskState::parse(&text(5)?),
        delivered: row.get(6)?,
        reported: row.get(7)?,
        created_at: row.get(8)?,
        ended_at: row.get(9)?,
        ended_by: row.get::<_, Option<String>>(10)?.and_then(|id| id.parse().ok()),
        asker_card: row.get::<_, Option<String>>(11)?.and_then(|id| id.parse().ok()),
        asked_card: row.get::<_, Option<String>>(12)?.and_then(|id| id.parse().ok()),
        given_after: row.get(13)?,
        rowid: row.get(14)?,
    })
}

const ASK_COLUMNS: &str = "a.post_id, a.room_id, a.asker, a.asked, a.chain, a.state, a.delivered, a.reported, a.created_at, a.ended_at, a.ended_by, k.card_id, k.asked_card, a.given_after, a.rowid";
const ASK_TABLES: &str = "room_asks a LEFT JOIN room_ask_cards k ON k.post_id = a.post_id";

fn post_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Option<StoredPost>> {
    let signed: String = row.get(1)?;
    let origin: String = row.get(2)?;
    Ok(serde_json::from_str(&signed).ok().map(|signed| StoredPost {
        rowid: row.get(0).unwrap_or_default(),
        signed,
        origin: origin.parse().ok(),
        received_at: row.get(3).unwrap_or_default(),
    }))
}

/// A post or record that this machine has to hand another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outgoing {
    pub item: String,
    pub machine: Uuid,
    pub room: Uuid,
    pub created_at: i64,
    /// When it was last handed to the Task Hub, which keeps it for its receiver a while.
    pub hub_at: Option<i64>,
    /// When it was last tried, any way.
    pub tried_at: Option<i64>,
}

/// The item that stands for a record in the outbox.
pub fn record_item(room: Uuid, version: i64) -> String {
    format!("{room}@{version}")
}

impl CardStore {
    /// Keeps a room's record if it is newer than the one held. `member` says whether this machine is
    /// still in it. Returns whether it was newer.
    pub fn keep_room(&self, signed: &SignedRoom, member: bool) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        let held: Option<i64> = db.query_row("SELECT version FROM rooms WHERE id = ?1", [signed.room.id.to_string()], |row| row.get(0)).optional()?;
        if held.is_some_and(|held| held >= signed.room.version) {
            return Ok(false);
        }
        db.execute(
            "INSERT INTO rooms (id, version, name, closed, record, member, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET version = excluded.version, name = excluded.name, closed = excluded.closed,
                 record = excluded.record, member = excluded.member, updated_at = excluded.updated_at",
            params![
                signed.room.id.to_string(),
                signed.room.version,
                signed.room.name,
                signed.room.closed,
                serde_json::to_string(signed).expect("a room serialises"),
                member,
                now()
            ],
        )?;
        // A conversation of the room is called by the room's name.
        db.execute("UPDATE cards SET title = ?1 WHERE room_id = ?2", params![unimatrix_protocol::cut(&signed.room.name, MAX_TITLE_CHARS), signed.room.id.to_string()])?;
        drop(db);
        self.changed();
        Ok(true)
    }

    /// The record held for a room, and whether this machine is still in it.
    pub fn room(&self, id: Uuid) -> anyhow::Result<Option<(SignedRoom, bool)>> {
        let db = self.db.lock().expect("database lock");
        let found: Option<(String, bool)> =
            db.query_row("SELECT record, member FROM rooms WHERE id = ?1", [id.to_string()], |row| Ok((row.get(0)?, row.get(1)?))).optional()?;
        Ok(found.and_then(|(record, member)| serde_json::from_str(&record).ok().map(|record| (record, member))))
    }

    /// Every room this machine is in, open or closed.
    pub fn rooms(&self) -> anyhow::Result<Vec<SignedRoom>> {
        let db = self.db.lock().expect("database lock");
        let mut statement = db.prepare("SELECT record FROM rooms WHERE member = 1 ORDER BY updated_at DESC")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
        Ok(rows.iter().filter_map(|record| serde_json::from_str(record).ok()).collect())
    }

    /// The conversations here of deleted rooms that are at rest and not in History yet. A room is deleted by closing it.
    /// One whose Proceed waits for the folder carries out that work first, as Move to History would have it wait.
    pub fn closed_room_cards(&self) -> anyhow::Result<Vec<Uuid>> {
        let db = self.db.lock().expect("database lock");
        let mut statement = db.prepare(
            "SELECT c.id FROM cards c JOIN rooms r ON r.id = c.room_id WHERE r.closed = 1 AND c.stage IN ('drafting', 'your_turn')",
        )?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
        Ok(rows.iter().filter_map(|id| id.parse().ok()).collect())
    }

    /// Moves a deleted room's conversation to History, as Move to History does.
    pub fn retire_room_card(&self, card: Uuid) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        let id = card.to_string();
        db.execute("UPDATE cards SET ask = '' WHERE id = ?1", [&id])?;
        set_stage(&db, &id, Stage::History, Some(Outcome::Done))?;
        drop(db);
        self.changed();
        Ok(())
    }

    /// Forgets what rooms deleted more than `seconds` ago held: their posts, asks, how far each agent read, why a machine
    /// was out of reach, and the posts still to hand on. A room waits while a conversation outside rooms has not heard how
    /// its ask there ended. The closed record stays, so no older record or late post brings the room back. Returns the
    /// rooms that were emptied, whose pictures go too.
    pub fn forget_closed_rooms(&self, seconds: i64) -> anyhow::Result<Vec<Uuid>> {
        let mut db = self.db.lock().expect("database lock");
        let tx = db.transaction()?;
        let rooms: Vec<String> = {
            let mut statement = tx.prepare(
                "SELECT r.id FROM rooms r WHERE r.closed = 1 AND r.updated_at < ?1
                   AND (EXISTS (SELECT 1 FROM room_posts p WHERE p.room_id = r.id) OR EXISTS (SELECT 1 FROM room_asks a WHERE a.room_id = r.id)
                        OR EXISTS (SELECT 1 FROM room_seen s WHERE s.room_id = r.id) OR EXISTS (SELECT 1 FROM room_reach h WHERE h.room_id = r.id))
                   AND NOT EXISTS (SELECT 1 FROM room_asks a JOIN room_ask_cards k ON k.post_id = a.post_id WHERE a.room_id = r.id AND a.reported = 0)",
            )?;
            let rows = statement.query_map([now() - seconds], |row| row.get(0))?.collect::<Result<_, _>>()?;
            rows
        };
        for room in &rooms {
            tx.execute("DELETE FROM room_ask_cards WHERE post_id IN (SELECT id FROM room_posts WHERE room_id = ?1)", [room])?;
            tx.execute("DELETE FROM room_asks WHERE room_id = ?1", [room])?;
            tx.execute("DELETE FROM room_posts WHERE room_id = ?1", [room])?;
            tx.execute("DELETE FROM room_seen WHERE room_id = ?1", [room])?;
            tx.execute("DELETE FROM room_reach WHERE room_id = ?1", [room])?;
            // The record that deletes the room is still handed on to a machine that has not had it.
            tx.execute("DELETE FROM room_outbox WHERE room_id = ?1 AND item NOT LIKE '%@%'", [room])?;
        }
        tx.commit()?;
        drop(db);
        if !rooms.is_empty() {
            self.changed();
        }
        Ok(rooms.iter().filter_map(|room| room.parse().ok()).collect())
    }

    /// Whether anything of a room still waits to be handed to another machine.
    pub fn outbox_holds(&self, room: Uuid) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        Ok(db.query_row("SELECT 1 FROM room_outbox WHERE room_id = ?1 LIMIT 1", [room.to_string()], |_| Ok(())).optional()?.is_some())
    }

    pub fn has_post(&self, id: Uuid) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        Ok(db.query_row("SELECT 1 FROM room_posts WHERE id = ?1", [id.to_string()], |_| Ok(())).optional()?.is_some())
    }

    /// Keeps a post whose signature has been checked, with the asks it opens or closes. `origin` is
    /// the machine that handed it over. Returns false for a post kept already, which changes nothing.
    pub fn add_post(&self, signed: &SignedPost, origin: Option<Uuid>) -> anyhow::Result<bool> {
        let mut db = self.db.lock().expect("database lock");
        let tx = db.transaction()?;
        let post = &signed.post;
        let signer = match post.signer {
            PostSigner::App(id) => format!("app:{id}"),
            PostSigner::Machine(id) => format!("machine:{id}"),
        };
        let added = tx.execute(
            "INSERT OR IGNORE INTO room_posts (id, room_id, kind, author, to_list, text, transcribed, chain, answers, ending, signer, signed, at, received_at, origin)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                post.id.to_string(),
                post.room_id.to_string(),
                post.kind.as_str(),
                post.author.key(),
                ids_json(&post.to),
                post.text,
                post.transcribed,
                ids_json(&post.chain),
                serde_json::to_string(&post.answers).expect("ids serialise"),
                post.ending.map(Ending::as_str),
                signer,
                serde_json::to_string(signed).expect("a post serialises"),
                post.at,
                now(),
                origin.map(|id| id.to_string()).unwrap_or_default(),
            ],
        )?;
        if added == 0 {
            return Ok(false);
        }
        if post.kind.asks() {
            for asked in post.to.iter().filter(|asked| !asked.is_user()) {
                tx.execute(
                    "INSERT OR IGNORE INTO room_asks (post_id, asked, room_id, asker, chain, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![post.id.to_string(), asked.key(), post.room_id.to_string(), post.author.key(), ids_json(&post.chain), now()],
                )?;
            }
        }
        let state = match (post.kind, post.ending) {
            (PostKind::Answer, _) => Some(AskState::Answered),
            (PostKind::Ended, Some(ending)) => Some(AskState::of(ending)),
            _ => None,
        };
        if let Some(state) = state {
            for asked_by in &post.answers {
                tx.execute(
                    "UPDATE room_asks SET state = ?1, ended_by = ?2, ended_at = ?3 WHERE post_id = ?4 AND asked = ?5 AND state = 'open'",
                    params![state.as_str(), post.id.to_string(), now(), asked_by.to_string(), post.author.key()],
                )?;
            }
        }
        tx.commit()?;
        drop(db);
        self.changed();
        Ok(true)
    }

    /// The posts of a room after `after` (a rowid), oldest first, at most `limit` of the newest.
    pub fn room_posts(&self, room: Uuid, after: i64, limit: usize) -> anyhow::Result<Vec<StoredPost>> {
        let db = self.db.lock().expect("database lock");
        let mut statement = db.prepare(
            "SELECT rowid, signed, origin, received_at FROM (
                 SELECT rowid, signed, origin, received_at FROM room_posts WHERE room_id = ?1 AND rowid > ?2 ORDER BY rowid DESC LIMIT ?3)
             ORDER BY rowid",
        )?;
        let rows = statement.query_map(params![room.to_string(), after, limit as i64], post_from_row)?.collect::<Result<Vec<_>, _>>()?;
        Ok(rows.into_iter().flatten().collect())
    }

    pub fn room_post(&self, id: Uuid) -> anyhow::Result<Option<StoredPost>> {
        let db = self.db.lock().expect("database lock");
        Ok(db.query_row("SELECT rowid, signed, origin, received_at FROM room_posts WHERE id = ?1", [id.to_string()], post_from_row).optional()?.flatten())
    }

    /// The asks of a room, all of them or only those still open.
    pub fn room_asks(&self, room: Uuid, open_only: bool) -> anyhow::Result<Vec<RoomAsk>> {
        let db = self.db.lock().expect("database lock");
        let filter = if open_only { "AND a.state = 'open'" } else { "" };
        let mut statement = db.prepare(&format!("SELECT {ASK_COLUMNS} FROM {ASK_TABLES} WHERE a.room_id = ?1 {filter} ORDER BY a.created_at, a.rowid"))?;
        let asks = statement.query_map([room.to_string()], ask_from_row)?.collect::<Result<Vec<_>, _>>()?;
        Ok(asks)
    }

    /// Every ask still open, in every room.
    pub fn open_asks(&self) -> anyhow::Result<Vec<RoomAsk>> {
        let db = self.db.lock().expect("database lock");
        let mut statement = db.prepare(&format!("SELECT {ASK_COLUMNS} FROM {ASK_TABLES} WHERE a.state = 'open' ORDER BY a.created_at, a.rowid"))?;
        let asks = statement.query_map([], ask_from_row)?.collect::<Result<Vec<_>, _>>()?;
        Ok(asks)
    }

    /// Notes that a conversation outside any room asks with the post `post`, before the post is kept,
    /// and optionally which open conversation `asked_card` it targets directly.
    pub fn note_ask_card(&self, post: Uuid, card: Uuid, asked_card: Option<Uuid>) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        db.execute(
            "INSERT OR REPLACE INTO room_ask_cards (post_id, card_id, asked_card) VALUES (?1, ?2, ?3)",
            params![post.to_string(), card.to_string(), asked_card.map(|id| id.to_string())],
        )?;
        Ok(())
    }

    /// The asks a conversation outside any room made whose askers have not been told how they ended, in any room.
    pub fn asks_of_card(&self, card: Uuid) -> anyhow::Result<Vec<RoomAsk>> {
        let db = self.db.lock().expect("database lock");
        let mut statement = db.prepare(&format!("SELECT {ASK_COLUMNS} FROM {ASK_TABLES} WHERE k.card_id = ?1 AND a.reported = 0 ORDER BY a.created_at, a.rowid"))?;
        let asks = statement.query_map([card.to_string()], ask_from_row)?.collect::<Result<Vec<_>, _>>()?;
        Ok(asks)
    }

    /// Open asks targeting an open conversation outside any room directly, in any room.
    pub fn asks_for_card(&self, card: Uuid) -> anyhow::Result<Vec<RoomAsk>> {
        let db = self.db.lock().expect("database lock");
        let mut statement = db.prepare(&format!("SELECT {ASK_COLUMNS} FROM {ASK_TABLES} WHERE k.asked_card = ?1 AND a.state = 'open' ORDER BY a.created_at, a.rowid"))?;
        let asks = statement.query_map([card.to_string()], ask_from_row)?.collect::<Result<Vec<_>, _>>()?;
        Ok(asks)
    }

    /// Open asks targeting `post_id`'s asked_card, if any.
    pub fn asked_card_of_post(&self, post: Uuid) -> anyhow::Result<Option<Uuid>> {
        let db = self.db.lock().expect("database lock");
        let found: Option<Option<String>> = db
            .query_row("SELECT asked_card FROM room_ask_cards WHERE post_id = ?1", [post.to_string()], |row| row.get(0))
            .optional()?;
        Ok(found.flatten().and_then(|id| id.parse().ok()))
    }

    /// Every open non-room conversation on this machine, ordered by project name and agent number.
    pub fn open_agents(&self) -> anyhow::Result<Vec<OpenAgent>> {
        let db = self.db.lock().expect("database lock");
        let mut statement = db.prepare(concat!(
            "SELECT c.id, c.project_id, COALESCE(p.name, c.project_name), c.number, c.agent_name, c.title,
                    CASE WHEN COALESCE(c.session_id, '') <> '' THEN COALESCE(c.harness, p.harness, '')
                         ELSE COALESCE(c.agent_harness, p.harness, '') END,
                    c.stage, c.spawned_by, c.role, ",
            started_by_director!(),
            "
             FROM cards c LEFT JOIN projects p ON p.id = c.project_id
             WHERE c.account_id = ?1 AND c.kind = 'task' AND c.room_id IS NULL AND COALESCE(c.role, '') NOT IN ('quota', 'startup') AND c.stage <> 'history'
             ORDER BY COALESCE(p.name, c.project_name) COLLATE NOCASE, COALESCE(c.number, 999999), c.created_at, c.id",
        ))?;
        let rows = statement
            .query_map([OWNER], open_agent_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows.into_iter().flatten().collect())
    }

    /// One non-room conversation as an [`OpenAgent`] (even if it has since moved to History), for labels and routing.
    pub fn agent_of_card(&self, card: Uuid) -> anyhow::Result<Option<OpenAgent>> {
        let db = self.db.lock().expect("database lock");
        let found = db
            .query_row(
                concat!(
                    "SELECT c.id, c.project_id, COALESCE(p.name, c.project_name), c.number, c.agent_name, c.title,
                        CASE WHEN COALESCE(c.session_id, '') <> '' THEN COALESCE(c.harness, p.harness, '')
                             ELSE COALESCE(c.agent_harness, p.harness, '') END,
                        c.stage, c.spawned_by, c.role, ",
                    started_by_director!(),
                    "
                 FROM cards c LEFT JOIN projects p ON p.id = c.project_id
                 WHERE c.id = ?1 AND c.account_id = ?2 AND c.kind = 'task' AND c.room_id IS NULL AND COALESCE(c.role, '') NOT IN ('quota', 'startup')",
                ),
                params![card.to_string(), OWNER],
                open_agent_from_row,
            )
            .optional()?
            .flatten();
        Ok(found)
    }

    /// Makes a visible open agent conversation in `project`, optionally pinned to `harness` and linked
    /// to the `spawned_by` instigator card, numbered automatically by the database trigger.
    pub fn create_agent_card(&self, project: Uuid, title: &str, harness: Option<Harness>, spawned_by: Option<Uuid>) -> anyhow::Result<Uuid> {
        let db = self.db.lock().expect("database lock");
        let (machine_id, project_name): (String, String) = db
            .query_row("SELECT machine_id, name FROM projects WHERE id = ?1", [project.to_string()], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?
            .ok_or_else(|| anyhow::anyhow!("that project is not on this machine"))?;
        let first_line = title.lines().find(|line| !line.trim().is_empty()).unwrap_or(NEW_TITLE).trim();
        let title = match unimatrix_protocol::cut(first_line, MAX_TITLE_CHARS) {
            cut if cut.is_empty() => NEW_TITLE.to_string(),
            cut => cut,
        };
        let id = Uuid::new_v4();
        let at = now();
        db.execute(
            "INSERT INTO cards (id, account_id, project_id, machine_id, project_name, title, stage, created_at, updated_at, agent_harness, spawned_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, ?10)",
            params![
                id.to_string(),
                OWNER,
                project.to_string(),
                machine_id,
                project_name,
                title,
                Stage::Drafting.as_str(),
                at,
                harness.map(Harness::as_str),
                spawned_by.map(|id| id.to_string()),
            ],
        )?;
        drop(db);
        self.changed();
        Ok(id)
    }

    /// Brings a non-room agent conversation back from History so a follow-up ask can resume its session.
    /// Returns whether the card moved out of History.
    pub fn reopen_agent_card(&self, card: Uuid) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        let reopened = db.execute(
            "UPDATE cards
             SET stage = CASE WHEN COALESCE(session_id, '') <> '' THEN 'your_turn' ELSE 'drafting' END,
                 outcome = NULL,
                 updated_at = ?2
             WHERE id = ?1 AND account_id = ?3 AND kind = 'task' AND room_id IS NULL AND stage = 'history' AND role IS NULL",
            params![card.to_string(), now(), OWNER],
        )? > 0;
        drop(db);
        if reopened {
            self.changed();
        }
        Ok(reopened)
    }

    /// Gives a project its Director: the conversation it had before, brought back from History with
    /// everything said in it, or a new one, on the project's agent program. It has no number. One that
    /// `renew_director` replaced is never brought back. Returns its id.
    pub fn open_director(&self, project: Uuid) -> anyhow::Result<Uuid> {
        let db = self.db.lock().expect("database lock");
        let (machine_id, project_name, harness): (String, String, String) = db
            .query_row("SELECT machine_id, name, harness FROM projects WHERE id = ?1", [project.to_string()], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .optional()?
            .ok_or_else(|| anyhow::anyhow!("that project is not on this machine"))?;
        let had: Option<String> = db
            .query_row("SELECT id FROM cards WHERE project_id = ?1 AND role = ?2 AND replaced_by IS NULL", params![project.to_string(), DIRECTOR], |row| row.get(0))
            .optional()?;
        let at = now();
        let id = match had {
            Some(id) => {
                db.execute(
                    "UPDATE cards SET stage = CASE WHEN COALESCE(session_id, '') <> '' THEN 'your_turn' ELSE 'drafting' END,
                         outcome = NULL, number = NULL, project_name = ?2, updated_at = ?3
                     WHERE id = ?1 AND stage = 'history'",
                    params![id, project_name, at],
                )?;
                id.parse()?
            }
            None => {
                let id = Uuid::new_v4();
                db.execute(
                    "INSERT INTO cards (id, account_id, project_id, machine_id, project_name, title, stage, created_at, updated_at, agent_harness, role)
                     VALUES (?1, ?2, ?3, ?4, ?5, 'Director', ?6, ?7, ?7, ?8, ?9)",
                    params![id.to_string(), OWNER, project.to_string(), machine_id, project_name, Stage::Drafting.as_str(), at, harness, DIRECTOR],
                )?;
                id
            }
        };
        drop(db);
        self.changed();
        Ok(id)
    }

    /// Starts a project's Director over: its conversation goes to History for good, and a new one on the same program
    /// takes its place, with everything that pointed at the old one: the work it handed out, the agents it started,
    /// the questions it asked and was asked, and the board cards it wrote. All of it or nothing, so no work is left
    /// with a conversation that is gone. Refused while it is at work or waits on the owner, and where nothing was
    /// said in it yet. Returns the new conversation's id.
    pub fn renew_director(&self, card: Uuid) -> Result<Uuid, String> {
        let mut db = self.db.lock().expect("database lock");
        let fresh = take_over(&mut db, card).map_err(|error| error.to_string())?;
        drop(db);
        self.changed();
        Ok(fresh)
    }

    /// Puts a project's Director on an agent program. One whose session ran on another program lets it go, with
    /// the model and reasoning chosen for that program, so its next turn starts a new session on this one. That
    /// session was told nothing yet: a card it was told to review is reported again, an open question another agent
    /// asked it is given again, and a turn or a question of its own that the old session was in is over. What waits
    /// for the machine still does. Returns whether its program changed.
    pub fn set_director_program(&self, project: Uuid, harness: Harness) -> anyhow::Result<bool> {
        let mut db = self.db.lock().expect("database lock");
        let tx = db.transaction()?;
        let found: Option<(String, String, String)> = tx
            .query_row(
                "SELECT c.id, COALESCE(NULLIF(c.harness, ''), NULLIF(c.agent_harness, ''), p.harness, ''), c.stage
                 FROM cards c LEFT JOIN projects p ON p.id = c.project_id WHERE c.project_id = ?1 AND c.role = ?2 AND c.replaced_by IS NULL",
                params![project.to_string(), DIRECTOR],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((id, was, stage)) = found else { return Err(anyhow::anyhow!("this project has no Director")) };
        if was == harness.as_str() {
            return Ok(false);
        }
        // Before its session goes, so the Card is shown as a conversation at rest rather than as a new one.
        if stage == Stage::Running.as_str() || crate::requests::asks_itself(&tx, &id)? {
            stopped(&tx, &id)?;
        }
        tx.execute(
            "UPDATE cards SET agent_harness = ?2, harness = NULL, session_id = NULL, agent_model = NULL, agent_effort = NULL, last_effort = NULL, updated_at = ?3 WHERE id = ?1",
            params![id, harness.as_str(), now()],
        )?;
        tx.execute("UPDATE directed SET reported = 0, reminded = 0 WHERE director_card = ?1 AND state = 'review'", [&id])?;
        tx.execute("UPDATE room_asks SET delivered = 0 WHERE state = 'open' AND post_id IN (SELECT post_id FROM room_ask_cards WHERE asked_card = ?1)", [&id])?;
        tx.commit()?;
        drop(db);
        self.changed();
        Ok(true)
    }

    /// Takes a project's Director away: its conversation goes to History, where it keeps what was said,
    /// and anything it waited on is dropped. Returns its id if the project had one open.
    pub fn close_director(&self, project: Uuid) -> anyhow::Result<Option<Uuid>> {
        let db = self.db.lock().expect("database lock");
        let open: Option<String> = db
            .query_row("SELECT id FROM cards WHERE project_id = ?1 AND role = ?2 AND stage <> 'history' AND replaced_by IS NULL", params![project.to_string(), DIRECTOR], |row| row.get(0))
            .optional()?;
        let Some(id) = open else { return Ok(None) };
        db.execute("UPDATE cards SET ask = '', current_instruction = NULL WHERE id = ?1", [&id])?;
        // An answer to a decision that did not get through leaves it open. The project keeps its decisions meanwhile.
        crate::decisions::let_go(&db, "pressed IN (SELECT id FROM instructions WHERE card_id = ?1 AND state = 'pending')", &id)?;
        db.execute("UPDATE instructions SET state = 'acknowledged' WHERE card_id = ?1 AND state = 'pending'", [&id])?;
        set_stage(&db, &id, Stage::History, Some(Outcome::Done))?;
        drop(db);
        self.changed();
        Ok(id.parse().ok())
    }

    /// The project's Director, while it has one switched on.
    pub fn director_of(&self, project: Uuid) -> anyhow::Result<Option<Uuid>> {
        let db = self.db.lock().expect("database lock");
        let open: Option<String> = db
            .query_row("SELECT id FROM cards WHERE project_id = ?1 AND role = ?2 AND stage <> 'history' AND replaced_by IS NULL", params![project.to_string(), DIRECTOR], |row| row.get(0))
            .optional()?;
        Ok(open.and_then(|id| id.parse().ok()))
    }

    /// Whether a conversation was its project's Director until a newer one took its place (`renew_director`), switched
    /// on or off. One the store cannot read counts as one, so nothing is started in it on an error.
    pub fn director_replaced(&self, card: Uuid) -> bool {
        let db = self.db.lock().expect("database lock");
        match db.query_row("SELECT replaced_by IS NOT NULL FROM cards WHERE id = ?1", [card.to_string()], |row| row.get(0)).optional() {
            Ok(replaced) => replaced.unwrap_or(false),
            Err(error) => {
                tracing::error!("could not read whether a Director was replaced: {error}");
                true
            }
        }
    }

    /// Whether a conversation is its project's Director, switched on or off. One the store cannot read
    /// counts as one, so nothing it may not do slips through on an error.
    pub fn is_director(&self, card: Uuid) -> bool {
        let db = self.db.lock().expect("database lock");
        match db.query_row("SELECT role FROM cards WHERE id = ?1", [card.to_string()], |row| row.get::<_, Option<String>>(0)).optional() {
            Ok(role) => role.flatten().as_deref() == Some(DIRECTOR),
            Err(error) => {
                tracing::error!("could not read a conversation's role: {error}");
                true
            }
        }
    }

    /// Whether a conversation is its project's owner's alone, open or in History: a Director's, a quota card, or an
    /// agent's in a room. No one the project is shared with lists it, reads it or writes in it. One the store cannot
    /// read counts as one.
    pub fn owners_alone(&self, card: Uuid) -> bool {
        let db = self.db.lock().expect("database lock");
        match db.query_row(concat!("SELECT ", owners_alone!(), " FROM cards c WHERE c.id = ?1"), [card.to_string()], |row| row.get::<_, bool>(0)).optional() {
            Ok(alone) => alone.unwrap_or(false),
            Err(error) => {
                tracing::error!("could not read whose a conversation is: {error}");
                true
            }
        }
    }

    /// Whether a session is a Director's own, switched on or off: it is carried on nowhere else, where
    /// nothing would hold it to reading. One the store cannot read counts as one.
    pub fn is_director_session(&self, session: &str) -> bool {
        let db = self.db.lock().expect("database lock");
        match db.query_row("SELECT 1 FROM cards WHERE session_id = ?1 AND role IS NOT NULL LIMIT 1", [session], |_| Ok(())).optional() {
            Ok(found) => found.is_some(),
            Err(error) => {
                tracing::error!("could not read whose session it is: {error}");
                true
            }
        }
    }

    /// Notes that the asked agent has been given these asks.
    pub fn asks_delivered(&self, asks: &[(Uuid, MemberId)]) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        for (post, asked) in asks {
            db.execute(
                "UPDATE room_asks SET delivered = 1, given_after = (SELECT MAX(rowid) FROM room_asks) WHERE post_id = ?1 AND asked = ?2",
                params![post.to_string(), asked.key()],
            )?;
        }
        Ok(())
    }

    /// Notes that these asks, still open, were never given after all: the conversation they were given to let them go
    /// unanswered, such as a Director whose session ended in the middle of its turn, so whoever holds the seat now is
    /// given them as new. An ask that has ended stays as it is.
    pub fn asks_undelivered(&self, asks: &[(Uuid, MemberId)]) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        for (post, asked) in asks {
            db.execute("UPDATE room_asks SET delivered = 0 WHERE post_id = ?1 AND asked = ?2 AND state = 'open'", params![post.to_string(), asked.key()])?;
        }
        Ok(())
    }

    /// Notes that the asker has been told how these asks ended.
    pub fn asks_reported(&self, asks: &[(Uuid, MemberId)]) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        for (post, asked) in asks {
            db.execute("UPDATE room_asks SET reported = 1 WHERE post_id = ?1 AND asked = ?2", params![post.to_string(), asked.key()])?;
        }
        Ok(())
    }

    /// Ends an ask here without a post, such as when the room closed: nobody else needs telling.
    pub fn end_ask(&self, post: Uuid, asked: MemberId, state: AskState) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        let ended = db.execute(
            "UPDATE room_asks SET state = ?1, ended_at = ?2 WHERE post_id = ?3 AND asked = ?4 AND state = 'open'",
            params![state.as_str(), now(), post.to_string(), asked.key()],
        )?;
        drop(db);
        if ended > 0 {
            self.changed();
        }
        Ok(ended > 0)
    }

    /// When a post signed by `machine` last arrived here, in any room.
    pub fn last_heard_from(&self, machine: Uuid) -> anyhow::Result<Option<i64>> {
        let db = self.db.lock().expect("database lock");
        Ok(db.query_row("SELECT MAX(received_at) FROM room_posts WHERE signer = ?1", [format!("machine:{machine}")], |row| row.get(0))?)
    }

    /// How far a member here has read a room.
    pub fn seen(&self, room: Uuid, member: MemberId) -> anyhow::Result<i64> {
        let db = self.db.lock().expect("database lock");
        let seen: Option<i64> = db.query_row("SELECT seen FROM room_seen WHERE room_id = ?1 AND member = ?2", params![room.to_string(), member.key()], |row| row.get(0)).optional()?;
        Ok(seen.unwrap_or(0))
    }

    pub fn set_seen(&self, room: Uuid, member: MemberId, seen: i64) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        db.execute(
            "INSERT INTO room_seen (room_id, member, seen) VALUES (?1, ?2, ?3) ON CONFLICT(room_id, member) DO UPDATE SET seen = MAX(seen, excluded.seen)",
            params![room.to_string(), member.key(), seen],
        )?;
        Ok(())
    }

    /// Forgets how far a member here has read its rooms, as `set_seen` only ever raises it: a fresh conversation in
    /// its seat was shown none of their posts.
    pub fn forget_seen(&self, member: MemberId) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        db.execute("DELETE FROM room_seen WHERE member = ?1", [member.key()])?;
        Ok(())
    }

    // ----- what this machine has to hand others -----

    /// Puts an item in the outbox for each machine named. One already there stays as it was.
    pub fn queue_outbox(&self, room: Uuid, item: &str, machines: &[Uuid]) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        for machine in machines {
            db.execute(
                "INSERT OR IGNORE INTO room_outbox (item, machine_id, room_id, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![item, machine.to_string(), room.to_string(), now()],
            )?;
        }
        Ok(())
    }

    /// What waits in the outbox, oldest first.
    pub fn outbox(&self) -> anyhow::Result<Vec<Outgoing>> {
        let db = self.db.lock().expect("database lock");
        let mut statement = db.prepare("SELECT item, machine_id, room_id, created_at, hub_at, tried_at FROM room_outbox ORDER BY created_at, rowid")?;
        let rows = statement.query_map([], |row| {
            Ok(Outgoing {
                item: row.get(0)?,
                machine: row.get::<_, String>(1)?.parse().unwrap_or_default(),
                room: row.get::<_, String>(2)?.parse().unwrap_or_default(),
                created_at: row.get(3)?,
                hub_at: row.get(4)?,
                tried_at: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Notes an attempt: the way it went, when it went to the Task Hub, and what went wrong.
    pub fn outbox_tried(&self, item: &str, machine: Uuid, way: Option<&str>, to_hub: bool, problem: Option<&str>) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        db.execute(
            "UPDATE room_outbox SET tried_at = ?1, way = COALESCE(?2, way), problem = ?3, hub_at = CASE WHEN ?4 THEN ?1 ELSE hub_at END
             WHERE item = ?5 AND machine_id = ?6",
            params![now(), way, problem, to_hub, item, machine.to_string()],
        )?;
        Ok(())
    }

    /// The machine has the item: it is not handed over again.
    pub fn outbox_done(&self, item: &str, machine: Uuid) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        Ok(db.execute("DELETE FROM room_outbox WHERE item = ?1 AND machine_id = ?2", params![item, machine.to_string()])? > 0)
    }

    /// The machine has a room's record at `version` or newer: no older record is handed to it again.
    pub fn outbox_done_records(&self, room: Uuid, machine: Uuid, version: i64) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        let mut statement = db.prepare("SELECT item FROM room_outbox WHERE room_id = ?1 AND machine_id = ?2 AND item LIKE '%@%'")?;
        let items = statement.query_map(params![room.to_string(), machine.to_string()], |row| row.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
        for item in items {
            let older = item.rsplit_once('@').and_then(|(_, held)| held.parse::<i64>().ok()).is_some_and(|held| held <= version);
            if older {
                db.execute("DELETE FROM room_outbox WHERE item = ?1 AND machine_id = ?2", params![item, machine.to_string()])?;
            }
        }
        Ok(())
    }

    /// When the user last stopped a room's work, as this machine heard it.
    pub fn last_stop(&self, room: Uuid) -> anyhow::Result<Option<i64>> {
        let db = self.db.lock().expect("database lock");
        Ok(db.query_row("SELECT MAX(received_at) FROM room_posts WHERE room_id = ?1 AND kind = 'stop'", [room.to_string()], |row| row.get(0))?)
    }

    /// The project a conversation is with.
    pub fn project_of_card(&self, card: Uuid) -> anyhow::Result<Option<Uuid>> {
        let db = self.db.lock().expect("database lock");
        let found: Option<String> = db.query_row("SELECT project_id FROM cards WHERE id = ?1", [card.to_string()], |row| row.get(0)).optional()?;
        Ok(found.and_then(|id| id.parse().ok()))
    }

    /// Lets go of what has waited longer than `seconds`, and of everything for a machine no longer in its room.
    pub fn outbox_drop_older_than(&self, seconds: i64) -> anyhow::Result<usize> {
        let db = self.db.lock().expect("database lock");
        Ok(db.execute("DELETE FROM room_outbox WHERE created_at < ?1", [now() - seconds])?)
    }

    pub fn outbox_forget_machine(&self, room: Uuid, machine: Uuid) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        db.execute("DELETE FROM room_outbox WHERE room_id = ?1 AND machine_id = ?2", params![room.to_string(), machine.to_string()])?;
        Ok(())
    }

    /// Keeps why another of a room's machines could not be reached, or forgets it once it is reached.
    pub fn set_reach(&self, room: Uuid, machine: Uuid, problem: Option<&str>) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        let changed = match problem {
            Some(problem) => db.execute(
                "INSERT INTO room_reach (room_id, machine_id, problem, at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(room_id, machine_id) DO UPDATE SET problem = excluded.problem, at = excluded.at WHERE problem <> excluded.problem",
                params![room.to_string(), machine.to_string(), problem, now()],
            )?,
            None => db.execute("DELETE FROM room_reach WHERE room_id = ?1 AND machine_id = ?2", params![room.to_string(), machine.to_string()])?,
        };
        drop(db);
        if changed > 0 {
            self.changed();
        }
        Ok(())
    }

    // ----- each agent's conversation in a room -----

    /// The conversation a project's agent has in a room, if it has one yet.
    pub fn room_card(&self, room: Uuid, project: Uuid) -> anyhow::Result<Option<Uuid>> {
        let db = self.db.lock().expect("database lock");
        let found: Option<String> = db
            // The newest: one made after the project got another agent takes over from the one before.
            .query_row("SELECT id FROM cards WHERE room_id = ?1 AND project_id = ?2 ORDER BY created_at DESC, rowid DESC LIMIT 1", params![room.to_string(), project.to_string()], |row| row.get(0))
            .optional()?;
        Ok(found.and_then(|id| id.parse().ok()))
    }

    /// The room a conversation belongs to, if any.
    pub fn room_of_card(&self, card: Uuid) -> anyhow::Result<Option<Uuid>> {
        let db = self.db.lock().expect("database lock");
        let found: Option<Option<String>> = db.query_row("SELECT room_id FROM cards WHERE id = ?1", [card.to_string()], |row| row.get(0)).optional()?;
        Ok(found.flatten().and_then(|id| id.parse().ok()))
    }

    /// Makes a project's conversation for a room, called by the room's name.
    pub fn create_room_card(&self, room: Uuid, project: Uuid, title: &str) -> anyhow::Result<Uuid> {
        let db = self.db.lock().expect("database lock");
        let (machine_id, project_name): (String, String) = db
            .query_row("SELECT machine_id, name FROM projects WHERE id = ?1", [project.to_string()], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?
            .ok_or_else(|| anyhow::anyhow!("that project is not on this machine"))?;
        let id = Uuid::new_v4();
        let at = now();
        db.execute(
            "INSERT INTO cards (id, account_id, project_id, machine_id, project_name, title, stage, created_at, updated_at, room_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9)",
            params![id.to_string(), OWNER, project.to_string(), machine_id, project_name, unimatrix_protocol::cut(title, MAX_TITLE_CHARS), Stage::Drafting.as_str(), at, room.to_string()],
        )?;
        drop(db);
        self.changed();
        Ok(id)
    }

    /// Shows posts in a conversation, each with its author, as the agent is given them.
    pub fn add_posts_to_card(&self, card: Uuid, posts: &[(String, String)]) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        for (author, text) in posts {
            db.execute(
                "INSERT INTO messages (card_id, role, text, created_at, author) VALUES (?1, 'post', ?2, ?3, ?4)",
                params![card.to_string(), text, now(), author],
            )?;
        }
        drop(db);
        self.changed();
        Ok(())
    }

    /// What a room's conversation on this machine is doing: working, waiting for the user on a plan,
    /// a question or a permission, or nothing.
    fn member_states(db: &Connection, room: Uuid) -> rusqlite::Result<Vec<serde_json::Value>> {
        let mut statement = db.prepare("SELECT c.id, c.project_id, c.machine_id, c.stage, c.ask FROM cards c WHERE c.room_id = ?1")?;
        let rows = statement.query_map([room.to_string()], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, String>(3)?, row.get::<_, String>(4)?))
        })?;
        let mut states = Vec::new();
        for row in rows {
            let (card, project, machine, stage, ask) = row?;
            let ask = serde_json::from_str::<Ask>(&ask).ok();
            let (waiting, plan) = match &ask {
                Some(Ask { kind: AskKind::Plan { plan }, .. }) => (Some("plan"), Some(sessions::plan_gist(plan))),
                Some(Ask { kind: AskKind::Question { .. }, .. }) => (Some("question"), None),
                Some(Ask { kind: AskKind::Permission { .. }, .. }) => (Some("permission"), None),
                None => (None, None),
            };
            let state = if waiting.is_some() { "waiting" } else if matches!(stage.as_str(), "running" | "queued") { "working" } else { "ready" };
            states.push(serde_json::json!({
                "member": format!("{machine}/{project}"), "card_id": card, "state": state, "waiting": waiting, "plan": plan,
            }));
        }
        Ok(states)
    }
}

/// `renew_director`, in one transaction: a refusal or a failure leaves everything as it was.
fn take_over(db: &mut Connection, card: Uuid) -> anyhow::Result<Uuid> {
    let tx = db.transaction()?;
    let old = card.to_string();
    let found = tx
        .query_row(
            "SELECT c.role, c.replaced_by IS NOT NULL, c.stage, COALESCE(c.ask, '') <> '', EXISTS (SELECT 1 FROM messages m WHERE m.card_id = c.id)
             FROM cards c WHERE c.id = ?1",
            [&old],
            |row| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, bool>(1)?, row.get::<_, String>(2)?, row.get::<_, bool>(3)?, row.get::<_, bool>(4)?)),
        )
        .optional()?;
    let Some((_, replaced, stage, asks, said)) = found.filter(|(role, ..)| role.as_deref() == Some(DIRECTOR)) else {
        anyhow::bail!("this conversation is not a Director's");
    };
    if replaced {
        anyhow::bail!(DIRECTOR_REPLACED);
    }
    if stage == Stage::History.as_str() {
        anyhow::bail!(DIRECTOR_OFF);
    }
    if asks || (stage != Stage::YourTurn.as_str() && stage != Stage::Drafting.as_str()) {
        anyhow::bail!(STOP_FIRST);
    }
    if !said {
        anyhow::bail!("This conversation is new already.");
    }

    // The old one gives up its place first: a project has one Director that was not replaced.
    let id = Uuid::new_v4();
    let fresh = id.to_string();
    tx.execute("UPDATE cards SET replaced_by = ?2, current_instruction = NULL WHERE id = ?1", params![old, fresh])?;
    set_stage(&tx, &old, Stage::History, Some(Outcome::Done))?;
    tx.execute(
        "INSERT INTO cards (id, account_id, project_id, machine_id, project_name, title, stage, created_at, updated_at, agent_harness, agent_model, agent_effort, role)
         SELECT ?2, c.account_id, c.project_id, c.machine_id, COALESCE(p.name, c.project_name), 'Director', ?3, ?4, ?4,
             COALESCE(NULLIF(c.harness, ''), NULLIF(c.agent_harness, ''), p.harness, ''), c.agent_model, c.agent_effort, c.role
         FROM cards c LEFT JOIN projects p ON p.id = c.project_id WHERE c.id = ?1",
        params![old, fresh, Stage::Drafting.as_str(), now()],
    )?;

    // What pointed at the old one. None of these rows is news, so `updated_at` stays as it is.
    let moved = [&old, &fresh];
    // A card it was told to review is reported again in full: the fresh one has read nothing of it.
    tx.execute(
        "UPDATE directed SET director_card = ?2, reported = CASE WHEN state = 'review' THEN 0 ELSE reported END,
             reminded = CASE WHEN state = 'review' THEN 0 ELSE reminded END
         WHERE director_card = ?1",
        moved,
    )?;
    tx.execute("UPDATE cards SET spawned_by = ?2 WHERE spawned_by = ?1", moved)?;
    tx.execute("UPDATE room_ask_cards SET card_id = ?2 WHERE card_id = ?1", moved)?;
    tx.execute("UPDATE room_asks SET delivered = 0 WHERE state = 'open' AND post_id IN (SELECT post_id FROM room_ask_cards WHERE asked_card = ?1)", [&old])?;
    tx.execute("UPDATE room_ask_cards SET asked_card = ?2 WHERE asked_card = ?1", moved)?;
    // A card in the board's archive keeps who wrote it: nothing is handed out from there.
    tx.execute("UPDATE tasks SET origin_card_id = ?2 WHERE origin_card_id = ?1 AND archived_at IS NULL", moved)?;
    tx.commit()?;
    Ok(id)
}

pub(crate) fn open_agent_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Option<OpenAgent>> {
    let id: String = row.get(0)?;
    let project_id: String = row.get(1)?;
    let (Ok(id), Ok(project_id)) = (id.parse(), project_id.parse()) else { return Ok(None) };
    let harness: String = row.get(6)?;
    let stage: String = row.get(7)?;
    let spawned_by: Option<String> = row.get(8)?;
    let role: Option<String> = row.get(9)?;
    Ok(Some(OpenAgent {
        director: role.as_deref() == Some(DIRECTOR),
        director_agent: row.get(10)?,
        id,
        project_id,
        project_name: row.get(2)?,
        number: row.get(3)?,
        name: row.get(4)?,
        title: row.get(5)?,
        harness: Harness::parse(&harness),
        stage: Stage::parse(&stage).unwrap_or(Stage::History),
        spawned_by: spawned_by.and_then(|s| s.parse().ok()),
    }))
}

fn ask_json(ask: &RoomAsk) -> serde_json::Value {
    serde_json::json!({
        "post_id": ask.post_id, "asker": ask.asker.key(), "asked": ask.asked.key(), "state": ask.state.as_str(),
        "created_at": ask.created_at, "ended_at": ask.ended_at, "asker_card": ask.asker_card, "asked_card": ask.asked_card,
    })
}

fn post_json(stored: &StoredPost) -> serde_json::Value {
    let post = stored.post();
    let keys = |ids: &[MemberId]| ids.iter().map(MemberId::key).collect::<Vec<_>>();
    let mut shown = serde_json::json!({
        "id": post.id, "kind": post.kind.as_str(), "author": post.author.key(), "to": keys(&post.to), "text": post.text,
        "transcribed": post.transcribed, "chain": keys(&post.chain), "answers": post.answers, "ending": post.ending.map(Ending::as_str),
        "at": post.at,
    });
    // The pictures that went with it, by the ids they are kept under with the room.
    if !post.pictures.is_empty() {
        shown["pictures"] = serde_json::json!(post.pictures.iter().map(|sha| picture_id(sha)).collect::<Vec<Uuid>>());
    }
    // Its files too, each with the name the post gives it.
    if !post.files.is_empty() {
        shown["files"] = post.files.iter().map(|file| serde_json::json!({ "id": picture_id(&file.sha256), "name": file.name })).collect();
    }
    shown
}

/// A room as the Apps list it: its record and when it last had a post.
fn room_summary(db: &Connection, signed: &SignedRoom) -> rusqlite::Result<serde_json::Value> {
    let last: Option<i64> = db.query_row("SELECT MAX(at) FROM room_posts WHERE room_id = ?1", [signed.room.id.to_string()], |row| row.get(0))?;
    Ok(serde_json::json!({
        "id": signed.room.id, "version": signed.room.version, "name": signed.room.name, "closed": signed.room.closed,
        "record": signed, "last_post_at": last,
    }))
}

pub(crate) async fn list_rooms(State(store): State<CardStore>) -> ApiResult<Json<Vec<serde_json::Value>>> {
    let rooms = store.rooms().map_err(|error| ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let db = store.db.lock().expect("database lock");
    let listed = rooms.iter().map(|room| room_summary(&db, room)).collect::<Result<Vec<_>, _>>()?;
    Ok(Json(listed))
}

/// How many of a room's newest posts an App is shown.
const POSTS_SHOWN: usize = 400;

pub(crate) async fn get_room(State(store): State<CardStore>, Path(id): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    let Ok(room) = id.parse::<Uuid>() else { return fail(StatusCode::NOT_FOUND, "no such room") };
    let internal = |error: anyhow::Error| ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string());
    let Some((record, _)) = store.room(room).map_err(internal)? else { return fail(StatusCode::NOT_FOUND, "this machine is not in that room") };
    let posts = store.room_posts(room, 0, POSTS_SHOWN).map_err(internal)?;
    let asks = store.room_asks(room, false).map_err(internal)?;
    let db = store.db.lock().expect("database lock");
    let machine: Option<String> = db.query_row("SELECT id FROM machines LIMIT 1", [], |row| row.get(0)).optional()?;
    let members = CardStore::member_states(&db, room)?;
    let mut statement = db.prepare("SELECT machine_id, problem FROM room_reach WHERE room_id = ?1")?;
    let reach = statement
        .query_map([room.to_string()], |row| Ok(serde_json::json!({ "machine_id": row.get::<_, String>(0)?, "problem": row.get::<_, String>(1)? })))?
        .collect::<Result<Vec<_>, _>>()?;
    let mut summary = room_summary(&db, &record)?;
    summary["machine_id"] = serde_json::json!(machine);
    summary["posts"] = serde_json::json!(posts.iter().map(post_json).collect::<Vec<_>>());
    summary["asks"] = serde_json::json!(asks.iter().map(ask_json).collect::<Vec<_>>());
    summary["members"] = serde_json::json!(members);
    summary["reach"] = serde_json::json!(reach);
    Ok(Json(summary))
}
