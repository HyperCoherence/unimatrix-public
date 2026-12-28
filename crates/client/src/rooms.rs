//! Rooms, as this App signs them: a room's record, with each machine's keys as this App holds them
//! from pairing, and the user's posts in it. The machines check both, so nothing here is trusted by
//! them for being sent by this App alone. The commands `room_save` and `room_post` are these.

use crate::link::{Access, Link, PairedMachine};
use data_encoding::BASE64;
use ed25519_dalek::SigningKey;
use serde::Deserialize;
use serde_json::Value;
use std::{collections::HashMap, path::Path};
use unimatrix_protocol::{
    file_bytes, file_name, picture_id,
    rooms::{MemberId, Post, PostFile, PostKind, PostSigner, Room, RoomApp, RoomMember, SignedPost, SignedRoom, MAX_PICTURES},
    sha256_hex, DeviceKeys,
};
use uuid::Uuid;

/// A project in a room, as the page names it on screen.
#[derive(Clone, Debug, Deserialize)]
pub struct RoomSeat {
    pub project_id: Uuid,
    pub machine_id: Uuid,
    pub project_name: String,
    pub machine_name: String,
}

/// A picture for a post, as the page has it: its bytes in base64.
#[derive(Clone, Deserialize)]
pub struct NewPicture {
    pub media_type: String,
    pub data: String,
}

/// A text file for a post, as the page has it: its text in UTF-8, in base64.
#[derive(Clone, Deserialize)]
pub struct NewFile {
    pub name: String,
    pub data: String,
}

/// The rooms this App signed or posted in, kept so it can post while their machines are busy
/// answering, and so a record it signs builds on the newest it knows.
fn kept_rooms(dir: &Path) -> HashMap<Uuid, SignedRoom> {
    std::fs::read_to_string(dir.join("rooms.json")).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

fn keep_room(dir: &Path, signed: &SignedRoom) {
    let mut kept = kept_rooms(dir);
    if kept.get(&signed.room.id).is_some_and(|held| held.room.version >= signed.room.version) {
        return;
    }
    kept.insert(signed.room.id, signed.clone());
    if let Ok(text) = serde_json::to_string(&kept) {
        let _ = std::fs::write(dir.join("rooms.json"), text);
    }
}

/// The newest record of a room this App can find: its own copy, or what the machines holding it say.
async fn newest_room(link: &Link, dir: &Path, access: &Access, room_id: Uuid) -> Option<SignedRoom> {
    let kept = kept_rooms(dir).remove(&room_id);
    let held = link.room(access, &room_id.to_string()).await.ok().and_then(|room| serde_json::from_value::<SignedRoom>(room["record"].clone()).ok());
    match (kept, held) {
        (Some(kept), Some(held)) => Some(if held.room.version > kept.room.version { held } else { kept }),
        (kept, held) => kept.or(held),
    }
}

fn own_entry(key: &SigningKey, access: &Access) -> RoomApp {
    RoomApp { app_id: access.app_id, signing: unimatrix_protocol::public_key_hex(key) }
}

/// Signs a room's record and hands it to every machine in it, and to every machine that was. Its
/// members are the projects on screen; each machine's keys are the ones this App holds from pairing,
/// so a record never vouches for a machine this App has not met. Returns the record and the machines
/// that could not be reached now, which hear of it from the others. `owner` is what agents call the user.
#[allow(clippy::too_many_arguments)]
pub async fn save(
    link: &Link,
    key: &SigningKey,
    dir: &Path,
    access: &Access,
    owner: String,
    room_id: Option<Uuid>,
    name: String,
    members: Vec<RoomSeat>,
    closed: bool,
) -> Result<Value, String> {
    let previous = match room_id {
        Some(id) => Some(newest_room(link, dir, access, id).await.ok_or("No machine that holds this room is answering.")?),
        None => None,
    };
    if members.is_empty() && !closed {
        return Err("Pick at least one agent.".to_string());
    }
    let mut seats = Vec::new();
    for seat in &members {
        let machine = link.machine(seat.machine_id).ok_or_else(|| format!("Pair this App with {} first, in Settings.", seat.machine_name))?;
        seats.push((seat, machine));
    }
    let names: Vec<(String, String)> = members.iter().map(|seat| (seat.project_name.clone(), seat.machine_name.clone())).collect();
    let handles = unimatrix_protocol::rooms::handles(&names);
    let own = own_entry(key, access);
    let mut apps: Vec<RoomApp> = previous.as_ref().map(|held| held.room.apps.clone()).unwrap_or_default();
    apps.retain(|app| app.app_id != own.app_id);
    apps.insert(0, own);
    let room = Room {
        id: room_id.unwrap_or_else(Uuid::new_v4),
        version: Room::next_version(previous.as_ref().map(|held| held.room.version)),
        name: name.trim().to_string(),
        owner,
        signed_by: access.app_id,
        apps,
        members: seats
            .iter()
            .zip(handles)
            .map(|((seat, machine), handle)| RoomMember {
                machine_id: machine.id,
                project_id: seat.project_id,
                machine_name: seat.machine_name.clone(),
                project_name: seat.project_name.clone(),
                handle,
                keys: DeviceKeys { signing: machine.signing.clone(), sealing: machine.sealing.clone() },
            })
            .collect(),
        closed,
    };
    if let Some(problem) = room.problem() {
        return Err(format!("{}{}.", problem[..1].to_uppercase(), &problem[1..]));
    }
    let signed = SignedRoom::sign(key, room);
    let mut targets: Vec<Uuid> = signed.room.machines().into_iter().map(|(id, _)| id).collect();
    for (id, _) in previous.iter().flat_map(|held| held.room.machines()) {
        if !targets.contains(&id) {
            targets.push(id);
        }
    }
    let body = serde_json::to_value(&signed).map_err(|e| e.to_string())?;
    let path = format!("/v1/rooms/{}", signed.room.id);
    let (mut taken, mut unreached, mut refused) = (0, Vec::new(), None);
    for machine in targets.iter().filter_map(|id| link.machine(*id)) {
        match link.ask(access, &machine, "PUT", &path, Some(body.clone())).await {
            Ok((status, _)) if status < 400 => taken += 1,
            // A Bridge Service from before rooms has no such request.
            Ok((404, _)) => unreached.push(format!("{} needs its Bridge Service updated for rooms", machine.name)),
            Ok((_, answer)) => refused = Some(format!("{} refused the room: {}", machine.name, answer["error"].as_str().unwrap_or("no reason given"))),
            Err(_) => unreached.push(machine.name.clone()),
        }
    }
    if let Some(refused) = refused {
        return Err(refused);
    }
    if taken == 0 && !targets.is_empty() {
        return Err("None of the room's machines is answering. Try again when one is.".to_string());
    }
    keep_room(dir, &signed);
    Ok(serde_json::json!({ "room": signed, "unreached": unreached }))
}

/// Signs the user's post in a room and hands it to one machine of the room that answers, which
/// hands it on to the others. `to` names the agents it asks, by `machine/project`; a post to nobody is
/// only read. `stop` stops every turn the room started instead.
#[allow(clippy::too_many_arguments)]
pub async fn post(
    link: &Link,
    key: &SigningKey,
    dir: &Path,
    access: &Access,
    room_id: Uuid,
    text: String,
    to: Vec<String>,
    transcribed: bool,
    stop: bool,
) -> Result<Value, String> {
    write(link, key, dir, access, room_id, text, to, transcribed, stop, &[], &[]).await
}

/// Posts as [`post`] does, with up to four pictures and text files. A post is handed on from machine to machine and each
/// checks its signature, so they are on the room's machines before it is posted: on each agent's it asks, or nothing is
/// posted and the error names the machine, and on any other that answers. A machine too old for them would lose the
/// post, so one known to be ends it too. Answers the post's id, in `pictures` the id of each picture given, and in
/// `files` the id and the clean name of each file given.
#[allow(clippy::too_many_arguments)]
pub async fn post_with_files(
    link: &Link,
    key: &SigningKey,
    dir: &Path,
    access: &Access,
    room_id: Uuid,
    text: String,
    to: Vec<String>,
    transcribed: bool,
    pictures: Vec<NewPicture>,
    files: Vec<NewFile>,
) -> Result<Value, String> {
    write(link, key, dir, access, room_id, text, to, transcribed, false, &pictures, &files).await
}

/// What a post is signed with: one for each picture and each file given, in that order.
#[derive(Default)]
struct Going {
    pictures: Vec<String>,
    files: Vec<PostFile>,
}

/// Sends a post's pictures and files to the machines of its room, one after another, and gives what it is signed with.
async fn keep_pictures(link: &Link, access: &Access, signed: &SignedRoom, asked: &[Uuid], machines: &[Uuid], pictures: &[NewPicture], files: &[NewFile]) -> Result<Going, String> {
    if pictures.len() + files.len() > MAX_PICTURES {
        return Err(format!("At most {MAX_PICTURES} pictures and files go with a message."));
    }
    let mut going = Going::default();
    // What each machine is sent, by the last part of its route.
    let mut uploads: Vec<(&'static str, Value)> = Vec::new();
    for picture in pictures {
        let bytes = BASE64.decode(picture.data.as_bytes()).map_err(|_| "That picture could not be read.".to_string())?;
        going.pictures.push(sha256_hex(&bytes));
        uploads.push(("pictures", serde_json::json!({ "media_type": picture.media_type, "data": picture.data })));
    }
    for file in files {
        // Clean before anything is worked out from it: every machine checks that the post's name is.
        let name = file_name(&file.name);
        let bytes = BASE64.decode(file.data.as_bytes()).map_err(|_| format!("{name} could not be read."))?;
        uploads.push(("files", serde_json::json!({ "name": name, "data": file.data })));
        going.files.push(PostFile { sha256: sha256_hex(&file_bytes(&name, &bytes)), name });
    }
    if let Some(unknown) = signed.room.members.iter().find(|member| asked.contains(&member.machine_id) && link.machine(member.machine_id).is_none()) {
        return Err(format!("Pair this App with {} first, in Settings.", unknown.machine_name));
    }
    let machines: Vec<PairedMachine> = machines.iter().filter_map(|id| link.machine(*id)).collect();
    let said = futures_util::future::join_all(machines.iter().map(|machine| link.about_now(access, machine, asked.contains(&machine.id)))).await;
    for (machine, (_, about)) in machines.iter().zip(&said) {
        let Some(about) = about else { continue };
        if let Some((what, _)) = uploads.iter().find(|(what, _)| about[*what] != true) {
            return Err(format!("{} needs a newer Bridge Service for {what}", machine.name));
        }
    }
    for (machine, (answers, _)) in machines.iter().zip(&said) {
        if !answers && asked.contains(&machine.id) {
            return Err(format!("{} is not answering.", machine.name));
        }
    }
    let mut taken = false;
    let mut last = "None of the room's machines is answering.".to_string();
    for (machine, (answers, _)) in machines.iter().zip(&said) {
        if !answers {
            continue;
        }
        match keep_on(link, access, machine, signed, &uploads).await {
            Ok(()) => taken = true,
            Err(why) if asked.contains(&machine.id) => return Err(why),
            // Its agents are told that they are not there, should they read the post.
            Err(why) => last = why,
        }
    }
    if taken {
        Ok(going)
    } else {
        Err(last)
    }
}

/// Sends a post's pictures and files to one machine of its room.
async fn keep_on(link: &Link, access: &Access, machine: &PairedMachine, signed: &SignedRoom, uploads: &[(&'static str, Value)]) -> Result<(), String> {
    let room = format!("/v1/rooms/{}", signed.room.id);
    for (what, body) in uploads {
        let path = format!("{room}/{what}");
        let mut answer = link.ask(access, machine, "POST", &path, Some(body.clone())).await?;
        // One that was off when the room was made may not have heard of it yet.
        if answer.0 == 404 {
            let record = serde_json::to_value(signed).map_err(|e| e.to_string())?;
            link.ask(access, machine, "PUT", &room, Some(record)).await?;
            answer = link.ask(access, machine, "POST", &path, Some(body.clone())).await?;
        }
        if answer.0 >= 400 {
            return Err(answer.1["error"].as_str().map(str::to_string).unwrap_or_else(|| format!("{} could not keep something sent with that post.", machine.name)));
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn write(
    link: &Link,
    key: &SigningKey,
    dir: &Path,
    access: &Access,
    room_id: Uuid,
    text: String,
    to: Vec<String>,
    transcribed: bool,
    stop: bool,
    pictures: &[NewPicture],
    files: &[NewFile],
) -> Result<Value, String> {
    let mut signed = newest_room(link, dir, access, room_id).await.ok_or("No machine that holds this room is answering.")?;
    if signed.room.closed {
        return Err("This room is closed.".to_string());
    }
    if !stop && text.trim().is_empty() {
        return Err("Say something first.".to_string());
    }
    // A room made in another of the user's Apps: this one adds itself, for the machines to know its key.
    if !signed.room.apps.iter().any(|app| app.app_id == access.app_id) {
        let mut room = signed.room.clone();
        for member in &room.members {
            if link.machine(member.machine_id).is_none() {
                return Err(format!("Pair this App with {} first, in Settings.", member.machine_name));
            }
        }
        room.apps.push(own_entry(key, access));
        room.signed_by = access.app_id;
        room.version = Room::next_version(Some(room.version));
        signed = SignedRoom::sign(key, room);
    }
    let to: Vec<MemberId> = to.iter().filter_map(|key| MemberId::parse(key)).filter(|id| signed.room.member(id).is_some()).collect();
    // A machine of an agent it asks first, since it acts on it at once; then any other.
    let mut machines: Vec<Uuid> = Vec::new();
    for id in to.iter().map(|id| id.machine) {
        if !machines.contains(&id) {
            machines.push(id);
        }
    }
    let asked = machines.clone();
    for (id, _) in signed.room.machines() {
        if !machines.contains(&id) {
            machines.push(id);
        }
    }
    let going = if pictures.is_empty() && files.is_empty() { Going::default() } else { keep_pictures(link, access, &signed, &asked, &machines, pictures, files).await? };
    let kind = if stop { PostKind::Stop } else { PostKind::Message };
    let mut post = Post::new(room_id, kind, MemberId::USER, PostSigner::App(access.app_id), text.trim());
    if !stop {
        post.to = to;
        post.chain = vec![MemberId::USER];
        post.transcribed = transcribed;
    }
    // One given twice is in the post once.
    for sha in &going.pictures {
        if !post.pictures.contains(sha) {
            post.pictures.push(sha.clone());
        }
    }
    for file in &going.files {
        if !post.files.contains(file) {
            post.files.push(file.clone());
        }
    }
    let post = SignedPost::sign(key, post);
    let body = serde_json::json!({ "room": signed, "post": post });
    let path = format!("/v1/rooms/{room_id}/posts");
    let mut last = "None of the room's machines is answering.".to_string();
    for machine in machines.iter().filter_map(|id| link.machine(*id)) {
        match link.ask(access, &machine, "POST", &path, Some(body.clone())).await {
            Ok((status, _)) if status < 400 => {
                keep_room(dir, &signed);
                let mut posted = serde_json::json!({ "id": post.post.id });
                if !going.pictures.is_empty() {
                    posted["pictures"] = serde_json::json!(going.pictures.iter().map(|sha| picture_id(sha)).collect::<Vec<Uuid>>());
                }
                if !going.files.is_empty() {
                    posted["files"] = going.files.iter().map(|file| serde_json::json!({ "id": picture_id(&file.sha256), "name": file.name })).collect();
                }
                return Ok(posted);
            }
            Ok((404, _)) => last = format!("{} needs its Bridge Service updated for rooms.", machine.name),
            Ok((_, answer)) => return Err(answer["error"].as_str().unwrap_or("The machine refused that.").to_string()),
            Err(reason) => last = reason,
        }
    }
    Err(last)
}
