//! Rooms: project agents on any of the user's machines, and the user, talking in one place.
//!
//! An App signs the room's record: who is in it, and the keys of each member's machine. The record
//! is what machines trust one another by. A post is signed where it was written: by an App for the
//! user's, by its machine for an agent's. Every machine checks that signature against the record, so
//! a post is trusted the same whichever machine or way carried it.
//!
//! Who a post is for, and who asked whom, is said with ids ([`MemberId`]), never with names, so a
//! room renamed or a member's handle changed cannot send an ask to someone else.

use crate::{parse_public_key, unix_now, DeviceKeys, VerifyError};
use ed25519_dalek::{Signature, Signer as _, SigningKey, Verifier};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const ROOM_DOMAIN: &[u8] = b"unimatrix-room-v1\n";
const POST_DOMAIN: &[u8] = b"unimatrix-post-v1\n";

/// What a machine that takes part in rooms says it can do, in its description.
pub const CAPABILITY: &str = "rooms";
/// A room holds at most this many agents.
pub const MAX_MEMBERS: usize = 12;
/// A room's name is at most this long.
pub const MAX_NAME_CHARS: usize = 60;
/// A post is at most this long. A longer answer is cut, with an ellipsis.
pub const MAX_POST_CHARS: usize = 20_000;
/// A message takes at most this many pictures and files, together.
pub const MAX_PICTURES: usize = 4;
/// How long a machine keeps trying to hand a post to a member machine, and how long an ask waits
/// for a sign of life from the machine it was for.
pub const KEPT_FOR_SECS: i64 = 7 * 24 * 60 * 60;

/// Who is meant: an agent, by its machine and project, or the user, whose ids are both nil.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MemberId {
    pub machine: Uuid,
    pub project: Uuid,
}

impl MemberId {
    /// The user, who is in every room.
    pub const USER: MemberId = MemberId { machine: Uuid::nil(), project: Uuid::nil() };

    pub fn new(machine: Uuid, project: Uuid) -> Self {
        Self { machine, project }
    }

    pub fn is_user(&self) -> bool {
        *self == Self::USER
    }

    /// As it is kept in a database: `machine/project`.
    pub fn key(&self) -> String {
        format!("{}/{}", self.machine, self.project)
    }

    pub fn parse(key: &str) -> Option<Self> {
        let (machine, project) = key.split_once('/')?;
        Some(Self { machine: machine.parse().ok()?, project: project.parse().ok()? })
    }
}

/// An agent in a room: which project on which machine, as the App named them, the handle the
/// others call it by, and its machine's two public keys, as the App holds them from pairing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomMember {
    pub machine_id: Uuid,
    pub project_id: Uuid,
    pub machine_name: String,
    pub project_name: String,
    pub handle: String,
    pub keys: DeviceKeys,
}

impl RoomMember {
    pub fn id(&self) -> MemberId {
        MemberId::new(self.machine_id, self.project_id)
    }
}

/// An App that may post as the user: its id and the key its signatures are checked with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomApp {
    pub app_id: Uuid,
    pub signing: String,
}

/// The part of a room's record covered by the signature. Field order is the serialisation order,
/// so it must not change without bumping the domain string.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Room {
    pub id: Uuid,
    /// A newer record replaces an older one: the time it was signed in milliseconds, or one more than
    /// the record it replaces, so two Apps whose clocks differ cannot bury an edit.
    pub version: i64,
    pub name: String,
    /// What the agents call the user.
    pub owner: String,
    /// The App that signed this record. It is one of `apps`.
    pub signed_by: Uuid,
    pub apps: Vec<RoomApp>,
    pub members: Vec<RoomMember>,
    /// A closed room takes no more posts, and every ask still open in it fails.
    #[serde(default)]
    pub closed: bool,
}

impl Room {
    /// The version a record replacing `previous` gets, signed now.
    pub fn next_version(previous: Option<i64>) -> i64 {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_millis() as i64);
        previous.map_or(now, |previous| now.max(previous + 1))
    }

    pub fn member(&self, id: &MemberId) -> Option<&RoomMember> {
        self.members.iter().find(|member| member.id() == *id)
    }

    pub fn is_member(&self, id: &MemberId) -> bool {
        id.is_user() || self.member(id).is_some()
    }

    /// What `id` is called in this room: the owner's name for the user, a member's handle, or
    /// "someone who left" for one no longer in it.
    pub fn handle(&self, id: &MemberId) -> String {
        if id.is_user() {
            return self.owner.clone();
        }
        self.member(id).map_or_else(|| "someone who has left".to_string(), |member| member.handle.clone())
    }

    /// The handles of several, joined as people say them: "A", "A and B", "A, B and C".
    pub fn handles(&self, ids: &[MemberId]) -> String {
        joined(&ids.iter().map(|id| self.handle(id)).collect::<Vec<_>>())
    }

    /// The member a name in an agent's tool call means: its handle, or its project's name when only
    /// one member has it, in any case. The user answers to the owner's name, and to the words agents
    /// may use for them.
    pub fn find(&self, name: &str) -> Option<MemberId> {
        let name = name.trim().trim_start_matches('@').trim();
        if name.eq_ignore_ascii_case(&self.owner)
            || name.eq_ignore_ascii_case("the user")
            || name.eq_ignore_ascii_case("user")
            || name.eq_ignore_ascii_case(crate::SOMEONE)
        {
            return Some(MemberId::USER);
        }
        if let Some(member) = self.members.iter().find(|member| member.handle.eq_ignore_ascii_case(name)) {
            return Some(member.id());
        }
        let named: Vec<&RoomMember> = self.members.iter().filter(|member| member.project_name.eq_ignore_ascii_case(name)).collect();
        match named.as_slice() {
            [one] => Some(one.id()),
            _ => None,
        }
    }

    /// Every machine with a member here, once, with its keys.
    pub fn machines(&self) -> Vec<(Uuid, DeviceKeys)> {
        let mut machines: Vec<(Uuid, DeviceKeys)> = Vec::new();
        for member in &self.members {
            if !machines.iter().any(|(id, _)| *id == member.machine_id) {
                machines.push((member.machine_id, member.keys.clone()));
            }
        }
        machines
    }

    /// The keys this record holds for a machine.
    pub fn machine_keys(&self, machine: Uuid) -> Option<&DeviceKeys> {
        self.members.iter().find(|member| member.machine_id == machine).map(|member| &member.keys)
    }

    /// Why this record cannot be a room's, if it cannot.
    pub fn problem(&self) -> Option<String> {
        if self.name.trim().is_empty() {
            return Some("a room needs a name".into());
        }
        if self.name.chars().count() > MAX_NAME_CHARS {
            return Some(format!("a room's name has {MAX_NAME_CHARS} characters at most"));
        }
        if self.members.len() > MAX_MEMBERS {
            return Some(format!("a room holds {MAX_MEMBERS} agents at most"));
        }
        if !self.apps.iter().any(|app| app.app_id == self.signed_by) {
            return Some("the App that signed the room is not one of its Apps".into());
        }
        for (index, member) in self.members.iter().enumerate() {
            if member.handle.trim().is_empty() {
                return Some("every member needs a handle".into());
            }
            if member.machine_id.is_nil() || member.project_id.is_nil() {
                return Some("a member names no project".into());
            }
            let later = &self.members[index + 1..];
            if later.iter().any(|other| other.id() == member.id()) {
                return Some(format!("{} is in the room twice", member.handle));
            }
            if later.iter().any(|other| other.handle.eq_ignore_ascii_case(&member.handle)) || member.handle.eq_ignore_ascii_case(&self.owner) {
                return Some(format!("two members are called {}", member.handle));
            }
            // One machine has one pair of keys, so every member on it must say the same.
            if later.iter().any(|other| other.machine_id == member.machine_id && other.keys != member.keys) {
                return Some(format!("{} is listed with two sets of keys", member.machine_name));
            }
        }
        None
    }

    fn signing_bytes(&self) -> Vec<u8> {
        let mut bytes = ROOM_DOMAIN.to_vec();
        bytes.extend(serde_json::to_vec(self).expect("a room serialises"));
        bytes
    }
}

/// A room's record with the signature of the App that made or changed it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedRoom {
    pub room: Room,
    pub signature: String,
}

impl SignedRoom {
    pub fn sign(key: &SigningKey, room: Room) -> Self {
        let signature = hex::encode(key.sign(&room.signing_bytes()).to_bytes());
        Self { room, signature }
    }

    pub fn verify(&self, app_public_key_hex: &str) -> Result<(), VerifyError> {
        verify(app_public_key_hex, &self.room.signing_bytes(), &self.signature)
    }
}

/// What a post is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostKind {
    /// The user's words. Its To list asks each agent on it.
    Message,
    /// An agent asks another, with its `ask` tool. Its To list is that one agent.
    Ask,
    /// An agent's final text, to those who asked it. It answers `answers`, and never asks.
    Answer,
    /// An agent's final text while its own asks are still open, or with nobody asking: read, never answered.
    Note,
    /// An agent's plan, waiting for the user's Proceed. Not an answer.
    Plan,
    /// The asks in `answers` ended without an answer, as `ending` says.
    Ended,
    /// The user stopped every turn the room started.
    Stop,
}

impl PostKind {
    pub fn as_str(self) -> &'static str {
        match self {
            PostKind::Message => "message",
            PostKind::Ask => "ask",
            PostKind::Answer => "answer",
            PostKind::Note => "note",
            PostKind::Plan => "plan",
            PostKind::Ended => "ended",
            PostKind::Stop => "stop",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Message, Self::Ask, Self::Answer, Self::Note, Self::Plan, Self::Ended, Self::Stop].into_iter().find(|kind| kind.as_str() == text)
    }

    /// Whether a post of this kind asks the members on its To list.
    pub fn asks(self) -> bool {
        matches!(self, PostKind::Message | PostKind::Ask)
    }
}

/// How an ask ended, when it was not answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ending {
    /// The asked agent's turn failed, the room closed, or its machine stayed out of reach.
    Failed,
    /// The user stopped it.
    Stopped,
    /// It would have circled back to someone waiting on the asker.
    Refused,
}

impl Ending {
    pub fn as_str(self) -> &'static str {
        match self {
            Ending::Failed => "failed",
            Ending::Stopped => "stopped",
            Ending::Refused => "refused",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Failed, Self::Stopped, Self::Refused].into_iter().find(|ending| ending.as_str() == text)
    }
}

/// Who signed a post: an App for the user's, a machine for its agents'.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "by", content = "id", rename_all = "snake_case")]
pub enum PostSigner {
    App(Uuid),
    Machine(Uuid),
}

/// The part of a post covered by the signature. Field order is the serialisation order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Post {
    pub id: Uuid,
    pub room_id: Uuid,
    pub kind: PostKind,
    pub author: MemberId,
    /// Who it is for. Only the members here are woken; a name in the text wakes nobody.
    pub to: Vec<MemberId>,
    pub text: String,
    /// The user spoke it, and the App turned it into text.
    #[serde(default)]
    pub transcribed: bool,
    /// For an ask: who asked whom, from the user's post to the author, so it can never circle back.
    #[serde(default)]
    pub chain: Vec<MemberId>,
    /// For an answer or an ending: the posts that asked the author.
    #[serde(default)]
    pub answers: Vec<Uuid>,
    #[serde(default)]
    pub ending: Option<Ending>,
    pub signer: PostSigner,
    /// When it was written, in seconds since 1970.
    pub at: i64,
    /// The SHA-256 of each picture that went with it, in hex. Every machine that takes them is handed the pictures
    /// themselves first. Left out when there are none, so that a post without pictures is signed as it was before there
    /// were any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<String>,
    /// The text files that went with it, handed to every machine first as pictures are. Last, and left out when there are
    /// none, for the same reason.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<PostFile>,
}

/// A text file that went with a post. Its name is in the post, so that each machine and App can say which file it was,
/// also where the file itself never came.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostFile {
    /// The SHA-256 of its [`crate::file_bytes`], in hex.
    pub sha256: String,
    /// Its name, as [`crate::file_name`] cleans it.
    pub name: String,
}

impl Post {
    /// A new post, written now.
    pub fn new(room_id: Uuid, kind: PostKind, author: MemberId, signer: PostSigner, text: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            room_id,
            kind,
            author,
            to: Vec::new(),
            text: crate::cut(&text.into(), MAX_POST_CHARS),
            transcribed: false,
            chain: Vec::new(),
            answers: Vec::new(),
            ending: None,
            signer,
            at: unix_now(),
            pictures: Vec::new(),
            files: Vec::new(),
        }
    }

    fn signing_bytes(&self) -> Vec<u8> {
        let mut bytes = POST_DOMAIN.to_vec();
        bytes.extend(serde_json::to_vec(self).expect("a post serialises"));
        bytes
    }

    /// Why this post cannot be in `room`, if it cannot: its signer must be the user's App or the
    /// author's own machine, and everyone it names must be in the room.
    pub fn problem(&self, room: &Room) -> Option<String> {
        if self.room_id != room.id {
            return Some("the post is for another room".into());
        }
        match self.signer {
            PostSigner::App(app) if !self.author.is_user() => return Some(format!("an App ({app}) signed an agent's post")),
            PostSigner::Machine(machine) if self.author.is_user() || self.author.machine != machine => {
                return Some(format!("machine {machine} signed a post for another"))
            }
            _ => {}
        }
        if self.author.is_user() && !matches!(self.kind, PostKind::Message | PostKind::Stop) {
            return Some("a person writes messages and stops, nothing else".into());
        }
        if !self.author.is_user() && matches!(self.kind, PostKind::Message | PostKind::Stop) {
            return Some("an agent asks with its ask tool".into());
        }
        if !room.is_member(&self.author) {
            return Some("its author is not in the room".into());
        }
        // Someone in its chain may have left since; who it is for may not.
        if self.to.iter().any(|id| !room.is_member(id)) {
            return Some("it is for someone not in the room".into());
        }
        if self.kind == PostKind::Ask && (self.to.len() != 1 || self.to[0].is_user()) {
            return Some("an ask goes to one agent".into());
        }
        if self.text.chars().count() > MAX_POST_CHARS {
            return Some("the post is too long".into());
        }
        let went = self.pictures.len() + self.files.len();
        if went > 0 && !(self.author.is_user() && self.kind == PostKind::Message) {
            return Some("pictures and files go only with a person's message".into());
        }
        if went > MAX_PICTURES {
            return Some(format!("a message takes {MAX_PICTURES} pictures and files at most"));
        }
        let is_hash = |sha: &str| sha.len() == 64 && sha.bytes().all(|byte| byte.is_ascii_hexdigit());
        if self.pictures.iter().any(|sha| !is_hash(sha)) {
            return Some("a picture that went with it could not be read".into());
        }
        // A name reaches agents and the App as it stands in the post, so it has to be clean already.
        if self.files.iter().any(|file| !is_hash(&file.sha256) || file.name != crate::file_name(&file.name)) {
            return Some("a file that went with it could not be read".into());
        }
        None
    }
}

/// A post with the signature of the App or machine where it was written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedPost {
    pub post: Post,
    pub signature: String,
}

impl SignedPost {
    pub fn sign(key: &SigningKey, post: Post) -> Self {
        let signature = hex::encode(key.sign(&post.signing_bytes()).to_bytes());
        Self { post, signature }
    }

    pub fn verify(&self, public_key_hex: &str) -> Result<(), VerifyError> {
        verify(public_key_hex, &self.post.signing_bytes(), &self.signature)
    }

    /// Checks the signature against the key `room` holds for whoever signed it.
    pub fn verify_in(&self, room: &Room) -> Result<(), String> {
        if let Some(problem) = self.post.problem(room) {
            return Err(problem);
        }
        let key = match self.post.signer {
            PostSigner::App(app) => room.apps.iter().find(|known| known.app_id == app).map(|known| known.signing.clone()),
            PostSigner::Machine(machine) => room.machine_keys(machine).map(|keys| keys.signing.clone()),
        };
        let key = key.ok_or_else(|| "whoever signed it is not in the room".to_string())?;
        self.verify(&key).map_err(|error| error.to_string())
    }
}

fn verify(public_key_hex: &str, bytes: &[u8], signature_hex: &str) -> Result<(), VerifyError> {
    let key = parse_public_key(public_key_hex).ok_or(VerifyError::Malformed)?;
    let signature: [u8; 64] = hex::decode(signature_hex).ok().and_then(|raw| raw.try_into().ok()).ok_or(VerifyError::Malformed)?;
    key.verify(bytes, &Signature::from_bytes(&signature)).map_err(|_| VerifyError::BadSignature)
}

/// Each member's handle: its project's name, with its machine's name after it where two members
/// share a project name. Given as `(project name, machine name)`.
pub fn handles(names: &[(String, String)]) -> Vec<String> {
    names
        .iter()
        .map(|(project, machine)| {
            let shared = names.iter().filter(|(other, _)| other.eq_ignore_ascii_case(project)).count() > 1;
            if shared {
                format!("{} ({})", project.trim(), machine.trim())
            } else {
                project.trim().to_string()
            }
        })
        .collect()
}

/// "A", "A and B", "A, B and C".
pub fn joined(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{generate_key, public_key_hex, SealingKey};

    fn keys(signing: &SigningKey) -> DeviceKeys {
        DeviceKeys { signing: public_key_hex(signing), sealing: SealingKey::generate().public_hex() }
    }

    struct World {
        app: SigningKey,
        app_id: Uuid,
        desk: (Uuid, SigningKey, DeviceKeys),
        server: (Uuid, SigningKey, DeviceKeys),
        room: Room,
    }

    fn world() -> World {
        let (app, app_id) = (generate_key(), Uuid::new_v4());
        let desk_key = generate_key();
        let server_key = generate_key();
        let desk = (Uuid::new_v4(), desk_key.clone(), keys(&desk_key));
        let server = (Uuid::new_v4(), server_key.clone(), keys(&server_key));
        let member = |machine: &(Uuid, SigningKey, DeviceKeys), machine_name: &str, project: &str, handle: &str| RoomMember {
            machine_id: machine.0,
            project_id: Uuid::new_v4(),
            machine_name: machine_name.into(),
            project_name: project.into(),
            handle: handle.into(),
            keys: machine.2.clone(),
        };
        let room = Room {
            id: Uuid::new_v4(),
            version: Room::next_version(None),
            name: "Launch".into(),
            owner: "Robin".into(),
            signed_by: app_id,
            apps: vec![RoomApp { app_id, signing: public_key_hex(&app) }],
            members: vec![member(&desk, "DESK", "Storefront", "Storefront"), member(&server, "SERVER", "DevOps", "DevOps")],
            closed: false,
        };
        World { app, app_id, desk, server, room }
    }

    #[test]
    fn a_room_is_signed_by_its_app_and_nothing_in_it_can_change() {
        let world = world();
        let signed = SignedRoom::sign(&world.app, world.room.clone());
        let wire: SignedRoom = serde_json::from_str(&serde_json::to_string(&signed).unwrap()).unwrap();
        assert_eq!(wire.verify(&public_key_hex(&world.app)), Ok(()));
        assert_eq!(world.room.problem(), None);
        let changes: [fn(&mut Room); 5] = [
            |room| room.name = "Other".into(),
            |room| room.version += 1,
            |room| room.members[1].keys.signing = public_key_hex(&generate_key()),
            |room| room.members[0].project_name = "Elsewhere".into(),
            |room| room.closed = true,
        ];
        for change in changes {
            let mut changed = signed.clone();
            change(&mut changed.room);
            assert_eq!(changed.verify(&public_key_hex(&world.app)), Err(VerifyError::BadSignature));
        }
        assert_eq!(signed.verify(&public_key_hex(&generate_key())), Err(VerifyError::BadSignature));
    }

    #[test]
    fn a_newer_version_is_always_higher_even_against_a_clock_ahead() {
        let now = Room::next_version(None);
        assert!(Room::next_version(Some(now)) > now);
        let ahead = now + 3_600_000;
        assert_eq!(Room::next_version(Some(ahead)), ahead + 1);
    }

    #[test]
    fn a_users_post_is_signed_by_the_app_and_an_agents_by_its_machine() {
        let world = world();
        let (storefront, devops) = (world.room.members[0].id(), world.room.members[1].id());
        let mut message = Post::new(world.room.id, PostKind::Message, MemberId::USER, PostSigner::App(world.app_id), "Check the release.");
        message.to = vec![storefront, devops];
        message.transcribed = true;
        let signed = SignedPost::sign(&world.app, message.clone());
        assert_eq!(signed.verify_in(&world.room), Ok(()));
        // The To list is signed: nobody on the way can wake someone else.
        let mut redirected = signed.clone();
        redirected.post.to = vec![devops];
        assert!(redirected.verify_in(&world.room).is_err());

        let mut ask = Post::new(world.room.id, PostKind::Ask, storefront, PostSigner::Machine(world.desk.0), "Is the server up?");
        ask.to = vec![devops];
        ask.chain = vec![MemberId::USER, storefront];
        let asked = SignedPost::sign(&world.desk.1, ask.clone());
        assert_eq!(asked.verify_in(&world.room), Ok(()));
        let mut longer = asked.clone();
        longer.post.chain.pop();
        assert!(longer.verify_in(&world.room).is_err(), "the chain is signed");
        // The server's machine cannot write as the desk's agent, nor sign as the desk.
        let forged = SignedPost::sign(&world.server.1, ask.clone());
        assert!(forged.verify_in(&world.room).is_err());
        let mut posing = ask.clone();
        posing.signer = PostSigner::Machine(world.server.0);
        assert!(SignedPost::sign(&world.server.1, posing).verify_in(&world.room).unwrap_err().contains("for another"));
        // An App cannot write as an agent, and an agent cannot write the user's messages.
        let mut as_agent = ask.clone();
        as_agent.signer = PostSigner::App(world.app_id);
        assert!(SignedPost::sign(&world.app, as_agent).verify_in(&world.room).is_err());
        let mut as_user = message.clone();
        as_user.author = storefront;
        as_user.signer = PostSigner::Machine(world.desk.0);
        assert!(SignedPost::sign(&world.desk.1, as_user).verify_in(&world.room).is_err());
        // A machine not in the room is not believed, whatever it signs.
        let stranger = generate_key();
        let mut outside = ask.clone();
        outside.author = MemberId::new(Uuid::new_v4(), Uuid::new_v4());
        outside.signer = PostSigner::Machine(outside.author.machine);
        assert!(SignedPost::sign(&stranger, outside).verify_in(&world.room).is_err());
        // An ask goes to one agent, never to the user.
        let mut to_user = ask;
        to_user.to = vec![MemberId::USER];
        assert!(SignedPost::sign(&world.desk.1, to_user).verify_in(&world.room).is_err());
    }

    #[test]
    fn handles_are_project_names_with_the_machine_only_where_two_share_one() {
        let names = [("Storefront".to_string(), "DESK".to_string()), ("Game".to_string(), "DESK".to_string()), ("game".to_string(), "LAPTOP".to_string())];
        assert_eq!(handles(&names), ["Storefront", "Game (DESK)", "game (LAPTOP)"]);
        assert_eq!(joined(&["A".to_string(), "B".to_string(), "C".to_string()]), "A, B and C");
        let world = world();
        assert_eq!(world.room.find("@devops"), Some(world.room.members[1].id()));
        assert_eq!(world.room.find("Robin"), Some(MemberId::USER));
        assert_eq!(world.room.find("Nobody"), None);
        assert_eq!(world.room.handles(&[MemberId::USER, world.room.members[0].id()]), "Robin and Storefront");
    }

    #[test]
    fn a_room_with_twins_or_a_machine_with_two_keys_is_not_a_room() {
        let world = world();
        let mut twins = world.room.clone();
        twins.members[1].handle = "storefront".into();
        assert!(twins.problem().unwrap().contains("two members"));
        let mut two_keys = world.room.clone();
        let mut again = two_keys.members[0].clone();
        again.project_id = Uuid::new_v4();
        again.handle = "Shop".into();
        again.keys.sealing = SealingKey::generate().public_hex();
        two_keys.members.push(again);
        assert!(two_keys.problem().unwrap().contains("two sets of keys"));
        let mut unsigned = world.room;
        unsigned.signed_by = Uuid::new_v4();
        assert!(unsigned.problem().is_some());
    }

    #[test]
    fn a_member_id_reads_back_from_its_key() {
        let id = MemberId::new(Uuid::new_v4(), Uuid::new_v4());
        assert_eq!(MemberId::parse(&id.key()), Some(id));
        assert_eq!(MemberId::parse(&MemberId::USER.key()), Some(MemberId::USER));
        assert!(MemberId::USER.is_user());
    }
}
