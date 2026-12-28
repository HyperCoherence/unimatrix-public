//! What the project's agents may look up of its earlier conversations: which there are, History included, and what was
//! said in one, read back from its end. It only reads. Rooms' conversations, quota cards and conversations nothing was
//! said in are left out here, for every caller.

use super::*;
use crate::rooms::open_agent_from_row;

/// How many messages are read from the database at a time. The database is free for others between two reads.
const AT_ONCE: i64 = 100;

/// A conversation as it is looked up.
#[derive(Clone, Debug)]
pub struct Recalled {
    /// Its agent, with its project, title, stage and agent program.
    pub agent: OpenAgent,
    /// The agent program's own session behind it, if it has one.
    pub session_id: Option<String>,
    /// How it ended, for one in History.
    pub outcome: Option<Outcome>,
    pub started_at: i64,
    /// When the last thing in it was said.
    pub last_at: i64,
}

/// One message of a conversation, whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecalledMessage {
    /// Its number, which rises through every conversation on the machine.
    pub id: i64,
    pub role: String,
    pub text: String,
    pub created_at: i64,
    /// Who wrote it, for a person's message whose App named them.
    pub author: Option<String>,
}

/// The conversations that may be looked up, each a row [`recalled_from_row`] reads.
macro_rules! recalled {
    ($which:literal) => {
        concat!(
            "SELECT c.id, c.project_id, COALESCE(p.name, c.project_name), c.number, c.agent_name, c.title,
                    CASE WHEN COALESCE(c.session_id, '') <> '' THEN COALESCE(c.harness, p.harness, '')
                         ELSE COALESCE(c.agent_harness, p.harness, '') END,
                    c.stage, c.spawned_by, c.role, ",
            started_by_director!(),
            ", NULLIF(c.session_id, ''), c.outcome, c.created_at,
               (SELECT m.created_at FROM messages m WHERE m.card_id = c.id ORDER BY m.id DESC LIMIT 1) AS last_at
             FROM cards c LEFT JOIN projects p ON p.id = c.project_id
             WHERE c.account_id = ?1 AND c.project_id = ?2 AND c.kind = 'task' AND c.room_id IS NULL AND COALESCE(c.role, '') NOT IN ('quota', 'startup')
               AND EXISTS (SELECT 1 FROM messages m WHERE m.card_id = c.id)",
            $which
        )
    };
}

fn recalled_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Option<Recalled>> {
    let Some(agent) = open_agent_from_row(row)? else { return Ok(None) };
    let outcome: Option<String> = row.get(12)?;
    Ok(Some(Recalled {
        agent,
        session_id: row.get(11)?,
        outcome: outcome.and_then(|outcome| [Outcome::Done, Outcome::Failed, Outcome::Cancelled].into_iter().find(|known| known.as_str() == outcome)),
        started_at: row.get(13)?,
        last_at: row.get(14)?,
    }))
}

fn message_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RecalledMessage> {
    Ok(RecalledMessage { id: row.get(0)?, role: row.get(1)?, text: row.get(2)?, created_at: row.get(3)?, author: row.get(4)? })
}

impl CardStore {
    /// A project's conversations with something said in them, those in History too, last active first.
    pub fn recall(&self, project: Uuid) -> anyhow::Result<Vec<Recalled>> {
        let db = self.db.lock().expect("database lock");
        let mut statement = db.prepare(recalled!(" ORDER BY last_at DESC, c.created_at DESC, c.id"))?;
        let rows = statement.query_map(params![OWNER, project.to_string()], recalled_from_row)?.collect::<Result<Vec<_>, _>>()?;
        Ok(rows.into_iter().flatten().collect())
    }

    /// One of them, by its ID. `None` for one of another project, as for one there never was.
    pub fn recall_one(&self, project: Uuid, card: Uuid) -> anyhow::Result<Option<Recalled>> {
        let db = self.db.lock().expect("database lock");
        let found = db
            .query_row(recalled!(" AND c.id = ?3"), params![OWNER, project.to_string(), card.to_string()], recalled_from_row)
            .optional()?;
        Ok(found.flatten())
    }

    /// The conversation an agent program's session belongs to now, of any project and any kind, so that what holds for
    /// the conversation holds for its session.
    pub fn conversation_of_session(&self, session: &str) -> anyhow::Result<Option<Uuid>> {
        let db = self.db.lock().expect("database lock");
        let found: Option<String> = db.query_row("SELECT id FROM cards WHERE session_id = ?1 LIMIT 1", [session], |row| row.get(0)).optional()?;
        Ok(found.map(|id| id.parse::<Uuid>()).transpose()?)
    }

    /// Goes back through what was said in a conversation, the newest first, from the message before `before` or from the
    /// end, for as long as `each` asks for more. Says whether it came to the first message. `each` runs with the
    /// database free, so it may take its time.
    pub fn recall_back(&self, card: Uuid, before: Option<i64>, mut each: impl FnMut(RecalledMessage) -> bool) -> anyhow::Result<bool> {
        let mut before = before.unwrap_or(i64::MAX);
        loop {
            let read = {
                let db = self.db.lock().expect("database lock");
                let mut statement = db.prepare("SELECT id, role, text, created_at, author FROM messages WHERE card_id = ?1 AND id < ?2 ORDER BY id DESC LIMIT ?3")?;
                let rows = statement.query_map(params![card.to_string(), before, AT_ONCE], message_from_row)?.collect::<Result<Vec<_>, _>>()?;
                rows
            };
            let Some(oldest) = read.last().map(|message| message.id) else { return Ok(true) };
            for message in read {
                if !each(message) {
                    return Ok(false);
                }
            }
            before = oldest;
        }
    }

    /// One message of a conversation, by its number.
    pub fn recall_message(&self, card: Uuid, id: i64) -> anyhow::Result<Option<RecalledMessage>> {
        let db = self.db.lock().expect("database lock");
        Ok(db
            .query_row("SELECT id, role, text, created_at, author FROM messages WHERE card_id = ?1 AND id = ?2", params![card.to_string(), id], message_from_row)
            .optional()?)
    }

    /// The Director's conversation this one took the place of (`renew_director`), with when the last thing in it was
    /// said. `None` for one that took no other's place.
    pub fn director_before(&self, card: Uuid) -> anyhow::Result<Option<(Uuid, i64)>> {
        let db = self.db.lock().expect("database lock");
        let found: Option<(String, i64)> = db
            .query_row(
                "SELECT c.id, COALESCE((SELECT m.created_at FROM messages m WHERE m.card_id = c.id ORDER BY m.id DESC LIMIT 1), c.updated_at)
                 FROM cards c WHERE c.replaced_by = ?1",
                [card.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(found.map(|(id, at)| id.parse::<Uuid>().map(|id| (id, at))).transpose()?)
    }
}
