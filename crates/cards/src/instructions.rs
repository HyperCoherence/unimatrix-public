//! Signed instructions from an App, queued for the Project Agent or, for a change
//! of access, for its project.

use super::*;
use unimatrix_protocol::{split_about, Answers, Permit, LISTENING_NOTE, TRANSCRIBED_NOTE};

/// A press as an App sends it: what it signed, and beside that how much of the conversation it wants back.
#[derive(Deserialize)]
pub(crate) struct Press {
    #[serde(flatten)]
    signed: SignedInstruction,
    #[serde(default)]
    last: serde_json::Value,
}

pub(crate) async fn submit_instruction(
    State(cards): State<CardStore>,
    Path(id): Path<String>,
    Json(Press { signed, last }): Json<Press>,
) -> ApiResult<Json<CardDetail>> {
    let part = Part::newest(&last);
    let db = cards.db.lock().expect("database lock");
    let card = load_card(&db, OWNER, &id)?;
    let instruction = &signed.instruction;
    if instruction.card_id.to_string() != card.id
        || instruction.machine_id.to_string() != card.machine_id
        || instruction.project_id.to_string() != card.project_id
    {
        return fail(StatusCode::BAD_REQUEST, "the instruction does not match this card");
    }
    let store = |state: &str| -> rusqlite::Result<()> {
        db.execute(
            "INSERT INTO instructions (id, card_id, machine_id, project_id, kind, body, state) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                instruction.id.to_string(),
                card.id,
                card.machine_id,
                card.project_id,
                instruction.kind.as_str(),
                serde_json::to_string(&signed).expect("instruction serialises"),
                state
            ],
        )?;
        Ok(())
    };
    // The agent takes what follows from the user: a message, an answer, Proceed or Allow, shown with
    // the name of whoever pressed, as their App signed it, or as the machine names them.
    let author = cards.author_named(instruction.id).or_else(|| instruction.from.as_deref().and_then(unimatrix_protocol::person_name));
    let hand_over = |said: &str, queued: bool| -> rusqlite::Result<()> {
        store("pending")?;
        add_queued_message(&db, &card.id, said, queued, author.as_deref())?;
        // A turn under way takes it where it is. Otherwise it waits for the machine.
        let stage = if card.stage() == Stage::Running { Stage::Running } else { Stage::Queued };
        // A new turn begins unless the agent works or waits on the user's answer already. On a card request it waits on none.
        let waits = card.ask.as_ref().is_some_and(|ask| !is_card_request(&ask.id) && !ask.id.starts_with("quota-"));
        let new_turn = !waits && !matches!(card.stage(), Stage::Running | Stage::Queued);
        db.execute(
            "UPDATE cards SET current_instruction = ?1, stage = ?2, outcome = NULL, ask = '', updated_at = ?3,
                 turn_at = CASE WHEN ?5 THEN ?3 ELSE turn_at END WHERE id = ?4",
            params![instruction.id.to_string(), stage.as_str(), now(), card.id, new_turn],
        )?;
        Ok(())
    };
    let waiting_for = |kind: &str| card.ask.as_ref().filter(|ask| ask_kind(ask) == kind);

    // A Director carries nothing out itself: nothing lets it carry out a plan or a board card, and one switched off hears nothing.
    // Nor does one whose conversation was replaced, whatever it is sent: the newer one is the Director now.
    if card.is_director() {
        if card.replaced == Some(true) {
            return fail(StatusCode::CONFLICT, DIRECTOR_REPLACED);
        }
        match instruction.kind {
            InstructionKind::Proceed => return fail(StatusCode::CONFLICT, DIRECTOR_READS),
            InstructionKind::Message | InstructionKind::Answer if card.stage() == Stage::History => return fail(StatusCode::CONFLICT, DIRECTOR_OFF),
            _ => {}
        }
    }

    // Nor is an agent there where the Bridge Service asks about start-up commands: it takes the answer and nothing else.
    if card.role.as_deref() == Some(crate::requests::STARTUP) && instruction.kind != InstructionKind::Permit {
        return fail(StatusCode::CONFLICT, "no agent works here. Answer the question instead");
    }

    // An answer to a decision. No agent waits on it, so the conversation stays as it is, at work or at rest, with
    // whatever it asks: the Bridge Service settles the decision, and the Director is told in a turn of its own.
    if let Some(answers) = decision_of(&signed) {
        if decided_answer(&answers).is_empty() {
            return fail(StatusCode::BAD_REQUEST, "pick an answer first");
        }
        if !card.is_director() {
            return fail(StatusCode::CONFLICT, DECISION_GONE);
        }
        // Both or neither: an answer that could not be queued would keep the decision off the Card for good.
        let both = db.unchecked_transaction()?;
        if let Err(why) = crate::decisions::press(&both, &card.project_id, &answers.ask, instruction.id)? {
            return fail(StatusCode::CONFLICT, why);
        }
        store("pending")?;
        both.commit()?;
        return Ok(Json(cards.detail(&db, OWNER, &id, part)?));
    }

    match instruction.kind {
        InstructionKind::Message => {
            // Which decision was on the screen is for the Director alone: no App shows that line, nor is it a title.
            let (text, _) = split_about(&signed.text);
            let said = text.trim();
            if said.is_empty() {
                return fail(StatusCode::BAD_REQUEST, "say something first");
            }
            // Two programs must not write to one session at once.
            if card.terminal {
                return fail(StatusCode::CONFLICT, "this session is open in a terminal on the machine. Close it there first.");
            }
            if instruction.session_id.is_some() && instruction.session_id != card.session_id {
                return fail(StatusCode::CONFLICT, "the message is for a different session");
            }
            if card.title == NEW_TITLE {
                let title = said.trim_end_matches(TRANSCRIBED_NOTE).trim_end_matches(LISTENING_NOTE).lines().find(|line| !line.trim().is_empty()).unwrap_or(NEW_TITLE);
                db.execute("UPDATE cards SET title = ?1 WHERE id = ?2", params![unimatrix_protocol::cut(title, MAX_TITLE_CHARS), card.id])?;
            }
            hand_over(said, card.stage() == Stage::Running)?;
        }
        // Start on the board: the user signed what the cards in Next say, as they were readied for this conversation.
        InstructionKind::Proceed if waiting_for("plan").is_none() && tasks_of_card_in(&db, &card.id)?.iter().any(|task| task.archived_at.is_none()) => {
            if tasks_of_card_in(&db, &card.id)?.iter().any(|task| task.archived_at.is_none() && task.lane == "in_progress") {
                return fail(StatusCode::CONFLICT, "these cards are in progress already");
            }
            let next = next_of(&db, &card.project_id)?;
            if next.is_empty() || next.iter().any(|task| task.card_id.as_deref() != Some(card.id.as_str())) || start_text(&next).trim() != signed.text.trim() {
                return fail(StatusCode::CONFLICT, "the cards in Next changed since you pressed Start. Press Start again.");
            }
            if let Err(why) = startable(&db, &card.project_id, &next) {
                return fail(StatusCode::CONFLICT, &why);
            }
            if card.terminal {
                return fail(StatusCode::CONFLICT, "this session is open in a terminal on the machine. Close it there first.");
            }
            // Taken now, so a second start, from here or anywhere, is refused.
            take_next(&db, &card.id)?;
            hand_over(signed.text.trim(), false)?;
        }
        InstructionKind::Proceed => {
            let Some(ask) = waiting_for("plan") else {
                return fail(StatusCode::CONFLICT, "the Project Agent is not waiting for Proceed");
            };
            // Proceed signs the plan the user read. A plan that changed since needs reading again.
            if !matches!(&ask.kind, AskKind::Plan { plan } if plan.trim() == signed.text.trim()) {
                return fail(StatusCode::CONFLICT, "the plan has changed since you read it. Read it again.");
            }
            add_proceeded(&db, &card, signed.text.trim())?;
            hand_over("Proceed", false)?;
        }
        InstructionKind::Answer => {
            let Ok(answers) = serde_json::from_str::<Answers>(&signed.text) else {
                return fail(StatusCode::BAD_REQUEST, "that answer cannot be read");
            };
            let Some(Ask { kind: AskKind::Question { questions }, .. }) = waiting_for("question").filter(|ask| ask.id == answers.ask) else {
                return fail(StatusCode::CONFLICT, "the Project Agent is not waiting for that answer");
            };
            let said: Vec<String> = questions
                .iter()
                .map(|question| {
                    let given = answers.answers.iter().find(|answer| answer.question == question.id).map(|answer| answer.answer.trim()).unwrap_or_default();
                    // Skip leaves a question to the agent. A card request is the Bridge Service's, which takes it for No.
                    let skipped = if answers.ask.starts_with("quota-") { "Hold" } else if is_card_request(&answers.ask) { "No" } else { "Your call." };
                    let given = if given.is_empty() { skipped } else { given };
                    if questions.len() == 1 { given.to_string() } else { format!("{}: {given}", question.header.trim().trim_end_matches(':')) }
                })
                .collect();
            hand_over(&said.join("\n"), false)?;
        }
        InstructionKind::Permit => {
            let Ok(permit) = serde_json::from_str::<Permit>(&signed.text) else {
                return fail(StatusCode::BAD_REQUEST, "that answer cannot be read");
            };
            let Some(ask) = waiting_for("permission").filter(|ask| ask.id == permit.ask) else {
                return fail(StatusCode::CONFLICT, "the Project Agent is not waiting for that");
            };
            let startup = ask.id.starts_with(crate::STARTUP_ASK);
            // What was trusted or left off stays there to read with the answer.
            if let (true, AskKind::Permission { action, .. }) = (startup, &ask.kind) {
                add_message(&db, &card.id, "system", action)?;
            }
            hand_over(
                match (permit.allow, permit.always) {
                    (true, _) if startup => "Trust",
                    (false, _) if startup => "Leave off",
                    (true, true) => "Always",
                    (true, false) => "Allow",
                    (false, _) => "Deny",
                },
                false,
            )?;
        }
        InstructionKind::Cancel => cancel(&db, &card, &store)?,
        InstructionKind::Access => return fail(StatusCode::BAD_REQUEST, "access is set on the project, not on a Card"),
        InstructionKind::Harness => return fail(StatusCode::BAD_REQUEST, "the agent is set on the project, not on a Card"),
        InstructionKind::Schedule => return fail(StatusCode::BAD_REQUEST, "a schedule is set on the project's board, not on a Card"),
        InstructionKind::Director => return fail(StatusCode::BAD_REQUEST, "a Director is switched on the project, not on a Card"),
        InstructionKind::Approve => return fail(StatusCode::BAD_REQUEST, "a card is checked on the project's board, not on a Card"),
        InstructionKind::NextLock => return fail(StatusCode::BAD_REQUEST, "Next is locked on the project's board, not on a Card"),
    }
    Ok(Json(cards.detail(&db, OWNER, &id, part)?))
}

/// Auto-approve switched on or off in an App: what the project's agents may do
/// after Proceed, signed like any other instruction and queued for the Bridge
/// Service to check and make. It belongs to the project, so no Card holds it.
pub(crate) async fn submit_access(
    State(cards): State<CardStore>,
    Path(id): Path<String>,
    Json(signed): Json<SignedInstruction>,
) -> ApiResult<Json<serde_json::Value>> {
    submit_to_project(&cards, &id, &signed, InstructionKind::Access, "only a change of access is sent here")
}

/// Another agent program picked for the project in an App, for the conversations started from
/// now on. Queued like a change of access, for the Bridge Service to check and make.
pub(crate) async fn submit_harness(
    State(cards): State<CardStore>,
    Path(id): Path<String>,
    Json(signed): Json<SignedInstruction>,
) -> ApiResult<Json<serde_json::Value>> {
    submit_to_project(&cards, &id, &signed, InstructionKind::Harness, "only a change of agent is sent here")
}

/// A Director switched on or off for the project in an App: the signed text is `on` or `off`. Queued
/// like a change of access, for the Bridge Service to check and make.
pub(crate) async fn submit_director(
    State(cards): State<CardStore>,
    Path(id): Path<String>,
    Json(signed): Json<SignedInstruction>,
) -> ApiResult<Json<serde_json::Value>> {
    if !matches!(signed.text.trim(), "on" | "off") {
        return fail(StatusCode::BAD_REQUEST, "a Director is switched on or off");
    }
    submit_to_project(&cards, &id, &signed, InstructionKind::Director, "only a Director's switch is sent here")
}

/// Queue the requested state. Only the Bridge Service may apply it after checking the signature.
pub(crate) async fn submit_next_lock(
    State(cards): State<CardStore>,
    Path(id): Path<String>,
    Json(signed): Json<SignedInstruction>,
) -> ApiResult<Json<serde_json::Value>> {
    if !matches!(signed.text.as_str(), "on" | "off") {
        return fail(StatusCode::BAD_REQUEST, "the lock on Next must be on or off");
    }
    submit_to_project(&cards, &id, &signed, InstructionKind::NextLock, "only the lock on Next is set here")
}

/// The user pressed Schedule on a board card: its brief as they read it and its times, signed. What
/// would not run is refused here, so the App says why at once; the Bridge Service checks the signature
/// before the card goes on its schedule.
pub(crate) async fn submit_schedule(
    State(cards): State<CardStore>,
    Path(id): Path<String>,
    Json(signed): Json<SignedInstruction>,
) -> ApiResult<Json<serde_json::Value>> {
    if signed.instruction.kind == InstructionKind::Schedule {
        let Ok(approval) = serde_json::from_str::<unimatrix_protocol::ScheduleApproval>(&signed.text) else {
            return fail(StatusCode::BAD_REQUEST, "that schedule cannot be read");
        };
        if let Err(why) = cards.check_approval(signed.instruction.project_id, &approval) {
            return fail(StatusCode::CONFLICT, &why);
        }
    }
    submit_to_project(&cards, &id, &signed, InstructionKind::Schedule, "only a schedule is sent here")
}

/// The owner checked a board card for the project's Director, or took the check back: the card's title and brief as
/// they read them, signed. What would not be taken is refused here, so the App says why at once; the Bridge Service
/// checks the signature before the card is checked.
pub(crate) async fn submit_approve(
    State(cards): State<CardStore>,
    Path(id): Path<String>,
    Json(signed): Json<SignedInstruction>,
) -> ApiResult<Json<serde_json::Value>> {
    if signed.instruction.kind == InstructionKind::Approve {
        let Ok(check) = serde_json::from_str::<unimatrix_protocol::CardCheck>(&signed.text) else {
            return fail(StatusCode::BAD_REQUEST, "that check cannot be read");
        };
        if let Err(why) = cards.checkable(signed.instruction.project_id, &check) {
            return fail(StatusCode::CONFLICT, &why);
        }
    }
    submit_to_project(&cards, &id, &signed, InstructionKind::Approve, "only a card's check is sent here")
}

/// Queues a signed change to a project, which no Card holds.
fn submit_to_project(cards: &CardStore, id: &str, signed: &SignedInstruction, kind: InstructionKind, other_kind: &str) -> ApiResult<Json<serde_json::Value>> {
    let db = cards.db.lock().expect("database lock");
    let instruction = &signed.instruction;
    if instruction.kind != kind {
        return fail(StatusCode::BAD_REQUEST, other_kind);
    }
    if id.parse::<Uuid>().ok() != Some(instruction.project_id) || !instruction.card_id.is_nil() {
        return fail(StatusCode::BAD_REQUEST, "the instruction does not match this project");
    }
    let project_id = instruction.project_id.to_string();
    let machine_id: Option<String> =
        db.query_row("SELECT machine_id FROM projects WHERE id = ?1", [&project_id], |row| row.get(0)).optional()?;
    // Never a 404, which is how an App tells a Bridge Service from before this route.
    let Some(machine_id) = machine_id else {
        return fail(StatusCode::CONFLICT, "that project is not on this machine any more");
    };
    if instruction.machine_id.to_string() != machine_id {
        return fail(StatusCode::BAD_REQUEST, "the instruction does not match this project");
    }
    db.execute(
        "INSERT INTO instructions (id, card_id, machine_id, project_id, kind, body, state) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending')",
        params![
            instruction.id.to_string(),
            Uuid::nil().to_string(),
            machine_id,
            project_id,
            instruction.kind.as_str(),
            serde_json::to_string(signed).expect("instruction serialises"),
        ],
    )?;
    Ok(Json(serde_json::Value::Null))
}

fn ask_kind(ask: &Ask) -> &'static str {
    match ask.kind {
        AskKind::Question { .. } => "question",
        AskKind::Plan { .. } => "plan",
        AskKind::Permission { .. } => "permission",
    }
}

pub(crate) fn cancel(db: &Connection, card: &CardView, store: &dyn Fn(&str) -> rusqlite::Result<()>) -> ApiResult<()> {
    // A card request shows on a Director's conversation that has not begun too.
    let asked = card.ask.as_ref().is_some_and(|ask| card.stage() == Stage::YourTurn || is_card_request(&ask.id) || ask.id.starts_with("quota-"));
    let working = matches!(card.stage(), Stage::Queued | Stage::Running) || asked;
    if !working {
        return fail(StatusCode::CONFLICT, "the Project Agent is not working on this");
    }
    // Not collected yet: withdraw it, so it never reaches the agent.
    let withdrawn = db.execute(
        "DELETE FROM instructions WHERE id = (SELECT current_instruction FROM cards WHERE id = ?1) AND state = 'pending'",
        [&card.id],
    )?;
    // The cancel always travels. It names the withdrawn instruction, so the
    // machine refuses that one if a copy of it ever turns up.
    store("pending")?;
    // A machine that is gone cannot confirm. The cancel waits for it, and the Card does not have to.
    if (withdrawn > 0 && card.stage() == Stage::Queued) || now() - card.machine_last_seen > OFFLINE_AFTER_SECONDS {
        stopped(db, &card.id)?;
    }
    Ok(())
}
