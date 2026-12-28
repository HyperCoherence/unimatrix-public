//! The decisions a project's Director put to the owner. Each stays open until it is settled: by an option picked, an
//! answer of the owner's own, or words of theirs the Director recorded. They belong to the project rather than to a
//! conversation, so a restart, a move to History and another agent program carry them over as they are.
//!
//! None of them is an ask on a Card: the Director goes on working, and nothing said in its conversation takes one off.

use super::*;
use unimatrix_protocol::{AskOption, DECISION};

const MAX_QUESTION_CHARS: usize = 400;
const MAX_LABEL_CHARS: usize = 60;
const MAX_DESCRIPTION_CHARS: usize = 200;
const MAX_WAITS_CHARS: usize = 120;
/// The most decisions a project has open at once.
const MOST_OPEN: usize = 8;
/// How many settled or withdrawn ones a project keeps, and how many settled ones an App is sent.
const KEPT_CLOSED: i64 = 100;

const OPEN: &str = "open";
const SETTLED: &str = "settled";
const WITHDRAWN: &str = "withdrawn";

/// What an App is told when it answers a decision that is no longer there.
pub const DECISION_GONE: &str = "that question was changed or taken back";
/// What an App is told when an answer to that decision is being taken already.
pub const DECISION_PRESSED: &str = "an answer to that question is on its way already";

/// A question a project's Director put to the owner, as the Apps are sent it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Decision {
    pub id: String,
    pub question: String,
    /// The first is the one the Director recommends.
    pub options: Vec<AskOption>,
    /// The board card it is about, while that is on the board or in its history.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card: Option<DecisionCard>,
    /// What waits on it, in the Director's words.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub waits: String,
    /// The agent that asked the Director for it, by the Bridge Service's own record.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub asker: String,
    pub created_at: i64,
    /// How it was settled, once it was.
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub settled: Option<Settled>,
    #[serde(skip)]
    pub project: Uuid,
    /// The Director took it back, or put another in its place.
    #[serde(skip)]
    pub withdrawn: bool,
    /// An answer from an App is on its way to the Bridge Service, which has not checked it yet.
    #[serde(skip)]
    pub pressed: bool,
    /// Settled in an App, and the Director was not told yet.
    #[serde(skip)]
    pub unheard: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DecisionCard {
    pub id: Uuid,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Settled {
    pub answer: String,
    /// The answer before this one, where it was changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub was: Option<String>,
    /// `pick` for an option pressed in an App, `words` for an answer of the owner's own.
    pub how: String,
    /// Whose answer it is, by name.
    pub by: String,
    pub settled_at: i64,
}

impl Decision {
    pub fn is_open(&self) -> bool {
        self.settled.is_none() && !self.withdrawn
    }

    /// Whether `answer` is one of its options, rather than words of the owner's own.
    pub fn offers(&self, answer: &str) -> bool {
        self.options.iter().any(|option| option.label == answer)
    }
}

/// What a Director puts to the owner.
#[derive(Clone, Debug, Default)]
pub struct NewDecision {
    pub question: String,
    pub options: Vec<AskOption>,
    /// A card of its project's board.
    pub card: Option<Uuid>,
    pub waits: String,
    pub asker: String,
    /// The open decision this one takes the place of.
    pub replaces: Option<String>,
}

/// Why a decision was not settled or taken back, with how it stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stands {
    /// The project has none with that id.
    Unknown,
    /// An answer from an App is on its way.
    Pressed(Decision),
    /// Settled in an App, and the Director was not told yet.
    Unheard(Decision),
    /// Settled already: as was asked now, or, for one to be taken back, at all.
    Settled(Decision),
    Withdrawn(Decision),
    /// The store could not be read or written.
    Failed(String),
}

impl From<rusqlite::Error> for Stands {
    fn from(error: rusqlite::Error) -> Self {
        Stands::Failed(error.to_string())
    }
}

/// Whether an answer with this id is to a decision, which no agent waits on.
pub fn is_decision(ask: &str) -> bool {
    ask.starts_with(DECISION)
}

/// The decision a signed answer is to, if it is to one.
pub fn decision_of(signed: &SignedInstruction) -> Option<unimatrix_protocol::Answers> {
    let answers = (signed.instruction.kind == InstructionKind::Answer).then(|| serde_json::from_str::<unimatrix_protocol::Answers>(&signed.text).ok()).flatten();
    answers.filter(|answers| is_decision(&answers.ask))
}

/// What an answer to a decision says: the one question's, trimmed. Empty when it answers nothing.
pub fn decided_answer(answers: &unimatrix_protocol::Answers) -> &str {
    match answers.answers.as_slice() {
        [only] if only.question == "0" => only.answer.trim(),
        _ => "",
    }
}

pub(crate) fn create_table(db: &Connection) -> rusqlite::Result<()> {
    // `place` orders the open ones and goes to the one that replaces another. `pressed` is the instruction on its way.
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS decisions (
             id TEXT PRIMARY KEY, project_id TEXT NOT NULL, place INTEGER NOT NULL, question TEXT NOT NULL, options TEXT NOT NULL,
             task_id TEXT, waits TEXT NOT NULL, asker TEXT NOT NULL, created_at INTEGER NOT NULL, state TEXT NOT NULL DEFAULT 'open',
             answer TEXT NOT NULL DEFAULT '', was TEXT, how TEXT NOT NULL DEFAULT '', by_name TEXT NOT NULL DEFAULT '', settled_at INTEGER,
             pressed TEXT, heard INTEGER NOT NULL DEFAULT 1);
         CREATE INDEX IF NOT EXISTS decisions_by_project ON decisions (project_id, state, place);",
    )
}

const COLUMNS: &str = "d.id, d.project_id, d.question, d.options, t.id, t.title, d.waits, d.asker, d.created_at, d.state, d.answer, d.was, d.how, d.by_name,
    d.settled_at, d.pressed IS NOT NULL, d.heard";
const TABLES: &str = "decisions d LEFT JOIN tasks t ON t.id = d.task_id";

fn from_row(row: &rusqlite::Row) -> rusqlite::Result<Decision> {
    let state: String = row.get(9)?;
    let task: Option<String> = row.get(4)?;
    let title: Option<String> = row.get(5)?;
    let settled = if state == SETTLED {
        Some(Settled { answer: row.get(10)?, was: row.get(11)?, how: row.get(12)?, by: row.get(13)?, settled_at: row.get::<_, Option<i64>>(14)?.unwrap_or_default() })
    } else {
        None
    };
    Ok(Decision {
        id: row.get(0)?,
        project: row.get::<_, String>(1)?.parse().unwrap_or_default(),
        question: row.get(2)?,
        options: serde_json::from_str(&row.get::<_, String>(3)?).unwrap_or_default(),
        card: task.and_then(|id| id.parse::<Uuid>().ok()).zip(title).map(|(id, title)| DecisionCard { id, title }),
        waits: row.get(6)?,
        asker: row.get(7)?,
        created_at: row.get(8)?,
        unheard: settled.is_some() && !row.get::<_, bool>(16)?,
        settled,
        withdrawn: state == WITHDRAWN,
        pressed: row.get(15)?,
    })
}

fn query(db: &Connection, filter: &str, values: impl rusqlite::Params) -> rusqlite::Result<Vec<Decision>> {
    let mut statement = db.prepare(&format!("SELECT {COLUMNS} FROM {TABLES} WHERE {filter}"))?;
    let rows = statement.query_map(values, from_row)?.collect();
    rows
}

fn find(db: &Connection, id: &str, project: Uuid) -> rusqlite::Result<Option<Decision>> {
    Ok(query(db, "d.id = ?1 AND d.project_id = ?2", params![id, project.to_string()])?.into_iter().next())
}

/// A project's open decisions, oldest first, one whose answer is on its way among them.
fn open_of(db: &Connection, project: &str) -> rusqlite::Result<Vec<Decision>> {
    query(db, "d.project_id = ?1 AND d.state = 'open' ORDER BY d.place", [project])
}

/// Puts the open decisions on the Card of a project's current Director, and on no other: a replaced one and one in
/// History say nothing of them. One whose answer is on its way is off it already.
pub(crate) fn fill(db: &Connection, card: &mut CardView) -> rusqlite::Result<()> {
    if card.is_director() && card.replaced == Some(false) && card.stage() != Stage::History {
        card.decisions = Some(open_of(db, &card.project_id)?.into_iter().filter(|decision| !decision.pressed).collect());
    }
    Ok(())
}

/// Makes the Card of a project's current Director newer. An App keeps the newer of two copies, so it would not show a
/// change to its decisions otherwise.
fn touch(db: &Connection, project: &str) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE cards SET updated_at = ?1 WHERE project_id = ?2 AND role = ?3 AND replaced_by IS NULL AND stage <> ?4",
        params![now(), project, DIRECTOR, Stage::History.as_str()],
    )?;
    Ok(())
}

/// Drops all but the newest closed decisions of a project's. One the Director was not told of, or whose answer is being
/// changed, stays whatever its age.
fn prune(db: &Connection, project: &str) -> rusqlite::Result<()> {
    db.execute(
        "DELETE FROM decisions WHERE project_id = ?1 AND state <> 'open' AND pressed IS NULL AND heard = 1 AND id NOT IN
             (SELECT id FROM decisions WHERE project_id = ?1 AND state <> 'open' ORDER BY settled_at DESC, rowid DESC LIMIT ?2)",
        params![project, KEPT_CLOSED],
    )?;
    Ok(())
}

/// Notes the press `instruction`, an answer from an App, on the decision it is to. That takes an open one off the Card
/// until the Bridge Service has checked it. Returns why not, for the App.
pub(crate) fn press(db: &Connection, project: &str, id: &str, instruction: Uuid) -> rusqlite::Result<Result<(), &'static str>> {
    let pressed = db.execute(
        "UPDATE decisions SET pressed = ?1 WHERE id = ?2 AND project_id = ?3 AND state IN ('open', 'settled') AND pressed IS NULL",
        params![instruction.to_string(), id, project],
    )? == 1;
    if pressed {
        touch(db, project)?;
        return Ok(Ok(()));
    }
    let on_its_way = db.query_row("SELECT EXISTS (SELECT 1 FROM decisions WHERE id = ?1 AND project_id = ?2 AND pressed IS NOT NULL)", params![id, project], |row| row.get(0))?;
    Ok(Err(if on_its_way { DECISION_PRESSED } else { DECISION_GONE }))
}

/// The presses matching `filter` are dealt with, so a decision none of them settled is as it was before. Says whether
/// there was one.
pub(crate) fn let_go(db: &Connection, filter: &str, value: &str) -> rusqlite::Result<bool> {
    let mut statement = db.prepare(&format!("UPDATE decisions SET pressed = NULL WHERE {filter} RETURNING project_id"))?;
    let projects = statement.query_map([value], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for project in &projects {
        touch(db, project)?;
    }
    Ok(!projects.is_empty())
}

/// Text as it is shown on one line, with nothing in it that ends a quotation where the Bridge Service names it.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").replace(['\u{201c}', '\u{201d}'], "'")
}

/// Refused rather than cut: the owner reads all of what they decide.
fn within(text: String, most: usize, what: &str) -> Result<String, String> {
    if text.chars().count() > most {
        return Err(format!("{what} is over {most} characters, and the owner reads all of it: shorten it"));
    }
    Ok(text)
}

/// The question, the options and what waits on it, as they are kept.
fn checked(new: &NewDecision) -> Result<(String, Vec<AskOption>, String), String> {
    let question = within(one_line(&new.question), MAX_QUESTION_CHARS, "the question")?;
    if question.is_empty() {
        return Err("ask the question".into());
    }
    if !(2..=4).contains(&new.options.len()) {
        return Err("give 2 to 4 options, the one you recommend first".into());
    }
    let mut options: Vec<AskOption> = Vec::new();
    for option in &new.options {
        let label = within(one_line(&option.label), MAX_LABEL_CHARS, "an option's label")?;
        if label.is_empty() {
            return Err("give every option a label".into());
        }
        if options.iter().any(|other| other.label.to_lowercase() == label.to_lowercase()) {
            return Err(format!("two options are called \u{201c}{label}\u{201d}: give each a label of its own"));
        }
        options.push(AskOption { label, description: within(one_line(&option.description), MAX_DESCRIPTION_CHARS, "an option's description")? });
    }
    Ok((question, options, within(one_line(&new.waits), MAX_WAITS_CHARS, "what waits on it")?))
}

impl CardStore {
    /// Keeps a decision a project's Director puts to the owner. Returns it, and whether it is new: a question the project
    /// has open already stays as it was put. With `replaces`, that one is taken back and this one takes its place in the
    /// order, in one step, so an answer to the old wording settles nothing. Refused with what to do about it.
    pub fn put_decision(&self, project: Uuid, new: &NewDecision) -> Result<(Decision, bool), String> {
        let (question, options, waits) = checked(new)?;
        let mut db = self.db.lock().expect("database lock");
        let tx = db.transaction().map_err(|error| error.to_string())?;
        let kept = put(&tx, project, new, &question, &options, &waits).map_err(|error| error.to_string())??;
        tx.commit().map_err(|error| error.to_string())?;
        drop(db);
        if kept.1 {
            self.changed();
        }
        Ok(kept)
    }

    /// A project's decision by its id, however it stands.
    pub fn decision(&self, id: &str, project: Uuid) -> anyhow::Result<Option<Decision>> {
        Ok(find(&self.db.lock().expect("database lock"), id, project)?)
    }

    /// A project's open decisions, oldest first, one whose answer is on its way among them.
    pub fn open_decisions(&self, project: Uuid) -> anyhow::Result<Vec<Decision>> {
        Ok(open_of(&self.db.lock().expect("database lock"), &project.to_string())?)
    }

    /// The decisions of a project's settled last, newest first.
    pub fn settled_decisions(&self, project: Uuid, most: usize) -> anyhow::Result<Vec<Decision>> {
        let db = self.db.lock().expect("database lock");
        Ok(query(
            &db,
            "d.project_id = ?1 AND d.state = 'settled' ORDER BY d.settled_at DESC, d.rowid DESC LIMIT ?2",
            params![project.to_string(), most as i64],
        )?)
    }

    /// The decisions settled in an App that the project's Director was not told of yet, in the order they were settled.
    pub fn unheard_decisions(&self, project: Uuid) -> anyhow::Result<Vec<Decision>> {
        let db = self.db.lock().expect("database lock");
        Ok(query(&db, "d.project_id = ?1 AND d.state = 'settled' AND d.heard = 0 ORDER BY d.settled_at, d.place", [project.to_string()])?)
    }

    /// The Director was told how these were settled. One whose answer changed since is still to be told. No App shows
    /// this, so its Card stays as it is.
    pub fn decisions_heard(&self, told: &[Decision]) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        for (decision, settled) in told.iter().filter_map(|decision| decision.settled.as_ref().map(|settled| (decision, settled))) {
            db.execute("UPDATE decisions SET heard = 1 WHERE id = ?1 AND state = 'settled' AND answer = ?2", params![decision.id, settled.answer])?;
        }
        Ok(())
    }

    /// Settles a decision with the answer the press `instruction` brought, checked by the Bridge Service. The Director is
    /// still to be told, unless the answer is the one it knows. None where that press is on no decision of the project's.
    pub fn settle_press(&self, project: Uuid, instruction: Uuid, answer: &str, picked: bool, by: &str) -> anyhow::Result<Option<Decision>> {
        let db = self.db.lock().expect("database lock");
        let id: Option<String> = db
            .query_row(
                "UPDATE decisions SET was = CASE WHEN state = 'settled' AND answer <> ?1 THEN answer ELSE was END,
                     heard = CASE WHEN state = 'settled' AND answer = ?1 THEN heard ELSE 0 END,
                     state = 'settled', answer = ?1, how = ?2, by_name = ?3, settled_at = ?4, pressed = NULL
                 WHERE pressed = ?5 AND project_id = ?6 AND state IN ('open', 'settled') RETURNING id",
                params![answer, if picked { "pick" } else { "words" }, by, now(), instruction.to_string(), project.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        let Some(id) = id else { return Ok(None) };
        let settled = find(&db, &id, project)?;
        touch(&db, &project.to_string())?;
        prune(&db, &project.to_string())?;
        drop(db);
        self.changed();
        Ok(settled)
    }

    /// Records what the owner said as the answer to a decision, or as the new answer to a settled one. It gives way to
    /// an answer from an App: one on its way, or one the Director was not told of yet.
    pub fn settle_in_words(&self, project: Uuid, id: &str, answer: &str, by: &str) -> Result<Decision, Stands> {
        let db = self.db.lock().expect("database lock");
        let settled = db.execute(
            "UPDATE decisions SET was = CASE WHEN state = 'settled' THEN answer ELSE was END, state = 'settled', answer = ?1, how = 'words', by_name = ?2, settled_at = ?3
             WHERE id = ?4 AND project_id = ?5 AND pressed IS NULL AND heard = 1 AND (state = 'open' OR (state = 'settled' AND answer <> ?1))",
            params![answer, by, now(), id, project.to_string()],
        )? == 1;
        self.closed(db, project, id, settled)
    }

    /// Takes an open decision back, with why. An answer on its way goes first.
    pub fn withdraw_decision(&self, project: Uuid, id: &str, why: &str) -> Result<Decision, Stands> {
        let db = self.db.lock().expect("database lock");
        let withdrawn = take_back(&db, project, id, why)?;
        self.closed(db, project, id, withdrawn)
    }

    /// What became of a decision that was to be closed: it, once it is, or how it stands instead.
    fn closed(&self, db: std::sync::MutexGuard<'_, Connection>, project: Uuid, id: &str, done: bool) -> Result<Decision, Stands> {
        let Some(decision) = find(&db, id, project)? else { return Err(Stands::Unknown) };
        if !done {
            return Err(stands(decision));
        }
        touch(&db, &project.to_string())?;
        prune(&db, &project.to_string())?;
        drop(db);
        self.changed();
        Ok(decision)
    }
}

/// How a decision that was not closed stands.
fn stands(decision: Decision) -> Stands {
    if decision.pressed {
        Stands::Pressed(decision)
    } else if decision.unheard {
        Stands::Unheard(decision)
    } else if decision.withdrawn {
        Stands::Withdrawn(decision)
    } else {
        Stands::Settled(decision)
    }
}

fn take_back(db: &Connection, project: Uuid, id: &str, why: &str) -> rusqlite::Result<bool> {
    Ok(db.execute(
        "UPDATE decisions SET state = 'withdrawn', answer = ?1, settled_at = ?2 WHERE id = ?3 AND project_id = ?4 AND state = 'open' AND pressed IS NULL",
        params![why, now(), id, project.to_string()],
    )? == 1)
}

/// `put_decision`, in one transaction. Outside the inner result only what the store failed at.
fn put(tx: &Connection, project: Uuid, new: &NewDecision, question: &str, options: &[AskOption], waits: &str) -> rusqlite::Result<Result<(Decision, bool), String>> {
    let id_of_project = project.to_string();
    if let Some(card) = new.card {
        let there: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM tasks WHERE id = ?1 AND project_id = ?2)", params![card.to_string(), id_of_project], |row| row.get(0))?;
        if !there {
            return Ok(Err("that card is not on this project's board".into()));
        }
    }
    let open = open_of(tx, &id_of_project)?;
    let same = open.iter().find(|open| open.question.to_lowercase() == question.to_lowercase() && Some(&open.id) != new.replaces.as_ref());
    // The place in the order, and the time it has been open since: both go to the one that replaces another.
    let (place, since): (i64, i64) = match &new.replaces {
        None => {
            if let Some(same) = same {
                return Ok(Ok((same.clone(), false)));
            }
            if open.len() >= MOST_OPEN {
                return Ok(Err(format!("{MOST_OPEN} decisions are open already: settle or take one back first")));
            }
            (tx.query_row("SELECT COALESCE(MAX(place), 0) + 1 FROM decisions WHERE project_id = ?1", [&id_of_project], |row| row.get(0))?, now())
        }
        Some(replaced) => {
            if let Some(same) = same {
                return Ok(Err(format!("that question is open already, as {}", same.id)));
            }
            if !take_back(tx, project, replaced, "Put again in other words.")? {
                return Ok(Err(match find(tx, replaced, project)?.map(stands) {
                    None | Some(Stands::Unknown | Stands::Failed(_)) => format!("no decision here has the id {replaced}"),
                    Some(Stands::Pressed(_)) => "an answer to that decision is on its way, so it stays as it is. You are told of it in a turn of its own".into(),
                    Some(Stands::Withdrawn(_)) => "that decision was taken back already".into(),
                    Some(Stands::Settled(was) | Stands::Unheard(was)) => {
                        format!("that decision is settled already: {}", was.settled.map(|settled| settled.answer).unwrap_or_default())
                    }
                }));
            }
            tx.query_row("SELECT place, created_at FROM decisions WHERE id = ?1", [replaced], |row| Ok((row.get(0)?, row.get(1)?)))?
        }
    };
    let id = format!("{DECISION}{}", Uuid::new_v4());
    tx.execute(
        "INSERT INTO decisions (id, project_id, place, question, options, task_id, waits, asker, created_at, state) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            id,
            id_of_project,
            place,
            question,
            serde_json::to_string(options).expect("options serialise"),
            new.card.map(|card| card.to_string()),
            waits,
            one_line(&new.asker),
            since,
            OPEN
        ],
    )?;
    touch(tx, &id_of_project)?;
    prune(tx, &id_of_project)?;
    let kept = find(tx, &id, project)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    Ok(Ok((kept, true)))
}

/// A settled decision as the Apps list it, over every project of the machine.
#[derive(Serialize)]
pub(crate) struct DecidedView {
    #[serde(flatten)]
    decision: Decision,
    project_id: String,
    project_name: String,
    machine_name: String,
    /// The Card to answer on, to change it. Left out while the project's Director is off.
    #[serde(skip_serializing_if = "Option::is_none")]
    director: Option<String>,
}

pub(crate) async fn list_decisions(State(store): State<CardStore>) -> ApiResult<Json<Vec<DecidedView>>> {
    let db = store.db.lock().expect("database lock");
    let mut statement = db.prepare(&format!(
        "SELECT {COLUMNS}, p.id, p.name, m.name,
             (SELECT c.id FROM cards c WHERE c.project_id = p.id AND c.role = ?1 AND c.replaced_by IS NULL AND c.stage <> ?2 LIMIT 1)
         FROM {TABLES} JOIN projects p ON p.id = d.project_id JOIN machines m ON m.id = p.machine_id
         WHERE d.state = 'settled' ORDER BY d.settled_at DESC, d.rowid DESC LIMIT ?3"
    ))?;
    let listed = statement
        .query_map(params![DIRECTOR, Stage::History.as_str(), KEPT_CLOSED], |row| {
            Ok(DecidedView { decision: from_row(row)?, project_id: row.get(17)?, project_name: row.get(18)?, machine_name: row.get(19)?, director: row.get(20)? })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(listed))
}
