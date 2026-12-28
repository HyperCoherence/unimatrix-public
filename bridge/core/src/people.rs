//! People on one project. An App the owner invites is a member: it reaches only the projects it was given,
//! each with a role. Plan talks to the agents, plans and puts cards on the board; Proceed also approves work;
//! Allow also allows what an agent asks to run. Everything else on the machine stays its owners': secrets,
//! the access level, the agent and model, schedules, rooms, terminals, sessions and people.
//!
//! The machine decides, never the App: every request a member's App sends is checked here before anything
//! else reads it, by a list of what a member may do, and everything not on it is refused. A project with a
//! member is shared, and its agents are held to their folder while they plan, and its secrets wait for the
//! owner's Allow (see `agent.rs` and `vault.rs`).

use super::{now, Engine};
use crate::store::TrustedApp;
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use unimatrix_protocol::{Answers, AskKind, Harness, InstructionKind, Permit, SignedInstruction};
use uuid::Uuid;

/// What a member may do on one project.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Talk to the agents, plan with them, and put cards on the board.
    Plan,
    /// Also approve work: Proceed on a plan, and starting the cards in Next.
    Proceed,
    /// Also allow what an agent asks to run. Never a secret: that stays the owner's.
    Allow,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Plan => "plan",
            Role::Proceed => "proceed",
            Role::Allow => "allow",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "plan" => Some(Role::Plan),
            "proceed" => Some(Role::Proceed),
            "allow" => Some(Role::Allow),
            _ => None,
        }
    }

    pub fn may_proceed(self) -> bool {
        self >= Role::Proceed
    }

    pub fn may_allow(self) -> bool {
        self == Role::Allow
    }
}

/// What an App may do on this machine.
#[derive(Clone, Debug)]
pub(crate) enum Grant {
    Owner,
    Member(Member),
}

#[derive(Clone, Debug)]
pub(crate) struct Member {
    /// The name the owner gave them, else the one their App signs with, which their words go out under.
    pub name: String,
    pub projects: HashMap<Uuid, Role>,
}

impl Member {
    pub fn role(&self, project: Uuid) -> Option<Role> {
        self.projects.get(&project).copied()
    }
}

/// Whom the owner lets in with a code: the name their words go out under (their App's own when left
/// empty), and the projects they reach, each with its role.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Invite {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub projects: HashMap<Uuid, Role>,
}

/// A paired App as the owner sees it, in the Bridge Service's window and in their App.
#[derive(Clone, Debug, Serialize)]
pub struct Person {
    pub app_id: Uuid,
    /// The name their words go out under. Empty for an owner whose App never signed one.
    pub name: String,
    /// The computer or phone the App runs on.
    pub device: String,
    pub version: String,
    pub added_at: i64,
    /// Whether it may do everything here, as every App paired before people existed may.
    pub owner: bool,
    /// A member's projects, each with its role.
    pub projects: HashMap<Uuid, Role>,
}

/// How a member's request is answered.
pub(crate) enum Gate {
    /// It goes ahead as an owner's would.
    Pass,
    /// It goes ahead, and the list it answers with keeps only the member's projects.
    Listed(Listed),
    /// A list the member is never shown any of, answered empty, since the App reads it from every machine.
    Empty,
    Refused(u16, String),
}

#[derive(Clone, Copy)]
pub(crate) enum Listed {
    Projects,
    Cards,
    Scheduled,
    TaskHistory,
    Images,
}

/// A project a member is not on.
const NOT_SHARED: &str = "That project isn't shared with you.";
const UNREADABLE: &str = "That request can't be read.";

fn refused(status: u16, why: impl Into<String>) -> Gate {
    Gate::Refused(status, why.into())
}

/// A reason as a sentence: a capital first, a full stop last.
fn sentence(why: &str) -> String {
    let mut chars = why.chars();
    let mut text: String = chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default();
    if !text.ends_with('.') {
        text.push('.');
    }
    text
}

impl Engine {
    /// What an App may do here. An App this machine does not trust may do nothing.
    pub(crate) fn grant(&self, app: Uuid) -> Grant {
        let Some(found) = self.store.trusted_app(app).ok().flatten() else {
            return Grant::Member(Member { name: String::new(), projects: HashMap::new() });
        };
        if found.owner {
            return Grant::Owner;
        }
        let projects = self
            .store
            .member_projects(Some(app))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|row| Role::parse(&row.role).map(|role| (row.project_id, role)))
            .collect();
        Grant::Member(Member { name: self.member_name(&found), projects })
    }

    /// A member's name: the one the owner gave them, else the one their App signs with, else its device's.
    fn member_name(&self, app: &TrustedApp) -> String {
        let given = app.given_name.trim();
        if !given.is_empty() {
            return given.to_string();
        }
        if let Some(person) = self.store.person_of(app.app_id).ok().flatten() {
            return person;
        }
        if app.device_name.trim().is_empty() {
            "someone".to_string()
        } else {
            app.device_name.trim().to_string()
        }
    }

    /// Whether anyone but an owner may reach the project. Unknown counts as shared, so a fault never opens it.
    pub(crate) fn shared(&self, project: Uuid) -> bool {
        self.store.project_shared(project).unwrap_or(true)
    }

    /// Whom a member is told a decision waits for: the owner, by the name their App signed with last.
    pub(crate) fn owner_name(&self) -> String {
        self.store.latest_person().ok().flatten().unwrap_or_else(|| "the owner".to_string())
    }

    /// Everyone paired with this machine: its owners first, then its members, each in the order they came.
    pub fn people(&self) -> Result<Vec<Person>> {
        let rows = self.store.member_projects(None)?;
        let mut people: Vec<Person> = self
            .store
            .trusted_apps()?
            .into_iter()
            .map(|app| {
                let projects = rows.iter().filter(|row| row.app_id == app.app_id).filter_map(|row| Role::parse(&row.role).map(|role| (row.project_id, role))).collect();
                let name = if app.owner { self.store.person_of(app.app_id).ok().flatten().unwrap_or_default() } else { self.member_name(&app) };
                Person { app_id: app.app_id, name, device: app.device_name, version: app.version, added_at: app.added_at, owner: app.owner, projects }
            })
            .collect();
        people.sort_by_key(|person| (!person.owner, person.added_at));
        Ok(people)
    }

    /// Why a project cannot be given to a member, if it cannot: one that is gone, one on Codex, which reads
    /// the whole computer while it plans and cannot be held to its folder yet, or one in a room.
    fn unshareable(&self, project: Uuid) -> Option<String> {
        let Ok(Some(found)) = self.store.project(project) else {
            return Some("That project is no longer on this machine.".into());
        };
        if found.harness == Harness::Codex || self.cards.has_open_codex_desk(project).unwrap_or(true) {
            return Some(format!("{} runs on Codex, which can't be shared yet. Switch it to another agent first.", found.name));
        }
        let in_room = self.cards.rooms().unwrap_or_default().iter().any(|signed| {
            !signed.room.closed && signed.room.members.iter().any(|member| member.machine_id == self.machine_id && member.project_id == project)
        });
        if in_room {
            return Some(format!("{} is in a room. Take it out of its rooms first.", found.name));
        }
        None
    }

    /// Lets in the App showing `code` as a member of the invite's projects. The pairing goes on as a code typed
    /// in the window does, and [`Engine::code_pairing`] says how it went.
    pub fn invite(&self, code: &str, invite: Invite) -> Result<()> {
        let invite = Invite { name: invite.name.trim().chars().take(40).collect(), projects: invite.projects };
        if invite.projects.is_empty() {
            return Err(anyhow!("Pick at least one project."));
        }
        if let Some(why) = invite.projects.keys().find_map(|project| self.unshareable(*project)) {
            return Err(anyhow!(why));
        }
        self.pair_with_invite(code, Some(invite))
    }

    /// Trusts an App the owner invited, as a member of the invite's projects, in one step.
    pub(crate) fn trust_member(&self, app: Uuid, keys: &unimatrix_protocol::DeviceKeys, identity: &unimatrix_protocol::AppIdentity, invite: &Invite) -> Result<()> {
        if let Some(why) = invite.projects.keys().find_map(|project| self.unshareable(*project)) {
            return Err(anyhow!(why));
        }
        let before = self.shared_projects();
        let projects: Vec<(Uuid, &str)> = invite.projects.iter().map(|(project, role)| (*project, role.as_str())).collect();
        self.store.add_member(app, keys, identity, &invite.name, &projects, now())?;
        self.sharing_changed(&before);
        Ok(())
    }

    /// Changes a member's name and projects. With none left, the App is removed. Returns whether it is still paired.
    pub fn set_person(&self, app: Uuid, name: Option<&str>, projects: HashMap<Uuid, Role>) -> Result<bool> {
        let had: HashSet<Uuid> = self.store.member_projects(Some(app))?.into_iter().map(|row| row.project_id).collect();
        if let Some(why) = projects.keys().filter(|project| !had.contains(project)).find_map(|project| self.unshareable(*project)) {
            return Err(anyhow!(why));
        }
        let before = self.shared_projects();
        let name = name.map(|name| name.trim().chars().take(40).collect::<String>());
        let rows: Vec<(Uuid, &str)> = projects.iter().map(|(project, role)| (*project, role.as_str())).collect();
        let kept = self.store.set_member(app, name.as_deref(), &rows)?;
        self.sharing_changed(&before);
        if !kept {
            // The Task Hub hears at once, so nothing more passes between them.
            self.poke.notify_one();
        }
        Ok(kept)
    }

    pub(crate) fn shared_projects(&self) -> HashSet<Uuid> {
        self.store.member_projects(None).unwrap_or_default().into_iter().map(|row| row.project_id).collect()
    }

    /// Who may see what changed: no App may take its last read as current, and a project shared from now on
    /// keeps none of the secrets its conversations were given while it was not.
    pub(crate) fn sharing_changed(&self, before: &HashSet<Uuid>) {
        for project in self.shared_projects().difference(before) {
            let cards = self.cards.cards_of_project(*project).unwrap_or_default();
            self.vault.forget_cards(&cards);
        }
        self.cards.touch();
        self.changed.notify_one();
    }

    /// Checks a member's request before anything else reads it.
    pub(crate) fn member_gate(&self, member: &Member, sender: Uuid, method: &str, path: &str, body: Option<&Value>) -> Gate {
        // A query never changes which route answers, and only reads carry one.
        let (route, query) = match path.split_once('?') {
            Some((route, query)) => (route, Some(query)),
            None => (path, None),
        };
        if (query.is_some() && method != "GET") || route.contains(['%', '\\']) || !route.starts_with("/v1/") {
            return refused(400, UNREADABLE);
        }
        let parts: Vec<&str> = route[1..].split('/').collect();
        if parts.iter().any(|part| part.is_empty() || *part == "." || *part == "..") {
            return refused(400, UNREADABLE);
        }
        let on_project = |id: &str| id.parse::<Uuid>().ok().and_then(|project| member.role(project).map(|role| (project, role)));
        // A Director talked with its project's owner alone, and so did an agent in one of the owner's rooms, so neither
        // conversation is a member's to read or write in, in History too: a project shared later keeps what was said
        // there to its owner.
        let on_card = |id: &str| {
            let card = id.parse::<Uuid>().ok().filter(|card| !self.cards.owners_alone(*card))?;
            self.cards.project_of_card(card).ok().flatten().and_then(|project| member.role(project).map(|role| (project, role)))
        };
        let owner = self.owner_name();
        let scheduled = || refused(403, format!("A scheduled card is {owner}'s to change."));
        match (method, parts.as_slice()) {
            ("GET", ["v1", "about"]) | ("GET", ["v1", "models"]) | ("GET", ["v1", "voices"]) | ("GET", ["v1", "presence"]) | ("POST", ["v1", "presence"]) => Gate::Pass,
            ("GET", ["v1", "projects"]) => Gate::Listed(Listed::Projects),
            ("GET", ["v1", "cards"]) => Gate::Listed(Listed::Cards),
            ("GET", ["v1", "scheduled"]) => Gate::Listed(Listed::Scheduled),
            ("GET", ["v1", "tasks", "history"]) => Gate::Listed(Listed::TaskHistory),
            ("GET", ["v1", "images"]) => Gate::Listed(Listed::Images),
            // Cut by the route itself, in its query: cut from a page already full of the owner's lines, hardly any would be left.
            ("GET", ["v1", "spoken"]) => Gate::Pass,
            ("GET", ["v1", "activity", "watch"]) => Gate::Empty,
            ("GET", ["v1", "sessions" | "activity" | "secret-uses" | "secret-grants" | "rooms" | "usage" | "decisions"]) => Gate::Empty,
            ("POST", ["v1", "cards"]) => match body.and_then(|body| body["project_id"].as_str()).and_then(on_project) {
                Some(_) => Gate::Pass,
                None => refused(403, NOT_SHARED),
            },
            ("GET", ["v1", "cards", card])
            | ("GET", ["v1", "cards", card, "images", _])
            | ("GET", ["v1", "cards", card, "images", _, _])
            | ("POST", ["v1", "cards", card, "close"])
            | ("POST", ["v1", "cards", card, "name"])
            | ("POST", ["v1", "cards", card, "voice", "transcribe"])
            | ("GET", ["v1", "cards", card, "files", _])
            | ("GET", ["v1", "cards", card, "whiteboard"]) => match on_card(card) {
                Some(_) => Gate::Pass,
                None => refused(403, NOT_SHARED),
            },
            // Whoever may write in a conversation may send a picture or a file with a message, and draw on its whiteboard.
            ("POST", ["v1", "cards", card, "pictures" | "files" | "whiteboard"])
            | ("POST", ["v1", "cards", card, "whiteboard", "pictures" | "snapshot"]) => match on_card(card).and(card.parse::<Uuid>().ok()) {
                Some(card) => self.closed_to_members(card).map_or(Gate::Pass, |why| refused(403, sentence(&why))),
                None => refused(403, NOT_SHARED),
            },
            ("POST", ["v1", "cards", card, "instructions"]) => {
                let Some((project, _)) = on_card(card) else { return refused(403, NOT_SHARED) };
                let Some(signed) = body.and_then(|body| serde_json::from_value::<SignedInstruction>(body.clone()).ok()) else {
                    return refused(400, UNREADABLE);
                };
                let instruction = &signed.instruction;
                // Signed by this App, for this card, as its project: never another App's press passed on.
                if instruction.app_id != sender || instruction.project_id != project || instruction.card_id.to_string() != *card {
                    return refused(403, "That press isn't yours to send.");
                }
                if let Some(why) = self.member_refusal(member, &signed) {
                    return refused(403, sentence(&why));
                }
                // Proceed on the plan that waits says only what the agent wrote. Any other starts board cards, whose words a
                // member may have written, so it writes in the conversation as a message does. Told apart here, since the
                // plan is off the conversation once the press is queued.
                let on_plan = || {
                    self.cards.ask_of(instruction.card_id).ok().flatten().is_some_and(|ask| matches!(&ask.kind, AskKind::Plan { plan } if plan.trim() == signed.text.trim()))
                };
                if instruction.kind == InstructionKind::Proceed && !on_plan() {
                    if let Some(why) = self.closed_to_members(instruction.card_id) {
                        return refused(403, sentence(&why));
                    }
                }
                // The Card store takes what waits off a conversation as a message comes. A message from someone who
                // can't approve work waits for the agent instead, so a request waiting on the owner stays theirs to answer.
                let held = instruction.kind == InstructionKind::Message && !member.role(project).is_some_and(Role::may_proceed);
                let asking = self.cards.ask_of(instruction.card_id).ok().flatten().is_some_and(|ask| matches!(ask.kind, AskKind::Permission { .. }));
                if held && asking {
                    return refused(409, format!("The agent is waiting for {owner} to answer it. Write again once they have."));
                }
                Gate::Pass
            }
            ("POST", ["v1", "projects", project, "voice", "transcribe" | "speak"])
            | ("GET", ["v1", "projects", project, "tasks"])
            | ("GET", ["v1", "projects", project, "tasks", "history"]) => match on_project(project) {
                Some(_) => Gate::Pass,
                None => refused(403, NOT_SHARED),
            },
            ("POST", ["v1", "projects", project, "tasks", "start"]) => match on_project(project) {
                Some((_, role)) if role.may_proceed() => Gate::Pass,
                Some(_) => refused(403, format!("Only {owner} can start the cards in Next on this project.")),
                None => refused(403, NOT_SHARED),
            },
            ("POST", ["v1", "projects", project, "next-lock"]) => {
                let Some((project, _)) = on_project(project) else { return refused(403, NOT_SHARED) };
                let Some(signed) = body.and_then(|body| serde_json::from_value::<SignedInstruction>(body.clone()).ok()) else {
                    return refused(400, UNREADABLE);
                };
                let instruction = &signed.instruction;
                if instruction.app_id != sender || instruction.project_id != project || !instruction.card_id.is_nil() || instruction.kind != InstructionKind::NextLock {
                    return refused(403, "That press isn't yours to send.");
                }
                self.member_refusal(member, &signed).map_or(Gate::Pass, |why| refused(403, sentence(&why)))
            }
            ("POST", ["v1", "projects", project, "tasks"]) => {
                if on_project(project).is_none() {
                    return refused(403, NOT_SHARED);
                }
                if body.is_some_and(|body| body["lane"] == "scheduled") {
                    return scheduled();
                }
                let origin = body.and_then(|body| body["origin_card_id"].as_str()).filter(|origin| !origin.is_empty());
                if origin.is_some_and(|origin| on_card(origin).is_none()) {
                    return refused(403, NOT_SHARED);
                }
                Gate::Pass
            }
            ("POST" | "DELETE", ["v1", "projects", _, "tasks", task]) | ("POST", ["v1", "projects", _, "tasks", task, "notes" | "brief" | "restore"]) => {
                // The Card store goes by the card alone, whatever project the path names.
                let Some(found) = task.parse::<Uuid>().ok().and_then(|task| self.cards.task(task).ok().flatten()) else {
                    return refused(404, "That card is no longer on the board.");
                };
                if found.project_id.parse::<Uuid>().ok().and_then(|project| member.role(project)).is_none() {
                    return refused(403, NOT_SHARED);
                }
                if found.lane == "scheduled" {
                    return scheduled();
                }
                let changes = method == "POST" && parts.len() == 5;
                if changes
                    && body.is_some_and(|body| {
                        body["lane"] == "scheduled" || !body["schedule"].is_null() || !body["paused"].is_null()
                    })
                {
                    return scheduled();
                }
                if changes
                    && body.is_some_and(|body| {
                        !body["run_harness"].is_null() || !body["run_model"].is_null() || !body["run_effort"].is_null()
                    })
                {
                    return refused(403, format!("Only {owner} can change which agent runs a card."));
                }
                Gate::Pass
            }
            _ => refused(403, format!("Only {owner} can do that on this machine.")),
        }
    }

    /// Why a member may not write in a conversation, as a clause, if it was ever given a secret: its agent may know the
    /// value, and would tell whoever asks. Not known counts as given, so a fault never opens it.
    pub(crate) fn closed_to_members(&self, card: Uuid) -> Option<String> {
        self.store.card_given_secret(card).unwrap_or(true).then(|| {
            let owner = self.owner_name();
            format!("this conversation used one of {owner}'s secrets, so only {owner} can write in it. Start a new conversation")
        })
    }

    /// Why a member may not send this signed press, as a clause, if they may not. The final word on every
    /// press a member signs is `refusal`, which asks this; the gate asks it too, before the press is queued.
    pub(crate) fn member_refusal(&self, member: &Member, signed: &SignedInstruction) -> Option<String> {
        let instruction = &signed.instruction;
        let Some(role) = member.role(instruction.project_id) else {
            return Some("that project isn't shared with them".into());
        };
        let owner = self.owner_name();
        // Their own words, and whatever goes along with a press. Cancel, Proceed and Allow alone say nothing of theirs.
        if matches!(instruction.kind, InstructionKind::Message | InstructionKind::Answer) || !instruction.attachment_sha256.is_empty() {
            if let Some(why) = self.closed_to_members(instruction.card_id) {
                return Some(why);
            }
        }
        match instruction.kind {
            InstructionKind::Message => {
                if self.cards.session_of(instruction.card_id).ok().flatten().and_then(|session| session.harness)
                    .or_else(|| self.cards.agent_harness(instruction.card_id).ok().flatten()) == Some(Harness::Codex) {
                    return Some("this conversation runs on Codex, which can't be shared yet. Start a new conversation".into());
                }
                None
            }
            // A card another agent asked a Director for, and a decision of the Director's, are put to the owner alone.
            InstructionKind::Answer => serde_json::from_str::<Answers>(&signed.text)
                .is_ok_and(|answers| unimatrix_cards::is_card_request(&answers.ask) || unimatrix_cards::is_decision(&answers.ask) || answers.ask.starts_with("quota-"))
                .then(|| format!("only {owner} can answer that")),
            InstructionKind::Cancel => None,
            InstructionKind::Proceed => (!role.may_proceed()).then(|| format!("only {owner} can approve work on this project")),
            InstructionKind::NextLock => (!role.may_proceed()).then(|| "you need Proceed or Allow to lock or unlock Next on this project".into()),
            InstructionKind::Permit => {
                let Ok(permit) = serde_json::from_str::<Permit>(&signed.text) else {
                    return Some("that answer can't be read".into());
                };
                if permit.ask.starts_with(unimatrix_cards::STARTUP_ASK) {
                    return Some(format!("only {owner} can trust this project's start-up commands"));
                }
                if permit.always {
                    return Some(format!("only {owner} can allow something for the rest of a conversation"));
                }
                let asked = self.cards.ask_of(instruction.card_id).ok().flatten().filter(|ask| ask.id == permit.ask);
                let secret = permit.ask.starts_with("secret-") || asked.is_some_and(|ask| matches!(ask.kind, AskKind::Permission { secret: Some(_), .. }));
                if secret {
                    return Some(format!("only {owner} can answer a request for a secret"));
                }
                if permit.ask.starts_with("board-") {
                    return (!role.may_proceed()).then(|| format!("only {owner} can start the cards in Next on this project"));
                }
                (!role.may_allow()).then(|| format!("only {owner} can allow what the agent asks to run on this project"))
            }
            InstructionKind::Access | InstructionKind::Harness | InstructionKind::Schedule | InstructionKind::Director | InstructionKind::Approve => {
                Some(format!("only {owner} can change that"))
            }
        }
    }

    /// A list keeping only the member's projects. Projects say the member's role on each, and whom a decision
    /// they cannot make waits for.
    pub(crate) fn listed_for(&self, member: &Member, listed: Listed, body: Value) -> Value {
        // Anything but a list is nothing they are shown.
        let Value::Array(items) = body else { return json!([]) };
        let key = if matches!(listed, Listed::Projects) { "id" } else { "project_id" };
        let owner = self.owner_name();
        Value::Array(
            items
                .into_iter()
                .filter_map(|mut item| {
                    let role = item[key].as_str().and_then(|id| id.parse::<Uuid>().ok()).and_then(|project| member.role(project))?;
                    // A Director's conversation and a room's are the owner's alone, and so is anything shown in them.
                    let alone = |key: &str| item[key].as_str().and_then(|id| id.parse::<Uuid>().ok()).is_none_or(|card| self.cards.owners_alone(card));
                    let owners = match listed {
                        Listed::Cards => alone("id"),
                        Listed::Images => alone("card_id"),
                        _ => false,
                    };
                    if owners {
                        return None;
                    }
                    if matches!(listed, Listed::Projects) {
                        item["role"] = json!(role.as_str());
                        item["owner_name"] = json!(owner);
                    }
                    if matches!(listed, Listed::Cards) {
                        self.say_who_writes(&mut item);
                    }
                    Some(item)
                })
                .collect(),
        )
    }

    /// Says on a conversation a member reads that only its owner writes in it (`owner_writes`), so their App offers no box.
    pub(crate) fn say_who_writes(&self, card: &mut Value) {
        let id = card["id"].as_str().and_then(|id| id.parse::<Uuid>().ok());
        if id.is_some_and(|id| self.closed_to_members(id).is_some()) {
            card["owner_writes"] = json!(true);
        }
    }

    /// Takes out of an answer to a member the links from its board cards to conversations that are the owner's alone,
    /// such as the one in a room where a card's plan was approved: they would open nothing, and they name the room.
    pub(crate) fn unlink(&self, body: &mut Value) {
        let alone = |card: Option<&Value>| card.and_then(Value::as_str).and_then(|id| id.parse::<Uuid>().ok()).is_some_and(|card| self.cards.owners_alone(card));
        match body {
            Value::Array(items) => items.iter_mut().for_each(|item| self.unlink(item)),
            Value::Object(fields) => {
                // A conversation carries the board cards it was started for.
                if let Some(tasks) = fields.get_mut("tasks") {
                    self.unlink(tasks);
                }
                let Some(Value::Array(sessions)) = fields.get_mut("sessions") else { return };
                sessions.retain(|session| !alone(session.get("card_id")));
                if alone(fields.get("card_id")) {
                    for link in ["card_id", "session_id", "stage"] {
                        fields.insert(link.to_string(), Value::Null);
                    }
                }
            }
            _ => {}
        }
    }

    /// The owner's routes for people, in their App: who is paired, letting someone in with their code,
    /// changing what a member reaches, and removing one.
    pub(crate) fn people_route(&self, method: &str, parts: &[&str], body: Option<&Value>) -> Option<(u16, Value)> {
        let failed = |status: u16, error: anyhow::Error| (status, json!({ "error": format!("{error:#}") }));
        Some(match (method, parts) {
            ("GET", ["v1", "people"]) => match self.people() {
                Ok(people) => (200, json!(people)),
                Err(error) => failed(500, error),
            },
            ("GET", ["v1", "people", "pairing"]) => (200, json!(self.code_pairing())),
            ("POST", ["v1", "people"]) => {
                let code = body.and_then(|body| body["code"].as_str()).unwrap_or_default().to_string();
                let invite: Invite = body.and_then(|body| serde_json::from_value(body.clone()).ok()).unwrap_or_default();
                match self.invite(&code, invite) {
                    Ok(()) => (202, json!(self.code_pairing())),
                    Err(error) => failed(409, error),
                }
            }
            ("PUT", ["v1", "people", app]) => {
                let Ok(app) = app.parse::<Uuid>() else { return Some((404, json!({ "error": "That App is no longer paired here." }))) };
                let invite: Option<Invite> = body.and_then(|body| serde_json::from_value(body.clone()).ok());
                let Some(invite) = invite else { return Some((400, json!({ "error": UNREADABLE }))) };
                let name = body.and_then(|body| body.get("name")).and_then(Value::as_str);
                match self.set_person(app, name, invite.projects) {
                    Ok(kept) => (200, json!({ "paired": kept })),
                    Err(error) => failed(409, error),
                }
            }
            ("DELETE", ["v1", "people", app]) => {
                let Ok(app) = app.parse::<Uuid>() else { return Some((404, json!({ "error": "That App is no longer paired here." }))) };
                if !matches!(self.grant(app), Grant::Member(_)) || self.store.trusted_app(app).ok().flatten().is_none() {
                    return Some((409, json!({ "error": "Only someone invited to projects can be removed from the App. Remove an owner in the Bridge Service." })));
                }
                match self.revoke_app(app) {
                    Ok(()) => (200, json!({ "paired": false })),
                    Err(error) => failed(500, error),
                }
            }
            _ => return None,
        })
    }
}
