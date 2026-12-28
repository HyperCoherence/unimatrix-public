//! The cards other agents asked a project's Director for. The Bridge Service puts each to the owner on the Director's
//! Card, one at a time, oldest first, and only the owner's answer adds one to the board. A request is kept as the
//! owner reads it, and only whether they were told of it changes: what they approve is what is added.

use super::*;

/// What the id of such a question starts with. No question of an agent's does.
const PREFIX: &str = "card-";
/// The longest note a request takes. A longer one is refused rather than cut: the owner reads all of what they approve.
const MAX_REQUEST_NOTE_CHARS: usize = 1_000;
/// The most requests a project has open at once.
const MOST_REQUESTS: i64 = 5;

/// A card another agent asked a project's Director for, which waits for the owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardRequest {
    /// The id of the question that puts it to the owner.
    pub id: String,
    pub project: Uuid,
    /// Who asked, by the Bridge Service's own record.
    pub asker: String,
    pub title: String,
    pub note: String,
    /// The column it goes to: `ideas` or `todo`.
    pub lane: String,
    /// The owner's phones were told of it.
    pub told: bool,
}

/// Whether a question with this id puts a card another agent asked for to the owner. The Bridge Service asks it, not
/// the Director, so no agent waits on its answer.
pub fn is_card_request(ask: &str) -> bool {
    ask.starts_with(PREFIX)
}

/// What the id of the question whether to trust a project's own start-up commands begins with. The SHA-256 of the text it
/// shows follows, so the answer signs what was on the screen.
pub const STARTUP_ASK: &str = "trust-";

/// The role of the Card that question is put on.
pub(crate) const STARTUP: &str = "startup";

const REQUEST_COLUMNS: &str = "id, project_id, asker, title, note, lane, told";

fn request_from_row(row: &rusqlite::Row) -> rusqlite::Result<CardRequest> {
    Ok(CardRequest {
        id: row.get(0)?,
        project: row.get::<_, String>(1)?.parse().unwrap_or_default(),
        asker: row.get(2)?,
        title: row.get(3)?,
        note: row.get(4)?,
        lane: row.get(5)?,
        told: row.get(6)?,
    })
}

pub(crate) fn create_table(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS quota_requests (
             id TEXT PRIMARY KEY, subject TEXT UNIQUE NOT NULL, revision TEXT NOT NULL, project TEXT NOT NULL, card TEXT,
             options TEXT NOT NULL, decision TEXT, signer TEXT, told INTEGER NOT NULL DEFAULT 0);
         CREATE TABLE IF NOT EXISTS quota_spawns (id TEXT PRIMARY KEY, asker TEXT NOT NULL, project TEXT NOT NULL, intent TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS card_requests (
             id TEXT PRIMARY KEY, project_id TEXT NOT NULL, asker TEXT NOT NULL, title TEXT NOT NULL,
             note TEXT NOT NULL, lane TEXT NOT NULL, created_at INTEGER NOT NULL, told INTEGER NOT NULL DEFAULT 0);
         CREATE INDEX IF NOT EXISTS card_requests_by_project ON card_requests (project_id, created_at);",
    )
}

/// What a Card asks, as it is kept.
fn ask_on(db: &Connection, card: &str) -> rusqlite::Result<Option<Ask>> {
    let ask: Option<String> = db.query_row("SELECT ask FROM cards WHERE id = ?1", [card], |row| row.get(0)).optional()?;
    Ok(ask.and_then(|ask| serde_json::from_str(&ask).ok()))
}

/// Whether a question is its agent's own, rather than one the Bridge Service put on the Card itself.
fn is_own(ask: &Ask) -> bool {
    !is_card_request(&ask.id) && !ask.id.starts_with("quota-") && !ask.id.starts_with(STARTUP_ASK)
}

/// Whether a Card shows a question of its agent's own.
pub(crate) fn asks_itself(db: &Connection, card: &str) -> rusqlite::Result<bool> {
    Ok(ask_on(db, card)?.is_some_and(|ask| is_own(&ask)))
}

/// Takes a Bridge question off a Card, and leaves any other ask there. Says whether one was there.
pub(crate) fn hide(db: &Connection, card: &str) -> rusqlite::Result<bool> {
    if !ask_on(db, card)?.is_some_and(|ask| !is_own(&ask)) {
        return Ok(false);
    }
    db.execute("UPDATE cards SET ask = '', updated_at = ?1 WHERE id = ?2", params![now(), card])?;
    Ok(true)
}

impl CardStore {
    pub fn quota_card(&self, project: Uuid) -> anyhow::Result<Uuid> {
        self.card_for(project, "quota", "Usage floor")
    }

    /// The Card a project's question about its own start-up commands is put on.
    pub fn startup_card(&self, project: Uuid) -> anyhow::Result<Uuid> {
        self.card_for(project, STARTUP, "Start-up commands")
    }

    /// The project's open Card for questions of the Bridge Service's own, made if there is none. No agent works in it.
    fn card_for(&self, project: Uuid, role: &str, title: &str) -> anyhow::Result<Uuid> {
        let db = self.db.lock().expect("database lock");
        let project = project.to_string();
        let card: Option<String> = db.query_row("SELECT id FROM cards WHERE project_id = ?1 AND role = ?2 AND stage <> 'history'", [project.as_str(), role], |r| r.get(0)).optional()?;
        if let Some(card) = card { return Ok(card.parse()?); }
        let id = Uuid::new_v4();
        anyhow::ensure!(db.execute("INSERT INTO cards (id, account_id, project_id, machine_id, project_name, title, stage, created_at, updated_at, role)
            SELECT ?1, ?2, id, machine_id, name, ?6, ?3, ?4, ?4, ?7 FROM projects WHERE id = ?5",
            params![id.to_string(), OWNER, Stage::Drafting.as_str(), now(), project, title, role])? == 1, "Project unavailable");
        Ok(id)
    }

    /// The question about start-up commands is answered, or its project is gone: its Card goes to History.
    pub fn startup_over(&self, card: Uuid) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        let card = card.to_string();
        if db.execute("UPDATE cards SET ask = '' WHERE id = ?1 AND role = ?2 AND stage <> 'history'", [card.as_str(), STARTUP])? == 1 {
            set_stage(&db, &card, Stage::History, Some(Outcome::Done))?;
            drop(db);
            self.changed();
        }
        Ok(())
    }

    pub fn is_quota_card(&self, card: Uuid) -> bool {
        self.db.lock().expect("database lock").query_row("SELECT EXISTS(SELECT 1 FROM cards WHERE id = ?1 AND role = 'quota')",
            [card.to_string()], |r| r.get(0)).unwrap_or(false)
    }

    pub fn defer_spawn(&self, id: &str, asker: Uuid, project: Uuid, intent: &str) -> anyhow::Result<()> {
        self.db.lock().expect("database lock").execute("INSERT OR IGNORE INTO quota_spawns VALUES (?1, ?2, ?3, ?4)",
            params![id, asker.to_string(), project.to_string(), intent])?;
        Ok(())
    }

    pub fn deferred_spawns(&self) -> anyhow::Result<Vec<(String, String, String, String)>> {
        let db = self.db.lock().expect("database lock");
        let mut stmt = db.prepare("SELECT id, asker, project, intent FROM quota_spawns ORDER BY rowid")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn forget_spawn(&self, id: &str) -> anyhow::Result<bool> {
        Ok(self.db.lock().expect("database lock").execute("DELETE FROM quota_spawns WHERE id = ?1", [id])? == 1)
    }

    pub fn dismiss_quota(&self, card: Uuid, id: &str) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        if ask_on(&db, &card.to_string())?.is_some_and(|ask| ask.id == id && id.starts_with("quota-")) {
            db.execute("UPDATE cards SET ask = '', updated_at = ?1 WHERE id = ?2", params![now(), card.to_string()])?;
            drop(db);
            self.changed();
        }
        Ok(())
    }

    pub fn has_quota_request(&self, subject: &str) -> anyhow::Result<bool> {
        Ok(self.db.lock().expect("database lock").query_row("SELECT EXISTS(SELECT 1 FROM quota_requests WHERE subject = ?1)", [subject], |r| r.get(0))?)
    }

    pub fn clear_quota(&self, subject: &str) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        let old: Option<(String, Option<String>)> = db.query_row("SELECT id, card FROM quota_requests WHERE subject = ?1", [subject], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        if let Some((id, card)) = old {
            if let Some(card) = card {
                if ask_on(&db, &card)?.is_some_and(|ask| ask.id == id) {
                    db.execute("UPDATE cards SET ask = '', updated_at = ?1 WHERE id = ?2", params![now(), card])?;
                }
            }
            db.execute("DELETE FROM quota_requests WHERE id = ?1", [id])?;
            drop(db);
            self.changed();
        }
        Ok(())
    }

    pub fn quota_request(&self, subject: &str, revision: &str, project: Uuid, options: &[String]) -> anyhow::Result<(String, Option<String>, Option<String>, Option<String>)> {
        let db = self.db.lock().expect("database lock");
        db.execute("INSERT OR IGNORE INTO quota_requests (id, subject, revision, project, options) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![format!("quota-{}", Uuid::new_v4()), subject, revision, project.to_string(), serde_json::to_string(options)?])?;
        let row = db.query_row("SELECT id, card, decision, signer FROM quota_requests WHERE subject = ?1 AND revision = ?2 AND project = ?3",
            params![subject, revision, project.to_string()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).optional()?;
        if let Some(row) = row { return Ok(row); }
        drop(db);
        self.clear_quota(subject)?;
        anyhow::bail!("The pending work changed.")
    }

    pub fn present_quota(&self, card: Uuid, ask: &Ask) -> anyhow::Result<bool> {
        let mut db = self.db.lock().expect("database lock");
        let tx = db.transaction()?;
        let told: Option<bool> = tx.query_row("SELECT told FROM quota_requests WHERE id = ?1 AND decision IS NULL", [&ask.id], |r| r.get(0)).optional()?;
        let Some(told) = told else { return Ok(false) };
        if tx.execute("UPDATE cards SET ask = ?1, updated_at = ?2 WHERE id = ?3 AND ask = '' AND stage IN (?4, ?5) AND replaced_by IS NULL
            AND project_id = (SELECT project FROM quota_requests WHERE id = ?6)",
            params![serde_json::to_string(ask)?, now(), card.to_string(), Stage::YourTurn.as_str(), Stage::Drafting.as_str(), ask.id])? == 0 { return Ok(false); }
        let AskKind::Question { questions } = &ask.kind else { return Ok(false) };
        let labels: Vec<_> = questions.iter().flat_map(|q| q.options.iter().map(|o| o.label.as_str())).collect();
        tx.execute("UPDATE quota_requests SET card = ?1, told = 1, options = ?3 WHERE id = ?2",
            params![card.to_string(), ask.id, serde_json::to_string(&labels)?])?;
        tx.commit()?;
        drop(db);
        self.changed();
        Ok(!told)
    }

    pub fn decide_quota(&self, id: &str, project: Uuid, card: Uuid, signer: Uuid, instruction: Option<Uuid>, choice: &str) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        let current = match instruction {
            Some(sent) => db.query_row("SELECT EXISTS(SELECT 1 FROM cards WHERE id = ?1 AND current_instruction = ?2 AND stage = ?3)",
                params![card.to_string(), sent.to_string(), Stage::Queued.as_str()], |r| r.get::<_, bool>(0))?,
            None => choice == "Hold" && ask_on(&db, &card.to_string())?.is_some_and(|ask| ask.id == id),
        };
        if !current { return Ok(false); }
        let options: Option<String> = db.query_row("SELECT options FROM quota_requests WHERE id = ?1 AND project = ?2 AND card = ?3 AND decision IS NULL",
            params![id, project.to_string(), card.to_string()], |r| r.get(0)).optional()?;
        let Some(options) = options else { return Ok(false) };
        let choice = if serde_json::from_str::<Vec<String>>(&options)?.iter().any(|o| o == choice) { choice } else { "Hold" };
        Ok(db.execute("UPDATE quota_requests SET decision = ?1, signer = ?2 WHERE id = ?3 AND decision IS NULL",
            params![choice, signer.to_string(), id])? == 1)
    }

    /// Move an approved spend to the exact conversation created for that ask. Delivery consumes it.
    pub fn bind_delivery(&self, subject: &str, card: Uuid, post: Uuid, harness: Harness, model: Option<&str>) -> anyhow::Result<()> {
        self.db.lock().expect("database lock").execute("UPDATE quota_requests SET subject = ?2 WHERE subject = ?1 AND decision = 'Spend once'",
            params![subject, format!("spawn-{card}-{post}-{harness:?}-{model:?}")])?;
        Ok(())
    }

    pub fn delivery_spend(&self, card: Uuid, project: Uuid, post: Uuid, harness: Harness, model: Option<&str>) -> anyhow::Result<Option<(String, String)>> {
        let db = self.db.lock().expect("database lock");
        Ok(db.query_row("SELECT id, signer FROM quota_requests WHERE subject = ?1 AND project = ?2 AND decision = 'Spend once'",
            params![format!("spawn-{card}-{post}-{harness:?}-{model:?}"), project.to_string()], |r| Ok((r.get(0)?, r.get(1)?))).optional()?)
    }

    pub fn clear_obsolete_quota(&self, off: bool) -> anyhow::Result<()> {
        let obsolete = {
            let db = self.db.lock().expect("database lock");
            let mut rows = db.prepare("SELECT subject FROM quota_requests q WHERE ?1 OR
                (subject LIKE 'schedule-%' AND NOT EXISTS (SELECT 1 FROM tasks t WHERE 'schedule-' || t.id = q.subject AND t.lane = 'scheduled' AND t.archived_at IS NULL AND t.paused = 0 AND t.approved IS NOT NULL)) OR
                (subject LIKE 'directed-%' AND NOT EXISTS (SELECT 1 FROM directed d JOIN tasks t ON t.id = d.task_id WHERE 'directed-' || d.task_id = q.subject AND d.state = 'waiting' AND t.lane = 'next' AND t.archived_at IS NULL)) OR
                (subject LIKE 'fix-%' AND NOT EXISTS (SELECT 1 FROM directed d WHERE 'fix-' || d.task_id = q.subject AND d.quota_fix IS NOT NULL)) OR
                (subject LIKE 'director-%' AND NOT EXISTS (SELECT 1 FROM cards c WHERE 'director-' || c.id = q.subject AND c.stage <> 'history' AND c.replaced_by IS NULL))")?;
            let found = rows.query_map([off], |r| r.get::<_, String>(0))?;
            found.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for subject in obsolete { self.clear_quota(&subject)?; }
        Ok(())
    }

    pub fn claim_quota(&self, id: &str, choice: &str) -> anyhow::Result<bool> {
        Ok(self.db.lock().expect("database lock").execute("DELETE FROM quota_requests WHERE id = ?1 AND decision = ?2 AND decision <> 'Hold'", params![id, choice])? == 1)
    }

    /// Keeps a card `asker` asked `project`'s Director for, to be put to the owner. Returns it, and whether it is new:
    /// one the project has open under the same title is kept as it is. It is refused, with what to do about it, when
    /// there is no title or the owner could not read all of it.
    pub fn add_request(&self, project: Uuid, asker: &str, title: &str, note: &str, lane: &str) -> Result<(CardRequest, bool), String> {
        if !matches!(lane, "ideas" | "todo") {
            return Err("a new card goes in Ideas or To do".into());
        }
        // One line, and nothing in it that ends a quotation where the Bridge Service names the card.
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ").replace(['\u{201c}', '\u{201d}'], "'");
        let note = note.trim();
        if title.is_empty() {
            return Err("give the card a title".into());
        }
        if title.chars().count() > MAX_TITLE_CHARS {
            return Err(format!("the title is over {MAX_TITLE_CHARS} characters: shorten it"));
        }
        if note.chars().count() > MAX_REQUEST_NOTE_CHARS {
            return Err(format!("the note is over {MAX_REQUEST_NOTE_CHARS} characters, and the owner reads all of it: shorten it"));
        }
        let db = self.db.lock().expect("database lock");
        let open = requests_of(&db, project).map_err(|error| error.to_string())?;
        if let Some(asked) = open.iter().find(|open| open.title.to_lowercase() == title.to_lowercase()) {
            return Ok((asked.clone(), false));
        }
        if open.len() as i64 >= MOST_REQUESTS {
            return Err(format!("{MOST_REQUESTS} cards other agents asked for wait for an answer already"));
        }
        let request = CardRequest {
            id: format!("{PREFIX}{}", Uuid::new_v4()),
            project,
            asker: asker.to_string(),
            title,
            note: note.to_string(),
            lane: lane.to_string(),
            told: false,
        };
        db.execute(
            "INSERT INTO card_requests (id, project_id, asker, title, note, lane, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![request.id, project.to_string(), request.asker, request.title, request.note, request.lane, now()],
        )
        .map_err(|error| error.to_string())?;
        Ok((request, true))
    }

    /// The card request of a project's that is put to the owner now: its oldest.
    pub fn front_request(&self, project: Uuid) -> anyhow::Result<Option<CardRequest>> {
        let db = self.db.lock().expect("database lock");
        Ok(requests_of(&db, project)?.into_iter().next())
    }

    /// A project's open card request, by the id of its question.
    pub fn request(&self, id: &str, project: Uuid) -> anyhow::Result<Option<CardRequest>> {
        let db = self.db.lock().expect("database lock");
        Ok(requests_of(&db, project)?.into_iter().find(|request| request.id == id))
    }

    /// Takes a project's card request for good, in one step: whoever gets it answers it, and nobody after them does.
    pub fn take_request(&self, id: &str, project: Uuid) -> anyhow::Result<Option<CardRequest>> {
        let db = self.db.lock().expect("database lock");
        Ok(db
            .query_row(
                &format!("DELETE FROM card_requests WHERE id = ?1 AND project_id = ?2 RETURNING {REQUEST_COLUMNS}"),
                params![id, project.to_string()],
                request_from_row,
            )
            .optional()?)
    }

    /// Drops every card request of a project's, as its Director is switched off. Returns them, oldest first.
    pub fn drop_requests(&self, project: Uuid) -> anyhow::Result<Vec<CardRequest>> {
        let db = self.db.lock().expect("database lock");
        let open = requests_of(&db, project)?;
        db.execute("DELETE FROM card_requests WHERE project_id = ?1", [project.to_string()])?;
        Ok(open)
    }

    /// The owner's phones were told of a card request, which happens once.
    pub fn request_told(&self, id: &str) -> anyhow::Result<()> {
        self.db.lock().expect("database lock").execute("UPDATE card_requests SET told = 1 WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Puts a card request's question on its Director's Card, while the request is open and the Card is at rest and asks
    /// nothing. Says whether it did. This is no event of the Director's turn, so none is recorded: nothing it did has ended.
    pub fn show_request(&self, card: Uuid, ask: &Ask) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        let shown = db.execute(
            "UPDATE cards SET ask = ?1, updated_at = ?2 WHERE id = ?3 AND ask = '' AND stage IN (?4, ?5) AND replaced_by IS NULL
                 AND EXISTS (SELECT 1 FROM card_requests WHERE id = ?6)",
            params![serde_json::to_string(ask).expect("an ask serialises"), now(), card.to_string(), Stage::YourTurn.as_str(), Stage::Drafting.as_str(), ask.id],
        )? > 0;
        drop(db);
        if shown {
            self.changed();
        }
        Ok(shown)
    }

    /// Takes a card request's question off its Director's Card. Any other ask stays.
    pub fn hide_request(&self, card: Uuid) -> anyhow::Result<()> {
        let hidden = hide(&self.db.lock().expect("database lock"), &card.to_string())?;
        if hidden {
            self.changed();
        }
        Ok(())
    }

    /// The Bridge Service dealt with `instruction` itself, an answer to a card request, so no agent picks it up: the
    /// Card that was queued for it is at rest again. One queued for something sent since stays so.
    pub fn request_settled(&self, card: Uuid, instruction: Uuid) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        let queued: Option<bool> = db
            .query_row("SELECT stage = ?1 AND current_instruction IS ?2 FROM cards WHERE id = ?3", params![Stage::Queued.as_str(), instruction.to_string(), card.to_string()], |row| row.get(0))
            .optional()?;
        if queued != Some(true) {
            return Ok(());
        }
        stopped(&db, &card.to_string())?;
        drop(db);
        self.changed();
        Ok(())
    }

    /// Whether a conversation's agent waits on the owner. A card request on its Card is the Bridge Service's question,
    /// so the agent waits on nothing: its other work goes on.
    pub fn waits_on_owner(&self, card: Uuid) -> bool {
        self.ask_of(card).ok().flatten().is_some_and(|ask| is_own(&ask))
    }
}

/// A project's open card requests, oldest first.
fn requests_of(db: &Connection, project: Uuid) -> rusqlite::Result<Vec<CardRequest>> {
    let mut statement = db.prepare(&format!("SELECT {REQUEST_COLUMNS} FROM card_requests WHERE project_id = ?1 ORDER BY created_at, rowid"))?;
    let rows = statement.query_map([project.to_string()], request_from_row)?.collect();
    rows
}
