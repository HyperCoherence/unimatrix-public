//! The decisions a project's Director puts to the owner: its two tools for them, the owner's signed answer from an App,
//! and what the Director is told of them. The Card store keeps them, by project: see [`unimatrix_cards::Decision`].
//!
//! The tools are answered here, on the conversation's own server, and not by the session: an agent program takes that
//! server's list at every start, also for a session that began without them. Nothing here waits on the owner. Putting a
//! question returns at once, and the Director goes on working.
//!
//! What the owner decided is their answer to that question and nothing else. It is never an Allow, a Proceed, leave for a
//! secret or the check on a card, and nothing may read it as one.

use super::*;
use crate::director::{Source, Turn};
use unimatrix_cards::{decided_answer, Decision, NewDecision, Stands};
use unimatrix_protocol::{rooms::joined, Answers, AskOption};

/// The name of each tool, as the Director calls them.
pub(crate) const PUT: &str = "decision_put";
pub(crate) const SETTLE: &str = "decision_settle";

/// How many of the decisions settled last a session is told as it starts.
const SETTLED_TOLD: usize = 10;
/// Whose answer it is where no name is known.
const OWNER: &str = "the owner";

/// Whether a tool is one of these.
pub(crate) fn is_tool(name: &str) -> bool {
    matches!(name, PUT | SETTLE)
}

/// The tools as a Director is offered them. Claude Code loads them at once rather than when the Director looks for them:
/// one that does not see them asks in its text instead, where nothing keeps the question.
pub(crate) fn tools(who: &Who) -> Vec<Value> {
    let name = who.call();
    vec![
        json!({
            "name": PUT,
            "description": format!(
                "Put a decision to {name}: one question with 2 to 4 options, the one you recommend first. It returns at once, so go on with what does not depend on it. \
                 The question stays in front of {name} until they pick an option, answer in their own words, or you record what they said with {SETTLE}; talking takes nothing away. \
                 What they pick reaches you in a turn of its own. Put only what is {name}'s to decide and what something waits on. \
                 The answer settles that question and nothing else: it is no Proceed, no Allow, no leave for a secret and no check on a card."
            ),
            "inputSchema": { "type": "object", "properties": {
                "question": { "type": "string", "description": format!("The whole question, in at most 400 characters. {name} may read it days from now, so it makes sense by itself.") },
                "options": { "type": "array", "minItems": 2, "maxItems": 4, "description": "What can be decided, the one you recommend first.", "items": { "type": "object", "properties": {
                    "label": { "type": "string", "description": "The answer itself, in at most 60 characters." },
                    "description": { "type": "string", "description": "What it would mean, in at most 200 characters." },
                }, "required": ["label"], "additionalProperties": false } },
                "card": { "type": "string", "description": "The id of the board card it is about, if it is about one." },
                "waits": { "type": "string", "description": "What waits on the answer, in at most 120 characters, such as: the two cards that build on it." },
                "replaces": { "type": "string", "description": "The id of an open decision this one takes the place of, to put it in other words or with other options." },
            }, "required": ["question", "options"], "additionalProperties": false },
            "_meta": { "anthropic/alwaysLoad": true },
        }),
        json!({
            "name": SETTLE,
            "description": format!(
                "Record what {name} said as their answer to a decision you put to them, or take the question back. Recording needs {name}'s own words in this turn, and no other agent's. \
                 When they think aloud about it or ask you something back, leave it open and answer them. What they pick in the App is recorded already. \
                 On a settled decision it records that they decided otherwise. With withdraw it takes an open question back, such as one that no longer matters."
            ),
            "inputSchema": { "type": "object", "properties": {
                "decision": { "type": "string", "description": "The decision's id, as decision_put gave it." },
                "answer": { "type": "string", "description": format!("What {name} decided: the option's label as it stands if it is one of them, else their decision in a few words.") },
                "withdraw": { "type": "boolean", "description": "True to take the question back instead, with why." },
                "why": { "type": "string", "description": format!("Why you take it back, in a sentence. {name} reads it.") },
            }, "required": ["decision"], "additionalProperties": false },
            "_meta": { "anthropic/alwaysLoad": true },
        }),
    ]
}

/// A text one of the tools was called with, unless it is empty.
fn given<'a>(arguments: &'a Value, key: &str) -> Option<&'a str> {
    arguments[key].as_str().map(str::trim).filter(|text| !text.is_empty())
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Words that end their sentence, with a full stop where they end with nothing.
fn ended(text: &str) -> String {
    let text = one_line(text);
    if text.is_empty() || text.ends_with(['.', '!', '?', '\u{2026}']) {
        text
    } else {
        format!("{text}.")
    }
}

/// How a decision was settled, in a few words, or nothing while it was not.
fn answer_of(decision: &Decision) -> String {
    decision.settled.as_ref().map(|settled| one_line(&settled.answer)).unwrap_or_default()
}

/// The options on one line each, numbered, so that one can be named in words. The first is the one recommended.
fn numbered(decision: &Decision) -> String {
    let line = |(at, option): (usize, &AskOption)| {
        let recommended = if at == 0 { " (recommended)" } else { "" };
        let means = if option.description.is_empty() { String::new() } else { format!(": {}", option.description) };
        format!("{}. {}{recommended}{means}", at + 1, option.label)
    };
    decision.options.iter().enumerate().map(line).collect::<Vec<_>>().join("\n")
}

/// The line in the Director's conversation for a decision that was settled, or settled anew.
fn settled_note(decision: &Decision) -> String {
    let (question, answer) = (&decision.question, answer_of(decision));
    match decision.settled.as_ref().and_then(|settled| settled.was.as_deref()) {
        Some(was) => format!("Changed: \u{201c}{question}\u{201d} {answer}, was {}", ended(was)),
        None => format!("Decided: \u{201c}{question}\u{201d} {}", ended(&answer)),
    }
}

/// What the Director is told of the decisions settled in an App since its last turn.
pub(super) fn told_settled(settled: &[Decision], who: &Who) -> String {
    let lines: Vec<String> = settled
        .iter()
        .filter_map(|decision| decision.settled.as_ref().map(|settled| (decision, settled)))
        .map(|(decision, settled)| {
            let how = if settled.how == "pick" { "picked" } else { "answered in their own words:" };
            let mut line = format!("- \u{201c}{}\u{201d} ({}): {} {how} \u{201c}{}\u{201d}.", decision.question, decision.id, settled.by, settled.answer.trim());
            if let Some(was) = &settled.was {
                line.push_str(&format!(" It was \u{201c}{}\u{201d} before.", was.trim()));
            }
            if let Some(card) = &decision.card {
                line.push_str(&format!(" It is about \u{201c}{}\u{201d} (card {}).", card.title.trim(), card.id));
            }
            if !decision.waits.is_empty() {
                line.push_str(&format!(" What waited on it: {}", ended(&decision.waits)));
            }
            line
        })
        .collect();
    format!(
        "[The Bridge Service: {who} settled what you put to them. Each is their answer to that question and nothing else: no Proceed, no Allow, no leave for a secret and no check on a card. A push, a deploy or a release is asked for only where the answer names it.]\n\n{}\n\nGo on with what waited on them.",
        lines.join("\n")
    )
}

impl Engine {
    /// Whether a conversation may put decisions to the owner: the one that is its project's Director now, while that is
    /// switched on.
    pub(crate) fn puts_decisions(&self, project: Uuid, card: Uuid) -> bool {
        self.has_director(project) && self.cards.director_of(project).ok().flatten() == Some(card)
    }

    /// Answers one of the tools: whether it worked, and what the Director is told.
    pub(crate) fn decision_tool(&self, project: Uuid, card: Uuid, name: &str, arguments: &Value) -> (bool, String) {
        if !self.puts_decisions(project, card) {
            return (false, "Not offered.".to_string());
        }
        // What the turn stands on is the session's to say, and nothing in the call.
        let turn = self.director_turns.lock().expect("director turns lock").get(&card).map(|turn| *turn.lock().expect("turn lock")).unwrap_or_default();
        let answered = match name {
            PUT => self.put_to_owner(project, card, arguments, turn),
            _ => self.settle_as_told(project, card, arguments, turn),
        };
        answered.map_or_else(|why| (false, why), |text| (true, text))
    }

    /// `decision_put`: the question is kept, and the Director goes on. The owner's phones are told of a new one, once.
    fn put_to_owner(&self, project: Uuid, director: Uuid, arguments: &Value, turn: Turn) -> Result<String, String> {
        let who = self.who_for_card(director);
        // Another agent's message may bring a question, and it is put as theirs. It changes none that is put already.
        let asked = turn.source == Source::Ask;
        let replaces = given(arguments, "replaces").map(str::to_string);
        if asked && replaces.is_some() {
            return Err(format!("Another agent's message is in this turn, so what {who} is asked already stays as it is. Put it in other words in a turn without one."));
        }
        let asker = match asked {
            false => String::new(),
            true => match self.askers_of_turn(director) {
                askers if askers.is_empty() => "another agent".to_string(),
                askers => joined(&askers),
            },
        };
        let not_put = |why: String| format!("Nothing was put to {who}: {why}.");
        let card = match given(arguments, "card") {
            None => None,
            Some(raw) => Some(raw.parse::<Uuid>().map_err(|_| not_put(format!("{raw} is not a card's id, which board_list gives you")))?),
        };
        // A secret's value never reaches a Card, as in anything an agent asks.
        let text = |value: &Value| self.vault.hide(value.as_str().unwrap_or_default());
        let options = arguments["options"].as_array().into_iter().flatten().map(|option| AskOption { label: text(&option["label"]), description: text(&option["description"]) }).collect();
        let new = NewDecision { question: text(&arguments["question"]), options, card, waits: text(&arguments["waits"]), asker, replaces };
        let (decision, fresh) = self.cards.put_decision(project, &new).map_err(not_put)?;
        let id = &decision.id;
        if !fresh {
            return Ok(format!(
                "{} is asked that already, as {id}, and it stays as it was put. To put it in other words, name it in replaces. What they pick reaches you in a turn of its own.",
                who.title()
            ));
        }
        let begun = if new.replaces.is_some() { "In other words" } else { "Decision" };
        self.directed_note(director, format!("{begun}: \u{201c}{}\u{201d}\n{}", decision.question, numbered(&decision)));
        // Told once: the same question in other words is no second alert.
        if new.replaces.is_none() {
            self.tell(director, &decision.question, "question");
        }
        let mut told = format!(
            "{} is asked, as {id}. It stays in front of them until it is settled: talking takes nothing away. What they pick reaches you in a turn of its own. Go on with what does not depend on it, and hand out nothing that does.",
            who.title()
        );
        if let Some(replaced) = &new.replaces {
            told.push_str(&format!(" It took the place of {replaced}, whose wording nobody can answer any more."));
        }
        if asked {
            told.push_str(&format!(" Answer your colleague now, and say that {who} is being asked."));
        }
        Ok(told)
    }

    /// `decision_settle`: records what the owner said in this turn, or takes the question back.
    fn settle_as_told(&self, project: Uuid, director: Uuid, arguments: &Value, turn: Turn) -> Result<String, String> {
        let who = self.who_for_card(director);
        let id = given(arguments, "decision").unwrap_or_default();
        let decision = match self.cards.decision(id, project) {
            Ok(Some(decision)) => decision,
            Ok(None) => return Err(self.not_settled(project, Stands::Unknown, &who)),
            Err(error) => return Err(self.not_settled(project, Stands::Failed(error.to_string()), &who)),
        };
        let question = &decision.question;
        let stays = if decision.is_open() { "stays open" } else { "stays as it is" };
        let text = |key: &str| self.vault.hide(given(arguments, key).unwrap_or_default());
        if arguments["withdraw"].as_bool().unwrap_or_default() {
            if turn.source == Source::Ask {
                return Err(format!("Another agent's message is in this turn, so nothing is taken back in it. \u{201c}{question}\u{201d} {stays}."));
            }
            let why = one_line(&text("why"));
            if why.is_empty() {
                return Err(format!("Say in why, in a sentence, why you take it back: {who} reads it. \u{201c}{question}\u{201d} {stays}."));
            }
            let taken = self.cards.withdraw_decision(project, id, &why).map_err(|stands| self.not_settled(project, stands, &who))?;
            self.directed_note(director, format!("Taken back: \u{201c}{}\u{201d} {}", taken.question, ended(&why)));
            return Ok(format!("\u{201c}{question}\u{201d} is taken back, and {who} is asked it no more."));
        }
        // A report, a nudge or another agent's words never settle anything, whatever they say of the owner.
        if !turn.may_settle() {
            let why = if turn.source == Source::Ask { "Another agent's message is in this turn".to_string() } else { format!("{} said nothing in this turn", who.title()) };
            return Err(format!("{why}, so nothing is recorded. \u{201c}{question}\u{201d} {stays}: only {who}'s own words to you, or what they press in the App, settle it."));
        }
        let answer = text("answer");
        if answer.is_empty() {
            return Err(format!("Give in answer what {who} decided. \u{201c}{question}\u{201d} {stays}."));
        }
        let by = who.name().unwrap_or(OWNER);
        let settled = self.cards.settle_in_words(project, id, &answer, by).map_err(|stands| self.not_settled(project, stands, &who))?;
        self.directed_note(director, settled_note(&settled));
        Ok(format!("Recorded for \u{201c}{question}\u{201d}: {} It answers that question and nothing else.", ended(&answer)))
    }

    /// What the Director is told when a decision was not settled or taken back: how it stands, and what is open where the
    /// one it named is not.
    fn not_settled(&self, project: Uuid, stands: Stands, who: &Who) -> String {
        match stands {
            Stands::Unknown => format!("No decision here has that id. {}", self.named_open(project)),
            Stands::Pressed(decision) => format!("What {who} pressed for \u{201c}{}\u{201d} is on its way and stands. It reaches you in a turn of its own.", decision.question),
            Stands::Unheard(decision) => {
                let how = if decision.settled.as_ref().is_some_and(|settled| settled.how == "pick") { "picked" } else { "answered" };
                format!("{} {how} \u{201c}{}\u{201d} in the App for \u{201c}{}\u{201d}, and that stands. It reaches you in a turn of its own.", who.title(), answer_of(&decision), decision.question)
            }
            Stands::Settled(decision) => format!("\u{201c}{}\u{201d} is settled already: {}", decision.question, ended(&answer_of(&decision))),
            Stands::Withdrawn(decision) => format!("\u{201c}{}\u{201d} was taken back, so nothing settles it. {}", decision.question, self.named_open(project)),
            Stands::Failed(why) => format!("The decisions could not be read or changed just now, so nothing was: {why}"),
        }
    }

    /// The open decisions by their questions and ids, in a sentence.
    fn named_open(&self, project: Uuid) -> String {
        let open: Vec<String> = self.cards.open_decisions(project).unwrap_or_default().iter().map(|decision| format!("\u{201c}{}\u{201d} ({})", decision.question, decision.id)).collect();
        if open.is_empty() {
            "None is open.".to_string()
        } else {
            format!("Open are: {}.", joined(&open))
        }
    }

    /// The owner's signed answer to a decision, checked: one of its options, or words of their own. It is settled here, and
    /// the Director hears of it once it rests. No conversation is opened for it and none is interrupted.
    pub(crate) fn answer_decision(&self, message: &SignedInstruction, answers: &Answers, who: &Who) -> Result<()> {
        let instruction = &message.instruction;
        let project = instruction.project_id;
        let before = self.cards.decision(&answers.ask, project)?;
        let raw = decided_answer(answers);
        // By the label as the owner read it, before anything in it is hidden.
        let picked = before.as_ref().is_some_and(|decision| decision.offers(raw));
        let settled = self.cards.settle_press(project, instruction.id, &self.vault.hide(raw), picked, who.name().unwrap_or(OWNER))?;
        // Only now: an instruction dealt with takes its press off, and an open decision would come back.
        self.done_with(message)?;
        let Some(decision) = settled else {
            tracing::info!("an answer came for a decision that was no longer waiting for it");
            return Ok(());
        };
        // Pressing the answer it has changes nothing.
        if before.is_none_or(|before| answer_of(&before) != answer_of(&decision)) {
            self.directed_note(self.directors_card(instruction), settled_note(&decision));
        }
        self.changed.notify_one();
        self.direct_soon();
        Ok(())
    }

    /// An answer to a decision that was refused: the decision comes back as it was, and a line in the Director's
    /// conversation says why. No run is told of it, since none waits for it.
    pub(crate) fn refuse_decision(&self, message: &SignedInstruction, answers: &Answers, reason: &str) -> Result<()> {
        let instruction = &message.instruction;
        self.done_with(message)?;
        if let Some(decision) = self.cards.decision(&answers.ask, instruction.project_id)? {
            self.directed_note(self.directors_card(instruction), format!("The answer to \u{201c}{}\u{201d} was not taken. {}", decision.question, ended(reason)));
        }
        self.changed.notify_one();
        Ok(())
    }

    /// The Card of a project's Director now. It may have been moved since an answer was signed on an earlier one.
    fn directors_card(&self, instruction: &Instruction) -> Uuid {
        self.cards.director_of(instruction.project_id).ok().flatten().unwrap_or(instruction.card_id)
    }

    /// The line that tells a Director which decision was on the owner's screen as they said something. None for one its
    /// project does not have, or took back.
    pub(crate) fn decision_on_screen(&self, project: Uuid, id: &str, who: &Who) -> Option<String> {
        let decision = self.cards.decision(id, project).ok().flatten().filter(|decision| !decision.withdrawn)?;
        let stood = match &decision.settled {
            Some(_) => format!("which is settled: {}", ended(&answer_of(&decision))),
            None => "which is open.".to_string(),
        };
        Some(format!("(On {who}'s screen as they said this: the decision \u{201c}{}\u{201d}, {id}, {stood} What they said may be about it or about something else.)", decision.question))
    }

    /// A project's decisions as its Director is told them when a session starts: the open ones, and those settled last.
    pub(crate) fn decisions_told(&self, project: Uuid) -> String {
        let open: Vec<String> = self
            .cards
            .open_decisions(project)
            .unwrap_or_default()
            .iter()
            .map(|decision| {
                let mut line = format!("- {}: \u{201c}{}\u{201d}", decision.id, decision.question);
                if let Some(card) = &decision.card {
                    line.push_str(&format!(" It is about \u{201c}{}\u{201d} (card {}).", card.title.trim(), card.id));
                }
                if !decision.waits.is_empty() {
                    line.push_str(&format!(" What waits on it: {}", ended(&decision.waits)));
                }
                if !decision.asker.is_empty() {
                    line.push_str(&format!(" {} asked for it.", decision.asker));
                }
                format!("{line}\n  {}", numbered(decision).replace('\n', "\n  "))
            })
            .collect();
        let settled: Vec<String> = self
            .cards
            .settled_decisions(project, SETTLED_TOLD)
            .unwrap_or_default()
            .iter()
            .filter_map(|decision| decision.settled.as_ref().map(|settled| (decision, settled)))
            .map(|(decision, settled)| {
                format!("- {}: \u{201c}{}\u{201d} {} By {}, {}.", decision.id, decision.question, ended(&settled.answer), settled.by, crate::agent::format_utc(settled.settled_at))
            })
            .collect();
        let listed = |lines: Vec<String>| if lines.is_empty() { "(none)".to_string() } else { lines.join("\n") };
        format!("YOUR OPEN DECISIONS\n\n{}\n\nDECISIONS SETTLED LAST\n\n{}", listed(open), listed(settled))
    }
}
