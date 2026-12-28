//! The Card store: every conversation with a Project Agent on a machine, with
//! what was said, what the agent waits on, and the rules that move a Card from
//! one stage to the next.
//!
//! It runs inside the Bridge Service. Apps reach it through sealed requests, and
//! the Bridge Service hands it what its Project Agents report. Nothing in here
//! touches the network, and nothing in here can start work: an instruction is
//! only queued, for the Bridge Service to check and run.

/// Whether the card `c` was started by a Director: its `spawned_by` is a Director's conversation, switched on or off.
macro_rules! started_by_director {
    () => {
        "EXISTS (SELECT 1 FROM cards d WHERE d.id = c.spawned_by AND d.role = 'director')"
    };
}

/// Whether the card `c` is its project's owner's alone, open or in History: one with a role, such as a Director's, or
/// an agent's in a room. The one that asks about start-up commands isn't: a member sees that it waits for the owner.
macro_rules! owners_alone {
    () => {
        "(COALESCE(c.role, '') NOT IN ('', 'startup') OR c.room_id IS NOT NULL)"
    };
}

mod cards;
mod db;
mod decisions;
pub mod directing;
mod events;
mod instructions;
mod projects;
mod recall;
mod requests;
mod rooms;
pub mod schedule;
mod sessions;
mod tasks;
#[cfg(test)]
mod tests;

pub use cards::{SpokenLine, DIRECTOR_OFF, DIRECTOR_READS, DIRECTOR_REPLACED, DIRECTOR_STAYS, STOP_FIRST};
pub use decisions::{decided_answer, decision_of, is_decision, Decision, DecisionCard, NewDecision, Settled, Stands, DECISION_GONE, DECISION_PRESSED};
pub use recall::{Recalled, RecalledMessage};
pub use requests::{is_card_request, CardRequest, STARTUP_ASK};
pub use rooms::{may_ask, record_item, refuses, turn_end, AskState, OpenAgent, Outgoing, Refusal, RoomAsk, StoredPost, TurnEnd};
pub use sessions::{CardSession, SessionMessage, WaitingSecret};
pub use tasks::{start_text, ScheduledStart, TaskChange, TaskConversation, TaskMessage, TaskNote, TaskSessionView, TaskView, Writer, BRIEF_LIMIT, LANES, NEXT_LOCKED};

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{SystemTime, UNIX_EPOCH},
};
use unimatrix_protocol::{Ask, AskKind, Harness, InstructionKind, Outcome, ProjectInfo, RunEvent, RunEventKind, SignedInstruction, Stage};
use uuid::Uuid;

use cards::*;
use db::*;
use events::*;
use instructions::*;
use projects::*;
use rooms::{get_room, list_rooms};
use tasks::*;

/// Every Card in this store belongs to the machine's one owner. The columns that
/// name an account remain from when one database held many users' Cards.
const OWNER: &str = "local";
const OFFLINE_AFTER_SECONDS: i64 = 45;
const MAX_TITLE_CHARS: usize = 80;
/// What a new conversation is called until its first message names it.
const NEW_TITLE: &str = "New conversation";
/// No answer to an App is larger than this. A conversation is held to less: see [`cards::card_detail`].
const MAX_ANSWER_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone)]
pub struct CardStore {
    db: Arc<Mutex<Connection>>,
    /// Goes up whenever anything in the store changes, so an App can ask whether
    /// it already has the latest.
    revision: Arc<AtomicI64>,
    /// Whether this machine turns voice messages into text.
    voice_messages: Arc<AtomicBool>,
    /// Whether this machine says agents' spoken lines for the Apps.
    voice_speaks: Arc<AtomicBool>,
    /// The names the machine shows some presses under, by instruction id, in place of the one their App signed
    /// them with: someone invited goes by the name the owner gave them.
    authors: Arc<Mutex<std::collections::HashMap<Uuid, String>>>,
    /// The most characters a card's brief holds, and the text of a fix: see [`CardStore::brief_limit`].
    brief_limit: Arc<AtomicUsize>,
    /// The most cards of one Director's that run side by side: see [`CardStore::cards_at_once`].
    cards_at_once: Arc<AtomicUsize>,
}

impl CardStore {
    pub fn open(path: &str) -> anyhow::Result<Self> {
        Ok(Self {
            db: Arc::new(Mutex::new(open_database(path)?)),
            // Starting from the clock means a restart never repeats an earlier number.
            revision: Arc::new(AtomicI64::new(now())),
            voice_messages: Arc::default(),
            voice_speaks: Arc::default(),
            authors: Arc::default(),
            brief_limit: Arc::new(AtomicUsize::new(BRIEF_LIMIT)),
            cards_at_once: Arc::new(AtomicUsize::new(directing::SIDE_BY_SIDE)),
        })
    }

    /// Shows the press `instruction` under `name` when it is queued, whatever name its App signed it with.
    /// `None` forgets that again.
    pub fn name_author(&self, instruction: Uuid, name: Option<&str>) {
        let mut authors = self.authors.lock().expect("authors lock");
        match name {
            Some(name) => authors.insert(instruction, name.to_string()),
            None => authors.remove(&instruction),
        };
    }

    fn author_named(&self, instruction: Uuid) -> Option<String> {
        self.authors.lock().expect("authors lock").get(&instruction).cloned()
    }

    pub fn revision(&self) -> i64 {
        self.revision.load(Ordering::SeqCst)
    }

    fn changed(&self) {
        self.revision.fetch_add(1, Ordering::SeqCst);
    }

    /// Something the store does not hold changed what an App is shown, such as who may see which project,
    /// so no App may take its last read as still current.
    pub fn touch(&self) {
        self.changed();
    }

    /// Every conversation a project has had.
    pub fn cards_of_project(&self, project: Uuid) -> anyhow::Result<Vec<Uuid>> {
        let db = self.db.lock().expect("database lock");
        let mut statement = db.prepare("SELECT id FROM cards WHERE project_id = ?1")?;
        let ids = statement.query_map([project.to_string()], |row| row.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
        Ok(ids.into_iter().filter_map(|id| id.parse().ok()).collect())
    }

    /// Tells the Apps whether a voice message can be sent to this machine.
    pub fn set_voice_messages(&self, on: bool) {
        if self.voice_messages.swap(on, Ordering::SeqCst) != on {
            self.changed();
        }
    }

    /// Tells the Apps whether this machine says agents' spoken lines. An older machine never
    /// says so, and an App then leaves its lines as text.
    pub fn set_voice_speaks(&self, on: bool) {
        if self.voice_speaks.swap(on, Ordering::SeqCst) != on {
            self.changed();
        }
    }

    /// A Card as the Apps see it, with what the machine can do for it right now: with every message,
    /// or with as much of the conversation as `part` says.
    fn detail(&self, db: &Connection, account: &str, id: &str, part: Part) -> ApiResult<CardDetail> {
        let mut detail = card_detail(db, account, id, part)?;
        detail.voice_messages = self.voice_messages.load(Ordering::SeqCst);
        detail.voice_speaks = self.voice_speaks.load(Ordering::SeqCst);
        Ok(detail)
    }

    /// Tells the store which machine it is on and which projects that machine has.
    pub fn describe(&self, machine_id: Uuid, name: &str, projects: &[ProjectInfo]) -> anyhow::Result<()> {
        let mut db = self.db.lock().expect("database lock");
        let tx = db.transaction()?;
        let machine_id = machine_id.to_string();
        tx.execute(
            "INSERT INTO machines (id, name, account_id, last_seen) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, last_seen = excluded.last_seen",
            params![machine_id, name, OWNER, now()],
        )?;
        tx.execute("DELETE FROM projects", [])?;
        for project in projects {
            tx.execute(
                "INSERT OR REPLACE INTO projects (id, machine_id, name, harness, access, busy, director) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![project.id.to_string(), machine_id, project.name, project.harness.as_str(), project.access.as_str(), project.busy, project.director],
            )?;
        }
        tx.commit()?;
        drop(db);
        self.changed();
        Ok(())
    }

    /// Answers one request from an App, as a status and a JSON body.
    pub async fn call(&self, method: &str, path: &str, body: Option<serde_json::Value>) -> (u16, serde_json::Value) {
        use tower::ServiceExt;
        let refused = |message: &str| (400, serde_json::json!({ "error": message }));
        let Ok(method) = axum::http::Method::from_bytes(method.as_bytes()) else {
            return refused("unknown method");
        };
        let reads_only = method == axum::http::Method::GET;
        let request = axum::http::Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json")
            .body(axum::body::Body::from(body.map(|body| body.to_string()).unwrap_or_default()));
        let Ok(request) = request else {
            return refused("that request cannot be read");
        };
        // The machine is answering, so it is here.
        if let Err(error) = self.db.lock().expect("database lock").execute("UPDATE machines SET last_seen = ?1", [now()]) {
            tracing::error!("could not note the time: {error}");
        }
        let response = match self.router().oneshot(request).await {
            Ok(response) => response,
            Err(never) => match never {},
        };
        let status = response.status();
        let bytes = match axum::body::to_bytes(response.into_body(), MAX_ANSWER_BYTES).await {
            Ok(bytes) => bytes,
            // Never answered as if there were nothing there.
            Err(_) if reads_only => return (413, serde_json::json!({ "error": "That is too long for this machine to send at once." })),
            Err(_) => Default::default(),
        };
        if !reads_only && status.is_success() {
            self.changed();
        }
        (status.as_u16(), serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
    }

    fn router(&self) -> Router {
        Router::new()
            .route("/v1/projects", get(list_projects))
            .route("/v1/projects/{id}/access", post(submit_access))
            .route("/v1/projects/{id}/harness", post(submit_harness))
            .route("/v1/projects/{id}/director", post(submit_director))
            .route("/v1/projects/{id}/next-lock", post(submit_next_lock))
            .route("/v1/projects/{id}/schedule", post(submit_schedule))
            .route("/v1/projects/{id}/approve", post(submit_approve))
            .route("/v1/scheduled", get(list_scheduled))
            .route("/v1/tasks/history", get(list_task_history))
            .route("/v1/cards", get(list_cards).post(create_card))
            .route("/v1/cards/{id}", get(get_card))
            .route("/v1/images", get(list_images))
            .route("/v1/cards/{id}/instructions", post(submit_instruction))
            .route("/v1/cards/{id}/close", post(close_card))
            .route("/v1/cards/{id}/name", post(name_card))
            .route("/v1/projects/{id}/tasks", get(list_tasks).post(create_task))
            .route("/v1/projects/{id}/tasks/history", get(list_project_task_history))
            .route("/v1/projects/{id}/tasks/{task}", post(change_task_route).delete(delete_task_route))
            .route("/v1/projects/{id}/tasks/{task}/restore", post(restore_task_route))
            .route("/v1/projects/{id}/tasks/start", post(start_tasks))
            .route("/v1/decisions", get(decisions::list_decisions))
            .route("/v1/rooms", get(list_rooms))
            .route("/v1/rooms/{id}", get(get_room))
            .with_state(self.clone())
    }

    /// Takes in the Cards a Task Hub stored for this machine before Cards moved to
    /// the machines. Work that was under way then cannot be picked up again, so
    /// those Cards say so. Returns how many Cards came in.
    pub fn import(&self, tables: &serde_json::Value) -> anyhow::Result<usize> {
        let mut db = self.db.lock().expect("database lock");
        let tx = db.transaction()?;
        let mut cards = 0;
        for table in ["cards", "messages", "instructions"] {
            let known: Vec<String> = {
                let mut statement = tx.prepare("SELECT name FROM pragma_table_info(?1)")?;
                let names = statement.query_map([table], |row| row.get(0))?.collect::<Result<_, _>>()?;
                names
            };
            for row in tables[table].as_array().into_iter().flatten().filter_map(|row| row.as_object()) {
                let columns: Vec<&String> = known.iter().filter(|column| row.contains_key(*column)).collect();
                if columns.is_empty() {
                    continue;
                }
                let values = columns.iter().map(|column| match &row[column.as_str()] {
                    // Everything here now belongs to the machine's one owner.
                    _ if column.as_str() == "account_id" => rusqlite::types::Value::Text(OWNER.to_string()),
                    serde_json::Value::Null => rusqlite::types::Value::Null,
                    serde_json::Value::Bool(flag) => rusqlite::types::Value::Integer(i64::from(*flag)),
                    serde_json::Value::Number(number) => match number.as_i64() {
                        Some(whole) => rusqlite::types::Value::Integer(whole),
                        None => rusqlite::types::Value::Real(number.as_f64().unwrap_or(0.0)),
                    },
                    serde_json::Value::String(text) => rusqlite::types::Value::Text(text.clone()),
                    other => rusqlite::types::Value::Text(other.to_string()),
                });
                let names = columns.iter().map(|column| column.as_str()).collect::<Vec<_>>().join(", ");
                let marks = vec!["?"; columns.len()].join(", ");
                let added = tx.execute(
                    &format!("INSERT OR IGNORE INTO {table} ({names}) VALUES ({marks})"),
                    rusqlite::params_from_iter(values),
                )?;
                if table == "cards" {
                    cards += added;
                }
            }
        }
        tx.execute("UPDATE instructions SET state = 'acknowledged' WHERE state = 'pending'", [])?;
        let under_way: Vec<String> = {
            let mut statement = tx.prepare("SELECT id FROM cards WHERE stage IN ('check', 'consulting', 'queued', 'running')")?;
            let rows = statement.query_map([], |row| row.get(0))?.collect::<Result<_, _>>()?;
            rows
        };
        for id in under_way {
            add_message(&tx, &id, "system", "This was under way when the Cards moved to this machine. Send it again.")?;
            set_stage(&tx, &id, Stage::History, Some(Outcome::Failed))?;
        }
        bring_stages_up_to_date(&tx)?;
        tx.commit()?;
        drop(db);
        self.changed();
        Ok(cards)
    }

    /// The instructions the Bridge Service should look at now: every cancel and
    /// every change of access, and per project folder the oldest waiting one.
    /// `busy` names the Card holding each busy folder: an instruction for that
    /// Card goes to its conversation, and one for any other Card waits.
    /// Queues a signed instruction straight into the table, for the engine's tests.
    #[doc(hidden)]
    pub fn queue_for_tests(&self, signed: &SignedInstruction) {
        let db = self.db.lock().expect("database lock");
        db.execute(
            "INSERT INTO instructions (id, card_id, machine_id, project_id, kind, body, state) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending')",
            rusqlite::params![
                signed.instruction.id.to_string(),
                signed.instruction.card_id.to_string(),
                signed.instruction.machine_id.to_string(),
                signed.instruction.project_id.to_string(),
                signed.instruction.kind.as_str(),
                serde_json::to_string(signed).expect("instruction serialises")
            ],
        )
        .expect("queued");
    }

    /// Queues an instruction as an App would, straight into the table, for the tests of `waiting`.
    #[cfg(test)]
    pub(crate) fn queue_for_test(&self, project: Uuid, card: Uuid, kind: unimatrix_protocol::InstructionKind) {
        let target = unimatrix_protocol::Target {
            machine_id: Uuid::new_v4(),
            machine_name: "DESK".into(),
            project_id: project,
            project_name: "Sample".into(),
            card_id: card,
            session_id: None,
            model: None,
            effort: None,
            from: None,
        };
        let signed = SignedInstruction::sign(&unimatrix_protocol::generate_key(), kind, Uuid::new_v4(), target, None, None, String::new());
        let db = self.db.lock().expect("database lock");
        db.execute(
            "INSERT INTO instructions (id, card_id, machine_id, project_id, kind, body, state) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending')",
            rusqlite::params![signed.instruction.id.to_string(), card.to_string(), Uuid::nil().to_string(), project.to_string(), kind.as_str(), serde_json::to_string(&signed).unwrap()],
        )
        .unwrap();
    }

    /// What may go ahead of the instructions queued on the Cards. `changing` names, by project, what
    /// may change its folder now: each conversation carrying out its plan, or (`true`) a session in a terminal.
    /// Before Proceed every conversation only reads, so they all talk at once; a Proceed waits while the
    /// project has `cap` at work already (None lets any number), and a conversation open in a terminal
    /// waits until it closes there.
    pub fn waiting(&self, changing: &HashMap<Uuid, Vec<(Uuid, bool)>>, cap: Option<usize>) -> anyhow::Result<Vec<SignedInstruction>> {
        let db = self.db.lock().expect("database lock");
        let mut statement = db.prepare("SELECT project_id, card_id, kind, body FROM instructions WHERE state = 'pending' ORDER BY rowid")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, String>(3)?))
        })?;
        // How many may change each project's folder once these go ahead: those at work, and the Proceeds offered.
        let mut proceeding: HashMap<String, usize> = HashMap::new();
        let mut instructions = Vec::new();
        for row in rows {
            let (project_id, card_id, kind, body) = row?;
            // A cancel, a project press and an answer to a request for leave never wait for a folder.
            let at_once = [
                InstructionKind::Cancel, InstructionKind::Access, InstructionKind::Harness, InstructionKind::Schedule,
                InstructionKind::Director, InstructionKind::Approve, InstructionKind::NextLock, InstructionKind::Permit,
            ]
            .iter()
            .any(|at_once| kind == at_once.as_str());
            let holders = project_id.parse().ok().and_then(|id: Uuid| changing.get(&id)).map(Vec::as_slice).unwrap_or_default();
            let mine = holders.iter().find(|(card, _)| card.to_string() == card_id).map(|(_, terminal)| *terminal);
            let offered = match mine {
                _ if at_once => true,
                // An answer to a decision writes to no session, so one open in a terminal holds it up no more than a Stop.
                Some(true) => kind == InstructionKind::Answer.as_str() && serde_json::from_str::<SignedInstruction>(&body).is_ok_and(|signed| decision_of(&signed).is_some()),
                _ if kind != InstructionKind::Proceed.as_str() => true,
                Some(false) => true,
                // A Proceed for each place free in the folder; the engine takes the place for it.
                None => {
                    let taken = proceeding.entry(project_id).or_insert(holders.len());
                    let room = cap.is_none_or(|cap| *taken < cap);
                    if room {
                        *taken += 1;
                    }
                    room
                }
            };
            if !offered {
                continue;
            }
            match serde_json::from_str::<SignedInstruction>(&body) {
                Ok(instruction) => instructions.push(instruction),
                Err(error) => tracing::error!("stored instruction is unreadable: {error}"),
            }
        }
        Ok(instructions)
    }

    /// The Bridge Service has dealt with an instruction, so it is not offered again. An answer to a decision that did
    /// not settle it, such as a refused one, leaves the decision as it was before.
    pub fn acknowledge(&self, id: Uuid) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        db.execute("UPDATE instructions SET state = 'acknowledged' WHERE id = ?1", [id.to_string()])?;
        let let_go = decisions::let_go(&db, "pressed = ?1", &id.to_string())?;
        drop(db);
        if let_go {
            self.changed();
        }
        Ok(())
    }

    /// Records what a conversation reported, which may move its Card to another stage.
    pub fn record(&self, event: &RunEvent) -> anyhow::Result<()> {
        apply_event(&self.db.lock().expect("database lock"), event)?;
        self.changed();
        Ok(())
    }

    /// What the agent of a Card waits on, if anything.
    pub fn ask_of(&self, card_id: Uuid) -> anyhow::Result<Option<Ask>> {
        let db = self.db.lock().expect("database lock");
        let ask: Option<String> = db.query_row("SELECT ask FROM cards WHERE id = ?1", [card_id.to_string()], |row| row.get(0)).optional()?;
        Ok(ask.and_then(|ask| serde_json::from_str(&ask).ok()))
    }
}

#[derive(Debug)]
struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(serde_json::json!({ "error": self.1 }))).into_response()
    }
}

impl From<rusqlite::Error> for ApiError {
    fn from(error: rusqlite::Error) -> Self {
        tracing::error!("database error: {error}");
        // The cause goes to the machine's log, not to the App.
        ApiError(StatusCode::INTERNAL_SERVER_ERROR, "the machine could not read or save its Cards. Its log, bridge.log, says why.".into())
    }
}

type ApiResult<T> = Result<T, ApiError>;

fn fail<T>(status: StatusCode, message: &str) -> ApiResult<T> {
    Err(ApiError(status, message.to_string()))
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}
