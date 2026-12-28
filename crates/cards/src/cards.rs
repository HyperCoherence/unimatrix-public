//! Cards: creating, reading and closing them.

use super::*;

#[derive(Serialize)]
pub(crate) struct CardView {
    pub(crate) id: String,
    pub(crate) project_id: String,
    pub(crate) machine_id: String,
    pub(crate) project_name: String,
    pub(crate) machine_name: String,
    pub(crate) machine_last_seen: i64,
    /// The agent program it talks to: the one its session is in once its agent has started, else its
    /// project's. The App shows its mark and signs the model the user picked for it.
    pub(crate) harness: String,
    pub(crate) title: String,
    pub(crate) stage: String,
    pub(crate) outcome: Option<String>,
    pub(crate) session_id: Option<String>,
    pub(crate) last_agent_message: Option<String>,
    pub(crate) updated_at: i64,
    /// The instruction a cancel would withdraw.
    pub(crate) current_instruction: Option<String>,
    /// The session is open in a terminal on the machine, so messages wait until it closes.
    pub(crate) terminal: bool,
    /// What the agent waits on in the middle of its turn.
    pub(crate) ask: Option<Ask>,
    /// The room this conversation is its agent's in, if it is one.
    pub(crate) room_id: Option<String>,
    /// How the board work this conversation carries out last ended, which the Apps tell the user once.
    pub(crate) task_end: Option<TaskEnd>,
    /// The board card it works on, which the Apps show as what the agent is about: its card in In progress. An agent a
    /// Director started keeps its card once that is done, or back in another column. Left out when there is none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) task: Option<TaskLink>,
    /// The times the plan it waits on proposes on its last line, which the user's Schedule signs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) plan_schedule: Option<unimatrix_protocol::Schedule>,
    /// Which of its project's agents this is, from 1, while it is open and not a room's. Kept while it is open.
    pub(crate) number: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) agent_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) agent_effort: Option<String>,
    /// What the agent actually ran on in its latest turn. Never used to choose the next turn's level.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) last_effort: Option<String>,
    /// The name the user gave its agent, shown in place of the project's name and number.
    pub(crate) name: Option<String>,
    /// The conversation that spawned this agent (such as via `ask`), if another agent did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) spawned_by: Option<String>,
    /// `director` on its project's Director, which leads its work: it keeps the project's notes, answers for it and
    /// hands its cards to agents of its own.
    /// Left out on every other conversation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) role: Option<String>,
    /// `true` on an agent a Director started, its `spawned_by` being a Director's conversation, which Apps call
    /// `Storefront Agent`. Left out on every other conversation. Sent because a member of a shared project never
    /// sees the Director's conversation, so cannot tell from `spawned_by`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) director_agent: bool,
    /// Who holds the plan it waits on in the owner's place, such as `Storefront Director`: a Director answers the
    /// plans of its own agents, and the owner may still press Proceed themselves. Left out while the owner holds it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) ask_with: Option<String>,
    /// It has a whiteboard on its machine: every conversation but a room's, a Director's too. An App that sees
    /// no such field is talking to a machine from before whiteboards, and a Director's that says false to one from
    /// before a Director had one.
    pub(crate) whiteboard: bool,
    /// Its machine keeps the pictures sent with a message, and its agent can look at them: every conversation, a room's
    /// too. An App that sees no such field is talking to a machine from before that.
    pub(crate) pictures: bool,
    /// Its machine keeps the text files sent with a message too, and its agent can read them.
    pub(crate) files: bool,
    /// On a Director, whether a newer conversation took this one's place: `true` on one moved to History for good,
    /// `false` on the project's current one. Left out on every other conversation. A Director without it is on a
    /// machine from before a Director's conversation could be moved there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) replaced: Option<bool>,
    /// On a project's current Director, the decisions it put to the owner that are still open, oldest first. Empty when
    /// there is none. Left out on every other conversation, on a replaced Director and on one in History.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) decisions: Option<Vec<Decision>>,
    /// On an agent of a Director's at rest whose card is done, what it still waits for before it goes to History:
    /// `merge`, `director` or `check`, as [`crate::directing::fill`] says. Left out when it waits for nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) waits_for: Option<String>,
}

/// How a conversation's board card last ended, and when: `done` (moved to Done), `unfinished` (back
/// in To do with a problem) or `open` (its run ended with it still In progress). Cards that ended
/// together are named by the first, with how many more.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct TaskEnd {
    pub(crate) at: i64,
    pub(crate) how: String,
    pub(crate) title: String,
    pub(crate) more: i64,
    pub(crate) problem: Option<String>,
}

/// The board card a conversation works on: its title, its column, and how many `more` of the conversation's cards are
/// in In progress.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct TaskLink {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) lane: String,
    pub(crate) more: i64,
}

pub(crate) const CARD_COLUMNS: &str = concat!(
    "c.id, c.project_id, c.machine_id, c.project_name, m.name, m.last_seen,
    CASE WHEN COALESCE(c.session_id, '') <> '' THEN COALESCE(c.harness, p.harness, '') ELSE COALESCE(c.agent_harness, p.harness, '') END, c.title, c.stage, c.outcome, c.session_id, c.last_agent_message, c.updated_at,
    c.current_instruction, c.terminal, c.ask, c.room_id,
    (SELECT json_object('at', t.ended_at, 'how', t.ended, 'title', t.title, 'problem', t.problem,
         'more', (SELECT COUNT(*) - 1 FROM tasks u WHERE u.card_id = c.id AND u.archived_at IS NULL AND u.ended = t.ended AND u.ended_at = t.ended_at))
     FROM tasks t WHERE t.card_id = c.id AND t.archived_at IS NULL AND t.ended IS NOT NULL ORDER BY t.ended_at DESC, t.position LIMIT 1),
    c.number, c.agent_name, c.agent_model, c.spawned_by, c.agent_effort, c.role, ",
    started_by_director!(),
    ", c.ask_with, c.ask_with_id, c.replaced_by IS NOT NULL,
    (SELECT json_object('id', t.id, 'title', t.title, 'lane', t.lane,
         'more', (SELECT COUNT(*) FROM tasks u WHERE u.card_id = c.id AND u.id <> t.id AND u.lane = 'in_progress' AND u.archived_at IS NULL))
     FROM tasks t WHERE t.card_id = c.id AND ((t.lane = 'in_progress' AND t.archived_at IS NULL) OR ",
    started_by_director!(),
    ")
     ORDER BY (t.lane = 'in_progress' AND t.archived_at IS NULL) DESC,
         CASE WHEN t.lane = 'in_progress' AND t.archived_at IS NULL THEN t.position END, t.updated_at DESC LIMIT 1),
    c.last_effort"
);

pub(crate) const CARD_TABLES: &str = "cards c JOIN machines m ON m.id = c.machine_id LEFT JOIN projects p ON p.id = c.project_id";

pub(crate) fn card_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CardView> {
    let ask: String = row.get(15)?;
    let ask: Option<Ask> = serde_json::from_str(&ask).ok();
    let plan_schedule = match &ask {
        Some(Ask { kind: AskKind::Plan { plan }, .. }) => crate::schedule::split(plan).1,
        _ => None,
    };
    let room_id: Option<String> = row.get(16)?;
    let role: Option<String> = row.get::<_, Option<String>>(23)?.filter(|role| !role.is_empty());
    // The mark holds for the ask it was set on, and for no other that took its place.
    let held_id: Option<String> = row.get(26)?;
    let ask_with = row.get::<_, Option<String>>(25)?.filter(|_| ask.as_ref().is_some_and(|ask| Some(&ask.id) == held_id.as_ref()));
    let replaced = if role.as_deref() == Some(DIRECTOR) { Some(row.get(27)?) } else { None };
    Ok(CardView {
        ask_with,
        replaced,
        // Other tables', which `load_card` and `list_cards` read.
        decisions: None,
        waits_for: None,
        whiteboard: room_id.is_none(),
        pictures: true,
        files: true,
        role,
        id: row.get(0)?,
        project_id: row.get(1)?,
        machine_id: row.get(2)?,
        project_name: row.get(3)?,
        machine_name: row.get(4)?,
        machine_last_seen: row.get(5)?,
        harness: row.get(6)?,
        title: row.get(7)?,
        stage: row.get(8)?,
        outcome: row.get(9)?,
        session_id: row.get(10)?,
        last_agent_message: row.get(11)?,
        updated_at: row.get(12)?,
        current_instruction: row.get(13)?,
        terminal: row.get(14)?,
        ask,
        room_id,
        task_end: row.get::<_, Option<String>>(17)?.and_then(|ended| serde_json::from_str(&ended).ok()),
        task: row.get::<_, Option<String>>(28)?.and_then(|task| serde_json::from_str(&task).ok()),
        plan_schedule,
        number: row.get(18)?,
        name: row.get(19)?,
        agent_model: row.get(20)?,
        spawned_by: row.get(21)?,
        agent_effort: row.get(22)?,
        last_effort: row.get(29)?,
        director_agent: row.get(24)?,
    })
}

impl CardView {
    /// A stage this machine does not know reads as finished.
    pub(crate) fn stage(&self) -> Stage {
        Stage::parse(&self.stage).unwrap_or(Stage::History)
    }

    /// Whether this is its project's Director.
    pub(crate) fn is_director(&self) -> bool {
        self.role.as_deref() == Some(DIRECTOR)
    }
}

/// What `cards.role` and a Card's `role` say on a project's Director.
pub(crate) const DIRECTOR: &str = "director";
/// What an App is told when it tries to put a Director in History.
pub const DIRECTOR_STAYS: &str = "A Director stays with its project. Switch it off on the project instead.";
/// What an App is told when it puts a conversation in History while its agent is at work.
pub const STOP_FIRST: &str = "stop the Project Agent before closing this";
/// What an App is told when it writes to a Director that was switched off.
pub const DIRECTOR_OFF: &str = "This project's Director is switched off. Switch it on on the project first.";
/// What an App is told when it writes to a Director whose conversation was moved to History for a fresh one.
pub const DIRECTOR_REPLACED: &str = "This project's Director has a newer conversation. Write to that one.";
/// What an App is told when it sends a Director a Proceed or a Start.
pub const DIRECTOR_READS: &str = "A Director hands work out to agents of its own and carries none out itself.";

pub(crate) fn load_card(db: &Connection, account: &str, id: &str) -> ApiResult<CardView> {
    let mut card = db
        .query_row(
            &format!("SELECT {CARD_COLUMNS} FROM {CARD_TABLES} WHERE c.id = ?1 AND c.account_id = ?2"),
            params![id, account],
            card_from_row,
        )
        .optional()?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "card not found".into()))?;
    crate::decisions::fill(db, &mut card)?;
    crate::directing::fill(db, &mut card)?;
    Ok(card)
}

pub(crate) async fn list_cards(State(store): State<CardStore>) -> ApiResult<Json<Vec<CardView>>> {
    let db = store.db.lock().expect("database lock");
    let mut statement = db.prepare(&format!(
        "SELECT {CARD_COLUMNS} FROM {CARD_TABLES} WHERE c.account_id = ?1 AND c.kind = 'task' ORDER BY c.updated_at DESC"
    ))?;
    let mut cards = statement.query_map([OWNER], card_from_row)?.collect::<Result<Vec<_>, _>>()?;
    for card in &mut cards {
        crate::decisions::fill(&db, card)?;
        crate::directing::fill(&db, card)?;
    }
    Ok(Json(cards))
}

#[derive(Deserialize)]
pub(crate) struct CreateCard {
    agent_harness: Option<String>,
    agent_model: Option<String>,
    agent_effort: Option<String>,
    name: Option<String>,
    pub(crate) project_id: String,
    /// Left out, the first message names the conversation.
    #[serde(default)]
    pub(crate) title: String,
}

pub(crate) async fn create_card(State(store): State<CardStore>, Json(request): Json<CreateCard>) -> ApiResult<Json<CardView>> {
    let db = store.db.lock().expect("database lock");
    let title = match unimatrix_protocol::cut(&request.title, MAX_TITLE_CHARS) {
        title if title.is_empty() => NEW_TITLE.to_string(),
        title => title,
    };
    let project: Option<(String, String)> = db
        .query_row(
            "SELECT p.machine_id, p.name FROM projects p JOIN machines m ON m.id = p.machine_id WHERE p.id = ?1 AND m.account_id = ?2",
            params![request.project_id, OWNER],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((machine_id, project_name)) = project else {
        return fail(StatusCode::NOT_FOUND, "project not found");
    };
    let name = request.name.map(|s| unimatrix_protocol::cut(s.trim(), MAX_AGENT_NAME_CHARS)).filter(|s| !s.is_empty());
    if let Some(harness) = &request.agent_harness {
        let offered: Option<String> = db.query_row("SELECT offered FROM machines WHERE id = ?1", [&machine_id], |r| r.get(0))?;
        if Harness::parse(harness).is_none() || !offered.as_deref().is_some_and(|s| s.split(',').any(|h| h == harness)) {
            return fail(StatusCode::BAD_REQUEST, "That agent is unavailable on this machine");
        }
    }
    if request.agent_model.as_deref().is_some_and(|s| request.agent_harness.is_none() || s.is_empty() || s.len() > 160 || s.starts_with('-') || s.chars().any(|c| c.is_whitespace() || c.is_control()) || unimatrix_protocol::model_refused(s)) {
        return fail(StatusCode::BAD_REQUEST, "Invalid agent model");
    }
    let effort = match request.agent_effort.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => match unimatrix_protocol::effort_clean(raw) {
            Some(clean) => Some(clean.to_string()),
            None => return fail(StatusCode::BAD_REQUEST, "Invalid reasoning effort"),
        },
        None => None,
    };
    let id = Uuid::new_v4().to_string();
    let at = now();
    db.execute(
        "INSERT INTO cards (id, account_id, project_id, machine_id, project_name, title, stage, created_at, updated_at, agent_harness, agent_model, agent_effort, agent_name)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?8, ?7, ?7, ?9, ?10, ?11, ?12)",
        params![id, OWNER, request.project_id, machine_id, project_name, title, at, Stage::Drafting.as_str(), request.agent_harness, request.agent_model, effort, name],
    )?;
    Ok(Json(load_card(&db, OWNER, &id)?))
}

#[derive(Serialize)]
pub(crate) struct MessageView {
    /// In the order said. Only ever added to: a message is never changed but for `queued` going off.
    pub(crate) id: i64,
    pub(crate) role: String,
    pub(crate) text: String,
    pub(crate) created_at: i64,
    /// Sent while the agent worked, and not taken in by it yet.
    pub(crate) queued: bool,
    /// Who wrote a post from a room.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) author: Option<String>,
    /// Language of a `said` line (such as "en" or "de") for multilingual speech synthesis.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) lang: Option<String>,
    /// `true` on one too long for a part, whose text ends early here. The store keeps all of it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) cut: bool,
}

#[derive(Serialize)]
pub(crate) struct CardDetail {
    pub(crate) card: CardView,
    pub(crate) messages: Vec<MessageView>,
    /// The machine takes voice messages.
    pub(crate) voice_messages: bool,
    /// The machine says the agent's spoken lines for the Apps, as audio.
    pub(crate) voice_speaks: bool,
    /// The board cards this conversation was started for, in board order. In a part, those in progress and then those
    /// changed last, a few at most.
    pub(crate) tasks: Vec<TaskView>,
    /// Asked for only the messages after this id, these are they, and `count` says how many it has in all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) after: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) count: Option<usize>,
    /// On a part, how many messages come before its first one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) earlier: Option<usize>,
    /// On a part, how many pictures an agent showed come before its first message, which an App numbers old ones by.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) pictures_before: Option<usize>,
}

/// The most messages of a part, whatever is asked for.
const PART_MESSAGES: usize = 1000;
/// The most a part's messages take, as they stand in the answer. An App's link holds its copy to the same.
const PART_BYTES: usize = 512 * 1024;
/// The most one text takes of that. A longer one is cut there.
const PART_TEXT_BYTES: usize = 256 * 1024;
/// The board cards that come with a part.
const PART_TASKS: usize = 20;
const PART_TASK_BYTES: usize = 256 * 1024;
/// The most a whole conversation takes. Sealed, the Task Hub would refuse a little more than this. A longer one is
/// answered with its newest part.
const WHOLE_BYTES: usize = 5 * 1024 * 1024;
/// What stands in front of that part, for an App that can't ask for the rest.
const LEFT_OUT: &str = "Earlier messages are left out here. This version of the App can't load a conversation this long. Update it to see them.";

/// How much of a conversation an answer brings: all of it, or all after the message `after`. With `last` it is a part of
/// at most so many messages: the newest, the one just before the message `before`, or what is new after `after`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Part {
    last: Option<usize>,
    before: Option<i64>,
    after: Option<i64>,
}

impl Part {
    /// What the body of a read asks for.
    fn read(body: &[u8]) -> Self {
        let asked: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
        Self { before: asked["before"].as_i64(), after: asked["after"].as_i64(), ..Self::newest(&asked["last"]) }
    }

    /// What a press is answered with: the newest part when it names `last`.
    pub(crate) fn newest(last: &serde_json::Value) -> Self {
        Self { last: last.as_i64().map(|last| last.clamp(1, PART_MESSAGES as i64) as usize), ..Self::default() }
    }
}

const MESSAGE_COLUMNS: &str = "id, role, text, created_at, queued, author, lang";

fn message_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MessageView> {
    Ok(MessageView {
        id: row.get(0)?,
        role: row.get(1)?,
        text: row.get(2)?,
        created_at: row.get(3)?,
        queued: row.get(4)?,
        author: row.get(5)?,
        lang: row.get(6)?,
        cut: false,
    })
}

/// How much something takes in an answer, with the comma after it.
fn json_size(value: &impl Serialize) -> usize {
    serde_json::to_vec(value).map_or(0, |json| json.len() + 1)
}

/// Cuts a text to what one takes of a part at most, as it stands in the answer. Returns whether it was longer.
fn cut_for_a_part(text: &mut String) -> bool {
    let mut size = 0;
    let end = text.char_indices().find_map(|(at, one)| {
        size += match one {
            '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
            '\0'..='\u{1f}' => 6,
            _ => one.len_utf8(),
        };
        (size > PART_TEXT_BYTES).then_some(at)
    });
    if let Some(end) = end {
        text.truncate(end);
    }
    end.is_some()
}

/// How many messages a conversation has before the one with this id. `i64::MAX` counts all.
fn count_before(db: &Connection, card: &str, id: i64) -> rusqlite::Result<usize> {
    db.query_row("SELECT COUNT(*) FROM messages WHERE card_id = ?1 AND id < ?2", params![card, id], |row| row.get::<_, i64>(0)).map(|count| count as usize)
}

/// How many pictures an agent showed in a conversation before the message with this id. What the user sent, a whiteboard
/// among it, is not one of them.
fn pictures_before(db: &Connection, card: &str, id: i64) -> rusqlite::Result<usize> {
    db.query_row(
        "SELECT COUNT(*) FROM messages WHERE card_id = ?1 AND id < ?2 AND role = 'image'
         AND NOT CASE WHEN json_valid(text) THEN COALESCE(json_extract(text, '$.whiteboard'), 0) ELSE 0 END",
        params![card, id],
        |row| row.get::<_, i64>(0),
    )
    .map(|count| count as usize)
}

/// A conversation, as much of it as is asked for. One too long to be sent whole is answered with its newest part, behind
/// a line that says so.
pub(crate) fn card_detail(db: &Connection, account: &str, id: &str, asked: Part) -> ApiResult<CardDetail> {
    let card = load_card(db, account, id)?;
    if let Some(last) = asked.last {
        return Ok(card_part(db, card, last, asked)?);
    }
    let tasks = tasks_of_card_in(db, id)?;
    if let Some(messages) = messages_after(db, id, asked.after, json_size(&card) + json_size(&tasks))? {
        let count = asked.after.map(|_| count_before(db, id, i64::MAX)).transpose()?;
        return Ok(CardDetail { card, messages, voice_messages: false, voice_speaks: false, tasks, after: asked.after, count, earlier: None, pictures_before: None });
    }
    let mut part = card_part(db, card, PART_MESSAGES, Part::default())?;
    if let Some((id, created_at)) = part.messages.first().map(|first| (first.id - 1, first.created_at)) {
        part.messages.insert(0, MessageView { id, role: "note".into(), text: LEFT_OUT.into(), created_at, queued: false, author: None, lang: None, cut: false });
    }
    Ok(part)
}

/// Every message of a conversation, or those after `after`. `None` when they are too much for one answer beside the
/// `rest` of it.
fn messages_after(db: &Connection, card: &str, after: Option<i64>, rest: usize) -> rusqlite::Result<Option<Vec<MessageView>>> {
    let mut statement = db.prepare(&format!("SELECT {MESSAGE_COLUMNS} FROM messages WHERE card_id = ?1 AND id > ?2 ORDER BY id"))?;
    let mut rows = statement.query(params![card, after.unwrap_or(i64::MIN)])?;
    let (mut messages, mut size) = (Vec::new(), rest);
    while size <= WHOLE_BYTES {
        let Some(row) = rows.next()? else { return Ok(Some(messages)) };
        let message = message_from_row(row)?;
        size += json_size(&message);
        messages.push(message);
    }
    Ok(None)
}

/// A part of a conversation: the messages from the newest back, or from the one before `before`, until there are `last`
/// or they take [`PART_BYTES`], and at least one. The newest part goes back to the first message still queued, as far as
/// its size allows, so such a mark on an earlier one is out of date. Asked for what is new after `after`, it is only
/// that where a part holds it all.
fn card_part(db: &Connection, mut card: CardView, last: usize, asked: Part) -> rusqlite::Result<CardDetail> {
    let before = asked.before;
    let after = asked.after.filter(|_| before.is_none());
    if let Some(said) = &mut card.last_agent_message {
        cut_for_a_part(said);
    }
    // The first message still queued, looked for only once there are enough without it: that goes through all of them.
    let mut queued: Option<Option<i64>> = before.map(|_| None);
    let mut statement = db.prepare(&format!("SELECT {MESSAGE_COLUMNS} FROM messages WHERE card_id = ?1 AND id < ?2 ORDER BY id DESC"))?;
    let mut rows = statement.query(params![card.id, before.unwrap_or(i64::MAX)])?;
    let (mut messages, mut size, mut holds_all) = (Vec::<MessageView>::new(), 0, true);
    while let Some(row) = rows.next()? {
        let mut message = message_from_row(row)?;
        if after.is_some_and(|after| message.id <= after) {
            break;
        }
        message.cut = cut_for_a_part(&mut message.text);
        size += json_size(&message);
        if messages.len() >= last && queued.is_none() {
            // Only what the user sent is ever queued.
            queued = Some(db.query_row("SELECT MIN(id) FROM messages WHERE card_id = ?1 AND role = 'reply' AND queued = 1", [&card.id], |row| row.get(0))?);
        }
        let enough = messages.len() >= last && queued.flatten().is_none_or(|queued| message.id < queued);
        if !messages.is_empty() && (enough || size > PART_BYTES) {
            holds_all = false;
            break;
        }
        messages.push(message);
    }
    messages.reverse();
    let after = after.filter(|_| holds_all);
    let count = Some(count_before(db, &card.id, i64::MAX)?);
    let (earlier, pictures) = match after {
        Some(_) => (None, None),
        None => {
            let first = messages.first().map_or(before.unwrap_or(i64::MAX), |first| first.id);
            (Some(count_before(db, &card.id, first)?), Some(pictures_before(db, &card.id, first)?))
        }
    };
    let tasks = tasks_for_a_part(tasks_of_card_in(db, &card.id)?);
    Ok(CardDetail { card, messages, voice_messages: false, voice_speaks: false, tasks, after, count, earlier, pictures_before: pictures })
}

/// The board cards that come with a part: those in progress, then those changed last, as many as fit. They carry whole
/// briefs, and there are more of them with every card the conversation carries out.
fn tasks_for_a_part(mut tasks: Vec<TaskView>) -> Vec<TaskView> {
    tasks.sort_by_key(|task| if task.lane == "in_progress" && task.archived_at.is_none() { (0, 0) } else { (1, -task.updated_at) });
    let (mut left, mut size) = (PART_TASKS, PART_TASK_BYTES);
    tasks.retain(|task| {
        let takes = json_size(task);
        let fits = left > 0 && takes <= size;
        if fits {
            (left, size) = (left - 1, size - takes);
        }
        fits
    });
    tasks
}

/// An image an agent showed, as the App's Files lists it.
#[derive(Serialize)]
pub(crate) struct ImageView {
    pub(crate) id: String,
    pub(crate) card_id: String,
    pub(crate) project_id: String,
    pub(crate) project_name: String,
    pub(crate) machine_name: String,
    /// The conversation's title.
    pub(crate) conversation: String,
    pub(crate) name: String,
    pub(crate) caption: String,
    pub(crate) created_at: i64,
}

/// Every image agents showed in this machine's conversations, newest first.
pub(crate) async fn list_images(State(store): State<CardStore>) -> ApiResult<Json<Vec<ImageView>>> {
    let db = store.db.lock().expect("database lock");
    let mut statement = db.prepare(
        "SELECT m.text, m.created_at, c.id, c.project_id, c.project_name, k.name, c.title
         FROM messages m JOIN cards c ON c.id = m.card_id JOIN machines k ON k.id = c.machine_id
         WHERE m.role = 'image' AND c.account_id = ?1 AND c.kind = 'task' ORDER BY m.created_at DESC, m.id DESC",
    )?;
    let rows = statement.query_map([OWNER], |row| {
        Ok((row.get::<_, String>(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?))
    })?;
    let mut images = Vec::new();
    for row in rows {
        let (text, created_at, card_id, project_id, project_name, machine_name, conversation) = row?;
        let tag: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        let Some(id) = tag["id"].as_str() else { continue };
        // A whiteboard or a picture sent with a message is the user's, not a file an agent showed.
        if tag["whiteboard"] == true {
            continue;
        }
        let field = |name: &str| tag[name].as_str().unwrap_or_default().to_string();
        images.push(ImageView {
            id: id.to_string(),
            card_id,
            project_id,
            project_name,
            machine_name,
            conversation,
            name: field("name"),
            caption: field("caption"),
            created_at,
        });
    }
    Ok(Json(images))
}

/// How many spoken lines one page holds.
const SPOKEN_PAGE: usize = 200;

/// A line an agent said aloud, as the App's Spoken lists it. `id` is a number and this machine's own, so the App knows a
/// line by its machine and id.
#[derive(Clone, Debug, Serialize)]
pub struct SpokenLine {
    pub id: i64,
    pub card_id: String,
    /// The room it was said in, if its conversation is an agent's in one.
    pub room_id: Option<String>,
    pub project_id: String,
    pub project_name: String,
    pub machine_id: String,
    pub text: String,
    /// The language it was said in, where its agent named one.
    pub lang: Option<String>,
    pub created_at: i64,
    /// `true` on a page's last line when this machine has more before it.
    pub more: bool,
}

impl CardStore {
    /// The tag of each picture in a conversation, oldest first: those its agent showed, and what the user sent, which says
    /// `whiteboard`.
    pub fn pictures_of(&self, card: Uuid) -> anyhow::Result<Vec<serde_json::Value>> {
        let db = self.db.lock().expect("database lock");
        let mut statement = db.prepare("SELECT text FROM messages WHERE card_id = ?1 AND role = 'image' ORDER BY id")?;
        let tags = statement.query_map([card.to_string()], |row| row.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
        Ok(tags.iter().filter_map(|tag| serde_json::from_str(tag).ok()).collect())
    }

    /// The lines agents said aloud, newest first, a page at a time, in rooms and in History too. `projects` keeps those
    /// projects' lines alone, so with none in it there are none. Without `owners`, the conversations that are the owner's
    /// alone, such as a Director's and a room's, are left out. `until` keeps what was said up to that second, itself
    /// included. All of it is cut in the query, before the page is, so a page is full whoever asks.
    pub fn spoken(&self, projects: Option<&[Uuid]>, owners: bool, until: Option<i64>) -> anyhow::Result<Vec<SpokenLine>> {
        let projects = projects.map(|projects| serde_json::json!(projects).to_string());
        let db = self.db.lock().expect("database lock");
        // CROSS JOIN has it go through the messages from the newest and stop once the page is full.
        let mut statement = db.prepare(concat!(
            "SELECT m.id, m.card_id, c.room_id, c.project_id, c.project_name, c.machine_id, m.text, m.lang, m.created_at
             FROM messages m CROSS JOIN cards c ON c.id = m.card_id
             WHERE m.role = 'said' AND c.account_id = ?1 AND c.kind = 'task'
               AND (?2 IS NULL OR c.project_id IN (SELECT value FROM json_each(?2)))
               AND (?3 OR NOT ",
            owners_alone!(),
            ")
               AND (?4 IS NULL OR m.created_at <= ?4)
             ORDER BY m.id DESC LIMIT ?5",
        ))?;
        let mut lines = statement
            .query_map(params![OWNER, projects, owners, until, SPOKEN_PAGE as i64 + 1], |row| {
                Ok(SpokenLine {
                    id: row.get(0)?,
                    card_id: row.get(1)?,
                    room_id: row.get(2)?,
                    project_id: row.get(3)?,
                    project_name: row.get(4)?,
                    machine_id: row.get(5)?,
                    text: row.get(6)?,
                    lang: row.get(7)?,
                    created_at: row.get(8)?,
                    more: false,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if lines.len() > SPOKEN_PAGE {
            lines.truncate(SPOKEN_PAGE);
            lines[SPOKEN_PAGE - 1].more = true;
        }
        Ok(lines)
    }
}

/// A conversation. `{"after": id}` in the body asks for only the messages after that one, and `{"last": n}`, alone or with
/// `before` or `after`, for a part of it: see [`Part`].
pub(crate) async fn get_card(State(store): State<CardStore>, Path(id): Path<String>, body: axum::body::Bytes) -> ApiResult<Json<CardDetail>> {
    let db = store.db.lock().expect("database lock");
    Ok(Json(store.detail(&db, OWNER, &id, Part::read(&body))?))
}

/// The longest name an agent is given, in characters.
pub(crate) const MAX_AGENT_NAME_CHARS: usize = 40;

#[derive(Deserialize)]
pub(crate) struct NameAgent {
    #[serde(default)]
    pub(crate) name: String,
}

/// Names a conversation's agent, on every App. An empty name goes back to its project's name and number.
/// It counts as a change to the conversation, so an App's read that set out before it does not bring the old name back.
pub(crate) async fn name_card(State(store): State<CardStore>, Path(id): Path<String>, Json(request): Json<NameAgent>) -> ApiResult<Json<CardView>> {
    let db = store.db.lock().expect("database lock");
    if load_card(&db, OWNER, &id)?.is_director() {
        return fail(StatusCode::CONFLICT, "a Director goes by its project's name");
    }
    let name = unimatrix_protocol::cut(request.name.trim(), MAX_AGENT_NAME_CHARS);
    db.execute("UPDATE cards SET agent_name = ?1, updated_at = ?2 WHERE id = ?3", params![(!name.is_empty()).then_some(name), now(), id])?;
    Ok(Json(load_card(&db, OWNER, &id)?))
}

/// Puts a conversation in History. Its session stays, so a message carries it on.
pub(crate) async fn close_card(State(store): State<CardStore>, Path(id): Path<String>, body: axum::body::Bytes) -> ApiResult<Json<CardDetail>> {
    let asked: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    let db = store.db.lock().expect("database lock");
    close(&db, &id)?;
    Ok(Json(store.detail(&db, OWNER, &id, Part::newest(&asked["last"]))?))
}

/// Moves a conversation to History, as Move to History does: never a Director, never one at work, and never the question
/// about start-up commands while it is open.
fn close(db: &Connection, id: &str) -> ApiResult<()> {
    let card = load_card(db, OWNER, id)?;
    if card.is_director() {
        return fail(StatusCode::CONFLICT, DIRECTOR_STAYS);
    }
    if !matches!(card.stage(), Stage::YourTurn | Stage::Drafting) {
        return fail(StatusCode::CONFLICT, STOP_FIRST);
    }
    // Put away unanswered, the project's own start-up commands would stay off with nothing left to say so.
    if card.role.as_deref() == Some(crate::requests::STARTUP) && card.ask.is_some() {
        return fail(StatusCode::CONFLICT, "answer it first");
    }
    db.execute("UPDATE cards SET ask = '' WHERE id = ?1", [id])?;
    set_stage(db, id, Stage::History, Some(Outcome::Done))?;
    Ok(())
}

impl CardStore {
    /// Moves a conversation to History as the owner's Move to History does, if it may go: never a Director, and
    /// never one at work. Its session stays, so a message carries it on. Says whether it went.
    pub fn put_away(&self, card: Uuid) -> bool {
        self.put_away_if(card, None)
    }

    /// Recheck automatic retirement while follow-ups and owner intervention are excluded.
    pub fn put_away_if(&self, card: Uuid, reason: Option<crate::directing::Retirement>) -> bool {
        let db = self.db.lock().expect("database lock");
        let id = card.to_string();
        let went = reason.is_none_or(|why| why.eligible(&db, &id).unwrap_or(false)) && close(&db, &id).is_ok();
        drop(db);
        if went {
            self.changed();
        }
        went
    }
}
