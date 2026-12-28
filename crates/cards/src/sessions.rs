//! Cards made from Project Agent sessions that started outside UniMatrix, such
//! as in a terminal, and what a phone is told when a Card needs its user.

use super::*;
use unimatrix_protocol::Alert;

/// A request for a secret that waits for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaitingSecret {
    pub card_id: Uuid,
    pub project_name: String,
    pub title: String,
    pub ask: Ask,
    /// When the Card last changed, which is when it came to wait, in seconds since 1970.
    pub since: i64,
}

/// One message read from a Project Agent session on the machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionMessage {
    /// The user typed it. Otherwise the Project Agent wrote it.
    pub from_user: bool,
    pub text: String,
}

/// A Card's session, as the Bridge Service needs it to open or follow it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardSession {
    pub project_id: Uuid,
    pub session_id: String,
    pub stage: Stage,
    /// The agent program the session is in. None for one this machine never noted, which is in its
    /// project's agent: a conversation from before conversations kept theirs.
    pub harness: Option<Harness>,
}

/// The start of a plan as one plain line: its lines before any heading, up to five,
/// which the agent is asked to make what will change. The App shows the same.
pub(crate) fn plan_gist(plan: &str) -> String {
    let mut kept: Vec<String> = Vec::new();
    for line in plan.lines().map(str::trim) {
        if line.starts_with('#') {
            if kept.is_empty() {
                continue;
            }
            break;
        }
        if !line.is_empty() {
            kept.push(line.trim_start_matches(['-', '*']).trim().replace("**", "").replace('`', ""));
        }
        if kept.len() == 5 {
            break;
        }
    }
    kept.join(" ")
}

/// A plan's title: its first heading or line, without "Plan:", or else `fallback`, its conversation's
/// title. It names the board card a plan becomes, so the Done card and the alert both read the plan's
/// first line. The App names a plan put on the board for later by the same
/// rule (`planTitle` in board.js), since that card is made there.
pub(crate) fn plan_title(plan: &str, fallback: &str) -> String {
    let line = plan.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    let mut title = line.trim_start_matches('#').trim_start();
    if title.get(..4).is_some_and(|word| word.eq_ignore_ascii_case("plan")) {
        let rest = title[4..].trim_start();
        if let Some(after) = rest.strip_prefix([':', '-', '–']) {
            title = after.trim_start();
        }
    }
    let title: String = title.chars().filter(|c| !matches!(c, '*' | '`' | '_')).collect();
    let title = if title.trim().is_empty() { fallback } else { title.trim() };
    unimatrix_protocol::cut(title, MAX_TITLE_CHARS)
}

/// A Card is no place for a whole day's terminal session, so only its end is kept.
const MAX_TAKEN_MESSAGES: usize = 80;
const MAX_MESSAGE_CHARS: usize = 20_000;

fn add_session_messages(db: &Connection, card_id: &str, messages: &[SessionMessage]) -> rusqlite::Result<()> {
    for message in messages {
        let role = if message.from_user { "reply" } else { "project_agent" };
        add_message(db, card_id, role, &unimatrix_protocol::cut(&message.text, MAX_MESSAGE_CHARS))?;
    }
    if let Some(last) = messages.iter().rev().find(|message| !message.from_user) {
        db.execute(
            "UPDATE cards SET last_agent_message = ?1 WHERE id = ?2",
            params![unimatrix_protocol::cut(&last.text, MAX_MESSAGE_CHARS), card_id],
        )?;
    }
    Ok(())
}

impl CardStore {
    /// Makes a Card of a session that started outside UniMatrix. It waits in Your
    /// turn, so the next reply continues the session. Returns the Card's id.
    pub fn adopt_session(
        &self,
        project_id: Uuid,
        session_id: &str,
        title: &str,
        messages: &[SessionMessage],
    ) -> anyhow::Result<Uuid> {
        let mut db = self.db.lock().expect("database lock");
        let tx = db.transaction()?;
        let (machine_id, project_name): (String, String) = tx
            .query_row(
                "SELECT machine_id, name FROM projects WHERE id = ?1",
                [project_id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| anyhow::anyhow!("project not found"))?;
        let id = Uuid::new_v4();
        let at = now();
        // The first thing the user asked is the task, so it serves as the brief.
        let brief = messages.iter().find(|message| message.from_user).map(|message| message.text.trim()).unwrap_or_default();
        let title = match unimatrix_protocol::cut(title, 120) {
            title if title.is_empty() => "Terminal session".to_string(),
            title => title,
        };
        tx.execute(
            "INSERT INTO cards (id, account_id, project_id, machine_id, project_name, title, brief, stage, session_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
            params![
                id.to_string(),
                OWNER,
                project_id.to_string(),
                machine_id,
                project_name,
                title,
                unimatrix_protocol::cut(brief, 8_000),
                Stage::YourTurn.as_str(),
                session_id,
                at
            ],
        )?;
        let kept = &messages[messages.len().saturating_sub(MAX_TAKEN_MESSAGES)..];
        add_session_messages(&tx, &id.to_string(), kept)?;
        tx.commit()?;
        drop(db);
        self.changed();
        Ok(id)
    }

    /// Adds what was said in a Card's session since the Card last saw it, such as
    /// in a terminal. A finished Card that was carried on there is back with the user.
    /// A Director's takes nothing from a terminal and never comes back that way: its switch decides.
    pub fn catch_up(&self, card_id: Uuid, messages: &[SessionMessage]) -> anyhow::Result<()> {
        if messages.is_empty() {
            return Ok(());
        }
        let mut db = self.db.lock().expect("database lock");
        let tx = db.transaction()?;
        let id = card_id.to_string();
        let role: Option<String> = tx.query_row("SELECT role FROM cards WHERE id = ?1", [&id], |row| row.get(0)).optional()?.flatten();
        if role.is_some() {
            return Ok(());
        }
        add_session_messages(&tx, &id, messages)?;
        tx.execute(
            "UPDATE cards SET stage = CASE WHEN stage = ?1 THEN ?2 ELSE stage END,
                 outcome = CASE WHEN stage = ?1 THEN NULL ELSE outcome END, updated_at = ?3
             WHERE id = ?4",
            params![Stage::History.as_str(), Stage::YourTurn.as_str(), now(), id],
        )?;
        tx.commit()?;
        drop(db);
        self.changed();
        Ok(())
    }

    /// Whether a Card is in History.
    pub fn in_history(&self, card_id: Uuid) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        let stage: Option<String> = db.query_row("SELECT stage FROM cards WHERE id = ?1", [card_id.to_string()], |row| row.get(0)).optional()?;
        Ok(stage.as_deref() == Some(Stage::History.as_str()))
    }

    /// A finished conversation whose session is open in a terminal again is one of its project's agents: it is
    /// back with the user, numbered among the project's open ones. A room's stays where it is, and so does a
    /// Director's, which only its project's switch brings back. Says whether it came back.
    pub fn bring_back(&self, card_id: Uuid) -> anyhow::Result<bool> {
        let back = self.db.lock().expect("database lock").execute(
            "UPDATE cards SET stage = ?2, outcome = NULL, updated_at = ?3 WHERE id = ?4 AND stage = ?1 AND room_id IS NULL AND role IS NULL",
            params![Stage::History.as_str(), Stage::YourTurn.as_str(), now(), card_id.to_string()],
        )? > 0;
        if back {
            self.changed();
        }
        Ok(back)
    }

    /// After a restart no agent is waiting any more: what one asked can no longer be answered. A card request was the
    /// Bridge Service's to ask, so its question only comes off, to be asked again. The one about a project's own start-up
    /// commands stays: no agent waits on it, and its answer counts as before.
    pub fn forget_asks(&self) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        let waiting: Vec<String> = {
            let mut statement = db.prepare("SELECT id FROM cards WHERE ask <> '' AND COALESCE(role, '') <> ?1")?;
            let rows = statement.query_map([crate::requests::STARTUP], |row| row.get(0))?.collect::<Result<_, _>>()?;
            rows
        };
        for id in &waiting {
            if crate::requests::hide(&db, id)? {
                continue;
            }
            add_message(&db, id, "system", "The machine restarted while the Project Agent waited for you. Send it a message to carry on.")?;
            stopped(&db, id)?;
        }
        drop(db);
        if !waiting.is_empty() {
            self.changed();
        }
        Ok(())
    }

    /// The requests for secrets that wait for the user, oldest first: each Card, its project's
    /// name, its title and what it asks.
    pub fn secret_asks(&self) -> anyhow::Result<Vec<WaitingSecret>> {
        let db = self.db.lock().expect("database lock");
        let mut statement = db.prepare("SELECT id, project_name, title, ask, updated_at FROM cards WHERE ask <> '' ORDER BY updated_at")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, String>(3)?, row.get::<_, i64>(4)?))
        })?;
        let mut waiting = Vec::new();
        for row in rows {
            let (card, project_name, title, ask, since) = row?;
            let Ok(ask) = serde_json::from_str::<Ask>(&ask) else { continue };
            let AskKind::Permission { secret: Some(_), .. } = &ask.kind else { continue };
            let Ok(card_id) = card.parse() else { continue };
            waiting.push(WaitingSecret { card_id, project_name, title, ask, since });
        }
        Ok(waiting)
    }

    /// Takes a request off its Card once it has been answered on the machine itself. False when
    /// the Card no longer waits for `ask`.
    pub fn answered(&self, card_id: Uuid, ask: &str) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        let waiting: Option<String> = db.query_row("SELECT ask FROM cards WHERE id = ?1", [card_id.to_string()], |row| row.get(0)).optional()?;
        let matches = waiting.and_then(|waiting| serde_json::from_str::<Ask>(&waiting).ok()).is_some_and(|waiting| waiting.id == ask);
        if matches {
            db.execute("UPDATE cards SET ask = '' WHERE id = ?1", [card_id.to_string()])?;
            set_stage(&db, &card_id.to_string(), Stage::Running, None)?;
            drop(db);
            self.changed();
        }
        Ok(matches)
    }

    /// After a restart no terminal is followed any more, so none is shown as open.
    pub fn clear_terminals(&self) -> anyhow::Result<()> {
        self.db.lock().expect("database lock").execute("UPDATE cards SET terminal = 0 WHERE terminal = 1", [])?;
        Ok(())
    }

    /// Notes whether a Card's session is open in a terminal on the machine.
    pub fn set_terminal(&self, card_id: Uuid, open: bool) -> anyhow::Result<()> {
        self.db
            .lock()
            .expect("database lock")
            .execute("UPDATE cards SET terminal = ?1 WHERE id = ?2", params![open, card_id.to_string()])?;
        self.changed();
        Ok(())
    }

    /// Notes that someone who may only plan wrote in this conversation or drew on its whiteboard:
    /// board edits made by its agent from now on need the owner's check before a Director may hand the card out.
    pub fn mark_plan_steered(&self, card_id: Uuid) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        db.execute("UPDATE cards SET plan_steered = 1 WHERE id = ?1", [card_id.to_string()])?;
        Ok(())
    }

    /// Whether someone who may only plan has written in this conversation or drawn on its whiteboard.
    pub fn is_plan_steered(&self, card_id: Uuid) -> bool {
        let db = self.db.lock().expect("database lock");
        db.query_row("SELECT plan_steered FROM cards WHERE id = ?1", [card_id.to_string()], |row| row.get(0))
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false)
    }

    /// A Card's title, as the App shows it.
    pub fn title_of(&self, card_id: Uuid) -> anyhow::Result<Option<String>> {
        let db = self.db.lock().expect("database lock");
        Ok(db.query_row("SELECT title FROM cards WHERE id = ?1", [card_id.to_string()], |row| row.get(0)).optional()?)
    }

    /// The name the last person who wrote or pressed in a conversation signed with, if any did: whom
    /// what the machine tells its agent on its own is about.
    pub fn last_author(&self, card_id: Uuid) -> anyhow::Result<Option<String>> {
        let db = self.db.lock().expect("database lock");
        Ok(db
            .query_row(
                "SELECT author FROM messages WHERE card_id = ?1 AND role = 'reply' AND COALESCE(author, '') <> '' ORDER BY id DESC LIMIT 1",
                [card_id.to_string()],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn has_open_codex_desk(&self, project: Uuid) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM cards WHERE project_id = ?1 AND stage <> 'history' AND agent_harness = 'codex')",
            [project.to_string()], |row| row.get(0),
        )?)
    }

    pub fn agent_harness(&self, card: Uuid) -> anyhow::Result<Option<Harness>> {
        let db = self.db.lock().expect("database lock");
        let value: Option<String> = db.query_row(
            "SELECT agent_harness FROM cards WHERE id = ?1", [card.to_string()], |row| row.get(0),
        ).optional()?.flatten();
        Ok(value.as_deref().and_then(Harness::parse))
    }

    pub fn pin_fresh(&self, card: Uuid, harness: Harness, model: Option<&str>) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        Ok(db.execute("UPDATE cards SET agent_harness = ?2, agent_model = ?3, agent_effort = NULL, last_effort = NULL WHERE id = ?1 AND COALESCE(session_id, '') = ''",
            params![card.to_string(), harness.as_str(), model])? == 1)
    }

    pub fn agent_model(&self, card: Uuid) -> anyhow::Result<Option<String>> {
        let db = self.db.lock().expect("database lock");
        let value: Option<String> = db.query_row(
            "SELECT agent_model FROM cards WHERE id = ?1", [card.to_string()], |row| row.get(0),
        ).optional()?.flatten();
        Ok(value.filter(|s| !s.trim().is_empty()))
    }

    pub fn agent_effort(&self, card: Uuid) -> anyhow::Result<Option<String>> {
        let db = self.db.lock().expect("database lock");
        let value: Option<String> = db.query_row(
            "SELECT agent_effort FROM cards WHERE id = ?1", [card.to_string()], |row| row.get(0),
        ).optional()?.flatten();
        Ok(value.as_deref().and_then(unimatrix_protocol::effort_clean).map(str::to_string))
    }

    /// Remember even a level newer than the pickers know, without moving the conversation in History.
    pub fn set_last_effort(&self, card: Uuid, effort: Option<&str>) -> anyhow::Result<bool> {
        let changed = self.db.lock().expect("database lock").execute(
            "UPDATE cards SET last_effort = ?2 WHERE id = ?1 AND last_effort IS NOT ?2",
            params![card.to_string(), effort],
        )? > 0;
        if changed {
            self.changed();
        }
        Ok(changed)
    }

    pub fn session_of(&self, card_id: Uuid) -> anyhow::Result<Option<CardSession>> {
        let db = self.db.lock().expect("database lock");
        let found: Option<(String, Option<String>, String, Option<String>)> = db
            .query_row(
                "SELECT project_id, session_id, stage, harness FROM cards WHERE id = ?1",
                [card_id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        Ok(found.and_then(|(project, session, stage, harness)| {
            Some(CardSession {
                project_id: project.parse().ok()?,
                session_id: session.filter(|id| !id.is_empty())?,
                stage: Stage::parse(&stage).unwrap_or(Stage::History),
                harness: harness.as_deref().and_then(Harness::parse),
            })
        }))
    }

    /// Notes the agent program a Card's agent was started in. Its session, once there is one, is in it,
    /// so the Card carries on in it whatever its project's agent becomes. A start that never got a
    /// session is noted again at the next start.
    pub fn set_harness(&self, card_id: Uuid, harness: Harness) -> anyhow::Result<()> {
        let changed = self
            .db
            .lock()
            .expect("database lock")
            .execute(
                "UPDATE cards SET harness = ?1 WHERE id = ?2 AND harness IS NOT ?1",
                params![harness.as_str(), card_id.to_string()],
            )?;
        if changed > 0 {
            self.changed();
        }
        Ok(())
    }

    /// Whether a Card talks to its project's agent. One whose session is in another agent program,
    /// from before the project got its agent, is carried on only by the user opening it.
    pub fn keeps_projects_agent(&self, card_id: Uuid) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        Ok(super::tasks::keeps_projects_agent(&db, &card_id.to_string())?)
    }

    /// Notes the agent programs this machine offers its projects, which the Apps let the user switch between.
    pub fn set_offered(&self, harnesses: &[Harness]) -> anyhow::Result<()> {
        let names = harnesses.iter().map(|harness| harness.as_str()).collect::<Vec<_>>().join(",");
        let changed = self
            .db
            .lock()
            .expect("database lock")
            .execute("UPDATE machines SET offered = ?1 WHERE offered IS NOT ?1", [names])?;
        if changed > 0 {
            self.changed();
        }
        Ok(())
    }

    /// What a phone is told about a Card, if the Card is waiting for its user: the
    /// Project Agent has finished its turn, asks something, or stopped with an error.
    /// A note for the phones about a Card that does not wait for the user, such as a secret its agent used.
    pub fn notice(&self, card_id: Uuid, text: &str, asking: &str) -> anyhow::Result<Option<Alert>> {
        let db = self.db.lock().expect("database lock");
        let Ok(card) = load_card(&db, OWNER, &card_id.to_string()) else {
            return Ok(None);
        };
        Ok(Some(
            Alert {
                card_id,
                title: card.title,
                project: card.project_name,
                stage: card.stage,
                outcome: card.outcome,
                text: text.to_string(),
                asking: Some(asking.to_string()),
                room_id: None,
            }
            .shortened(),
        ))
    }

    pub fn alert(&self, card_id: Uuid) -> anyhow::Result<Option<Alert>> {
        let db = self.db.lock().expect("database lock");
        let Ok(card) = load_card(&db, OWNER, &card_id.to_string()) else {
            return Ok(None);
        };
        let kind: String = db.query_row("SELECT kind FROM cards WHERE id = ?1", [&card.id], |row| row.get(0))?;
        if kind != "task" || card.stage() != Stage::YourTurn {
            return Ok(None);
        }
        // A plan held for a Director waits on it, not on the user, who hears of it if it comes to them.
        if card.ask_with.is_some() {
            return Ok(None);
        }
        // A card request is told once, as it is first shown, and not again as each of its Director's turns ends.
        let ask = card.ask.as_ref().filter(|ask| !is_card_request(&ask.id));
        // A room's conversation ends turns the agents started among themselves: the user hears of a
        // plan, a question or a permission there, and of an answer to them, which the room says.
        if card.room_id.is_some() && ask.is_none() {
            return Ok(None);
        }
        let last: Option<(String, String)> = db
            .query_row("SELECT role, text FROM messages WHERE card_id = ?1 ORDER BY id DESC LIMIT 1", [&card.id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        // A board card that ended in this turn, after the turn began, says how it ended. Work left
        // open is the user's turn like any other.
        let turn_at: Option<i64> = db.query_row("SELECT turn_at FROM cards WHERE id = ?1", [&card.id], |row| row.get(0))?;
        let ended = card
            .task_end
            .as_ref()
            .filter(|end| turn_at.is_none_or(|began| end.at > began))
            .and_then(|end| ["done", "unfinished"].into_iter().find(|how| *how == end.how));
        let (asking, text) = match ask {
            Some(Ask { kind: AskKind::Question { questions }, .. }) => {
                (Some("question"), questions.iter().map(|question| question.question.as_str()).collect::<Vec<_>>().join(" "))
            }
            Some(Ask { kind: AskKind::Plan { plan }, .. }) => (Some("plan"), plan_gist(plan)),
            // Never the commands themselves, which would land on a lock screen.
            Some(Ask { id, .. }) if id.starts_with(crate::STARTUP_ASK) => (Some("permission"), "Trust this project's own start-up commands?".to_string()),
            Some(Ask { kind: AskKind::Permission { action, secret }, .. }) => (Some(if secret.is_some() { "secret" } else { "permission" }), action.clone()),
            None => match last {
                Some((role, text)) if role == "system" => (ended, text),
                _ => (ended, card.last_agent_message.clone().unwrap_or_default()),
            },
        };
        // Board work that ended is named as its card is, as the App says it aloud, rather than by the conversation.
        let title = match (&card.task_end, asking) {
            (Some(end), Some("done" | "unfinished")) if end.more > 0 => format!("{} and {} more", end.title, end.more),
            (Some(end), Some("done" | "unfinished")) => end.title.clone(),
            _ => card.title,
        };
        Ok(Some(
            Alert {
                card_id,
                title,
                project: card.project_name,
                stage: card.stage,
                outcome: card.outcome,
                text,
                asking: asking.map(str::to_string),
                room_id: None,
            }
            .shortened(),
        ))
    }
}
