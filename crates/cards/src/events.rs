//! What a conversation reports, and what that does to its Card.

use super::*;

pub(crate) fn add_message(db: &Connection, card_id: &str, role: &str, text: &str) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO messages (card_id, role, text, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![card_id, role, text, now()],
    )?;
    Ok(())
}

pub(crate) fn add_said_message(db: &Connection, card_id: &str, text: &str, lang: Option<&str>) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO messages (card_id, role, text, created_at, lang) VALUES (?1, 'said', ?2, ?3, ?4)",
        params![card_id, text, now(), lang],
    )?;
    Ok(())
}

/// What the user said to the agent. `queued` while the agent works and has not taken it in. `author`
/// is the name the person's App signed it with, so a conversation several people talk in shows who
/// said what.
pub(crate) fn add_queued_message(db: &Connection, card_id: &str, text: &str, queued: bool, author: Option<&str>) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO messages (card_id, role, text, created_at, queued, author) VALUES (?1, 'reply', ?2, ?3, ?4, ?5)",
        params![card_id, text, now(), queued, author],
    )?;
    Ok(())
}

/// Moves a Card to a stage. A Director's conversation that a newer one replaced stays in History for good, whatever
/// its old process still reports.
pub(crate) fn set_stage(db: &Connection, card_id: &str, stage: Stage, outcome: Option<Outcome>) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE cards SET stage = ?1, outcome = ?2, updated_at = ?3 WHERE id = ?4 AND (replaced_by IS NULL OR ?1 = 'history')",
        params![stage.as_str(), outcome.map(Outcome::as_str), now(), card_id],
    )?;
    Ok(())
}

/// The agent's turn is over, however it ended: the next move is the user's. A
/// conversation that never reached the agent is still a new one.
pub(crate) fn stopped(db: &Connection, card_id: &str) -> rusqlite::Result<()> {
    db.execute("UPDATE cards SET ask = '' WHERE id = ?1", [card_id])?;
    db.execute("UPDATE messages SET queued = 0 WHERE card_id = ?1", [card_id])?;
    let started: bool = db.query_row("SELECT COALESCE(session_id, '') <> '' FROM cards WHERE id = ?1", [card_id], |row| row.get(0))?;
    set_stage(db, card_id, if started { Stage::YourTurn } else { Stage::Drafting }, None)
}

/// Records what happened in a conversation on the machine.
pub(crate) fn apply_event(db: &Connection, event: &RunEvent) -> rusqlite::Result<()> {
    let first_time = db.execute("INSERT OR IGNORE INTO seen_events (event_id) VALUES (?1)", [event.event_id.to_string()])?;
    if first_time == 0 {
        return Ok(());
    }
    let card_id = event.card_id.to_string();
    let Some(stage): Option<String> = db.query_row("SELECT stage FROM cards WHERE id = ?1", [&card_id], |row| row.get(0)).optional()? else {
        tracing::warn!("event for an unknown Card was ignored");
        return Ok(());
    };
    match &event.kind {
        RunEventKind::Started => {
            // Messages that waited for the folder are with the agent now.
            if stage != Stage::Running.as_str() {
                db.execute("UPDATE messages SET queued = 0 WHERE card_id = ?1", [&card_id])?;
            }
            // A card request is put to the owner only while its Director is at rest. It comes back once this turn is over.
            crate::requests::hide(db, &card_id)?;
            set_stage(db, &card_id, Stage::Running, None)?;
        }
        RunEventKind::Session { session_id } => {
            db.execute("UPDATE cards SET session_id = ?1 WHERE id = ?2", params![session_id, card_id])?;
        }
        RunEventKind::Message { text } => {
            add_message(db, &card_id, "project_agent", text)?;
            db.execute("UPDATE cards SET last_agent_message = ?1, updated_at = ?2 WHERE id = ?3", params![text, now(), card_id])?;
        }
        RunEventKind::Asked { ask } => {
            // A plan is the agent's own words, so it stays in the conversation. Proceed sits under it.
            if let AskKind::Plan { plan } = &ask.kind {
                add_message(db, &card_id, "project_agent", plan)?;
                db.execute("UPDATE cards SET last_agent_message = ?1 WHERE id = ?2", params![plan, card_id])?;
            }
            let ask = serde_json::to_string(ask).expect("an ask serialises");
            // A Director's conversation that was replaced waits on nobody any more.
            db.execute("UPDATE cards SET ask = ?1 WHERE id = ?2 AND replaced_by IS NULL", params![ask, card_id])?;
            set_stage(db, &card_id, Stage::YourTurn, None)?;
        }
        RunEventKind::Delivered => {
            db.execute("UPDATE messages SET queued = 0 WHERE card_id = ?1", [&card_id])?;
        }
        // What the agent said aloud stays in the conversation, for whoever reads rather than listens.
        RunEventKind::Said { text, lang } => add_said_message(db, &card_id, text, lang.as_deref())?,
        // An image is a tag in the conversation. The App fetches the image itself from the machine when it is opened.
        // On a whiteboard it has its number there, and a whiteboard, a picture or a file sent with a message is the user's.
        RunEventKind::Image { id, name, caption, number, whiteboard, pasted, file } => {
            let mut tag = serde_json::json!({ "id": id, "name": name, "caption": caption });
            if let Some(number) = number {
                tag["number"] = serde_json::json!(number);
            }
            if *whiteboard {
                tag["whiteboard"] = serde_json::json!(true);
            }
            if *pasted {
                tag["pasted"] = serde_json::json!(true);
            }
            if *file {
                tag["file"] = serde_json::json!(true);
            }
            add_message(db, &card_id, "image", &tag.to_string())?
        }
        RunEventKind::TurnEnded { final_message } => {
            let last: Option<String> = db
                .query_row(
                    "SELECT text FROM messages WHERE card_id = ?1 AND role = 'project_agent' ORDER BY id DESC LIMIT 1",
                    [&card_id],
                    |row| row.get(0),
                )
                .optional()?;
            if !final_message.trim().is_empty() && last.as_deref() != Some(final_message.as_str()) {
                add_message(db, &card_id, "project_agent", final_message)?;
            }
            if !final_message.trim().is_empty() {
                db.execute("UPDATE cards SET last_agent_message = ?1 WHERE id = ?2", params![final_message, card_id])?;
            }
            stopped(db, &card_id)?;
        }
        RunEventKind::Failed { reason } => {
            add_message(db, &card_id, "system", reason)?;
            stopped(db, &card_id)?;
            // A board card whose work failed goes back to To do, saying why, to be started again.
            task_back(db, &card_id, reason, false)?;
        }
        RunEventKind::Rejected { reason } => {
            add_message(db, &card_id, "system", reason)?;
            // Only what waited for the machine is affected. A turn under way carries on.
            if stage == Stage::Queued.as_str() {
                stopped(db, &card_id)?;
                task_back(db, &card_id, reason, false)?;
            }
        }
        // The user stopped it, so there is nothing to tell them.
        RunEventKind::Cancelled => {
            stopped(db, &card_id)?;
            task_back(db, &card_id, "It was stopped before it finished.", true)?;
        }
        RunEventKind::Note { text } => add_message(db, &card_id, "note", text)?,
    }
    Ok(())
}
