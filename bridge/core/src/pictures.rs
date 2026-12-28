//! The pictures a person puts into a message. The App keeps each on the conversation's machine first and signs its
//! SHA-256 with the message, as it does a whiteboard's. The message stays text: it names each picture in a line of the
//! Bridge Service's, and the agent sees it with `picture_look`. A picture is kept under an id made from its content
//! ([`picture_id`]), so the hash a message is signed with finds it, and no list of them is needed.
//! See docs/whiteboard.md.
//!
//! A room's post takes them too. They are kept with the room on each of its machines, and a conversation that is handed
//! the post gets its own copy. See docs/rooms.md.
//!
//! Text files go with a message the same way, and `sent_files.rs` keeps them. What went with a message in all is worked
//! out here.

use super::rooms::ONLY_TO_READ;
use super::sent_files;
use super::whiteboard::{before_the_note, refused, uploaded, with_board, Answer, Snapshot};
use super::Engine;
use crate::images::{self, Picture};
use data_encoding::BASE64;
use serde_json::{json, Value};
use unimatrix_cards::StoredPost;
use unimatrix_protocol::{picture_id, rooms::Post, sha256_hex, RunEventKind, SignedInstruction, Who};
use uuid::Uuid;

/// The tool that shows an agent a picture sent with a message.
pub(crate) const LOOK: &str = "picture_look";

/// The most a message is signed with: four pictures and files in all, and a whiteboard.
const MAX_SENT: usize = 5;

pub(crate) fn is_tool(name: &str) -> bool {
    name == LOOK
}

/// The tool as an MCP server lists it to a conversation's agent.
pub(crate) fn tool(who: &Who) -> Value {
    json!({
        "name": LOOK,
        "description": format!(
            "See a picture {} sent with a message. A line under the message names it by its id. One picture per call.",
            who.call()
        ),
        "inputSchema": {
            "type": "object",
            "properties": { "picture": { "type": "string", "description": "The picture's id, as the message names it." } },
            "required": ["picture"],
            "additionalProperties": false,
        },
    })
}

/// What a message was signed with, found on this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Went {
    /// A picture put into the message, by its id.
    Picture(Uuid),
    /// A text file sent with it, by its id and name.
    File(Uuid, String),
    /// The whiteboard, as it was sent.
    Board(Snapshot),
}

/// What a message's signed attachments name, checked: SHA-256 hashes in hex, a few at most, each once.
fn attachments(signed: &[String]) -> Result<Vec<String>, String> {
    if signed.len() > MAX_SENT {
        return Err(format!("A message takes at most {MAX_SENT} pictures and files."));
    }
    let mut hashes = Vec::new();
    for sha in signed {
        if sha.len() != 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err("Something sent with this message could not be read.".to_string());
        }
        let sha = sha.to_ascii_lowercase();
        if !hashes.contains(&sha) {
            hashes.push(sha);
        }
    }
    Ok(hashes)
}

/// The line an agent reads about the pictures that went with a "message" or a "post", or none when none did.
fn line(pictures: &[Uuid], what: &str) -> Option<String> {
    match pictures {
        [] => None,
        [one] => Some(format!("(A picture went with this {what}: call {LOOK} with \"{one}\" to see it.)")),
        several => {
            let named: Vec<String> = several.iter().map(|id| format!("\"{id}\"")).collect();
            Some(format!("({} pictures went with this {what}: call {LOOK} once for each to see them: {}.)", several.len(), named.join(", ")))
        }
    }
}

/// The lines an agent reads under a room's post about the pictures and files that went with it: for each kind one for
/// those that are `here`, and then those this machine never got, as when it was off when they were sent. A file is named
/// there too, since the post has its name.
pub(crate) fn lines_under(post: &Post, here: impl Fn(Uuid) -> bool) -> Vec<String> {
    let mut pictures: Vec<Uuid> = Vec::new();
    for picture in post.pictures.iter().map(|sha| picture_id(sha)) {
        if !pictures.contains(&picture) {
            pictures.push(picture);
        }
    }
    let (kept, missing): (Vec<Uuid>, Vec<Uuid>) = pictures.into_iter().partition(|picture| here(*picture));
    let missing = match missing.len() {
        0 => None,
        1 => Some("(A picture went with this post, but it is not on this machine.)".to_string()),
        several => Some(format!("({several} pictures went with this post, but they are not on this machine.)")),
    };
    let mut files: Vec<(Uuid, String)> = Vec::new();
    for file in &post.files {
        let id = picture_id(&file.sha256);
        if !files.iter().any(|(named, _)| *named == id) {
            files.push((id, file.name.clone()));
        }
    }
    let (kept_files, missing_files): (Vec<_>, Vec<_>) = files.into_iter().partition(|(id, _)| here(*id));
    let missing_files = missing_files.into_iter().map(|(_, name)| format!("(A file went with this post, \"{name}\", but it is not on this machine.)"));
    line(&kept, "post").into_iter().chain(missing).chain(sent_files::line(&kept_files, "post")).chain(missing_files).collect()
}

impl Engine {
    /// `POST /v1/cards/{card}/pictures` with `{"media_type", "data"}`: a picture for a message, kept with the
    /// conversation. Answers its id and its SHA-256, which the message is signed with. Any conversation takes one, but a
    /// Director's that a newer conversation replaced.
    pub(crate) async fn picture_upload(&self, card: &str, body: Option<&Value>) -> (u16, Value) {
        let card = match self.takes_with_a_message(card).await {
            Ok(card) => card,
            Err(refusal) => return refusal,
        };
        match uploaded(body) {
            Ok(picture) => self.keep_picture(card, picture).await,
            Err(error) => refused(400, error),
        }
    }

    /// The conversation a picture or a file for a message is kept with, or the answer when it takes none.
    pub(crate) async fn takes_with_a_message(&self, card: &str) -> Result<Uuid, (u16, Value)> {
        let Ok(card) = card.parse::<Uuid>() else { return Err(refused(404, "There is no such conversation.")) };
        let (status, detail) = self.without_messages(card).await;
        if status != 200 {
            return Err((status, detail));
        }
        if detail["card"]["replaced"] == true {
            return Err(refused(409, unimatrix_cards::DIRECTOR_REPLACED));
        }
        Ok(card)
    }

    /// `POST /v1/rooms/{room}/pictures` with `{"media_type", "data"}`: a picture for a post, kept with the room. Each
    /// machine of the room is sent it before the post, and answers as for a message's.
    pub(crate) async fn room_picture_upload(&self, room: &str, body: Option<&Value>) -> (u16, Value) {
        let room = match self.takes_with_a_post(room) {
            Ok(room) => room,
            Err(refusal) => return refusal,
        };
        match uploaded(body) {
            Ok(picture) => self.keep_picture(room, picture).await,
            Err(error) => refused(400, error),
        }
    }

    /// The room a picture or a file for a post is kept with, or the answer when it takes none.
    pub(crate) fn takes_with_a_post(&self, room: &str) -> Result<Uuid, (u16, Value)> {
        let held = room.parse::<Uuid>().ok().and_then(|room| self.cards.room(room).ok().flatten());
        let Some((held, true)) = held else { return Err(refused(404, "This machine is not in that room.")) };
        if held.room.closed {
            return Err(refused(409, "This room is closed."));
        }
        // No post of an App's is taken there, so nothing is kept for one.
        if self.is_machine_room(&held.room) {
            return Err(refused(409, ONLY_TO_READ));
        }
        Ok(held.room.id)
    }

    /// Keeps the pictures and files of a room's posts with a conversation that is handed them, for its agent to look at
    /// and read. One that is not on this machine is left out.
    pub(crate) fn hand_pictures(&self, room: Uuid, card: Uuid, posts: &[StoredPost]) {
        for picture in posts.iter().flat_map(|stored| &stored.post().pictures).map(|sha| picture_id(sha)) {
            if !images::is_kept(&self.images, room, picture) {
                continue;
            }
            if let Err(error) = images::share(&self.images, room, card, picture) {
                tracing::error!("could not hand a room's picture to its agent: {error:#}");
            }
        }
        for file in posts.iter().flat_map(|stored| &stored.post().files).map(|file| picture_id(&file.sha256)) {
            if !sent_files::is_kept(&self.images, room, file) {
                continue;
            }
            if let Err(error) = sent_files::share(&self.images, room, card, file) {
                tracing::error!("could not hand a room's file to its agent: {error:#}");
            }
        }
    }

    /// Whether the agent of a conversation can look at a picture, or read a file.
    pub(crate) fn has_picture(&self, card: Uuid, id: Uuid) -> bool {
        images::is_kept(&self.images, card, id) || sent_files::is_kept(&self.images, card, id)
    }

    /// Keeps a picture with a conversation or a room, under the id its content gives it, and answers that id and its hash.
    async fn keep_picture(&self, holder: Uuid, picture: Picture) -> (u16, Value) {
        let sha256 = sha256_hex(&picture.bytes);
        let id = picture_id(&sha256);
        let root = self.images.clone();
        let kept = {
            let root = root.clone();
            tokio::task::spawn_blocking(move || images::keep_as(&root, holder, id, &picture)).await
        };
        if !matches!(kept, Ok(Ok(()))) {
            return refused(500, "That picture could not be kept on this machine.");
        }
        tokio::task::spawn_blocking(move || images::prepare(&root, holder, id));
        (200, json!({ "id": id, "sha256": sha256 }))
    }

    /// What went with a signed message from an App, each found among what is kept for its conversation: the message's id,
    /// its conversation, and the pictures, files and whiteboards. None when nothing did; the error is the App's.
    pub(crate) fn went_with(&self, body: Option<&Value>) -> Result<Option<(Uuid, Uuid, Vec<Went>)>, String> {
        let Some(signed) = body.and_then(|body| serde_json::from_value::<SignedInstruction>(body.clone()).ok()) else { return Ok(None) };
        let instruction = &signed.instruction;
        if instruction.attachment_sha256.is_empty() {
            return Ok(None);
        }
        let went = attachments(&instruction.attachment_sha256)?
            .iter()
            .map(|sha| {
                let id = picture_id(sha);
                if images::is_kept(&self.images, instruction.card_id, id) {
                    return Ok(Went::Picture(id));
                }
                if let Some(name) = sent_files::name_of(&self.images, instruction.card_id, id) {
                    return Ok(Went::File(id, name));
                }
                let board = self.whiteboards.snapshot(instruction.card_id, sha);
                board.map(Went::Board).ok_or_else(|| "Something sent with this message is not on the machine. Send it again.".to_string())
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Some((instruction.id, instruction.card_id, went)))
    }

    /// What went with a message, shown in its conversation under it as the user's. A picture is marked as a whiteboard is,
    /// so that everything which leaves the user's own out does so with it too, and a file as a picture is, for the same
    /// reason. An App from before files shows one it cannot open.
    pub(crate) fn tell_what_went(&self, instruction: Uuid, card: Uuid, went: &[Went]) {
        for one in went {
            let (id, name, pasted, file) = match one {
                Went::Picture(id) => (*id, "Picture", true, false),
                Went::File(id, name) => (*id, name.as_str(), true, true),
                Went::Board(snapshot) => (snapshot.id, "Whiteboard", false, false),
            };
            self.emit(instruction, card, RunEventKind::Image { id, name: name.into(), caption: String::new(), number: None, whiteboard: true, pasted, file });
        }
    }

    /// A message as its agent gets it when pictures, files or a whiteboard went with it: a line for each kind, before the
    /// App's note that the person listens or spoke. Which hash is which is looked up again here, as the message may have
    /// waited.
    pub(crate) fn with_what_went(&self, text: String, card: Uuid, signed: &[String]) -> String {
        let (mut pictures, mut files, mut board) = (Vec::new(), Vec::<(Uuid, String)>::new(), None);
        for sha in signed {
            let id = picture_id(sha);
            if images::is_kept(&self.images, card, id) {
                if !pictures.contains(&id) {
                    pictures.push(id);
                }
            } else if let Some(name) = sent_files::name_of(&self.images, card, id) {
                if !files.iter().any(|(kept, _)| *kept == id) {
                    files.push((id, name));
                }
            } else {
                board = Some(sha);
            }
        }
        let text = match board {
            Some(sha) => with_board(&text, self.whiteboards.page_sent(card, sha)),
            None => text,
        };
        [line(&pictures, "message"), sent_files::line(&files, "message")].into_iter().flatten().fold(text, |text, line| before_the_note(&text, &line))
    }

    /// Answers a call to `picture_look` from the agent of conversation `card`: that picture, from its own conversation
    /// alone.
    pub(crate) fn picture_look(&self, card: Uuid, arguments: &Value, who: &Who) -> Answer {
        let Ok(id) = arguments["picture"].as_str().unwrap_or_default().trim().parse::<Uuid>() else {
            return Answer::refusal("Give the picture's id, as the message names it.");
        };
        let Some((bytes, kind)) = images::kept(&self.images, card, id) else {
            return Answer::refusal("There is no such picture in this conversation.");
        };
        let mut answer = Answer::text(true, format!("The picture, as {} sent it.", who.call()));
        answer.content.push(json!({ "type": "image", "data": BASE64.encode(&bytes), "mimeType": kind.media_type() }));
        answer
    }
}
