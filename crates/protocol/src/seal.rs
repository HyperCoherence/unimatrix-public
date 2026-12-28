//! Sealed messages: what an App and a Bridge Service send each other through
//! the Task Hub.
//!
//! A message is signed by its sender and encrypted for its receiver, so the Task
//! Hub that carries it can neither read it nor change it, and cannot pass it to
//! a different device or send it a second time.
//!
//! The encryption is HPKE (RFC 9180) with X25519, HKDF-SHA256 and
//! ChaCha20-Poly1305. The signature is Ed25519, made with the same key that
//! signs instructions.

use data_encoding::BASE64;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use hpke::{
    aead::ChaCha20Poly1305, kdf::HkdfSha256, kem::X25519HkdfSha256, Deserializable, Kem as KemTrait, OpModeR,
    OpModeS, Serializable,
};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicI64, Ordering};
use thiserror::Error;
use uuid::Uuid;

type Kem = X25519HkdfSha256;

const SEAL_INFO: &[u8] = b"unimatrix-seal-v1";
const SIGNED_DOMAIN: &[u8] = b"unimatrix-sealed-message-v1\n";
const SIGNATURE_BYTES: usize = 64;
const COUNTER_BYTES: usize = 8;

/// The private half of the key a device receives sealed messages with. It never
/// leaves the device.
#[derive(Clone)]
pub struct SealingKey(<Kem as KemTrait>::PrivateKey);

impl SealingKey {
    pub fn generate() -> Self {
        Self(Kem::gen_keypair().0)
    }

    pub fn to_hex(&self) -> String {
        hex::encode(self.0.to_bytes())
    }

    pub fn from_hex(text: &str) -> Option<Self> {
        let bytes = hex::decode(text).ok()?;
        <Kem as KemTrait>::PrivateKey::from_bytes(&bytes).ok().map(Self)
    }

    /// The half that is given to the other side when pairing.
    pub fn public_hex(&self) -> String {
        hex::encode(Kem::sk_to_pk(&self.0).to_bytes())
    }
}

/// A sealed message as the Task Hub sees it: who it is from, who it is for, and
/// bytes it cannot read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sealed {
    pub from: Uuid,
    pub to: Uuid,
    /// The one-time key the receiver needs to open the message.
    pub key: String,
    pub content: String,
    /// Asks the Task Hub to hand the message to the receiving phone's push service
    /// instead of keeping it. It tells the Task Hub only that something needs the
    /// user, never what. It is not sealed, so the Task Hub could drop it, as it
    /// could drop any message.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub alert: bool,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SealError {
    #[error("the receiver's key is not valid")]
    BadReceiverKey,
    #[error("the message is for a different device")]
    WrongReceiver,
    #[error("the message cannot be opened")]
    CannotOpen,
    #[error("the message was not signed by its sender")]
    BadSignature,
}

/// What a sealed message held, once opened and checked.
#[derive(Debug, PartialEq, Eq)]
pub struct Opened {
    /// Goes up with every message from this sender. The receiver drops anything
    /// that is not newer than the last one it accepted.
    pub counter: i64,
    pub body: Vec<u8>,
}

fn header(from: Uuid, to: Uuid) -> Vec<u8> {
    let mut bytes = from.as_bytes().to_vec();
    bytes.extend(to.as_bytes());
    bytes
}

fn signed_bytes(from: Uuid, to: Uuid, counter: i64, body: &[u8]) -> Vec<u8> {
    let mut bytes = SIGNED_DOMAIN.to_vec();
    bytes.extend(header(from, to));
    bytes.extend(counter.to_be_bytes());
    bytes.extend(body);
    bytes
}

/// Seals `body` from one device for another.
pub fn seal(
    from: Uuid,
    signer: &SigningKey,
    to: Uuid,
    receiver_public_hex: &str,
    counter: i64,
    body: &[u8],
) -> Result<Sealed, SealError> {
    let receiver = hex::decode(receiver_public_hex)
        .ok()
        .and_then(|bytes| <Kem as KemTrait>::PublicKey::from_bytes(&bytes).ok())
        .ok_or(SealError::BadReceiverKey)?;
    let signature = signer.sign(&signed_bytes(from, to, counter, body));
    let mut plain = signature.to_bytes().to_vec();
    plain.extend(counter.to_be_bytes());
    plain.extend(body);
    // The header travels in the clear so the Task Hub can route the message.
    // Binding it here means a message moved to another header will not open.
    let (key, content) = hpke::single_shot_seal::<ChaCha20Poly1305, HkdfSha256, Kem>(
        &OpModeS::Base,
        &receiver,
        SEAL_INFO,
        &plain,
        &header(from, to),
    )
    .map_err(|_| SealError::BadReceiverKey)?;
    Ok(Sealed { from, to, key: BASE64.encode(&key.to_bytes()), content: BASE64.encode(&content), alert: false })
}

/// Opens a message addressed to `me` and checks that `sender_public_hex`, the
/// signing key this device holds for the sender, signed it.
pub fn open(sealed: &Sealed, me: Uuid, my_key: &SealingKey, sender_public_hex: &str) -> Result<Opened, SealError> {
    unseal(sealed, me, my_key)?.check(sender_public_hex)
}

/// A message decrypted, whose sender has not been checked yet. Nothing in it may be acted on
/// before [`Unsealed::check`]: it only lets a machine read the room record that a post from
/// another machine carries, which names the key that sender's signature is checked with.
#[derive(Debug)]
pub struct Unsealed {
    pub from: Uuid,
    to: Uuid,
    pub counter: i64,
    pub body: Vec<u8>,
    signature: [u8; SIGNATURE_BYTES],
}

impl Unsealed {
    /// Checks that `sender_public_hex` signed the message.
    pub fn check(self, sender_public_hex: &str) -> Result<Opened, SealError> {
        let sender: [u8; 32] = hex::decode(sender_public_hex)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or(SealError::BadSignature)?;
        let sender = VerifyingKey::from_bytes(&sender).map_err(|_| SealError::BadSignature)?;
        sender
            .verify(&signed_bytes(self.from, self.to, self.counter, &self.body), &Signature::from_bytes(&self.signature))
            .map_err(|_| SealError::BadSignature)?;
        Ok(Opened { counter: self.counter, body: self.body })
    }
}

/// Decrypts a message addressed to `me`, without checking who signed it.
pub fn unseal(sealed: &Sealed, me: Uuid, my_key: &SealingKey) -> Result<Unsealed, SealError> {
    if sealed.to != me {
        return Err(SealError::WrongReceiver);
    }
    let key = BASE64
        .decode(sealed.key.as_bytes())
        .ok()
        .and_then(|bytes| <Kem as KemTrait>::EncappedKey::from_bytes(&bytes).ok())
        .ok_or(SealError::CannotOpen)?;
    let content = BASE64.decode(sealed.content.as_bytes()).map_err(|_| SealError::CannotOpen)?;
    let plain = hpke::single_shot_open::<ChaCha20Poly1305, HkdfSha256, Kem>(
        &OpModeR::Base,
        &my_key.0,
        &key,
        SEAL_INFO,
        &content,
        &header(sealed.from, sealed.to),
    )
    .map_err(|_| SealError::CannotOpen)?;
    if plain.len() < SIGNATURE_BYTES + COUNTER_BYTES {
        return Err(SealError::CannotOpen);
    }
    let (signature, rest) = plain.split_at(SIGNATURE_BYTES);
    let (counter, body) = rest.split_at(COUNTER_BYTES);
    let counter = i64::from_be_bytes(counter.try_into().expect("eight bytes"));
    Ok(Unsealed {
        from: sealed.from,
        to: sealed.to,
        counter,
        body: body.to_vec(),
        signature: signature.try_into().expect("sixty-four bytes"),
    })
}

/// Numbers a device's outgoing messages. The numbers follow the clock, so they
/// keep going up across restarts without being stored.
#[derive(Default)]
pub struct Counter(AtomicI64);

impl Counter {
    pub fn next(&self) -> i64 {
        let clock = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as i64)
            .unwrap_or(0);
        let mut last = self.0.load(Ordering::SeqCst);
        loop {
            let next = clock.max(last + 1);
            match self.0.compare_exchange(last, next, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => return next,
                Err(seen) => last = seen,
            }
        }
    }
}

/// What travels inside a sealed message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Envelope {
    /// An App asks a machine for something, or to change something. `since` is
    /// the machine's revision the App already has an answer for: if nothing has
    /// changed, the machine says so instead of sending it all again.
    Request {
        id: Uuid,
        method: String,
        path: String,
        #[serde(default)]
        body: Option<serde_json::Value>,
        #[serde(default)]
        since: Option<i64>,
        /// The App's version, which the machine shows beside the App. An App
        /// from before this was added sends none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        app_version: Option<String>,
    },
    /// What a machine's agents are doing, whole, never a difference.
    Activity {
        #[serde(default)]
        lease: Uuid,
        #[serde(default = "whole")]
        complete: bool,
        /// The request it answers. None for unsolicited snapshots.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<Uuid>,
        generation: i64,
        seq: i64,
        items: Vec<serde_json::Value>,
    },
    /// A machine's answer. `unchanged` means the App's earlier answer still holds.
    Response {
        id: Uuid,
        status: u16,
        #[serde(default)]
        body: serde_json::Value,
        revision: i64,
        #[serde(default)]
        unchanged: bool,
    },
    /// A machine tells a paired App that something on it has changed.
    Changed { revision: i64 },
    /// A machine tells a paired phone that a Card needs the user. It travels
    /// through the phone vendor's push service, so it is kept short.
    Alert(Alert),
    /// One machine hands another a room's record, and a post in it unless the record is all that is
    /// new. The record says who may sign what, so a machine that missed it can check the post.
    Post {
        room: crate::rooms::SignedRoom,
        #[serde(default)]
        post: Option<crate::rooms::SignedPost>,
    },
    /// The receiving machine has kept what `item` names: a post's id, or a record as `room@version`.
    /// The sender stops trying to hand it over.
    PostReceived { room: Uuid, item: String },
}

/// The two forms of an [`Envelope`] that machines send each other, read before their sender is checked
/// (see [`Unsealed`]). Anyone can seal a message for a machine, so no other form is read here, and
/// neither of these holds free-form JSON.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MachineEnvelope {
    /// See [`Envelope::Post`].
    Post {
        room: crate::rooms::SignedRoom,
        #[serde(default)]
        post: Option<crate::rooms::SignedPost>,
    },
    /// See [`Envelope::PostReceived`].
    PostReceived { room: Uuid, item: String },
}

impl MachineEnvelope {
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        serde_json::from_slice(bytes).ok()
    }
}

/// What a phone shows when a Card needs its user. The App words it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alert {
    pub card_id: Uuid,
    pub title: String,
    pub project: String,
    pub stage: String,
    #[serde(default)]
    pub outcome: Option<String>,
    /// The start of what the Project Agent last wrote or asks, or why the work failed.
    #[serde(default)]
    pub text: String,
    /// What the agent waits on in the middle of its turn: `question`, `plan`, `permission`, or
    /// `secret` for a secret it asks to use. `used_secret` tells of a secret used, which waits on nothing.
    /// `done` and `unfinished` say how the board work its turn carried out ended; an older App reads
    /// them as the user's turn. `waits` says work waits on a project's Director, which stopped acting on
    /// it, and is told once; an App that doesn't know it reads it as the user's turn and opens the card.
    #[serde(default)]
    pub asking: Option<String>,
    /// For an answer reaching the user in a room: the room, which a tap opens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_id: Option<Uuid>,
}

impl Alert {
    /// Push services carry a few kilobytes at most, and the sealed copy is larger
    /// than the text, so every field is cut short.
    pub fn shortened(mut self) -> Self {
        self.title = cut(&self.title, 120);
        self.project = cut(&self.project, 60);
        self.text = cut(&self.text, 280);
        self
    }
}

/// The text up to `limit` characters, ending in an ellipsis when it was longer.
pub fn cut(text: &str, limit: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let kept: String = text.chars().take(limit.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

impl Envelope {
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("an envelope serialises")
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        serde_json::from_slice(bytes).ok()
    }
}

// ---------------------------------------------------------------------------
// The relay, as a device talks to the Task Hub
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RelaySend {
    pub message: Sealed,
}

fn whole() -> bool { true }

pub const EPHEMERAL_CAPABILITY: &str = "ephemeral";
pub const MAX_EPHEMERAL_BYTES: usize = 16 * 1024;
pub const MAX_EPHEMERAL_PLAIN: usize = 12_000;

#[derive(Debug, Serialize, Deserialize)]
pub struct EphemeralSent {
    pub kept: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RelayReceive {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ephemeral: bool,
    /// The device asking. An App names itself, a machine is known by its token.
    #[serde(default)]
    pub device: Option<Uuid>,
    /// Messages from an earlier answer that have arrived and can be forgotten.
    #[serde(default)]
    pub received: Vec<i64>,
    /// Hold the call open until something is waiting.
    #[serde(default)]
    pub wait: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RelayItem {
    pub id: i64,
    pub message: Sealed,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RelayBatch {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ephemeral: Vec<Sealed>,
    pub messages: Vec<RelayItem>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{generate_key, public_key_hex};

    struct Device {
        id: Uuid,
        signing: SigningKey,
        sealing: SealingKey,
    }

    fn device() -> Device {
        Device { id: Uuid::new_v4(), signing: generate_key(), sealing: SealingKey::generate() }
    }

    fn sealed(from: &Device, to: &Device, body: &[u8]) -> Sealed {
        seal(from.id, &from.signing, to.id, &to.sealing.public_hex(), 7, body).unwrap()
    }

    #[test]
    fn optional_relay_extensions_and_wire_budget() {
        let batch: RelayBatch = serde_json::from_str(r#"{"messages":[]}"#).unwrap();
        let poll: crate::PollResponse = serde_json::from_str(r#"{"pairing_claims":[]}"#).unwrap();
        assert!(serde_json::to_value(batch).unwrap().get("ephemeral").is_none());
        assert!(serde_json::to_value(poll).unwrap().get("capabilities").is_none());
        assert!(serde_json::to_value(RelayReceive::default()).unwrap().get("ephemeral").is_none());
        let build = |n| Envelope::Activity { lease: Uuid::nil(), complete: true, id: None, generation: 1, seq: 1,
            items: vec![serde_json::Value::String("x".repeat(n))] }.to_bytes();
        let body = build(MAX_EPHEMERAL_PLAIN - build(0).len());
        assert_eq!(body.len(), MAX_EPHEMERAL_PLAIN);
        let message = sealed(&device(), &device(), &body);
        assert!(message.key.len() + message.content.len() <= MAX_EPHEMERAL_BYTES);
    }

    #[test]
    fn a_sealed_message_opens_for_its_receiver_only() {
        let (app, machine, other) = (device(), device(), device());
        let message = sealed(&app, &machine, b"the brief");
        let opened = open(&message, machine.id, &machine.sealing, &public_key_hex(&app.signing)).unwrap();
        assert_eq!(opened, Opened { counter: 7, body: b"the brief".to_vec() });

        assert_eq!(open(&message, other.id, &other.sealing, &public_key_hex(&app.signing)), Err(SealError::WrongReceiver));
        // Another device cannot open it even when it is readdressed.
        let redirected = Sealed { to: other.id, ..message.clone() };
        assert_eq!(open(&redirected, other.id, &other.sealing, &public_key_hex(&app.signing)), Err(SealError::CannotOpen));
    }

    #[test]
    fn what_the_task_hub_carries_does_not_contain_the_text() {
        let (app, machine) = (device(), device());
        let message = sealed(&app, &machine, b"delete the production database");
        let carried = serde_json::to_string(&message).unwrap();
        assert!(!carried.contains("production"));
        let bytes = BASE64.decode(message.content.as_bytes()).unwrap();
        assert!(!bytes.windows(10).any(|window| window == b"production"));
    }

    #[test]
    fn a_message_changed_on_the_way_does_not_open() {
        let (app, machine) = (device(), device());
        let message = sealed(&app, &machine, b"the brief");
        let mut bytes = BASE64.decode(message.content.as_bytes()).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        let changed = Sealed { content: BASE64.encode(&bytes), ..message };
        assert_eq!(open(&changed, machine.id, &machine.sealing, &public_key_hex(&app.signing)), Err(SealError::CannotOpen));
    }

    #[test]
    fn a_message_claiming_another_sender_is_refused() {
        let (app, machine, stranger) = (device(), device(), device());
        // A stranger knows the machine's public key and encrypts to it, but cannot sign as the App.
        let forged = seal(app.id, &stranger.signing, machine.id, &machine.sealing.public_hex(), 7, b"run this").unwrap();
        assert_eq!(open(&forged, machine.id, &machine.sealing, &public_key_hex(&app.signing)), Err(SealError::BadSignature));
        // Nor can it relabel its own message as coming from the App.
        let own = sealed(&stranger, &machine, b"run this");
        let relabelled = Sealed { from: app.id, ..own };
        assert_eq!(open(&relabelled, machine.id, &machine.sealing, &public_key_hex(&app.signing)), Err(SealError::CannotOpen));
    }

    /// A machine that has never seen a room opens a post from another machine in it: it decrypts
    /// first, checks the App's signature on the record the post carries, and only then checks the
    /// sender against the key that record holds for it.
    #[test]
    fn a_post_opens_with_the_record_that_arrives_with_it() {
        use crate::rooms::{MemberId, Post, PostKind, PostSigner, Room, RoomApp, RoomMember, SignedPost, SignedRoom};
        use crate::DeviceKeys;
        let (app, desk, server, stranger) = (device(), device(), device(), device());
        let keys = |device: &Device| DeviceKeys { signing: public_key_hex(&device.signing), sealing: device.sealing.public_hex() };
        let member = |device: &Device, name: &str| RoomMember {
            machine_id: device.id,
            project_id: Uuid::new_v4(),
            machine_name: name.into(),
            project_name: name.into(),
            handle: name.into(),
            keys: keys(device),
        };
        let room = Room {
            id: Uuid::new_v4(),
            version: 1,
            name: "Launch".into(),
            owner: "Robin".into(),
            signed_by: app.id,
            apps: vec![RoomApp { app_id: app.id, signing: public_key_hex(&app.signing) }],
            members: vec![member(&desk, "Storefront"), member(&server, "DevOps")],
            closed: false,
        };
        let signed_room = SignedRoom::sign(&app.signing, room.clone());
        let mut ask = Post::new(room.id, PostKind::Ask, room.members[0].id(), PostSigner::Machine(desk.id), "Is it up?");
        ask.to = vec![room.members[1].id()];
        ask.chain = vec![MemberId::USER, room.members[0].id()];
        let envelope = Envelope::Post { room: signed_room.clone(), post: Some(SignedPost::sign(&desk.signing, ask)) };
        let message = seal(desk.id, &desk.signing, server.id, &server.sealing.public_hex(), 9, &envelope.to_bytes()).unwrap();

        let unsealed = unseal(&message, server.id, &server.sealing).unwrap();
        let Some(Envelope::Post { room: carried, post: Some(post) }) = Envelope::from_bytes(&unsealed.body) else { panic!("not a post") };
        assert_eq!(carried.verify(&public_key_hex(&app.signing)), Ok(()));
        let sender = carried.room.machine_keys(unsealed.from).unwrap().signing.clone();
        assert_eq!(post.verify_in(&carried.room), Ok(()));
        assert_eq!(unsealed.check(&sender).unwrap().counter, 9);

        // A machine outside the room seals the same envelope: it decrypts, but the record has no key for it.
        let outsider = seal(stranger.id, &stranger.signing, server.id, &server.sealing.public_hex(), 9, &envelope.to_bytes()).unwrap();
        let unsealed = unseal(&outsider, server.id, &server.sealing).unwrap();
        assert!(signed_room.room.machine_keys(unsealed.from).is_none());
        // And one in the room cannot pass off another's message as its own.
        let posing = seal(desk.id, &stranger.signing, server.id, &server.sealing.public_hex(), 9, &envelope.to_bytes()).unwrap();
        assert_eq!(unseal(&posing, server.id, &server.sealing).unwrap().check(&sender), Err(SealError::BadSignature));
    }

    #[test]
    fn a_sealing_key_reads_back_from_its_text() {
        let key = SealingKey::generate();
        let again = SealingKey::from_hex(&key.to_hex()).unwrap();
        assert_eq!(again.public_hex(), key.public_hex());
        assert!(SealingKey::from_hex("not a key").is_none());
    }

    #[test]
    fn message_numbers_only_go_up() {
        let counter = Counter::default();
        let numbers: Vec<i64> = (0..1000).map(|_| counter.next()).collect();
        assert!(numbers.windows(2).all(|pair| pair[1] > pair[0]));
    }

    #[test]
    fn an_envelope_reads_back() {
        let request = Envelope::Request { id: Uuid::new_v4(), method: "GET".into(), path: "/v1/cards".into(), body: None, since: Some(4), app_version: Some("0.2.0 (1a2b3c4)".into()) };
        assert_eq!(Envelope::from_bytes(&request.to_bytes()), Some(request));
        for id in [Some(Uuid::new_v4()), None] {
            let activity = Envelope::Activity { lease: Uuid::nil(), complete: true, id, generation: 123, seq: 4, items: vec![serde_json::json!({"working": true})] };
            assert_eq!(Envelope::from_bytes(&activity.to_bytes()), Some(activity));
        }
        assert_eq!(Envelope::from_bytes(b"{\"kind\":\"unknown\"}"), None);
    }

    #[test]
    fn a_sealed_alert_fits_in_a_push_message() {
        let (machine, app) = (device(), device());
        let long = "word ".repeat(2_000);
        let alert = Alert {
            card_id: Uuid::new_v4(),
            title: long.clone(),
            project: long.clone(),
            stage: "your_turn".into(),
            outcome: None,
            text: long,
            asking: Some("plan".into()),
            room_id: None,
        }
        .shortened();
        assert!(alert.text.ends_with('…') && alert.text.chars().count() <= 280);
        let mut message = sealed(&machine, &app, &Envelope::Alert(alert.clone()).to_bytes());
        message.alert = true;
        // Firebase takes 4 KB of data, and the Task Hub's wrapping needs some of it.
        assert!(serde_json::to_string(&message).unwrap().len() < 3_000);
        let opened = open(&message, app.id, &app.sealing, &public_key_hex(&machine.signing)).unwrap();
        assert_eq!(Envelope::from_bytes(&opened.body), Some(Envelope::Alert(alert)));
    }

    #[test]
    fn the_alert_flag_is_left_out_unless_it_is_set() {
        let (machine, app) = (device(), device());
        let message = sealed(&machine, &app, b"note");
        assert!(!serde_json::to_string(&message).unwrap().contains("alert"));
        let wire = r#"{"from":"00000000-0000-0000-0000-000000000000","to":"00000000-0000-0000-0000-000000000000","key":"","content":""}"#;
        assert!(!serde_json::from_str::<Sealed>(wire).unwrap().alert);
    }

    #[test]
    fn text_is_cut_on_a_character_boundary() {
        assert_eq!(cut("  short  ", 10), "short");
        assert_eq!(cut("ééééé", 3), "éé…");
    }
}
