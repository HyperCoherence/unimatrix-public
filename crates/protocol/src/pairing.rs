//! Pairing with a short code, such as `D4S1-DFR4`: the App shows it, and the user types it on
//! the machine.
//!
//! The code is eight characters of Crockford's base32, which has no look-alikes. The first three
//! name the slot where the two devices meet: on the Task Hub, or on the machine itself when they
//! reach each other directly. The other five are a secret the App made, which no Task Hub ever
//! sees. The whole code is the password of a SPAKE2 exchange (the `spake2` crate, as Magic Wormhole
//! uses), so whoever carries the messages, the Task Hub included, gets one guess at it per code: a
//! wrong one fails its proof, and the App throws that code away.
//!
//! SPAKE2 agrees a key whether or not the passwords matched, so each side proves it holds the same
//! key with an HMAC over who it is, under a domain of its own so a proof cannot be sent back. In
//! order:
//!
//! 1. The opener (the App showing the code): its SPAKE2 message.
//! 2. The joiner (the machine the code was typed on): its SPAKE2 message, who it is, and its proof.
//!    The joiner proves first, so the App judges the one attempt it takes before it sends anything
//!    that depends on the code.
//! 3. The opener: who it is, and its proof.
//! 4. The joiner: a proof that it trusts the opener now.
//!
//! The App enforces what keeps the code to one guess: it takes one joiner's message, right or wrong,
//! and none after the code has run out. A Task Hub limits strangers on top of that, but a Task Hub
//! that has been broken into would not limit itself.

use crate::DeviceKeys;
use data_encoding::BASE64;
use hmac::{Hmac, Mac};
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use spake2::{Ed25519Group, Identity, Password, Spake2};
use thiserror::Error;
use uuid::Uuid;

/// How long a code works, in seconds.
pub const CODE_SECS: i64 = 300;
/// The characters of a code that name its slot. The rest are the secret.
pub const SLOT_CHARS: usize = 3;
const CODE_CHARS: usize = 8;
/// Crockford's base32: no I, L, O or U.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// The most one message of the exchange may hold. A Task Hub refuses a longer one.
pub const MAX_MESSAGE_CHARS: usize = 4096;

const OPENER: &[u8] = b"unimatrix-pairing-opener";
const JOINER: &[u8] = b"unimatrix-pairing-joiner";
const JOIN_PROOF: &[u8] = b"unimatrix-pairing-join-v1\n";
const ANSWER_PROOF: &[u8] = b"unimatrix-pairing-answer-v1\n";
const DONE_PROOF: &[u8] = b"unimatrix-pairing-done-v1\n";

/// A short pairing code. Its secret part never reaches a Task Hub, and is not printed by `{:?}`.
#[derive(Clone, PartialEq, Eq)]
pub struct ShortCode([u8; CODE_CHARS]);

impl ShortCode {
    /// A new code, slot and secret both made here.
    pub fn generate() -> Self {
        let mut rng = rand::rngs::OsRng;
        let mut chars = [0u8; CODE_CHARS];
        for char in &mut chars {
            *char = ALPHABET[rng.gen_range(0..ALPHABET.len())];
        }
        Self(chars)
    }

    /// A code as the user typed it: any case, with or without the dash or spaces, and O, I or L
    /// taken for 0 or 1.
    pub fn parse(text: &str) -> Option<Self> {
        let mut chars = Vec::with_capacity(CODE_CHARS);
        for char in text.chars().filter(|char| *char != '-' && !char.is_whitespace()) {
            chars.push(normalized(char)?);
        }
        chars.try_into().ok().map(Self)
    }

    /// Where the two devices meet. This is all of the code a Task Hub is told.
    pub fn slot(&self) -> String {
        String::from_utf8_lossy(&self.0[..SLOT_CHARS]).into_owned()
    }

    fn password(&self) -> Password {
        Password::new(self.0)
    }
}

impl std::fmt::Display for ShortCode {
    /// Two groups of four, as `D4S1-DFR4`.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = String::from_utf8_lossy(&self.0);
        write!(formatter, "{}-{}", &text[..4], &text[4..])
    }
}

impl std::fmt::Debug for ShortCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "ShortCode({}…)", self.slot())
    }
}

fn normalized(char: char) -> Option<u8> {
    let char = match char.to_ascii_uppercase() {
        'O' => '0',
        'I' | 'L' => '1',
        other => other,
    };
    (char.is_ascii() && ALPHABET.contains(&(char as u8))).then_some(char as u8)
}

/// Whether text can be a code's slot, for a Task Hub checking the address it was given.
pub fn is_slot(text: &str) -> bool {
    text.len() == SLOT_CHARS && text.bytes().all(|byte| ALPHABET.contains(&byte))
}

/// A slot made up here, for meeting a machine directly, where no Task Hub hands them out.
pub fn random_slot() -> String {
    ShortCode::generate().slot()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    App,
    Machine,
}

impl DeviceKind {
    fn as_str(self) -> &'static str {
        match self {
            DeviceKind::App => "app",
            DeviceKind::Machine => "machine",
        }
    }
}

/// Who a device is, as it tells the other when pairing: covered by its proof, so nobody carrying
/// it can change it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Introduction {
    pub kind: DeviceKind,
    pub id: Uuid,
    /// The name the other device shows it under.
    pub name: String,
    pub keys: DeviceKeys,
}

/// One message of the exchange, as text, which the Task Hub carries without reading.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum Step {
    Open { spake: String },
    Join { spake: String, device: Introduction, proof: String },
    Answer { device: Introduction, proof: String },
    Done { proof: String },
}

impl Step {
    pub fn to_text(&self) -> String {
        serde_json::to_string(self).expect("a pairing step serialises")
    }

    pub fn from_text(text: &str) -> Option<Self> {
        serde_json::from_str(text).ok()
    }
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum PairingError {
    #[error("That code didn't match.")]
    WrongCode,
    #[error("That code has run out.")]
    Expired,
    #[error("That code was already used.")]
    Used,
    #[error("The pairing message could not be read.")]
    Unreadable,
}

fn proof(key: &[u8], domain: &[u8], devices: &[&Introduction]) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("hmac accepts any key length");
    mac.update(domain);
    for device in devices {
        mac.update(device.kind.as_str().as_bytes());
        mac.update(device.id.as_bytes());
        // Each field is preceded by its length, so text cannot slide from one into the next.
        for field in [&device.name, &device.keys.signing, &device.keys.sealing] {
            mac.update(&(field.len() as u64).to_le_bytes());
            mac.update(field.as_bytes());
        }
    }
    mac
}

fn prove(key: &[u8], domain: &[u8], devices: &[&Introduction]) -> String {
    hex::encode(proof(key, domain, devices).finalize().into_bytes())
}

fn proven(key: &[u8], domain: &[u8], devices: &[&Introduction], given: &str) -> bool {
    hex::decode(given).is_ok_and(|given| proof(key, domain, devices).verify_slice(&given).is_ok())
}

fn spake_message(text: &str) -> Result<Vec<u8>, PairingError> {
    BASE64.decode(text.as_bytes()).map_err(|_| PairingError::Unreadable)
}

/// The App's side: it shows the code and waits for the device it was typed on.
pub struct Opener {
    code: ShortCode,
    me: Introduction,
    expires_at: i64,
    /// Taken by the first joiner's message, so the code answers no other.
    spake: Option<Spake2<Ed25519Group>>,
    /// The agreed key and the joiner, once its proof held.
    agreed: Option<(Vec<u8>, Introduction)>,
}

impl Opener {
    /// Starts an exchange for `code` as of `now`, in seconds since 1970. Gives its first message.
    pub fn new(code: ShortCode, me: Introduction, now: i64) -> (Self, String) {
        let (spake, message) = Spake2::<Ed25519Group>::start_a(&code.password(), &Identity::new(OPENER), &Identity::new(JOINER));
        let opener = Self { code, me, expires_at: now + CODE_SECS, spake: Some(spake), agreed: None };
        (opener, Step::Open { spake: BASE64.encode(&message) }.to_text())
    }

    pub fn code(&self) -> &ShortCode {
        &self.code
    }

    pub fn expires_at(&self) -> i64 {
        self.expires_at
    }

    /// Whether the code may still take a joiner.
    pub fn open(&self, now: i64) -> bool {
        self.spake.is_some() && now < self.expires_at
    }

    /// The joiner's message, as of `now`. The code takes one: right or wrong, it takes none after.
    /// Gives the answer to send back once the joiner proved it knows the code.
    pub fn take_join(&mut self, text: &str, now: i64) -> Result<String, PairingError> {
        if now >= self.expires_at {
            self.spake = None;
            return Err(PairingError::Expired);
        }
        let spake = self.spake.take().ok_or(PairingError::Used)?;
        let Some(Step::Join { spake: theirs, device, proof }) = Step::from_text(text) else {
            return Err(PairingError::Unreadable);
        };
        let key = spake.finish(&spake_message(&theirs)?).map_err(|_| PairingError::WrongCode)?;
        if !proven(&key, JOIN_PROOF, &[&device], &proof) {
            return Err(PairingError::WrongCode);
        }
        let answer = Step::Answer { device: self.me.clone(), proof: prove(&key, ANSWER_PROOF, &[&self.me, &device]) };
        self.agreed = Some((key, device));
        Ok(answer.to_text())
    }

    /// Who the joiner says it is, once it proved it knows the code.
    pub fn joiner(&self) -> Option<&Introduction> {
        self.agreed.as_ref().map(|(_, joiner)| joiner)
    }

    /// The joiner's last message: it trusts this device now. Gives who the joiner is.
    pub fn take_done(&self, text: &str) -> Result<Introduction, PairingError> {
        let (key, joiner) = self.agreed.as_ref().ok_or(PairingError::Used)?;
        let Some(Step::Done { proof }) = Step::from_text(text) else {
            return Err(PairingError::Unreadable);
        };
        if !proven(key, DONE_PROOF, &[&self.me, joiner], &proof) {
            return Err(PairingError::WrongCode);
        }
        Ok(joiner.clone())
    }
}

/// The side the code was typed on.
pub struct Joiner {
    me: Introduction,
    key: Vec<u8>,
}

impl Joiner {
    /// Answers the opener's first message. Gives the message to send, which proves the code.
    pub fn join(code: &ShortCode, opening: &str, me: Introduction) -> Result<(Self, String), PairingError> {
        let Some(Step::Open { spake: theirs }) = Step::from_text(opening) else {
            return Err(PairingError::Unreadable);
        };
        let (spake, mine) = Spake2::<Ed25519Group>::start_b(&code.password(), &Identity::new(OPENER), &Identity::new(JOINER));
        let key = spake.finish(&spake_message(&theirs)?).map_err(|_| PairingError::Unreadable)?;
        let step = Step::Join { spake: BASE64.encode(&mine), device: me.clone(), proof: prove(&key, JOIN_PROOF, &[&me]) };
        Ok((Self { me, key }, step.to_text()))
    }

    /// The opener's answer. Gives who the opener is, and the last message, which says this side
    /// trusts it: send it once the opener is kept.
    pub fn take_answer(&self, text: &str) -> Result<(Introduction, String), PairingError> {
        let Some(Step::Answer { device, proof }) = Step::from_text(text) else {
            return Err(PairingError::Unreadable);
        };
        if !proven(&self.key, ANSWER_PROOF, &[&device, &self.me], &proof) {
            return Err(PairingError::WrongCode);
        }
        let done = Step::Done { proof: prove(&self.key, DONE_PROOF, &[&device, &self.me]) };
        Ok((device, done.to_text()))
    }
}

// ---------------------------------------------------------------------------
// Carrying the messages
// ---------------------------------------------------------------------------

/// A message for the other side of a slot. Through the Task Hub: `PUT /v1/pairing/{slot}` opens
/// the slot with the opener's first message, `POST /v1/pairing/{slot}` adds one.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PairingSay {
    pub message: String,
}

/// Asks the Task Hub for the other side's messages from number `after` on, waiting for one with
/// `wait`: `POST /v1/pairing/{slot}/hear`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PairingHear {
    #[serde(default)]
    pub after: usize,
    #[serde(default)]
    pub wait: bool,
}

/// The other side's messages, and whether the slot has been closed: used, burned or run out.
/// `POST /v1/pairing/{slot}/join` answers with the opener's, and makes the caller its joiner.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PairingHeard {
    pub messages: Vec<String>,
    #[serde(default)]
    pub closed: bool,
}

/// A message for a machine directly, at [`crate::direct::CODE_PAIR`]: the opener's first message,
/// answered with the joiner's, then the opener's answer, answered with the last.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DirectPairing {
    pub slot: String,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{generate_key, public_key_hex, SealingKey};

    fn device(kind: DeviceKind, name: &str) -> Introduction {
        Introduction {
            kind,
            id: Uuid::new_v4(),
            name: name.into(),
            keys: DeviceKeys { signing: public_key_hex(&generate_key()), sealing: SealingKey::generate().public_hex() },
        }
    }

    #[test]
    fn a_code_reads_back_however_it_is_typed() {
        let code = ShortCode::generate();
        let text = code.to_string();
        assert_eq!(text.len(), 9);
        assert_eq!(&text[4..5], "-");
        assert_eq!(ShortCode::parse(&text), Some(code.clone()));
        assert_eq!(ShortCode::parse(&text.to_lowercase().replace('-', " ")), Some(code.clone()));
        // Look-alikes are taken for what they look like.
        assert_eq!(ShortCode::parse("o4s1-dfr4"), ShortCode::parse("04S1DFR4"));
        assert_eq!(ShortCode::parse("I4SL-DFR4"), ShortCode::parse("14S1-DFR4"));
        for wrong in ["D4S1-DFR", "D4S1-DFR45", "D4S1-DFRU", "D4S1-DFR!", "D4S1-DFRé", ""] {
            assert_eq!(ShortCode::parse(wrong), None, "{wrong}");
        }
        assert_eq!(ShortCode::parse("D4S1-DFR4").unwrap().slot(), "D4S");
        assert!(is_slot("D4S") && !is_slot("D4") && !is_slot("D4U") && !is_slot("d4s"));
        // The secret part is never printed by accident.
        let debug = format!("{code:?}");
        assert!(debug.contains(&code.slot()) && !debug.contains(&text[4..]), "{debug}");
    }

    /// Both sides agree, learn who the other is, and the joiner's last word holds.
    #[test]
    fn the_right_code_pairs_both_ways() {
        let code = ShortCode::generate();
        let (app, machine) = (device(DeviceKind::App, "Pixel 9"), device(DeviceKind::Machine, "DESK"));
        let (mut opener, opening) = Opener::new(code.clone(), app.clone(), 1000);
        let typed = ShortCode::parse(&code.to_string().to_lowercase()).unwrap();
        let (joiner, join) = Joiner::join(&typed, &opening, machine.clone()).unwrap();
        let answer = opener.take_join(&join, 1001).unwrap();
        let (opened_by, done) = joiner.take_answer(&answer).unwrap();
        assert_eq!(opened_by, app);
        assert_eq!(opener.take_done(&done).unwrap(), machine);
    }

    /// A wrong code fails at the App, which then takes no other attempt, not even the right one.
    #[test]
    fn a_wrong_code_fails_and_burns_the_code() {
        let code = ShortCode::generate();
        let (mut opener, opening) = Opener::new(code.clone(), device(DeviceKind::App, "Pixel 9"), 1000);
        let guess = ShortCode::generate();
        let (_, join) = Joiner::join(&guess, &opening, device(DeviceKind::Machine, "HUB")).unwrap();
        assert_eq!(opener.take_join(&join, 1001), Err(PairingError::WrongCode));
        assert!(!opener.open(1001));
        let (_, right) = Joiner::join(&code, &opening, device(DeviceKind::Machine, "DESK")).unwrap();
        assert_eq!(opener.take_join(&right, 1002), Err(PairingError::Used));
    }

    /// Something unreadable counts as the one attempt too.
    #[test]
    fn a_used_code_takes_no_second_joiner() {
        let code = ShortCode::generate();
        let (mut opener, opening) = Opener::new(code.clone(), device(DeviceKind::App, "Pixel 9"), 1000);
        assert_eq!(opener.take_join("noise", 1001), Err(PairingError::Unreadable));
        let (_, join) = Joiner::join(&code, &opening, device(DeviceKind::Machine, "DESK")).unwrap();
        assert_eq!(opener.take_join(&join, 1002), Err(PairingError::Used));

        // And after a good pairing, too.
        let (mut opener, opening) = Opener::new(code.clone(), device(DeviceKind::App, "Pixel 9"), 1000);
        let (_, join) = Joiner::join(&code, &opening, device(DeviceKind::Machine, "DESK")).unwrap();
        opener.take_join(&join, 1001).unwrap();
        let (_, again) = Joiner::join(&code, &opening, device(DeviceKind::Machine, "OTHER")).unwrap();
        assert_eq!(opener.take_join(&again, 1002), Err(PairingError::Used));
    }

    #[test]
    fn a_code_runs_out_after_five_minutes() {
        let code = ShortCode::generate();
        let (mut opener, opening) = Opener::new(code.clone(), device(DeviceKind::App, "Pixel 9"), 1000);
        assert!(opener.open(1000 + CODE_SECS - 1));
        let (_, join) = Joiner::join(&code, &opening, device(DeviceKind::Machine, "DESK")).unwrap();
        assert_eq!(opener.take_join(&join, 1000 + CODE_SECS), Err(PairingError::Expired));
        assert!(!opener.open(1000));
    }

    /// Whoever carries the messages cannot swap the keys either side sends.
    #[test]
    fn keys_changed_on_the_way_fail_the_proof() {
        let code = ShortCode::generate();
        let (app, machine) = (device(DeviceKind::App, "Pixel 9"), device(DeviceKind::Machine, "DESK"));
        let (mut opener, opening) = Opener::new(code.clone(), app.clone(), 1000);
        let (joiner, join) = Joiner::join(&code, &opening, machine.clone()).unwrap();
        let Some(Step::Join { spake, mut device, proof }) = Step::from_text(&join) else { panic!() };
        device.keys.sealing = SealingKey::generate().public_hex();
        let swapped = Step::Join { spake, device, proof }.to_text();
        assert_eq!(opener.take_join(&swapped, 1001), Err(PairingError::WrongCode));

        let (mut opener, opening) = Opener::new(code.clone(), app, 1000);
        let (joiner2, join) = Joiner::join(&code, &opening, machine).unwrap();
        let answer = opener.take_join(&join, 1001).unwrap();
        let Some(Step::Answer { mut device, proof }) = Step::from_text(&answer) else { panic!() };
        device.name = "ROGUE".into();
        assert_eq!(joiner2.take_answer(&Step::Answer { device, proof }.to_text()).unwrap_err(), PairingError::WrongCode);
        // An answer meant for one exchange does not fit another.
        assert_eq!(joiner.take_answer(&answer).unwrap_err(), PairingError::WrongCode);
    }

    /// A proof sent one way cannot be sent back as the other side's.
    #[test]
    fn a_proof_cannot_be_reflected() {
        let code = ShortCode::generate();
        let app = device(DeviceKind::App, "Pixel 9");
        let (mut opener, opening) = Opener::new(code.clone(), app.clone(), 1000);
        let (_, join) = Joiner::join(&code, &opening, device(DeviceKind::Machine, "DESK")).unwrap();
        let answer = opener.take_join(&join, 1001).unwrap();
        let Some(Step::Answer { proof, .. }) = Step::from_text(&answer) else { panic!() };
        assert_eq!(opener.take_done(&Step::Done { proof }.to_text()), Err(PairingError::WrongCode));
    }
}
