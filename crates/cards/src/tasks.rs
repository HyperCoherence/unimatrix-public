//! The board: each project's cards of work, from a rough idea to done. Their notes are the user's
//! words, spoken or typed. An idea keeps only its notes until it is briefed; the Bridge Service then
//! writes its brief from them and it goes to To do. The cards the user puts in Next start together,
//! once, as one task in one conversation, when the user signs a Proceed on what they say, and move
//! to Done together when that conversation's work is finished. A plan the user proceeds in a conversation
//! is a card in In progress too, so everything being worked on is on the board.

use super::*;
use crate::schedule;
use unimatrix_protocol::{sha256_hex, Schedule, ScheduleApproval, When, Who};

/// The board's columns, in order. A card reaches In progress only by Next being started, a plan proceeded
/// or its schedule coming due. Scheduled cards are listed on a page of their own rather than the board.
pub const LANES: [&str; 6] = ["ideas", "todo", "next", "scheduled", "in_progress", "done"];
/// What takes a card's schedule off until the user signs it again.
const UNAPPROVED: &str = "approved = NULL, next_at = NULL";
/// How a card's problem begins when its brief could not be written, so a brief written later clears it.
const BRIEF_FAILED: &str = "The brief could not be written";
/// The most characters a note holds. A longer one is refused, never cut.
const MAX_NOTE_CHARS: usize = 20_000;
/// What [`CardStore::brief_limit`] is while the owner set no other number.
pub const BRIEF_LIMIT: usize = 100_000;

/// One of the user's notes on a card, as said or typed.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskNote {
    pub text: String,
    #[serde(default)]
    pub spoken: bool,
    #[serde(default)]
    pub at: i64,
}

/// A conversation or agent session that executed a board card.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskSessionView {
    pub card_id: Option<String>,
    pub session_id: Option<String>,
    pub harness: Option<String>,
    pub title: Option<String>,
    pub stage: Option<String>,
    pub outcome: Option<String>,
    pub linked_at: i64,
}

/// One message from a conversation that executed a card, returned on demand to agents.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskMessage {
    pub role: String,
    pub text: String,
    pub created_at: i64,
}

/// Summary (and optional message transcript) of a conversation that executed a card.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskConversation {
    pub card_id: String,
    pub title: String,
    pub harness: Option<String>,
    pub session_id: Option<String>,
    pub stage: String,
    pub outcome: Option<String>,
    pub last_agent_message: Option<String>,
    pub messages: Vec<TaskMessage>,
}

/// A card on the board, as the Apps and the agents see it.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct TaskView {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub lane: String,
    pub position: f64,
    pub notes: Vec<TaskNote>,
    pub brief: String,
    /// The Bridge Service is writing the brief again.
    pub briefing: bool,
    /// The conversation working on it, or the last one that did.
    pub card_id: Option<String>,
    /// The conversation it came from, such as a plan put on the board for later.
    pub origin_card_id: Option<String>,
    /// Why it went back to To do, such as a turn that was stopped.
    pub problem: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub done_at: Option<i64>,
    /// Its conversation's stage, while it has one.
    pub stage: Option<String>,
    /// When it runs: an agent's proposal, or the times the user signed.
    pub schedule: Option<Schedule>,
    /// The user signed its brief and schedule as they are, so it runs at those times.
    pub approved: bool,
    /// The user paused its schedule, which keeps the times until they press Schedule again.
    pub paused: bool,
    pub next_at: Option<i64>,
    pub last_at: Option<i64>,
    /// On a run of a repeating card, the card it was made from.
    pub schedule_of: Option<String>,
    /// When the card was removed from the board and kept in card history.
    pub archived_at: Option<i64>,
    /// The executing conversation's agent session id, if started.
    pub session_id: Option<String>,
    /// The executing conversation's agent program (`claude`, `codex`, `agy`).
    pub harness: Option<String>,
    /// Optional per-card harness override (`claude`, `codex`, `agy`); `None` uses the project default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_harness: Option<String>,
    /// Optional per-card model override; `None` uses the default model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_model: Option<String>,
    /// Optional per-card reasoning effort override; `None` uses the default effort.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_effort: Option<String>,
    /// The card's project name, for cross-project history lists.
    pub project_name: Option<String>,
    /// Every conversation or session linked as an executor of this card, oldest first.
    pub sessions: Vec<TaskSessionView>,
    /// Where it stands, when the project's Director handed it out: `waiting` in Next for its turn, `working` with
    /// its agent, `review` while the Director checks it, `done`, or `owner` when it waits for the owner.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub directed: Option<String>,
    /// While it waits its turn: its batch's place among the Director's batches not through yet, the first being 1.
    /// The cards of one batch run side by side, and the batches one after another.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch: Option<i64>,
    /// While it waits for its first start and the Director named the cards it waits for, in place of its batch: the ids of
    /// those whose work is not in yet, none left once it waits only for a free place.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<Vec<String>>,
    /// The owner checked it for the project's Director to run, and it reads as it did then: the same title, and the
    /// same brief or, where it had none, the first one written.
    pub checked: bool,
    /// Written or changed by someone who may only plan: needs the owner's check before a Director may hand it out.
    #[serde(default)]
    pub needs_check: bool,
}

/// What a change may set. A card is moved to In progress only by starting it, and its schedule runs
/// only once the user signs it, which no change does: any change to the brief or the times waits for that.
#[derive(Debug, Default, Deserialize)]
pub struct TaskChange {
    pub title: Option<String>,
    pub lane: Option<String>,
    pub position: Option<f64>,
    pub brief: Option<String>,
    #[serde(default)]
    pub schedule: Option<Schedule>,
    /// Pauses its schedule. Starting it again is the user's signed press.
    #[serde(default)]
    pub paused: Option<bool>,
    /// Optional per-card execution overrides; empty string resets to project default (`NULL`).
    #[serde(default)]
    pub run_harness: Option<String>,
    #[serde(default)]
    pub run_model: Option<String>,
    #[serde(default)]
    pub run_effort: Option<String>,
}

const TASK_COLUMNS: &str = concat!("t.id, t.project_id, t.title, t.lane, t.position, t.notes, t.brief, t.briefing, t.card_id, t.origin_card_id, t.problem,
    t.created_at, t.updated_at, t.done_at, c.stage, t.schedule, t.approved IS NOT NULL, t.paused, t.next_at, t.last_at, t.schedule_of,
    t.archived_at, NULLIF(c.session_id, ''), COALESCE(NULLIF(c.harness, ''), NULLIF(c.agent_harness, ''), NULLIF(t.run_harness, ''), p.harness), p.name,
    NULLIF(t.run_harness, ''), NULLIF(t.run_model, ''), NULLIF(t.run_effort, ''), (SELECT CASE WHEN d.state = 'closed' THEN 'done' ELSE d.state END FROM directed d WHERE d.task_id = t.id),
    t.checked_title, t.checked_brief,
    (SELECT (SELECT COUNT(DISTINCT b.batch) FROM directed b WHERE b.project_id = w.project_id AND b.batch <= w.batch AND b.apart = 0
        AND (b.state IN ('waiting', 'working', 'review') OR (b.state = 'done' AND ((b.branch IS NOT NULL AND COALESCE(b.merge, '') != 'merged') OR b.fix_text IS NOT NULL))
          OR (b.is_check = 1 AND b.barrier = 1 AND b.state = 'owner' AND EXISTS (SELECT 1 FROM tasks g WHERE g.id = b.task_id AND g.lane != 'done' AND g.archived_at IS NULL))))
     FROM directed w WHERE w.task_id = t.id AND w.state = 'waiting' AND w.apart = 0),
    (SELECT ", crate::directing::still_after!(), " FROM directed d WHERE d.task_id = t.id AND d.state = 'waiting' AND d.agent_card IS NULL AND d.after_cards IS NOT NULL), t.needs_check");
/// How many columns [`TASK_COLUMNS`] reads, after which a query's own follow.
const TASK_COLUMN_COUNT: usize = 34;

const TASK_TABLES: &str = "tasks t LEFT JOIN cards c ON c.id = t.card_id LEFT JOIN projects p ON p.id = t.project_id";

fn task_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskView> {
    let notes: String = row.get(5)?;
    let (title, brief): (String, String) = (row.get(2)?, row.get(6)?);
    let needs_check: bool = row.get(33)?;
    let checked = crate::directing::still_checked(&title, &brief, row.get(29)?, row.get(30)?, needs_check);
    Ok(TaskView {
        id: row.get(0)?,
        project_id: row.get(1)?,
        title: row.get(2)?,
        lane: row.get(3)?,
        position: row.get(4)?,
        notes: serde_json::from_str(&notes).unwrap_or_default(),
        brief: row.get(6)?,
        briefing: row.get(7)?,
        card_id: row.get(8)?,
        origin_card_id: row.get(9)?,
        problem: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
        done_at: row.get(13)?,
        stage: row.get(14)?,
        schedule: row.get::<_, Option<String>>(15)?.and_then(|schedule| serde_json::from_str(&schedule).ok()),
        approved: row.get(16)?,
        paused: row.get(17)?,
        next_at: row.get(18)?,
        last_at: row.get(19)?,
        schedule_of: row.get(20)?,
        archived_at: row.get(21)?,
        session_id: row.get(22)?,
        harness: row.get(23)?,
        project_name: row.get(24)?,
        run_harness: row.get(25)?,
        run_model: row.get(26)?,
        run_effort: row.get(27)?,
        directed: row.get(28)?,
        batch: row.get(31)?,
        after: row.get::<_, Option<String>>(32)?.map(|after| crate::directing::ids(&after).iter().map(Uuid::to_string).collect()),
        checked,
        needs_check,
        sessions: Vec::new(),
    })
}

fn sessions_of_task(db: &Connection, task_id: &str) -> rusqlite::Result<Vec<TaskSessionView>> {
    let mut statement = db.prepare(
        "SELECT ts.card_id,
                COALESCE(NULLIF(c.session_id, ''), NULLIF(ts.session_id, '')),
                COALESCE(NULLIF(c.harness, ''), NULLIF(c.agent_harness, ''), NULLIF(ts.harness, ''), p.harness),
                c.title, c.stage, c.outcome, ts.linked_at
         FROM task_sessions ts
         LEFT JOIN cards c ON c.id = ts.card_id
         LEFT JOIN projects p ON p.id = c.project_id
         WHERE ts.task_id = ?1
         ORDER BY ts.linked_at ASC, ts.id ASC",
    )?;
    let sessions = statement
        .query_map([task_id], |row| {
            Ok(TaskSessionView {
                card_id: row.get(0)?,
                session_id: row.get(1)?,
                harness: row.get(2)?,
                title: row.get(3)?,
                stage: row.get(4)?,
                outcome: row.get(5)?,
                linked_at: row.get(6)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(sessions)
}

fn attach_sessions(db: &Connection, tasks: &mut [TaskView]) -> rusqlite::Result<()> {
    for task in tasks {
        task.sessions = sessions_of_task(db, &task.id)?;
        if task.session_id.is_none() {
            task.session_id = task.sessions.iter().rev().find_map(|session| session.session_id.clone());
        }
        if task.harness.is_none() {
            task.harness = task.sessions.iter().rev().find_map(|session| session.harness.clone());
        }
    }
    Ok(())
}

/// Records an executing conversation or standalone agent session on a board card, without duplicating.
pub(crate) fn record_task_session(
    db: &Connection,
    task_id: &str,
    card_id: Option<&str>,
    session_id: Option<&str>,
    harness: Option<&str>,
    at: i64,
) -> rusqlite::Result<()> {
    let session_id = session_id.map(str::trim).filter(|s| !s.is_empty());
    let harness = harness.map(str::trim).filter(|s| !s.is_empty());
    if let Some(card) = card_id.map(str::trim).filter(|s| !s.is_empty()) {
        db.execute(
            "INSERT OR IGNORE INTO task_sessions (task_id, card_id, session_id, harness, linked_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![task_id, card, session_id, harness, at],
        )?;
        if session_id.is_some() || harness.is_some() {
            db.execute(
                "UPDATE task_sessions
                 SET session_id = COALESCE(session_id, ?3), harness = COALESCE(harness, ?4)
                 WHERE task_id = ?1 AND card_id = ?2",
                params![task_id, card, session_id, harness],
            )?;
        }
    } else if let Some(session) = session_id {
        let exists: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_sessions WHERE task_id = ?1 AND card_id IS NULL AND session_id = ?2)",
            params![task_id, session],
            |row| row.get(0),
        )?;
        if !exists {
            db.execute(
                "INSERT INTO task_sessions (task_id, card_id, session_id, harness, linked_at)
                 VALUES (?1, NULL, ?2, ?3, ?4)",
                params![task_id, session, harness, at],
            )?;
        }
    }
    Ok(())
}

pub(crate) fn load_task(db: &Connection, id: &str) -> rusqlite::Result<Option<TaskView>> {
    let mut task = db.query_row(&format!("SELECT {TASK_COLUMNS} FROM {TASK_TABLES} WHERE t.id = ?1"), [id], task_from_row).optional()?;
    if let Some(task) = task.as_mut() {
        attach_sessions(db, std::slice::from_mut(task))?;
    }
    Ok(task)
}

/// The cards a conversation was started for, in board order (including archived ones so closed conversations keep their link).
pub(crate) fn tasks_of_card_in(db: &Connection, card: &str) -> rusqlite::Result<Vec<TaskView>> {
    let mut statement = db.prepare(&format!("SELECT {TASK_COLUMNS} FROM {TASK_TABLES} WHERE t.card_id = ?1 ORDER BY t.position"))?;
    let mut tasks = statement.query_map([card], task_from_row)?.collect::<Result<Vec<_>, _>>()?;
    attach_sessions(db, &mut tasks)?;
    Ok(tasks)
}

/// A first start must read the lock while it holds the connection that takes the cards.
pub(crate) fn next_locked_in(db: &Connection, project: &str) -> anyhow::Result<bool> {
    db.query_row("SELECT EXISTS (SELECT 1 FROM next_locks WHERE project_id = ?1) FROM projects WHERE id = ?1", [project], |row| row.get(0))
        .optional()?
        .ok_or_else(|| anyhow::anyhow!("that project is not on this machine"))
}

pub const NEXT_LOCKED: &str = "Next is locked for this project";

/// The cards waiting in a project's Next, in board order. Those its Director handed out wait for their own turn,
/// so a start leaves them alone.
pub(crate) fn next_of(db: &Connection, project: &str) -> rusqlite::Result<Vec<TaskView>> {
    let mut statement = db.prepare(&format!(
        "SELECT {TASK_COLUMNS} FROM {TASK_TABLES} WHERE t.project_id = ?1 AND t.lane = 'next' AND t.archived_at IS NULL
         AND t.id NOT IN (SELECT task_id FROM directed WHERE state = 'waiting') ORDER BY t.position"
    ))?;
    let mut tasks = statement.query_map([project], task_from_row)?.collect::<Result<Vec<_>, _>>()?;
    attach_sessions(db, &mut tasks)?;
    Ok(tasks)
}

/// What the task started from Next says, which the user signs: one card's brief, or each card's
/// title and brief in board order.
pub fn start_text(tasks: &[TaskView]) -> String {
    match tasks {
        [one] => one.brief.trim().to_string(),
        _ => {
            let mut text = format!("Carry out these {} cards together, as one task.", tasks.len());
            for (number, task) in tasks.iter().enumerate() {
                text.push_str(&format!("\n\n## {}. {}\n\n{}", number + 1, task.title.trim(), task.brief.trim()));
            }
            text
        }
    }
}

/// Whether Next is open and has cards with finished briefs.
pub(crate) fn startable(db: &Connection, project: &str, next: &[TaskView]) -> Result<(), String> {
    if next_locked_in(db, project).map_err(|error| error.to_string())? {
        return Err(NEXT_LOCKED.into());
    }
    if next.is_empty() {
        return Err("put the cards to start in Next first".into());
    }
    if next.iter().any(|task| task.briefing) {
        return Err("a brief in Next is being written; start once it is done".into());
    }
    if let Some(task) = next.iter().find(|task| task.brief.trim().is_empty()) {
        return Err(format!("\u{201c}{}\u{201d} has no brief yet; brief it first", task.title));
    }
    Ok(())
}

/// The cards in Next a conversation was made for go to In progress, taken at once so they never start twice.
pub(crate) fn take_next(db: &Connection, card: &str) -> rusqlite::Result<usize> {
    db.execute(
        "UPDATE tasks SET lane = 'in_progress', problem = NULL, done_at = NULL, ended = NULL, ended_at = NULL, updated_at = ?1 WHERE card_id = ?2 AND lane = 'next' AND archived_at IS NULL
         AND id NOT IN (SELECT task_id FROM directed WHERE state = 'waiting')",
        params![now(), card],
    )
}

/// A plan the user proceeded in a conversation is on the board as that conversation's work: in In progress,
/// named after the plan's first line, with the plan as its brief. It finishes, or goes back to To do, with the work.
pub(crate) fn add_proceeded(db: &Connection, card: &CardView, plan: &str) -> rusqlite::Result<()> {
    let at = now();
    let task_id = Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO tasks (id, project_id, title, lane, position, notes, brief, card_id, origin_card_id, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'in_progress', ?4, '[]', ?5, ?6, ?6, ?7, ?7)",
        params![
            task_id,
            card.project_id,
            sessions::plan_title(plan, card.title.trim()),
            next_position(db, &card.project_id, "in_progress")?,
            // Whole, however long it is: the user signed exactly this text.
            plan.trim(),
            card.id,
            at
        ],
    )?;
    record_task_session(db, &task_id, Some(&card.id), card.session_id.as_deref(), Some(&card.harness), at)?;
    Ok(())
}

/// Refuses a text over `limit` characters, since what a card keeps is never cut. `what` names the text, `holder` what
/// it is too long for, and `instead` says what to do about it.
fn fits(text: &str, limit: usize, what: &str, holder: &str, instead: &str) -> Result<(), String> {
    let chars = text.trim().chars().count();
    if chars <= limit {
        return Ok(());
    }
    Err(format!("{what} has {} characters, and {holder} holds {}. {instead}", grouped(chars), grouped(limit)))
}

/// Refuses a note longer than a card keeps.
fn note_fits(note: &str) -> Result<(), String> {
    fits(note, MAX_NOTE_CHARS, "The note", "a note", "Shorten it, or split it into several notes.")
}

/// A number with a comma between its thousands, such as 123,456.
fn grouped(number: usize) -> String {
    let digits = number.to_string();
    let mut shown = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at) % 3 == 0 {
            shown.push(',');
        }
        shown.push(digit);
    }
    shown
}

/// Whether a conversation talks to its project's agent: one whose session is in another agent
/// program, from before the project got its agent, carries on only when the user opens it.
pub(crate) fn keeps_projects_agent(db: &Connection, card: &str) -> rusqlite::Result<bool> {
    let same: Option<bool> = db
        .query_row(
            "SELECT COALESCE(c.session_id, '') = '' OR c.harness IS NULL OR c.harness = p.harness
             FROM cards c JOIN projects p ON p.id = c.project_id WHERE c.id = ?1",
            [card],
            |row| row.get(0),
        )
        .optional()?;
    Ok(same.unwrap_or(true))
}

/// The conversation the cards in Next start in: the one they all came back from, carried on while its agent
/// matches the cards' execution profile, or a new one pinned to their resolved harness, model and effort.
fn conversation_for_next(db: &Connection, project: &str, next: &[TaskView]) -> Result<String, String> {
    let found: Option<(String, String, String)> = db
        .query_row("SELECT machine_id, name, harness FROM projects WHERE id = ?1", [project], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .optional()
        .map_err(|error| error.to_string())?;
    let Some((machine, project_name, project_harness)) = found else { return Err("that project is not on this machine any more".into()) };
    if next.is_empty() {
        return Err("put the cards to start in Next first".into());
    }
    fn profile_of<'a>(task: &'a TaskView, fallback: &'a str) -> (&'a str, Option<&'a str>, Option<&'a str>) {
        (
            task.run_harness.as_deref().unwrap_or(fallback),
            task.run_model.as_deref(),
            task.run_effort.as_deref(),
        )
    }
    let expected = profile_of(&next[0], &project_harness);
    if next.iter().skip(1).any(|task| profile_of(task, &project_harness) != expected) {
        return Err("the cards in Next pick different agents, models or reasoning levels; start matching cards together".into());
    }
    let shared = next.first().and_then(|task| task.card_id.clone()).filter(|card| next.iter().all(|task| task.card_id.as_deref() == Some(card.as_str()) && task.stage.is_some()));
    // Never a Director's: it carries nothing out itself, so the cards start in a conversation of their own. Nor a room's
    // once the room is deleted or the project out of it: that one is over, and whoever the project is shared with since
    // may neither read it nor press Proceed in it.
    let over = |card: &str| {
        db.query_row(
            "SELECT c.role IS NOT NULL OR (c.room_id IS NOT NULL AND NOT EXISTS (
                 SELECT 1 FROM rooms r, json_each(r.record, '$.room.members') m
                 WHERE r.id = c.room_id AND r.closed = 0 AND r.member = 1 AND json_extract(m.value, '$.project_id') = c.project_id))
             FROM cards c WHERE c.id = ?1",
            [card],
            |row| row.get::<_, bool>(0),
        )
        .optional()
        .map(|over| over.unwrap_or(false))
    };
    let shared = match shared {
        Some(card) if over(&card).map_err(|error| error.to_string())? => None,
        shared => shared,
    };
    if let Some(card) = shared {
        let running: Option<()> = db.query_row("SELECT 1 FROM tasks WHERE card_id = ?1 AND lane = 'in_progress' AND archived_at IS NULL", [&card], |_| Ok(())).optional().map_err(|error| error.to_string())?;
        let existing: Option<(Option<String>, Option<String>, Option<String>)> = db
            .query_row(
                "SELECT COALESCE(NULLIF(harness, ''), NULLIF(agent_harness, ''), ?2), NULLIF(agent_model, ''), NULLIF(agent_effort, '') FROM cards WHERE id = ?1",
                params![card, project_harness],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        let matches_profile = existing.is_some_and(|(h, m, e)| h.as_deref() == Some(expected.0) && m.as_deref() == expected.1 && e.as_deref() == expected.2);
        if running.is_none() && matches_profile {
            let at = now();
            for task in next {
                record_task_session(db, &task.id, Some(&card), None, None, at).map_err(|error| error.to_string())?;
            }
            return Ok(card);
        }
    }
    let title = match next {
        [one] => one.title.clone(),
        [first, rest @ ..] => format!("{} and {} more", first.title, rest.len()),
        [] => return Err("put the cards to start in Next first".into()),
    };
    let card = Uuid::new_v4().to_string();
    let at = now();
    let pin_harness = next[0].run_harness.as_deref();
    let pin_model = next[0].run_model.as_deref();
    let pin_effort = next[0].run_effort.as_deref();
    db.execute(
        "INSERT INTO cards (id, account_id, project_id, machine_id, project_name, title, stage, created_at, updated_at, agent_harness, agent_model, agent_effort)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, ?10, ?11)",
        params![card, OWNER, project, machine, project_name, unimatrix_protocol::cut(&title, MAX_TITLE_CHARS), Stage::Drafting.as_str(), at, pin_harness, pin_model, pin_effort],
    )
    .map_err(|error| error.to_string())?;
    for task in next {
        db.execute("UPDATE tasks SET card_id = ?1, updated_at = ?2 WHERE id = ?3", params![card, at, task.id]).map_err(|error| error.to_string())?;
        record_task_session(db, &task.id, Some(&card), None, pin_harness, at).map_err(|error| error.to_string())?;
    }
    Ok(card)
}

/// A card that was started and did not get its work done goes back to To do, saying why, so it
/// can be started again. Its conversation stays linked, and a new start carries it on. It ended
/// `unfinished`, which the user is told, unless `stopped`: the user stopped it themselves. A card the Director
/// handed out stays where it is while it is the Director's: its review says what became of the work.
pub(crate) fn task_back(db: &Connection, card: &str, problem: &str, stopped: bool) -> rusqlite::Result<()> {
    let at = now();
    db.execute(
        &format!("UPDATE tasks SET lane = 'todo', problem = ?1, ended = ?2, ended_at = ?3, updated_at = ?4 WHERE card_id = ?5 AND lane = 'in_progress' AND archived_at IS NULL
         AND id NOT IN (SELECT task_id FROM directed WHERE state IN {})", crate::directing::HELD),
        params![unimatrix_protocol::cut(problem, 300), (!stopped).then_some("unfinished"), (!stopped).then_some(at), at, card],
    )?;
    Ok(())
}

fn project_exists(db: &Connection, project: &str) -> rusqlite::Result<bool> {
    Ok(db.query_row("SELECT 1 FROM projects WHERE id = ?1", [project], |_| Ok(())).optional()?.is_some())
}

pub(crate) fn next_position(db: &Connection, project: &str, lane: &str) -> rusqlite::Result<f64> {
    let last: Option<f64> = db.query_row("SELECT MAX(position) FROM tasks WHERE project_id = ?1 AND lane = ?2 AND archived_at IS NULL", params![project, lane], |row| row.get(0))?;
    Ok(last.unwrap_or(0.0) + 1.0)
}

/// Who changes a card, which decides whether a Director may still run it by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Writer {
    /// The owner, a member who may do more than plan, a Director, or an agent a Director started.
    Trusted,
    /// Someone who may only plan, or an agent they steered: the card needs the owner's check in every turn.
    PlanOnly,
    /// Any other agent, such as one in a terminal: a Director's card whose words it changes is not that Director's own
    /// any more, and a brief it writes takes the owner's check off a card checked without one.
    OtherAgent,
}

/// Keeps what follows from `writer` having changed the words of a card, which is in `lane` now. `brief` says whether its
/// brief is among them.
fn mark_written(db: &Connection, id: &str, project_id: &str, lane: &str, at: i64, writer: Writer, brief: bool) -> rusqlite::Result<()> {
    match writer {
        Writer::Trusted => Ok(()),
        Writer::PlanOnly => mark_plan_change(db, id, project_id, lane, at, true),
        Writer::OtherAgent => mark_agent_change(db, id, project_id, lane, at, brief),
    }
}

/// Marks a card as changed by someone who may only plan, clearing any owner check.
/// When `bounce_next` is true and the card is in `next`, moves it back to `todo` and drops any waiting grant.
fn mark_plan_change(db: &Connection, id: &str, project_id: &str, lane: &str, at: i64, bounce_next: bool) -> rusqlite::Result<()> {
    if bounce_next && lane == "next" {
        back_to_todo(db, id, project_id, at)?;
    }
    db.execute(
        "UPDATE tasks SET needs_check = 1, checked_title = NULL, checked_brief = NULL, checked_at = NULL, updated_at = ?1 WHERE id = ?2",
        params![at, id],
    )?;
    Ok(())
}

/// Marks a card as changed by an agent that is neither a Director nor started by one. A card a Director wrote is not
/// its own any more, whatever column it is in. A card the owner checked without a brief loses that check once such an
/// agent wrote its `brief`, which the owner never read. Either goes back to To do if it was handed out and still waits
/// in Next. In any other column it stays where it is, and its work goes on as before. Any other card stays as it is.
fn mark_agent_change(db: &Connection, id: &str, project_id: &str, lane: &str, at: i64, brief: bool) -> rusqlite::Result<()> {
    let disowned = db.execute(
        "UPDATE tasks SET origin_card_id = NULL, updated_at = ?1
         WHERE id = ?2 AND EXISTS (SELECT 1 FROM cards d WHERE d.id = tasks.origin_card_id AND d.role = 'director')",
        params![at, id],
    )?;
    let unchecked = if brief {
        db.execute(
            "UPDATE tasks SET checked_title = NULL, checked_brief = NULL, checked_at = NULL, updated_at = ?1 WHERE id = ?2 AND checked_brief = ?3",
            params![at, id, sha256_hex(b"")],
        )?
    } else {
        0
    };
    if disowned + unchecked > 0 && lane == "next" && db.query_row("SELECT 1 FROM directed WHERE task_id = ?1 AND state = 'waiting'", [id], |_| Ok(())).optional()?.is_some() {
        back_to_todo(db, id, project_id, at)?;
    }
    Ok(())
}

/// Moves a card from Next back to To do, dropping any waiting grant.
fn back_to_todo(db: &Connection, id: &str, project_id: &str, at: i64) -> rusqlite::Result<()> {
    crate::directing::moved_by_hand(db, id, "todo")?;
    let position = next_position(db, project_id, "todo")?;
    db.execute(
        &format!("UPDATE tasks SET lane = 'todo', position = ?1, paused = 0, {UNAPPROVED}, updated_at = ?2 WHERE id = ?3"),
        params![position, at, id],
    )?;
    Ok(())
}

impl CardStore {
    /// A project's active board cards, column by column, in their order.
    pub fn tasks_of(&self, project: Uuid) -> anyhow::Result<Vec<TaskView>> {
        let db = self.db.lock().expect("database lock");
        let mut statement = db.prepare(&format!(
            "SELECT {TASK_COLUMNS} FROM {TASK_TABLES} WHERE t.project_id = ?1 AND t.archived_at IS NULL ORDER BY t.position"
        ))?;
        let mut tasks = statement.query_map([project.to_string()], task_from_row)?.collect::<Result<Vec<_>, _>>()?;
        attach_sessions(&db, &mut tasks)?;
        tasks.sort_by_key(|task| LANES.iter().position(|lane| *lane == task.lane).unwrap_or(0));
        Ok(tasks)
    }

    /// Completed and archived cards, newest first. `project` scopes to one project or all on this machine.
    /// `status` is `"completed"` (`done_at IS NOT NULL`), `"deleted"` (archived without completing), or `"all"`.
    pub fn task_history(&self, project: Option<Uuid>, status: &str, query: Option<&str>, limit: usize) -> anyhow::Result<Vec<TaskView>> {
        let db = self.db.lock().expect("database lock");
        let filter = match status {
            "completed" => "t.done_at IS NOT NULL",
            "deleted" => "t.archived_at IS NOT NULL AND t.done_at IS NULL",
            _ => "(t.archived_at IS NOT NULL OR t.lane = 'done')",
        };
        let mut tasks = match project {
            Some(project) => {
                let mut statement = db.prepare(&format!(
                    "SELECT {TASK_COLUMNS} FROM {TASK_TABLES}
                     WHERE t.project_id = ?1 AND {filter}
                     ORDER BY COALESCE(t.done_at, t.archived_at, t.updated_at) DESC, t.updated_at DESC"
                ))?;
                let rows = statement.query_map([project.to_string()], task_from_row)?.collect::<Result<Vec<_>, _>>()?;
                rows
            }
            None => {
                let mut statement = db.prepare(&format!(
                    "SELECT {TASK_COLUMNS} FROM {TASK_TABLES}
                     WHERE {filter}
                     ORDER BY COALESCE(t.done_at, t.archived_at, t.updated_at) DESC, t.updated_at DESC"
                ))?;
                let rows = statement.query_map([], task_from_row)?.collect::<Result<Vec<_>, _>>()?;
                rows
            }
        };
        if let Some(needle) = query.map(str::trim).filter(|q| !q.is_empty()) {
            let needle = needle.to_lowercase();
            tasks.retain(|task| {
                task.title.to_lowercase().contains(&needle)
                    || task.brief.to_lowercase().contains(&needle)
                    || task.notes.iter().any(|note| note.text.to_lowercase().contains(&needle))
            });
        }
        tasks.truncate(limit.clamp(1, 500));
        attach_sessions(&db, &mut tasks)?;
        Ok(tasks)
    }

    /// How many archived cards a project has in history, for board_list to mention.
    pub fn archived_count(&self, project: Uuid) -> anyhow::Result<usize> {
        let db = self.db.lock().expect("database lock");
        let count: i64 = db.query_row(
            "SELECT COUNT(*) FROM tasks WHERE project_id = ?1 AND archived_at IS NOT NULL",
            [project.to_string()],
            |row| row.get(0),
        )?;
        Ok(count.max(0) as usize)
    }

    /// Links a conversation or standalone agent session as an executor of a card.
    pub fn link_session(
        &self,
        task_id: Uuid,
        card_id: Option<Uuid>,
        session_id: Option<&str>,
        harness: Option<Harness>,
    ) -> Result<TaskView, String> {
        let db = self.db.lock().expect("database lock");
        let id = task_id.to_string();
        let Some(task) = load_task(&db, &id).map_err(|error| error.to_string())? else {
            return Err("that card is no longer on the board".into());
        };
        let card_str = card_id.map(|cid| cid.to_string());
        if let Some(card) = card_str.as_deref() {
            let belongs: Option<(String, Option<String>)> = db
                .query_row("SELECT project_id, role FROM cards WHERE id = ?1", [card], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()
                .map_err(|error| error.to_string())?;
            match belongs {
                // A card linked to a Director's conversation would start in it, and a Director carries out nothing.
                Some((_, Some(_))) => return Err("a Director carries out no cards, so none is linked to its conversation".into()),
                Some((project, None)) if project == task.project_id => {}
                Some(_) => return Err("that conversation belongs to another project".into()),
                None => return Err("that conversation was not found".into()),
            }
        }
        let at = now();
        record_task_session(&db, &id, card_str.as_deref(), session_id, harness.map(Harness::as_str), at).map_err(|error| error.to_string())?;
        if task.card_id.is_none() {
            if let Some(card) = card_str.as_deref() {
                db.execute("UPDATE tasks SET card_id = ?1, updated_at = ?2 WHERE id = ?3", params![card, at, id]).map_err(|error| error.to_string())?;
            }
        }
        let task = load_task(&db, &id).map_err(|error| error.to_string())?.expect("still there");
        drop(db);
        self.changed();
        Ok(task)
    }

    /// Summaries (and optional message history) of the conversations linked to a card on `project`.
    pub fn task_conversations(&self, task_id: Uuid, project: Uuid, include_messages: bool) -> anyhow::Result<Vec<TaskConversation>> {
        const MAX_MESSAGES: usize = 40;
        const MAX_TOTAL_CHARS: usize = 30_000;
        let db = self.db.lock().expect("database lock");
        let Some(task) = load_task(&db, &task_id.to_string())? else { return Ok(Vec::new()) };
        if task.project_id != project.to_string() {
            return Ok(Vec::new());
        }
        let mut card_ids: Vec<String> = Vec::new();
        for session in &task.sessions {
            if let Some(cid) = session.card_id.as_ref().filter(|cid| !card_ids.contains(cid)) {
                card_ids.push(cid.clone());
            }
        }
        if let Some(cid) = task.card_id.as_ref().filter(|cid| !card_ids.contains(cid)) {
            card_ids.push(cid.clone());
        }
        let mut conversations = Vec::new();
        for cid in card_ids {
            let found: Option<(String, Option<String>, Option<String>, String, Option<String>, Option<String>)> = db
                .query_row(
                    "SELECT c.title,
                            COALESCE(NULLIF(c.harness, ''), NULLIF(c.agent_harness, ''), p.harness),
                            NULLIF(c.session_id, ''), c.stage, c.outcome, c.last_agent_message
                     FROM cards c LEFT JOIN projects p ON p.id = c.project_id
                     WHERE c.id = ?1 AND c.project_id = ?2",
                    params![cid, project.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?)),
                )
                .optional()?;
            let Some((title, harness, session_id, stage, outcome, last_agent_message)) = found else { continue };
            let mut messages = Vec::new();
            if include_messages {
                let mut statement = db.prepare(
                    "SELECT role, text, created_at FROM messages
                     WHERE card_id = ?1 AND role IN ('reply', 'project_agent', 'system')
                     ORDER BY id DESC LIMIT ?2",
                )?;
                let mut fetched = statement
                    .query_map(params![cid, MAX_MESSAGES as i64], |row| {
                        Ok(TaskMessage { role: row.get(0)?, text: row.get(1)?, created_at: row.get(2)? })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                fetched.reverse();
                let mut budget = MAX_TOTAL_CHARS;
                for mut message in fetched {
                    if budget == 0 {
                        break;
                    }
                    if message.text.chars().count() > budget {
                        message.text = unimatrix_protocol::cut(&message.text, budget);
                    }
                    budget = budget.saturating_sub(message.text.chars().count());
                    messages.push(message);
                }
            }
            conversations.push(TaskConversation { card_id: cid, title, harness, session_id, stage, outcome, last_agent_message, messages });
        }
        Ok(conversations)
    }

    pub fn task(&self, id: Uuid) -> anyhow::Result<Option<TaskView>> {
        let db = self.db.lock().expect("database lock");
        Ok(load_task(&db, &id.to_string())?)
    }

    /// The cards a conversation was started for, if it was.
    pub fn tasks_of_card(&self, card: Uuid) -> anyhow::Result<Vec<TaskView>> {
        let db = self.db.lock().expect("database lock");
        Ok(tasks_of_card_in(&db, &card.to_string())?)
    }

    /// The cards waiting in a project's Next, in board order.
    pub fn next_tasks(&self, project: Uuid) -> anyhow::Result<Vec<TaskView>> {
        let db = self.db.lock().expect("database lock");
        Ok(next_of(&db, &project.to_string())?)
    }

    pub fn next_locked(&self, project: Uuid) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        next_locked_in(&db, &project.to_string())
    }

    /// Applies the state signed in the App, even on an empty board or without a Director.
    pub fn set_next_locked(&self, project: Uuid, locked: bool) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        let project = project.to_string();
        if next_locked_in(&db, &project)? == locked {
            return Ok(());
        }
        if locked {
            db.execute("INSERT INTO next_locks (project_id) VALUES (?1)", [&project])?;
        } else {
            db.execute("DELETE FROM next_locks WHERE project_id = ?1", [&project])?;
        }
        drop(db);
        self.changed();
        Ok(())
    }

    /// The most characters a card's brief holds, and the text of a fix. Longer ones are refused, never cut. Only a plan
    /// the user proceeded and a check's brief that the Bridge Service writes are kept however long they are.
    pub fn brief_limit(&self) -> usize {
        self.brief_limit.load(Ordering::SeqCst)
    }

    /// Sets it for the briefs and fixes that come. The briefs on the board stay as they are, and still run.
    pub fn set_brief_limit(&self, characters: usize) {
        self.brief_limit.store(characters, Ordering::SeqCst);
    }

    fn brief_fits(&self, brief: &str) -> Result<(), String> {
        fits(brief, self.brief_limit(), "The brief", "a card", "Shorten it, or put the long part in a file of the project and name that file in the brief.")
    }

    /// Refuses the text of a fix that is too long to be kept whole. `what` names it, such as "The text".
    pub fn fix_fits(&self, what: &str, text: &str) -> Result<(), String> {
        fits(text, self.brief_limit(), what, "a fix", "Shorten it, or put the rest on a new card.")
    }

    /// Refuses a brief or a note that is too long for a card, for a caller that changes more than those and so asks
    /// first. The brief the card has already always fits, as a long plan the user proceeded does.
    pub fn holds(&self, id: Uuid, brief: Option<&str>, note: Option<&str>) -> Result<(), String> {
        if let Some(note) = note {
            note_fits(note)?;
        }
        match brief {
            Some(brief) if self.task(id).ok().flatten().is_none_or(|task| task.brief != brief.trim()) => self.brief_fits(brief),
            _ => Ok(()),
        }
    }

    /// A new card in Ideas or To do, with its first note or a brief, such as a plan put on the board for later.
    pub fn add_task(&self, project: Uuid, title: &str, lane: &str, note: Option<TaskNote>, brief: Option<&str>, origin: Option<Uuid>) -> Result<TaskView, String> {
        self.add_task_with(project, title, lane, note, brief, origin, Writer::Trusted)
    }

    /// Server-side variant of [`Self::add_task`]: a card written by someone who may only plan needs the owner's check.
    pub fn add_task_with(&self, project: Uuid, title: &str, lane: &str, note: Option<TaskNote>, brief: Option<&str>, origin: Option<Uuid>, writer: Writer) -> Result<TaskView, String> {
        if !matches!(lane, "ideas" | "todo") {
            return Err("a new card goes in Ideas or To do".into());
        }
        let note = note.filter(|note| !note.text.trim().is_empty());
        let title = unimatrix_protocol::cut(title.trim(), MAX_TITLE_CHARS);
        let title = if title.is_empty() {
            note.as_ref().and_then(|note| note.text.lines().find(|line| !line.trim().is_empty())).map(|line| unimatrix_protocol::cut(line.trim(), MAX_TITLE_CHARS)).unwrap_or_default()
        } else {
            title
        };
        if title.is_empty() {
            return Err("give the card a title or a note".into());
        }
        if let Some(note) = note.as_ref() {
            note_fits(&note.text)?;
        }
        if let Some(brief) = brief {
            self.brief_fits(brief)?;
        }
        let db = self.db.lock().expect("database lock");
        let project = project.to_string();
        if !project_exists(&db, &project).map_err(|error| error.to_string())? {
            return Err("that project is not on this machine".into());
        }
        let id = Uuid::new_v4().to_string();
        let at = now();
        let notes: Vec<TaskNote> = note.into_iter().map(|note| TaskNote { text: note.text.trim().to_string(), spoken: note.spoken, at }).collect();
        let position = next_position(&db, &project, lane).map_err(|error| error.to_string())?;
        db.execute(
            "INSERT INTO tasks (id, project_id, title, lane, position, notes, brief, origin_card_id, needs_check, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
            params![id, project, title, lane, position, serde_json::to_string(&notes).unwrap(), brief.map(str::trim).unwrap_or_default(), origin.map(|origin| origin.to_string()), writer == Writer::PlanOnly, at],
        )
        .map_err(|error| error.to_string())?;
        let task = load_task(&db, &id).map_err(|error| error.to_string())?.expect("just added");
        drop(db);
        self.changed();
        Ok(task)
    }

    /// Changes a card's title, column, order or brief. A card goes to Next only with a brief, In
    /// progress is reached only by starting Next, and a card that was started keeps its brief.
    pub fn change_task(&self, id: Uuid, change: TaskChange) -> Result<TaskView, String> {
        self.change_task_with(id, change, Writer::Trusted)
    }

    /// Server-side variant of [`Self::change_task`], for when the title or brief actually changes. By someone who may
    /// only plan, it marks the card as needing the owner's check, clears any existing check, and returns a card in Next
    /// to To do. By another agent, it makes a Director's card not its own any more, and a brief clears a check set on a
    /// card without one.
    pub fn change_task_with(&self, id: Uuid, change: TaskChange, writer: Writer) -> Result<TaskView, String> {
        let guard = self.db.lock().expect("database lock");
        let db = guard.unchecked_transaction().map_err(|error| error.to_string())?;
        let id = id.to_string();
        let Some(task) = load_task(&db, &id).map_err(|error| error.to_string())? else { return Err("that card is no longer on the board".into()) };
        if task.archived_at.is_some() {
            return Err("that card is in history; restore it first".into());
        }
        let at = now();
        let (mut text_changed, mut brief_changed) = (false, false);
        if let Some(title) = change.title.as_deref().map(str::trim) {
            if title.is_empty() {
                return Err("a card needs a title".into());
            }
            let title = unimatrix_protocol::cut(title, MAX_TITLE_CHARS);
            if title != task.title {
                text_changed = true;
            }
            db.execute("UPDATE tasks SET title = ?1, updated_at = ?2 WHERE id = ?3", params![title, at, id]).map_err(|error| error.to_string())?;
        }
        if let Some(brief) = change.brief.as_deref() {
            if matches!(task.lane.as_str(), "in_progress" | "done") {
                return Err("a card that was started keeps its brief".into());
            }
            if task.briefing {
                return Err("its brief is being written; try again in a moment".into());
            }
            let brief = brief.trim();
            // A brief that changed runs only once the user has read it and pressed Schedule again.
            if brief != task.brief {
                self.brief_fits(brief)?;
                (text_changed, brief_changed) = (true, true);
                db.execute(&format!("UPDATE tasks SET brief = ?1, {UNAPPROVED}, updated_at = ?2 WHERE id = ?3"), params![brief, at, id]).map_err(|error| error.to_string())?;
            }
        }
        if let Some(proposed) = change.schedule.as_ref() {
            if matches!(task.lane.as_str(), "in_progress" | "done") {
                return Err("a card that was started keeps its schedule".into());
            }
            let proposed = schedule::tidy(proposed);
            schedule::check(&proposed, false)?;
            // Times that changed run only once the user presses Schedule on them.
            if task.schedule.as_ref() != Some(&proposed) {
                db.execute(
                    &format!("UPDATE tasks SET schedule = ?1, {UNAPPROVED}, updated_at = ?2 WHERE id = ?3"),
                    params![serde_json::to_string(&proposed).expect("a schedule serialises"), at, id],
                )
                .map_err(|error| error.to_string())?;
            }
        }
        if let Some(paused) = change.paused {
            if !paused {
                return Err("press Schedule to start it again".into());
            }
            if task.lane != "scheduled" {
                return Err("only a card on a schedule can be paused".into());
            }
            db.execute(&format!("UPDATE tasks SET paused = 1, {UNAPPROVED}, updated_at = ?1 WHERE id = ?2"), params![at, id]).map_err(|error| error.to_string())?;
        }
        if change.run_harness.is_some() || change.run_model.is_some() || change.run_effort.is_some() {
            if matches!(task.lane.as_str(), "in_progress" | "done") {
                return Err("a card that was started keeps its agent settings".into());
            }
            let mut next_harness = task.run_harness.clone();
            let mut next_model = task.run_model.clone();
            let mut next_effort = task.run_effort.clone();
            if let Some(raw) = change.run_harness.as_deref() {
                let trimmed = raw.trim();
                let parsed = if trimmed.is_empty() {
                    None
                } else {
                    let Some(h) = Harness::parse(trimmed) else { return Err(format!("unknown agent {trimmed}")) };
                    let offered: Option<String> = db
                        .query_row("SELECT m.offered FROM projects p JOIN machines m ON m.id = p.machine_id WHERE p.id = ?1", [&task.project_id], |row| row.get(0))
                        .optional()
                        .map_err(|error| error.to_string())?
                        .flatten();
                    if let Some(list) = offered.as_deref().filter(|s| !s.trim().is_empty()) {
                        if !list.split(',').any(|item| item == h.as_str()) {
                            return Err("that agent is unavailable on this machine".into());
                        }
                    }
                    Some(h.as_str().to_string())
                };
                if parsed != next_harness {
                    next_harness = parsed;
                    if change.run_model.is_none() {
                        next_model = None;
                    }
                    if change.run_effort.is_none() {
                        next_effort = None;
                    }
                }
            }
            if let Some(raw) = change.run_model.as_deref() {
                let trimmed = raw.trim();
                let parsed = if trimmed.is_empty() {
                    None
                } else {
                    if trimmed.len() > 160 || trimmed.starts_with('-') || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) || unimatrix_protocol::model_refused(trimmed) {
                        return Err("invalid model".into());
                    }
                    Some(trimmed.to_string())
                };
                if parsed != next_model {
                    next_model = parsed;
                    if change.run_effort.is_none() {
                        next_effort = None;
                    }
                }
            }
            if let Some(raw) = change.run_effort.as_deref() {
                let trimmed = raw.trim();
                next_effort = if trimmed.is_empty() {
                    None
                } else {
                    let Some(clean) = unimatrix_protocol::effort_clean(trimmed) else { return Err("invalid reasoning effort".into()) };
                    Some(clean.to_string())
                };
            }
            if next_harness != task.run_harness || next_model != task.run_model || next_effort != task.run_effort {
                db.execute(
                    &format!("UPDATE tasks SET run_harness = ?1, run_model = ?2, run_effort = ?3, {UNAPPROVED}, updated_at = ?4 WHERE id = ?5"),
                    params![next_harness, next_model, next_effort, at, id],
                )
                .map_err(|error| error.to_string())?;
            }
        }
        let mut current_lane = task.lane.as_str();
        if let Some(lane) = change.lane.as_deref().filter(|lane| *lane != task.lane) {
            if !LANES.contains(&lane) {
                return Err(format!("there is no column {lane}"));
            }
            if lane == "in_progress" {
                return Err("a card goes to In progress when Next is started".into());
            }
            // What the card is now, with the brief and times this change gave it.
            let now_is = load_task(&db, &id).map_err(|error| error.to_string())?.expect("still there");
            if lane == "next" || lane == "scheduled" {
                if task.lane == "in_progress" {
                    return Err("it is running; move it to Done or To do instead".into());
                }
                if task.briefing {
                    return Err("its brief is being written; move it once it is done".into());
                }
                if now_is.brief.trim().is_empty() {
                    return Err("brief it first".into());
                }
            }
            if lane == "scheduled" && now_is.schedule.is_none() {
                return Err("give it a schedule first".into());
            }
            let position = change.position.unwrap_or(next_position(&db, &task.project_id, lane).map_err(|error| error.to_string())?);
            // Moved by hand, a card the Director handed out is its no more: taken back while it waited, and the
            // owner's once its agent began.
            crate::directing::moved_by_hand(&db, &id, lane).map_err(|error| error.to_string())?;
            let done_at = (lane == "done").then_some(at);
            // Started work moved to Done, as its agent does once the work is finished, ended done.
            // Any other move leaves no ending to tell.
            let finished = lane == "done" && task.lane == "in_progress";
            // A card leaves its schedule with the times kept, as a proposal for the next time it is scheduled.
            // One put on a schedule here waits for the user's signed press, as it does after any change.
            db.execute(
                &format!("UPDATE tasks SET lane = ?1, position = ?2, done_at = ?3, problem = NULL, ended = ?4, ended_at = ?5, paused = 0, {UNAPPROVED}, updated_at = ?6 WHERE id = ?7"),
                params![lane, position, done_at, finished.then_some("done"), finished.then_some(at), at, id],
            )
            .map_err(|error| error.to_string())?;
            current_lane = lane;
        } else if let Some(position) = change.position {
            db.execute("UPDATE tasks SET position = ?1, updated_at = ?2 WHERE id = ?3", params![position, at, id]).map_err(|error| error.to_string())?;
        }
        if text_changed {
            mark_written(&db, &id, &task.project_id, current_lane, at, writer, brief_changed).map_err(|error| error.to_string())?;
        }
        let task = load_task(&db, &id).map_err(|error| error.to_string())?.expect("still there");
        db.commit().map_err(|error| error.to_string())?;
        drop(guard);
        self.changed();
        Ok(task)
    }

    /// Adds one of the user's notes to a card. Its brief is written again from them.
    pub fn add_note(&self, id: Uuid, note: TaskNote) -> Result<TaskView, String> {
        self.add_note_with(id, note, Writer::Trusted)
    }

    /// Server-side variant of [`Self::add_note`]: by someone who may only plan, it marks the card as needing the owner's
    /// check, clears any existing check, and returns a card in Next to To do. By another agent, it makes a Director's
    /// card not its own any more.
    pub fn add_note_with(&self, id: Uuid, note: TaskNote, writer: Writer) -> Result<TaskView, String> {
        let text = note.text.trim().to_string();
        if text.is_empty() {
            return Err("say something first".into());
        }
        note_fits(&text)?;
        let guard = self.db.lock().expect("database lock");
        let db = guard.unchecked_transaction().map_err(|error| error.to_string())?;
        let id = id.to_string();
        let Some(mut task) = load_task(&db, &id).map_err(|error| error.to_string())? else { return Err("that card is no longer on the board".into()) };
        if task.archived_at.is_some() {
            return Err("that card is in history; restore it first".into());
        }
        let at = now();
        task.notes.push(TaskNote { text, spoken: note.spoken, at });
        db.execute("UPDATE tasks SET notes = ?1, updated_at = ?2 WHERE id = ?3", params![serde_json::to_string(&task.notes).unwrap(), at, id]).map_err(|error| error.to_string())?;
        mark_written(&db, &id, &task.project_id, &task.lane, at, writer, false).map_err(|error| error.to_string())?;
        let task = load_task(&db, &id).map_err(|error| error.to_string())?.expect("still there");
        db.commit().map_err(|error| error.to_string())?;
        drop(guard);
        self.changed();
        Ok(task)
    }

    /// Marks a card's brief as being written, or done being written with `brief`. An idea that gets
    /// its brief goes to To do, a card started meanwhile keeps the brief it was started with, and a
    /// brief that could not be written before is no longer a problem. One too long for a card changes nothing: the
    /// error is what [`Self::brief_failed`] is to say.
    pub fn set_briefing(&self, id: Uuid, briefing: bool, brief: Option<&str>) -> anyhow::Result<()> {
        self.set_briefing_with(id, briefing, brief, Writer::Trusted)
    }

    /// Server-side variant of [`Self::set_briefing`]: asked for by someone who may only plan, it marks the card as
    /// needing the owner's check, clears any existing check, and returns a card in Next to To do. Asked for by another
    /// agent, a brief that reads differently makes a Director's card not its own any more, and clears a check set on a
    /// card without one.
    pub fn set_briefing_with(&self, id: Uuid, briefing: bool, brief: Option<&str>, writer: Writer) -> anyhow::Result<()> {
        if let Some(brief) = brief {
            fits(brief, self.brief_limit(), "it", "a card", "Ask for a shorter one in a note, or split the work over several cards.").map_err(anyhow::Error::msg)?;
        }
        let guard = self.db.lock().expect("database lock");
        let db = guard.unchecked_transaction()?;
        let id = id.to_string();
        let Some(task) = load_task(&db, &id)? else { return Ok(()) };
        if task.archived_at.is_some() {
            return Ok(());
        }
        let at = now();
        match brief {
            Some(brief) => {
                let position = if task.lane == "ideas" { next_position(&db, &task.project_id, "todo")? } else { task.position };
                db.execute(
                    &format!(
                        "UPDATE tasks SET brief = CASE WHEN lane IN ('ideas', 'todo', 'next', 'scheduled') THEN ?1 ELSE brief END,
                         approved = CASE WHEN lane = 'scheduled' AND brief <> ?1 THEN NULL ELSE approved END,
                         next_at = CASE WHEN lane = 'scheduled' AND brief <> ?1 THEN NULL ELSE next_at END,
                         lane = CASE WHEN lane = 'ideas' THEN 'todo' ELSE lane END, position = ?2, briefing = ?3,
                         problem = CASE WHEN problem LIKE '{BRIEF_FAILED}%' THEN NULL ELSE problem END, updated_at = ?4 WHERE id = ?5 AND archived_at IS NULL"
                    ),
                    params![brief.trim(), position, briefing, at, id],
                )?;
            }
            None => {
                db.execute("UPDATE tasks SET briefing = ?1, updated_at = ?2 WHERE id = ?3 AND archived_at IS NULL", params![briefing, at, id])?;
            }
        }
        // A card started or done meanwhile kept its brief, so its words are as they were.
        let rewritten = !matches!(task.lane.as_str(), "in_progress" | "done") && brief.is_some_and(|brief| brief.trim() != task.brief);
        if writer == Writer::PlanOnly || rewritten {
            mark_written(&db, &id, &task.project_id, &task.lane, at, writer, rewritten)?;
        }
        db.commit()?;
        drop(guard);
        self.changed();
        Ok(())
    }

    /// A brief that could not be written: the card says why, so the user can ask again.
    pub fn brief_failed(&self, id: Uuid, why: &str) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        db.execute(
            "UPDATE tasks SET briefing = 0, problem = ?1, updated_at = ?2 WHERE id = ?3 AND archived_at IS NULL",
            params![unimatrix_protocol::cut(&format!("{BRIEF_FAILED}: {why}"), 300), now(), id.to_string()],
        )?;
        drop(db);
        self.changed();
        Ok(())
    }

    /// Removes a card from the active board. By default it is archived into card history so its
    /// completion state, timestamp and session links stay searchable; `purge` permanently deletes it.
    pub fn delete_task(&self, id: Uuid, purge: bool) -> Result<(), String> {
        let guard = self.db.lock().expect("database lock");
        let db = guard.unchecked_transaction().map_err(|error| error.to_string())?;
        let id = id.to_string();
        let Some(task) = load_task(&db, &id).map_err(|error| error.to_string())? else { return Err("that card is no longer on the board".into()) };
        if task.archived_at.is_none() && task.lane == "in_progress" {
            return Err("its conversation is working on it; stop that first, or move the card to Done".into());
        }
        if purge {
            db.execute("DELETE FROM task_sessions WHERE task_id = ?1", [&id]).map_err(|error| error.to_string())?;
            db.execute("DELETE FROM tasks WHERE id = ?1", [&id]).map_err(|error| error.to_string())?;
        } else if task.archived_at.is_none() {
            crate::directing::moved_by_hand(&db, &id, "done").map_err(|error| error.to_string())?;
            let at = now();
            db.execute(
                &format!("UPDATE tasks SET archived_at = ?1, briefing = 0, paused = 0, {UNAPPROVED}, updated_at = ?1 WHERE id = ?2"),
                params![at, id],
            )
            .map_err(|error| error.to_string())?;
        }
        db.commit().map_err(|error| error.to_string())?;
        drop(guard);
        self.changed();
        Ok(())
    }

    /// Restores an archived card from history back to the active board. Cards that were in Next or
    /// on a schedule return to To do so nothing runs or queues unexpectedly.
    pub fn restore_task(&self, id: Uuid) -> Result<TaskView, String> {
        self.restore_task_with(id, Writer::Trusted)
    }

    /// Server-side variant of [`Self::restore_task`]: by someone who may only plan, it marks the restored card as
    /// needing the owner's check and clears any earlier check.
    pub fn restore_task_with(&self, id: Uuid, writer: Writer) -> Result<TaskView, String> {
        let guard = self.db.lock().expect("database lock");
        let db = guard.unchecked_transaction().map_err(|error| error.to_string())?;
        let id = id.to_string();
        let Some(task) = load_task(&db, &id).map_err(|error| error.to_string())? else { return Err("that card is no longer on the board".into()) };
        if task.archived_at.is_none() {
            return Ok(task);
        }
        let target_lane = match task.lane.as_str() {
            "ideas" | "todo" | "done" => task.lane.as_str(),
            _ => "todo",
        };
        let position = next_position(&db, &task.project_id, target_lane).map_err(|error| error.to_string())?;
        let at = now();
        db.execute(
            &format!("UPDATE tasks SET archived_at = NULL, lane = ?1, position = ?2, paused = 0, {UNAPPROVED}, updated_at = ?3 WHERE id = ?4"),
            params![target_lane, position, at, id],
        )
        .map_err(|error| error.to_string())?;
        if writer == Writer::PlanOnly {
            mark_plan_change(&db, &id, &task.project_id, target_lane, at, false).map_err(|error| error.to_string())?;
        }
        let task = load_task(&db, &id).map_err(|error| error.to_string())?.expect("still there");
        db.commit().map_err(|error| error.to_string())?;
        drop(guard);
        self.changed();
        Ok(task)
    }

    /// Readies the cards in Next to start: their conversation, which they are linked to, and the text
    /// the user signs a Proceed on to start them.
    pub fn prepare_start(&self, project: Uuid) -> Result<(String, String), String> {
        let db = self.db.lock().expect("database lock");
        let project = project.to_string();
        let next = next_of(&db, &project).map_err(|error| error.to_string())?;
        startable(&db, &project, &next)?;
        let card = conversation_for_next(&db, &project, &next)?;
        let next = next_of(&db, &project).map_err(|error| error.to_string())?;
        drop(db);
        self.changed();
        Ok((card, start_text(&next)))
    }

    /// Starts the cards in Next on the user's signed Allow of an agent's request: once, and only if
    /// they are what the user was shown. Their conversation gets the text as the user's first message.
    pub fn start_next(&self, project: Uuid, text: &str) -> Result<Uuid, String> {
        let db = self.db.lock().expect("database lock");
        let project = project.to_string();
        let next = next_of(&db, &project).map_err(|error| error.to_string())?;
        startable(&db, &project, &next)?;
        if start_text(&next).trim() != text.trim() {
            return Err("the cards in Next changed since you asked; ask again".into());
        }
        let card = conversation_for_next(&db, &project, &next)?;
        take_next(&db, &card).map_err(|error| error.to_string())?;
        add_queued_message(&db, &card, text.trim(), false, None).map_err(|error| error.to_string())?;
        db.execute("UPDATE cards SET stage = ?1, outcome = NULL, ask = '', updated_at = ?2, turn_at = ?2 WHERE id = ?3", params![Stage::Queued.as_str(), now(), card])
            .map_err(|error| error.to_string())?;
        drop(db);
        self.changed();
        card.parse().map_err(|_| "its conversation could not be made".to_string())
    }

    /// The conversation's approved work ended, so its cards move to Done together: the plan it proceeded
    /// whatever the work was, such as a commit, a scheduled run, which may only remind or check, and
    /// the cards started from Next once it `changed` files. Cards it leaves In progress ended `open`,
    /// so the user hears the work stopped with them open. A card the Director handed out is moved by
    /// [`CardStore::finished`] instead.
    pub fn task_done(&self, card: Uuid, changed: bool) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        let at = now();
        let held = format!("id NOT IN (SELECT task_id FROM directed WHERE state IN {})", crate::directing::HELD);
        let moved = db.execute(
            &format!("UPDATE tasks SET lane = 'done', done_at = ?1, problem = NULL, ended = 'done', ended_at = ?1, updated_at = ?1
             WHERE card_id = ?2 AND lane = 'in_progress' AND archived_at IS NULL AND (?3 OR origin_card_id IS card_id OR schedule_of IS NOT NULL OR last_at IS NOT NULL) AND {held}"),
            params![at, card.to_string(), changed],
        )?;
        let open = db.execute(
            &format!("UPDATE tasks SET ended = 'open', ended_at = ?1 WHERE card_id = ?2 AND lane = 'in_progress' AND archived_at IS NULL AND {held}"),
            params![at, card.to_string()],
        )?;
        drop(db);
        if moved + open > 0 {
            self.changed();
        }
        Ok(moved > 0)
    }

    /// Every card on a schedule on this machine, the soonest first, then those waiting for the user's press.
    pub fn scheduled(&self) -> anyhow::Result<Vec<TaskView>> {
        let db = self.db.lock().expect("database lock");
        let mut statement = db.prepare(&format!(
            "SELECT {TASK_COLUMNS} FROM {TASK_TABLES} WHERE t.lane = 'scheduled' AND t.archived_at IS NULL
             ORDER BY t.next_at IS NULL, t.next_at, t.paused, t.position"
        ))?;
        let mut tasks = statement.query_map([], task_from_row)?.collect::<Result<Vec<_>, _>>()?;
        attach_sessions(&db, &mut tasks)?;
        Ok(tasks)
    }

    /// Why what the user is about to sign would not run, if it would not: so the App says so at once,
    /// before the signed press travels to the Bridge Service, which checks it again.
    pub fn check_approval(&self, project: Uuid, approval: &ScheduleApproval) -> Result<(), String> {
        let db = self.db.lock().expect("database lock");
        approvable(&db, project, approval, now()).map(|_| ())
    }

    /// Puts a card on the schedule the user signed, once the Bridge Service has checked the signature:
    /// it runs at those times, carrying out its brief as it is now, until either changes.
    pub fn approve_schedule(&self, signed: &SignedInstruction, approval: &ScheduleApproval) -> Result<TaskView, String> {
        let db = self.db.lock().expect("database lock");
        let at = now();
        let task = approvable(&db, signed.instruction.project_id, approval, at)?;
        let proposed = schedule::tidy(&approval.schedule);
        let first = if approval.run_now { Some(at) } else { first_run(&proposed, at)? };
        let Some(first) = first else { return Err("that time has passed; pick another".into()) };
        let position = if task.lane == "scheduled" { task.position } else { next_position(&db, &task.project_id, "scheduled").map_err(|error| error.to_string())? };
        db.execute(
            "UPDATE tasks SET lane = 'scheduled', position = ?1, schedule = ?2, approved = ?3, paused = 0, next_at = ?4, model = ?5,
                 problem = NULL, done_at = NULL, updated_at = ?6 WHERE id = ?7",
            params![
                position,
                serde_json::to_string(&proposed).expect("a schedule serialises"),
                serde_json::to_string(signed).expect("an instruction serialises"),
                first,
                signed.instruction.model,
                at,
                task.id
            ],
        )
        .map_err(|error| error.to_string())?;
        let task = load_task(&db, &task.id).map_err(|error| error.to_string())?.expect("still there");
        drop(db);
        self.changed();
        Ok(task)
    }

    /// The cards whose time has come: on a schedule the user signed, not paused, due by `now`, with
    /// the user's signed press, for the Bridge Service to check again before it starts them.
    pub fn due(&self, now: i64) -> anyhow::Result<Vec<(TaskView, SignedInstruction)>> {
        let db = self.db.lock().expect("database lock");
        let mut statement = db.prepare(&format!(
            "SELECT {TASK_COLUMNS}, t.approved FROM {TASK_TABLES}
             WHERE t.lane = 'scheduled' AND t.archived_at IS NULL AND t.approved IS NOT NULL AND t.paused = 0 AND t.next_at <= ?1 ORDER BY t.next_at"
        ))?;
        let rows = statement.query_map([now], |row| Ok((task_from_row(row)?, row.get::<_, String>(TASK_COLUMN_COUNT)?)))?;
        let mut due = Vec::new();
        for row in rows {
            let (mut task, signed) = row?;
            attach_sessions(&db, std::slice::from_mut(&mut task))?;
            match serde_json::from_str(&signed) {
                Ok(signed) => due.push((task, signed)),
                Err(error) => tracing::error!("a stored schedule approval is unreadable: {error}"),
            }
        }
        Ok(due)
    }

    /// When the next card on a schedule is due, if one is.
    pub fn next_due_after(&self, now: i64) -> anyhow::Result<Option<i64>> {
        let db = self.db.lock().expect("database lock");
        Ok(db.query_row("SELECT MIN(next_at) FROM tasks WHERE lane = 'scheduled' AND archived_at IS NULL AND approved IS NOT NULL AND paused = 0 AND next_at > ?1", [now], |row| row.get(0))?)
    }

    pub fn next_due(&self) -> anyhow::Result<Option<i64>> {
        let db = self.db.lock().expect("database lock");
        Ok(db.query_row("SELECT MIN(next_at) FROM tasks WHERE lane = 'scheduled' AND archived_at IS NULL AND approved IS NOT NULL AND paused = 0", [], |row| row.get(0))?)
    }

    /// A Schedule press its machine could not take when it came to it, such as one for a time that had
    /// passed by then: the card keeps what it had, and says why.
    pub fn refuse_press(&self, task: Uuid, why: &str) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        db.execute("UPDATE tasks SET problem = ?1, updated_at = ?2 WHERE id = ?3", params![unimatrix_protocol::cut(why, 300), now(), task.to_string()])?;
        drop(db);
        self.changed();
        Ok(())
    }

    /// A schedule that may not run any more, such as one whose App was unpaired, waits for the user's
    /// press again, and the card says why.
    pub fn unapprove(&self, task: Uuid, why: &str) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        db.execute(
            &format!("UPDATE tasks SET {UNAPPROVED}, problem = ?1, updated_at = ?2 WHERE id = ?3"),
            params![unimatrix_protocol::cut(why, 300), now(), task.to_string()],
        )?;
        drop(db);
        self.changed();
        Ok(())
    }

    /// Starts a scheduled card's run in the new conversation `card`: a one-off moves there itself, and a
    /// repeating card makes a copy for the run, staying on its schedule. Only while its brief and times
    /// are what the user signed. A repeat whose last run is still open is skipped, and the card says so.
    /// `who` signed the schedule, and its agent is told so by their name.
    pub fn start_scheduled(&self, task: Uuid, card: Uuid, at: i64, who: &Who) -> Result<ScheduledStart, String> {
        self.start_occurrence(task, card, at, who, None)
    }

    /// Check the exact occurrence under the same database lock as starting it. Any switch applies
    /// only to the new conversation and the run copy, never to the schedule.
    pub fn start_occurrence(&self, task: Uuid, card: Uuid, at: i64, who: &Who,
        expected: Option<(&TaskView, &SignedInstruction, Option<(Harness, Option<&str>)>)>) -> Result<ScheduledStart, String> {
        let db = self.db.lock().expect("database lock");
        let id = task.to_string();
        let Some(mut task) = load_task(&db, &id).map_err(|error| error.to_string())? else { return Err("that card is no longer on the board".into()) };
        if task.archived_at.is_some() {
            return Err("that card is no longer on the board".into());
        }
        let signed: Option<String> = db.query_row("SELECT approved FROM tasks WHERE id = ?1", [&id], |row| row.get(0)).map_err(|error| error.to_string())?;
        let (Some(proposed), Some(due)) = (task.schedule.clone(), task.next_at) else { return Err("it is not on a schedule".into()) };
        if task.lane != "scheduled" || task.paused || due > at {
            return Err("it is not due".into());
        }
        if let Some((before, press, route)) = expected {
            if task.next_at != before.next_at || task.id != before.id || task.brief != before.brief || task.title != before.title
                || task.run_harness != before.run_harness || task.run_model != before.run_model || task.run_effort != before.run_effort
                || signed.as_deref() != Some(serde_json::to_string(press).map_err(|e| e.to_string())?.as_str()) {
                return Err("The approved occurrence changed before it could start.".into());
            }
            if let Some((h, model)) = route {
                task.run_harness = Some(h.as_str().to_string());
                task.run_model = model.map(str::to_string);
                task.run_effort = None;
            }
        }
        let approval = signed.and_then(|signed| serde_json::from_str::<SignedInstruction>(&signed).ok()).and_then(|signed| serde_json::from_str::<ScheduleApproval>(&signed.text).ok());
        let signed_as_is = approval.is_some_and(|approval| {
            approval.task.to_string() == task.id && schedule::tidy(&approval.schedule) == proposed && approval.brief_sha256 == sha256_hex(task.brief.as_bytes())
        });
        if !signed_as_is {
            db.execute(
                &format!("UPDATE tasks SET {UNAPPROVED}, problem = ?1, updated_at = ?2 WHERE id = ?3"),
                params!["Its brief or times changed since you pressed Schedule. Press Schedule again.", at, id],
            )
            .map_err(|error| error.to_string())?;
            drop(db);
            self.changed();
            return Err("its brief or times changed since they were signed".into());
        }
        let repeats = !matches!(proposed.when, When::Once { .. });
        let after = schedule::next_run(&proposed, at)?;
        if repeats {
            let open: Option<()> = db.query_row("SELECT 1 FROM tasks WHERE schedule_of = ?1 AND lane = 'in_progress' AND archived_at IS NULL", [&id], |_| Ok(())).optional().map_err(|error| error.to_string())?;
            if open.is_some() {
                let why = format!("Skipped the run due {}: the last run is still open", schedule::local(due, &proposed));
                db.execute("UPDATE tasks SET next_at = ?1, problem = ?2, updated_at = ?3 WHERE id = ?4", params![after, why, at, id]).map_err(|error| error.to_string())?;
                drop(db);
                self.changed();
                return Ok(ScheduledStart::Skipped);
            }
        }
        let found: Option<(String, String)> = db
            .query_row("SELECT machine_id, name FROM projects WHERE id = ?1", [&task.project_id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()
            .map_err(|error| error.to_string())?;
        let Some((machine, project_name)) = found else { return Err("that project is not on this machine any more".into()) };
        let conversation = card.to_string();
        db.execute(
            "INSERT INTO cards (id, account_id, project_id, machine_id, project_name, title, stage, created_at, updated_at, agent_harness, agent_model, agent_effort)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, ?10, ?11)",
            params![
                conversation,
                OWNER,
                task.project_id,
                machine,
                project_name,
                unimatrix_protocol::cut(&task.title, MAX_TITLE_CHARS),
                Stage::Drafting.as_str(),
                at,
                task.run_harness.as_deref(),
                task.run_model.as_deref(),
                task.run_effort.as_deref(),
            ],
        )
        .map_err(|error| error.to_string())?;
        if repeats {
            let run_id = Uuid::new_v4().to_string();
            db.execute(
                "INSERT INTO tasks (id, project_id, title, lane, position, notes, brief, card_id, schedule_of, run_harness, run_model, run_effort, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 'in_progress', ?4, '[]', ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
                params![
                    run_id,
                    task.project_id,
                    task.title,
                    next_position(&db, &task.project_id, "in_progress").map_err(|error| error.to_string())?,
                    task.brief,
                    conversation,
                    id,
                    task.run_harness.as_deref(),
                    task.run_model.as_deref(),
                    task.run_effort.as_deref(),
                    at,
                ],
            )
            .map_err(|error| error.to_string())?;
            record_task_session(&db, &run_id, Some(&conversation), None, None, at).map_err(|error| error.to_string())?;
            db.execute("UPDATE tasks SET last_at = ?1, next_at = ?2, problem = NULL, updated_at = ?1 WHERE id = ?3", params![at, after, id]).map_err(|error| error.to_string())?;
        } else {
            db.execute(
                &format!(
                    "UPDATE tasks SET lane = 'in_progress', position = ?1, card_id = ?2, {UNAPPROVED}, last_at = ?3, problem = NULL, ended = NULL, ended_at = NULL,
                         done_at = NULL, updated_at = ?3 WHERE id = ?4"
                ),
                params![next_position(&db, &task.project_id, "in_progress").map_err(|error| error.to_string())?, conversation, at, id],
            )
            .map_err(|error| error.to_string())?;
            record_task_session(&db, &id, Some(&conversation), None, None, at).map_err(|error| error.to_string())?;
        }
        add_queued_message(&db, &conversation, &task.brief, false, None).map_err(|error| error.to_string())?;
        db.execute("UPDATE cards SET stage = ?1, outcome = NULL, ask = '', updated_at = ?2, turn_at = ?2 WHERE id = ?3", params![Stage::Queued.as_str(), at, conversation])
            .map_err(|error| error.to_string())?;
        let model: Option<String> = db.query_row("SELECT model FROM tasks WHERE id = ?1", [&id], |row| row.get(0)).map_err(|error| error.to_string())?;
        drop(db);
        self.changed();
        let zone = if proposed.zone.is_empty() { String::new() } else { format!(" ({})", proposed.zone) };
        let late = if at - due > 120 { format!(", and starts at {} because the machine was off or busy then", schedule::local(at, &proposed)) } else { String::new() };
        let note = format!(
            "({} scheduled this card to run {}{zone}. This run was due {}{late}. When you have done it, say the outcome in a sentence or two: that is what reaches the phone of {}.)",
            who.title(),
            schedule::words(&proposed),
            schedule::local(due, &proposed),
            who.call()
        );
        Ok(ScheduledStart::Run { text: task.brief, model, note })
    }
}

/// What starting a scheduled card's run came to.
#[derive(Debug, PartialEq, Eq)]
pub enum ScheduledStart {
    /// It starts: its conversation's first message, the model the user's press named, and a note for its agent.
    Run { text: String, model: Option<String>, note: String },
    /// Its last run is still open, so this one is left out.
    Skipped,
}

/// The card the user is about to sign a schedule for, if it may be: on this project, with a brief that
/// is not being written and is the one they read, not started, and times that can run.
fn approvable(db: &Connection, project: Uuid, approval: &ScheduleApproval, at: i64) -> Result<TaskView, String> {
    let Some(task) = load_task(db, &approval.task.to_string()).map_err(|error| error.to_string())? else { return Err("that card is no longer on the board".into()) };
    if task.archived_at.is_some() {
        return Err("that card is no longer on the board".into());
    }
    if task.project_id != project.to_string() {
        return Err("that card is on another project's board".into());
    }
    if matches!(task.lane.as_str(), "in_progress" | "done") {
        return Err("that card was started already".into());
    }
    if task.briefing {
        return Err("its brief is being written; schedule it once it is done".into());
    }
    if task.brief.trim().is_empty() {
        return Err("brief it first".into());
    }
    if approval.brief_sha256 != sha256_hex(task.brief.as_bytes()) {
        return Err("its brief changed since you read it. Read it again.".into());
    }
    let proposed = schedule::tidy(&approval.schedule);
    schedule::check(&proposed, true)?;
    if !approval.run_now && first_run(&proposed, at)?.is_none() {
        return Err("that time has passed; pick another".into());
    }
    Ok(task)
}

/// When a schedule signed at `at` first runs: a one-off at its time, or at once if that was a moment
/// ago, and a repeat at its next time.
fn first_run(proposed: &Schedule, at: i64) -> Result<Option<i64>, String> {
    Ok(match proposed.when {
        When::Once { .. } => schedule::next_run(proposed, at - 60)?.map(|first| first.max(at)),
        _ => schedule::next_run(proposed, at)?,
    })
}

// ----- the routes an App reaches, over the same sealed channel as the conversations ---------------

#[derive(Deserialize)]
pub(crate) struct NewTask {
    #[serde(default)]
    title: String,
    #[serde(default)]
    lane: Option<String>,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    spoken: bool,
    #[serde(default)]
    brief: Option<String>,
    #[serde(default)]
    origin_card_id: Option<String>,
}

fn parse(id: &str) -> ApiResult<Uuid> {
    id.parse().or_else(|_| fail(StatusCode::NOT_FOUND, "that card is no longer on the board"))
}

fn conflict<T>(message: String) -> ApiResult<T> {
    let status = if message.contains("no longer on the board") || message.contains("not on this machine") { StatusCode::NOT_FOUND } else { StatusCode::CONFLICT };
    Err(ApiError(status, message))
}

pub(crate) async fn list_tasks(State(store): State<CardStore>, Path(project): Path<String>) -> ApiResult<Json<Vec<TaskView>>> {
    let project = project.parse().or_else(|_| fail(StatusCode::NOT_FOUND, "that project is not on this machine"))?;
    store.tasks_of(project).map(Json).or_else(|error| conflict(error.to_string()))
}

/// Every card on a schedule on this machine, for the Scheduled page.
pub(crate) async fn list_scheduled(State(store): State<CardStore>) -> ApiResult<Json<Vec<TaskView>>> {
    store.scheduled().map(Json).or_else(|error| conflict(error.to_string()))
}

/// Completed and archived cards across all projects on this machine, for the History page.
pub(crate) async fn list_task_history(State(store): State<CardStore>) -> ApiResult<Json<Vec<TaskView>>> {
    store.task_history(None, "all", None, 200).map(Json).or_else(|error| conflict(error.to_string()))
}

/// Completed and archived cards for one project.
pub(crate) async fn list_project_task_history(State(store): State<CardStore>, Path(project): Path<String>) -> ApiResult<Json<Vec<TaskView>>> {
    let project = project.parse().or_else(|_| fail(StatusCode::NOT_FOUND, "that project is not on this machine"))?;
    store.task_history(Some(project), "all", None, 200).map(Json).or_else(|error| conflict(error.to_string()))
}

pub(crate) async fn create_task(State(store): State<CardStore>, Path(project): Path<String>, Json(new): Json<NewTask>) -> ApiResult<Json<TaskView>> {
    let project = project.parse().or_else(|_| fail(StatusCode::NOT_FOUND, "that project is not on this machine"))?;
    let note = new.note.map(|text| TaskNote { text, spoken: new.spoken, at: 0 });
    let origin = new.origin_card_id.and_then(|origin| origin.parse().ok());
    store.add_task(project, &new.title, new.lane.as_deref().unwrap_or("ideas"), note, new.brief.as_deref(), origin).map(Json).or_else(conflict)
}

pub(crate) async fn change_task_route(State(store): State<CardStore>, Path((_, id)): Path<(String, String)>, Json(change): Json<TaskChange>) -> ApiResult<Json<TaskView>> {
    store.change_task(parse(&id)?, change).map(Json).or_else(conflict)
}

pub(crate) async fn delete_task_route(State(store): State<CardStore>, Path((_, id)): Path<(String, String)>, body: axum::body::Bytes) -> ApiResult<Json<serde_json::Value>> {
    let purge = serde_json::from_slice::<serde_json::Value>(&body).ok().and_then(|body| body["purge"].as_bool()).unwrap_or(false);
    store.delete_task(parse(&id)?, purge).map(|_| Json(serde_json::json!({ "deleted": id, "purged": purge }))).or_else(conflict)
}

pub(crate) async fn restore_task_route(State(store): State<CardStore>, Path((_, id)): Path<(String, String)>) -> ApiResult<Json<TaskView>> {
    store.restore_task(parse(&id)?).map(Json).or_else(conflict)
}

/// Readies the cards in Next to start: the conversation to sign the Proceed for, and what it signs.
pub(crate) async fn start_tasks(State(store): State<CardStore>, Path(project): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    let project = project.parse().or_else(|_| fail(StatusCode::NOT_FOUND, "that project is not on this machine"))?;
    let (card, text) = store.prepare_start(project).or_else(conflict)?;
    let db = store.db.lock().expect("database lock");
    Ok(Json(serde_json::json!({ "card": load_card(&db, OWNER, &card)?, "text": text })))
}
