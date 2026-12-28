//! The Card store's database: its tables, and bringing an older one up to date.

use super::*;

pub(crate) fn open_database(path: &str) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
    // `machines` holds the one machine this store is on, and `projects` mirrors
    // the Bridge Service's own list, so a Card can be read with their names.
    db.execute_batch(
        "PRAGMA journal_mode = WAL;
         CREATE TABLE IF NOT EXISTS machines (
             id TEXT PRIMARY KEY, name TEXT NOT NULL, account_id TEXT, last_seen INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS projects (
             id TEXT PRIMARY KEY, machine_id TEXT NOT NULL, name TEXT NOT NULL,
             harness TEXT NOT NULL, busy INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS cards (
             id TEXT PRIMARY KEY, account_id TEXT NOT NULL, project_id TEXT NOT NULL,
             machine_id TEXT NOT NULL, project_name TEXT NOT NULL, title TEXT NOT NULL,
             brief TEXT NOT NULL DEFAULT '', stage TEXT NOT NULL, outcome TEXT, session_id TEXT,
             last_agent_message TEXT, reply_draft TEXT NOT NULL DEFAULT '',
             current_instruction TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS messages (
             id INTEGER PRIMARY KEY AUTOINCREMENT, card_id TEXT NOT NULL, role TEXT NOT NULL,
             text TEXT NOT NULL, created_at INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS instructions (
             id TEXT PRIMARY KEY, card_id TEXT NOT NULL, machine_id TEXT NOT NULL,
             project_id TEXT NOT NULL, kind TEXT NOT NULL, body TEXT NOT NULL,
             state TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS seen_events (event_id TEXT PRIMARY KEY);",
    )?;
    // Plans and briefings were Cards of their own kinds. They are kept, and not listed.
    add_column(&db, "cards", "kind", "TEXT NOT NULL DEFAULT 'task'")?;
    // Set while the Card's session is open in a terminal on the machine.
    add_column(&db, "cards", "terminal", "INTEGER NOT NULL DEFAULT 0")?;
    // What the agent waits on in the middle of its turn, as JSON: a question, a plan or a permission.
    add_column(&db, "cards", "ask", "TEXT NOT NULL DEFAULT ''")?;
    // A message sent while the agent worked, which it has not taken in yet.
    add_column(&db, "messages", "queued", "INTEGER NOT NULL DEFAULT 0")?;
    // Language of a `said` line (ISO 639-1, such as "en" or "de") for multilingual speech normalization.
    add_column(&db, "messages", "lang", "TEXT")?;
    // One conversation's messages are read without going through every other's.
    db.execute_batch("CREATE INDEX IF NOT EXISTS messages_by_card ON messages (card_id);")?;
    // What the project's agents may do after Proceed, which an App switches with auto-approve.
    add_column(&db, "projects", "access", "TEXT NOT NULL DEFAULT 'edit_folder'")?;
    // Whether the project has a Director, which an App switches on its sheet.
    add_column(&db, "projects", "director", "INTEGER NOT NULL DEFAULT 0")?;
    // The board: keep the lock apart from the project list, which describe replaces each time.
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS next_locks (project_id TEXT PRIMARY KEY);
         CREATE TABLE IF NOT EXISTS tasks (
             id TEXT PRIMARY KEY, project_id TEXT NOT NULL, title TEXT NOT NULL, lane TEXT NOT NULL,
             position REAL NOT NULL, notes TEXT NOT NULL DEFAULT '[]', brief TEXT NOT NULL DEFAULT '',
             briefing INTEGER NOT NULL DEFAULT 0, card_id TEXT, origin_card_id TEXT, problem TEXT,
             created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, done_at INTEGER);
         CREATE INDEX IF NOT EXISTS tasks_by_project ON tasks (project_id, lane, position);
         CREATE INDEX IF NOT EXISTS tasks_by_card ON tasks (card_id);",
    )?;
    // How a started card's work ended, and when, so the Apps tell the user once: `done`, `unfinished`
    // (back in To do with a problem) or `open` (the run ended with it still In progress).
    add_column(&db, "tasks", "ended", "TEXT")?;
    add_column(&db, "tasks", "ended_at", "INTEGER")?;
    // A card on a schedule: its times as JSON (an agent's proposal, or what the user signed), the user's
    // signed press that lets it run, whether the user paused it, when it runs next and last ran, and the
    // model the press named. Each run of a repeating card is a copy of it, which names it in `schedule_of`.
    add_column(&db, "tasks", "schedule", "TEXT")?;
    add_column(&db, "tasks", "approved", "TEXT")?;
    add_column(&db, "tasks", "paused", "INTEGER NOT NULL DEFAULT 0")?;
    add_column(&db, "tasks", "next_at", "INTEGER")?;
    add_column(&db, "tasks", "last_at", "INTEGER")?;
    add_column(&db, "tasks", "model", "TEXT")?;
    add_column(&db, "tasks", "schedule_of", "TEXT")?;
    // Optional per-card execution override (NULL = project default).
    add_column(&db, "tasks", "run_harness", "TEXT")?;
    add_column(&db, "tasks", "run_model", "TEXT")?;
    add_column(&db, "tasks", "run_effort", "TEXT")?;
    // When a card was archived (removed from the board) so its history and session links remain.
    add_column(&db, "tasks", "archived_at", "INTEGER")?;
    // Every conversation or agent session that executed a board card, kept across retries and archiving.
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS task_sessions (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             task_id TEXT NOT NULL,
             card_id TEXT,
             session_id TEXT,
             harness TEXT,
             linked_at INTEGER NOT NULL
         );
         CREATE UNIQUE INDEX IF NOT EXISTS task_sessions_by_task_card
             ON task_sessions (task_id, card_id) WHERE card_id IS NOT NULL;
         CREATE INDEX IF NOT EXISTS task_sessions_by_task ON task_sessions (task_id, linked_at);
         CREATE INDEX IF NOT EXISTS task_sessions_by_card ON task_sessions (card_id);",
    )?;
    // When the conversation's agent last began a turn: the user's word reaching it while it neither
    // worked nor waited on them. An answer, an Allow or a word sent while it works is the same turn.
    add_column(&db, "cards", "turn_at", "INTEGER")?;
    // The agent program a conversation's session belongs to, kept once its agent starts, so a conversation
    // carries on with the agent it began with when its project gets another. Conversations from before
    // took their project's agent, which is still the one their session is in.
    if !has_column(&db, "cards", "harness")? {
        add_column(&db, "cards", "harness", "TEXT")?;
        db.execute(
            "UPDATE cards SET harness = (SELECT p.harness FROM projects p WHERE p.id = cards.project_id) WHERE COALESCE(session_id, '') <> ''",
            [],
        )?;
    }
    // The agent programs the machine offers its projects, by name and comma-separated. Empty until it says.
    add_column(&db, "machines", "offered", "TEXT")?;
    rooms::create_tables(&db)?;
    // The cards a project's Director handed out, and where each stands.
    crate::directing::create_table(&db)?;
    // The cards other agents asked a Director for, which wait for the owner.
    crate::requests::create_table(&db)?;
    // The decisions a Director put to the owner, which stay open until they are settled.
    crate::decisions::create_table(&db)?;
    // A card the owner checked for the Director to run: its title and brief as they read them, and when.
    add_column(&db, "tasks", "checked_title", "TEXT")?;
    add_column(&db, "tasks", "checked_brief", "TEXT")?;
    add_column(&db, "tasks", "checked_at", "INTEGER")?;
    // A card written or changed by someone who may only plan: needs the owner's check before a Director may hand it out.
    add_column(&db, "tasks", "needs_check", "INTEGER NOT NULL DEFAULT 0")?;
    // A plan an agent of a Director's waits on, held for that Director to proceed in the owner's place: who holds
    // it, such as `Storefront Director`, and the ask it holds, so the mark goes with any other ask.
    add_column(&db, "cards", "ask_with", "TEXT")?;
    add_column(&db, "cards", "ask_with_id", "TEXT")?;
    // The owner wrote to an agent a Director started, or stopped it: what it asks from then on is theirs.
    add_column(&db, "cards", "stepped_in", "INTEGER NOT NULL DEFAULT 0")?;
    // Someone who may only plan wrote in this conversation or drew on its whiteboard: board edits from it need the owner's check.
    add_column(&db, "cards", "plan_steered", "INTEGER NOT NULL DEFAULT 0")?;
    number_agents(&db)?;
    // Backfill executing conversation links for existing board cards.
    db.execute(
        "INSERT OR IGNORE INTO task_sessions (task_id, card_id, session_id, harness, linked_at)
         SELECT t.id, t.card_id, NULLIF(c.session_id, ''), COALESCE(NULLIF(c.harness, ''), NULLIF(c.agent_harness, '')),
                COALESCE(t.done_at, t.updated_at, t.created_at)
         FROM tasks t LEFT JOIN cards c ON c.id = t.card_id
         WHERE t.card_id IS NOT NULL",
        [],
    )?;
    // A brief was being written when the machine stopped, so none is any more.
    db.execute("UPDATE tasks SET briefing = 0 WHERE briefing = 1", [])?;
    bring_stages_up_to_date(&db)?;
    Ok(db)
}

/// The open conversations of a project not in a room, as `o`, other than `NEW`: those whose numbers are taken.
const NUMBERED_BESIDE: &str = "cards o WHERE o.project_id = NEW.project_id AND o.id <> NEW.id AND o.stage <> 'history'
    AND o.room_id IS NULL AND o.kind = 'task' AND o.number IS NOT NULL";

/// Each open conversation of a project is one agent, told apart by a number: the lowest free among the
/// project's open conversations when it is made, or comes back from History, and kept until it goes there.
/// The Apps show it once a project has more than one, unless the user named the agent (`agent_name`).
/// Triggers give it, so every way a conversation is made, from an App, the board, a schedule or a
/// terminal's session, numbers it the same.
pub(crate) fn number_agents(db: &Connection) -> rusqlite::Result<()> {
    if !has_column(db, "cards", "number")? {
        add_column(db, "cards", "number", "INTEGER")?;
        // Those open already are numbered in the order they were made.
        db.execute(
            "UPDATE cards SET number = (SELECT COUNT(*) FROM cards o WHERE o.project_id = cards.project_id AND o.stage <> 'history'
                 AND o.room_id IS NULL AND o.kind = 'task' AND (o.created_at < cards.created_at OR (o.created_at = cards.created_at AND o.id <= cards.id)))
             WHERE stage <> 'history' AND room_id IS NULL AND kind = 'task'",
            [],
        )?;
    }
    add_column(db, "cards", "agent_name", "TEXT")?;
    add_column(db, "cards", "agent_harness", "TEXT")?;
    add_column(db, "cards", "agent_model", "TEXT")?;
    add_column(db, "cards", "agent_effort", "TEXT")?;
    add_column(db, "cards", "last_effort", "TEXT")?;
    add_column(db, "cards", "spawned_by", "TEXT")?;
    // What a conversation is in its project, when it is more than one of its agents: `director` for the one
    // that leads its work, keeps the project's notes and answers for it. It has no number, so the triggers are made
    // again to pass it by.
    add_column(db, "cards", "role", "TEXT")?;
    // The Director conversation that took this one's place, on one that was moved to History for good. A project has
    // one at most that was not replaced: its current Director. The index keeps its name, or a build from before would
    // make its own beside it, which fails on a project with two.
    add_column(db, "cards", "replaced_by", "TEXT")?;
    db.execute_batch(
        "DROP INDEX IF EXISTS one_director;
         CREATE UNIQUE INDEX one_director ON cards (project_id) WHERE role = 'director' AND replaced_by IS NULL;
         DROP TRIGGER IF EXISTS number_new_agent;
         DROP TRIGGER IF EXISTS number_agent_back;",
    )?;
    let lowest_free = format!(
        "UPDATE cards SET number = (SELECT MIN(f.n) FROM (SELECT 1 AS n UNION SELECT o.number + 1 FROM {NUMBERED_BESIDE}) f
             WHERE f.n NOT IN (SELECT o.number FROM {NUMBERED_BESIDE}))
         WHERE id = NEW.id;"
    );
    db.execute_batch(&format!(
        "CREATE TRIGGER number_new_agent AFTER INSERT ON cards
             WHEN NEW.room_id IS NULL AND NEW.kind = 'task' AND NEW.stage <> 'history' AND NEW.role IS NULL
         BEGIN {lowest_free} END;
         CREATE TRIGGER number_agent_back AFTER UPDATE OF stage ON cards
             WHEN OLD.stage = 'history' AND NEW.stage <> 'history' AND NEW.room_id IS NULL AND NEW.kind = 'task' AND NEW.role IS NULL
         BEGIN {lowest_free} END;"
    ))
}

/// The stages of the brief and its check are gone. A Card in one of them is a
/// conversation the user carries on, or a new one if nothing reached the agent.
pub(crate) fn bring_stages_up_to_date(db: &Connection) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE cards SET stage = CASE WHEN COALESCE(session_id, '') <> '' THEN 'your_turn' ELSE 'drafting' END
         WHERE stage IN ('planning', 'consulting', 'check', 'awaiting_approval')",
        [],
    )?;
    Ok(())
}

pub(crate) fn has_column(db: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    let present: i64 = db.query_row(
        "SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name = ?2",
        params![table, column],
        |row| row.get(0),
    )?;
    Ok(present > 0)
}

/// Brings a database from an earlier version up to date. Existing rows are kept.
pub(crate) fn add_column(db: &Connection, table: &str, column: &str, definition: &str) -> rusqlite::Result<()> {
    if !has_column(db, table, column)? {
        db.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"))?;
    }
    Ok(())
}
