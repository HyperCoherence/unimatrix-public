//! A card another agent asks a project's Director for. In a turn another agent's message is in, the Director's
//! `board_add` adds nothing: it leaves a card request here and returns at once, so that agent has its answer and the
//! Director's other work goes on. Once the Director is at rest, the Bridge Service puts the request to the owner itself,
//! as a question on the Director's Card, and takes the signed answer itself.
//!
//! What was approved is only ever text the Bridge Service showed: the title, the note word for word, and who asked by its
//! own record. No answer changes what a turn of the Director's may do: the Director hears of one in a turn of its own.
//! The owner's own words are no answer here: they go to the Director as any message of theirs does.

use super::*;
use unimatrix_cards::{is_card_request, CardRequest, TaskNote};
use unimatrix_protocol::{rooms::joined, Answers, AskOption, AskedQuestion, CardCheck};

/// The owner's answers, as the question's buttons name them. Only these words, whole, are an answer.
pub(crate) const PUT_ON: &str = "Put it on the board";
/// Over 24 characters on purpose: Home shows a question whose options are all shorter as buttons that answer in one tap
/// (`quickQuestion` in the App), and Answer for any other, which opens it. So the owner sees the whole note before they
/// approve a run.
pub(crate) const PUT_ON_AND_RUN: &str = "Put it on the board and run it";
pub(crate) const NO: &str = "No";

/// The one question's id within its ask.
const QUESTION: &str = "0";

/// What the owner decided with a button.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Decision {
    Board,
    Run,
    No,
}

/// What the owner reads: who asks, the title and the whole note, each on lines of its own. The first line holds nothing
/// another agent wrote.
fn question_of(request: &CardRequest) -> String {
    let mut parts = vec![format!("Put this card on the board, as {} asks?", request.asker), request.title.clone()];
    if !request.note.is_empty() {
        parts.push(request.note.clone());
    }
    parts.join("\n\n")
}

fn ask_of_request(request: &CardRequest) -> Ask {
    let options = [PUT_ON, PUT_ON_AND_RUN, NO].into_iter().map(|label| AskOption { label: label.to_string(), description: String::new() }).collect();
    let question = AskedQuestion { id: QUESTION.to_string(), header: String::new(), question: question_of(request), options, multiple: false };
    Ask { id: request.id.clone(), kind: AskKind::Question { questions: vec![question] } }
}

/// Who asked, at the start of a sentence.
fn leading(asker: &str) -> String {
    let mut letters = asker.chars();
    letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
}

impl Engine {
    /// A preview can make a job runnable, but only the final admission consumes its answer.
    pub(crate) fn fixed_route(&self, project: &Project, subject: &str, revision: &str, title: &str,
        harness: Harness, model: Option<String>, claim: bool, switch: bool) -> std::result::Result<(Harness, Option<String>), String> {
        let decision = self.quota(harness, model.as_deref());
        let Some(reason) = decision.hold() else {
            let _ = self.cards.clear_quota(subject);
            return Ok((harness, model));
        };
        if decision == usage::Admission::Pending { return Err(reason); }
        let revision = sha256_hex(format!("{revision}|{}|{harness:?}|{model:?}", project.id).as_bytes());
        let mut routes = vec![];
        if switch {
            for agent in self.agents().into_iter().filter(|a| a.found && a.offered) {
                let h = agent.harness;
                if h == Harness::Codex && self.shared(project.id) { continue; }
                let mut models = vec![self.model_default(h)];
                if h == harness {
                    if h == Harness::Claude {
                        for alias in ["opus", "sonnet"] {
                            let pin = Some(alias.to_string());
                            if self.model_matches_harness(h, alias) && !models.contains(&pin) { models.push(pin); }
                        }
                    }
                    if let Ok(guard) = self.models.try_lock() {
                        if let Some((_, listed)) = guard.as_ref() {
                            for value in listed.iter().filter(|m| m["harness"] == h.as_str()) {
                                if let Some(id) = value["id"].as_str().filter(|v| !model_refused(v)) {
                                    let pin = Some(id.to_string());
                                    if !models.contains(&pin) { models.push(pin); }
                                }
                            }
                        }
                    }
                }
                for pin in models {
                    if h == harness && (pin == model || pin.is_none()) { continue; }
                    let alternative = self.quota(h, pin.as_deref());
                    if alternative == usage::Admission::Pending { return Err(reason); }
                    if matches!(alternative, usage::Admission::Ready | usage::Admission::NoQuota) {
                        routes.push((format!("Use {}/{}", h.name(), pin.as_deref().unwrap_or("default")), h, pin));
                    }
                }
            }
        }
        let reason = if routes.is_empty() { format!("{reason}. No verified alternatives") } else {
            format!("{reason}. Eligible alternatives: {}", routes.iter().map(|(name, _, _)| name.as_str()).collect::<Vec<_>>().join(", "))
        };
        let mut labels = vec!["Hold".to_string(), "Spend once".to_string()];
        labels.extend(routes.iter().map(|(label, _, _)| label.clone()));
        let Ok((id, previous, choice, signer)) = self.cards.quota_request(subject, &revision, project.id, &labels) else { return Err(reason) };
        if let Some(choice) = choice {
            if choice == "Hold" { return Err(reason); }
            let valid = signer.and_then(|s| s.parse().ok()).is_some_and(|app| self.store.trusted_app_key(app).ok().flatten().is_some() && matches!(self.grant(app), Grant::Owner));
            if !valid { let _ = self.cards.clear_quota(subject); return Err(reason); }
            let route = if choice == "Spend once" {
                self.agents().iter().any(|a| a.harness == harness && a.found && a.offered).then_some((harness, model))
            } else {
                routes.into_iter().find(|(label, _, _)| *label == choice).map(|(_, h, m)| (h, m))
            };
            let Some(route) = route else {
                let _ = self.cards.clear_quota(subject);
                self.usage.changed.notify_one();
                return Err(reason);
            };
            if claim && !self.cards.claim_quota(&id, &choice).unwrap_or(false) { return Err(reason); }
            return Ok(route);
        }
        let director = self.cards.director_of(project.id).ok().flatten();
        let card = previous.and_then(|c| c.parse().ok()).filter(|c| Some(*c) == director || self.cards.is_quota_card(*c))
            .or(director).or_else(|| self.cards.quota_card(project.id).ok());
        if let Some(card) = card.filter(|c| !self.running.lock().expect("running lock").contains_key(c)) {
            let text = self.vault.hide(&format!("{title} on {} / {}. {reason}. What should the Bridge do for this run?", harness.name(), model.as_deref().unwrap_or("default")));
            let options = labels.into_iter().map(|label| AskOption { label, description: String::new() }).collect();
            let question = AskedQuestion { id: "0".into(), header: String::new(), question: text.clone(), options, multiple: false };
            let ask = Ask { id, kind: AskKind::Question { questions: vec![question] } };
            if self.cards.present_quota(card, &ask).unwrap_or(false) {
                self.tell(card, &text, "question");
                self.changed.notify_one();
            }
        }
        Err(reason)
    }

    /// What `board_add` does in a turn another agent's message is in: the card is kept as a request, to be put to the
    /// owner once the Director is at rest. Who asks is what the Bridge Service knows, whatever the call or its note says.
    pub(crate) fn request_card(&self, project: Uuid, director: Uuid, arguments: &Value) -> Result<String, String> {
        if !self.has_director(project) {
            return Err(unimatrix_cards::DIRECTOR_OFF.to_string());
        }
        let askers = self.askers_of_turn(director);
        let asker = if askers.is_empty() { "another agent".to_string() } else { joined(&askers) };
        // A secret's value never reaches the Card, as in anything an agent asks. It is hidden before it is kept, so what is
        // shown is what is added.
        let text = |key: &str| self.vault.hide(arguments[key].as_str().unwrap_or_default());
        let lane = arguments["lane"].as_str().map(str::trim).filter(|lane| !lane.is_empty()).unwrap_or("ideas");
        let (request, new) = self.cards.add_request(project, &asker, &text("title"), &text("note"), lane)?;
        let who = self.who_here();
        if !new {
            return Ok(format!(
                "{} is being asked about \u{201c}{}\u{201d} already, so nothing more is asked. What {who} decides reaches you in a turn of its own. Answer your colleague now, and say so.",
                who.title(),
                request.title
            ));
        }
        self.directed_note(director, format!("{} asks for a card: \u{201c}{}\u{201d}.", leading(&request.asker), request.title));
        Ok(format!(
            "Nothing is on the board yet: {who} is asked whether to put \u{201c}{}\u{201d} there. What {who} decides reaches you in a turn of its own. Answer your colleague now, and say that {who} is being asked.",
            request.title
        ))
    }

    /// Puts a project's oldest card request to the owner, on its Director's Card, while the Director is at rest and asks
    /// nothing itself. It goes by how things stand, not by a turn that ended, so a question that came off as the Director
    /// worked, as a member wrote, as its process closed or as the Bridge Service started again comes back. The owner's
    /// phones are told once. Nothing is emitted: no run of the Director's asked or ended.
    pub(crate) fn show_card_request(&self, project: Uuid) {
        let Ok(Some(request)) = self.cards.front_request(project) else { return };
        let Ok(Some(director)) = self.cards.director_of(project) else { return };
        if !self.director_idle(project, director) {
            return;
        }
        match self.cards.show_request(director, &ask_of_request(&request)) {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                tracing::error!("could not put a card another agent asked for to the owner: {error:#}");
                return;
            }
        }
        if !request.told {
            if let Err(error) = self.cards.request_told(&request.id) {
                tracing::error!("could not note that the owner was told of a card request: {error:#}");
            }
            self.tell(director, &question_of(&request), "question");
        }
        self.changed.notify_one();
    }

    /// The owner's signed answer to a card request. One of its three options, or Skip, which is No, is carried out here,
    /// once, and the Card is at rest again. Returns the request and the words when they answered in their own: those are for
    /// the Director, and nothing is done with the request yet.
    pub(crate) fn answer_card_request(&self, message: &SignedInstruction, answers: &Answers, who: &Who) -> Result<Option<(CardRequest, String)>> {
        let instruction = &message.instruction;
        let given = answers.answers.iter().find(|answer| answer.question == QUESTION).map(|answer| answer.answer.as_str()).unwrap_or_default();
        let decision = match given {
            PUT_ON => Some(Decision::Board),
            PUT_ON_AND_RUN => Some(Decision::Run),
            NO => Some(Decision::No),
            skipped if skipped.trim().is_empty() => Some(Decision::No),
            _ => None,
        };
        if decision.is_none() {
            if let Some(request) = self.cards.request(&answers.ask, instruction.project_id)? {
                return Ok(Some((request, given.to_string())));
            }
        }
        self.done_with(message)?;
        match (decision, self.cards.take_request(&answers.ask, instruction.project_id)?) {
            (Some(decision), Some(request)) => self.decide_card_request(instruction.card_id, &request, decision, who),
            _ => self.directed_note(instruction.card_id, "That card was no longer waiting for an answer, so nothing was done with it.".to_string()),
        }
        self.cards.request_settled(instruction.card_id, instruction.id)?;
        self.changed.notify_one();
        self.direct_soon();
        Ok(None)
    }

    /// Stop while a card request shows is No: the Director is at rest, so there is nothing else to stop. Says whether one
    /// showed.
    pub(crate) fn stop_card_request(&self, instruction: &Instruction, who: &Who) -> bool {
        let card = instruction.card_id;
        let Some(ask) = self.cards.ask_of(card).ok().flatten().filter(|ask| is_card_request(&ask.id)) else { return false };
        if self.running.lock().expect("running lock").contains_key(&card) {
            return false;
        }
        match self.cards.take_request(&ask.id, instruction.project_id) {
            Ok(Some(request)) => self.decide_card_request(card, &request, Decision::No, who),
            Ok(None) => {}
            Err(error) => tracing::error!("could not take back a card request: {error:#}"),
        }
        if let Err(error) = self.cards.hide_request(card) {
            tracing::error!("could not take a card request off its Card: {error:#}");
        }
        self.changed.notify_one();
        self.direct_soon();
        true
    }

    /// Carries out what the owner decided about a request that was just taken, notes it in the Director's conversation, and
    /// has the Director hear of it. A card put on the board has no Director behind it, so it is the owner's to check; run as
    /// well, it is checked as the ring on it would be, with no brief yet, and the Director takes it up by the same gate.
    fn decide_card_request(&self, director: Uuid, request: &CardRequest, decision: Decision, who: &Who) {
        let CardRequest { project, title, asker, .. } = request;
        if decision == Decision::No {
            self.directed_note(director, format!("{} said no to \u{201c}{title}\u{201d}, which {asker} asked for.", who.title()));
            let told = format!("{} said no to \u{201c}{title}\u{201d}, which {asker} asked for, so it is not on the board. Leave it at that unless {who} brings it up.", who.title());
            return self.decided_for_director(*project, told);
        }
        let asked = format!("{} asked for this", leading(asker));
        let note = if request.note.is_empty() { format!("{asked}.") } else { format!("{asked}:\n\n{}", request.note) };
        let lane = if decision == Decision::Run { "todo" } else { request.lane.as_str() };
        let added = self
            .cards
            .add_task(*project, title, lane, Some(TaskNote { text: note, spoken: false, at: 0 }), None, None)
            .and_then(|task| task.id.parse::<Uuid>().map(|id| (id, task)).map_err(|error| error.to_string()));
        let (id, task) = match added {
            Ok(added) => added,
            Err(why) => {
                tracing::error!("could not put a card another agent asked for on the board: {why}");
                return self.directed_note(director, format!("\u{201c}{title}\u{201d} was not put on the board: {why}."));
            }
        };
        if decision == Decision::Run {
            let check = CardCheck { task: id, title_sha256: sha256_hex(task.title.as_bytes()), brief_sha256: sha256_hex(task.brief.as_bytes()), checked: true };
            match self.cards.set_check(*project, &check) {
                Ok(_) => {
                    self.directed_note(director, format!("{} put \u{201c}{title}\u{201d} on the board for the Director to run, as {asker} asked.", who.title()));
                    return self.checked_for_director(*project, id, true);
                }
                // It is on the board all the same, unchecked.
                Err(why) => tracing::error!("could not check a card another agent asked for: {why}"),
            }
        }
        self.directed_note(director, format!("{} put \u{201c}{title}\u{201d} on the board, as {asker} asked.", who.title()));
        let column = if lane == "todo" { "To do" } else { "Ideas" };
        let told = format!(
            "{} put \u{201c}{title}\u{201d} on the board, in {column} (card {id}), as {asker} asked. Write its brief with board_update. It is not yours to hand out until {who} checks it on the board or names it to you.",
            who.title()
        );
        self.decided_for_director(*project, told);
    }

    /// The card request a message of the owner's to its Director is written under: the one put to them, while the Director
    /// is at rest. It comes off for good, since their words go to the Director. A command for the agent program, such as
    /// /compact, says nothing of a card and leaves it.
    pub(crate) fn request_written_under(&self, message: &SignedInstruction) -> Option<CardRequest> {
        let instruction = &message.instruction;
        let asked = self.cards.front_request(instruction.project_id).ok().flatten().filter(|request| request.told)?;
        let here = self.cards.director_of(instruction.project_id).ok().flatten() == Some(instruction.card_id);
        (here && !message.text.trim_start().starts_with('/') && self.director_idle(instruction.project_id, instruction.card_id)).then_some(asked)
    }

    /// The owner's words over the request they were written under, as the Director is told them: the request is taken, and
    /// what was asked goes before the words, by its title and who asked. Its note is another agent's, and stays out of a
    /// turn that is the owner's. One answered meanwhile is not spoken of.
    pub(crate) fn words_over_request(&self, request: &CardRequest, who: &Who, words: String) -> String {
        match self.cards.take_request(&request.id, request.project) {
            Ok(Some(CardRequest { title, asker, .. })) => format!(
                "[The Bridge Service: {who} was being asked whether to put \u{201c}{title}\u{201d} on the board, which {asker} asked you for. That question is taken off now, and nothing was added. \
                {} may not have seen it, so what follows answers it only if it plainly speaks of this card. Otherwise answer what follows, add nothing to the board for it, and put this card to {who} again with decision_put if it still matters.]\n\n{words}",
                who.title()
            ),
            Ok(None) => words,
            Err(error) => {
                tracing::error!("could not take a card request off as the owner wrote: {error:#}");
                words
            }
        }
    }

    /// A Director was switched off: nobody puts the cards other agents asked it for to the owner any more, so they are
    /// dropped, and one line in its conversation names them.
    pub(crate) fn drop_card_requests(&self, project: Uuid, director: Option<Uuid>) {
        let dropped = match self.cards.drop_requests(project) {
            Ok(dropped) => dropped,
            Err(error) => return tracing::error!("could not drop the cards other agents asked a Director for: {error:#}"),
        };
        let Some(director) = director.filter(|_| !dropped.is_empty()) else { return };
        if let Err(error) = self.cards.hide_request(director) {
            tracing::error!("could not take a card request off its Card: {error:#}");
        }
        let named: Vec<String> = dropped.iter().map(|request| format!("\u{201c}{}\u{201d}", request.title)).collect();
        self.directed_note(director, format!("The Director was switched off, so what other agents asked to put on the board was dropped: {}.", joined(&named)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(note: &str) -> CardRequest {
        CardRequest { id: "card-1".into(), project: Uuid::nil(), asker: "Billing".into(), title: "The export is broken".into(), note: note.into(), lane: "todo".into(), told: false }
    }

    /// The owner reads who asks, the title and the note word for word, each on lines of its own, and nothing else.
    #[test]
    fn the_question_shows_who_asks_the_title_and_the_whole_note() {
        assert_eq!(question_of(&asked("It stops at row 100.\n\nSince Monday.")), "Put this card on the board, as Billing asks?\n\nThe export is broken\n\nIt stops at row 100.\n\nSince Monday.");
        assert_eq!(question_of(&asked("")), "Put this card on the board, as Billing asks?\n\nThe export is broken");
        let ask = ask_of_request(&asked("It stops at row 100."));
        assert!(is_card_request(&ask.id));
        let AskKind::Question { questions } = ask.kind else { panic!("not a question") };
        assert_eq!(questions.len(), 1);
        assert_eq!(questions[0].options.iter().map(|option| option.label.as_str()).collect::<Vec<_>>(), [PUT_ON, PUT_ON_AND_RUN, NO]);
        assert!(questions[0].options.iter().all(|option| option.description.is_empty()) && !questions[0].multiple);
        // Home answers a question in one tap only where every label is 24 characters at most.
        assert!(PUT_ON_AND_RUN.chars().count() > 24);
    }
}
