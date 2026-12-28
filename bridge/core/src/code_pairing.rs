//! Pairing with the short code an App shows, typed here: in the Bridge Service's window, or with
//! `unimatrix-bridge-server pair D4S1-DFR4`.
//!
//! This machine joins the code's slot on the Task Hub, or, when the App does not use one, waits for
//! the App to come directly, on this computer or network. Either way the two run the exchange in
//! `unimatrix_protocol::pairing`, and this machine trusts the App once it has proved the code.

use super::{accepted, now, Engine};
use anyhow::{anyhow, Result};
use serde::Serialize;
use serde_json::json;
use std::time::{Duration, Instant};
use unimatrix_protocol::{
    pairing::{DeviceKind, DirectPairing, Introduction, Joiner, PairingHear, PairingHeard, PairingSay, ShortCode, Step, CODE_SECS},
    AppIdentity,
};

/// How a code typed here is doing, for the window and the server's `pair` to show.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CodePairing {
    #[default]
    Idle,
    /// Waiting for the App, through the Task Hub or directly.
    Waiting,
    /// The App is trusted now, under this name.
    Paired { app: String },
    Failed { reason: String },
}

/// The code typed last, while it can still pair.
pub(crate) struct Typed {
    code: ShortCode,
    expires: Instant,
    /// The exchange, once the App's first message came. A code joins one App.
    joiner: Option<Joiner>,
    /// Which typed code this is, so the work for an older one stops.
    number: u64,
    /// Whom the owner invites with it, to some projects only. None pairs an App that may do everything.
    invite: Option<super::Invite>,
}

const WRONG_CODE: &str = "That code didn't work. Show a new one in the App and type that.";
const NO_APP: &str = "No App showed that code. Check it, or show a new one in the App.";
const NOT_A_CODE: &str = "That isn't a code from the App. It looks like D4S1-DFR4.";

/// Why the Task Hub would not let this machine join a slot, or that it has no such slot.
enum Joined {
    Heard(PairingHeard),
    NoSuchSlot,
    Refused(String),
}

/// Why the App's first message was not answered.
enum NotJoined {
    /// The App came directly first, and that way carries the exchange.
    Taken,
    Failed(String),
}

impl Engine {
    /// This machine as it introduces itself to an App.
    fn introduction(&self) -> Introduction {
        Introduction { kind: DeviceKind::Machine, id: self.machine_id, name: self.machine_name(), keys: self.keys() }
    }

    /// Starts pairing with the App showing `text`, to do everything here. What becomes of it is in
    /// [`Engine::code_pairing`].
    pub fn pair_with_code(&self, text: &str) -> Result<()> {
        self.pair_with_invite(text, None)
    }

    /// Starts pairing with the App showing `text`: with an invite, as a member of its projects only.
    pub(crate) fn pair_with_invite(&self, text: &str, invite: Option<super::Invite>) -> Result<()> {
        let code = ShortCode::parse(text).ok_or_else(|| anyhow!(NOT_A_CODE))?;
        let number = {
            let mut typed = self.typed.lock().expect("typed lock");
            let number = typed.as_ref().map_or(1, |typed| typed.number + 1);
            *typed = Some(Typed { code: code.clone(), expires: Instant::now() + Duration::from_secs(CODE_SECS as u64), joiner: None, number, invite });
            number
        };
        *self.code_status.lock().expect("code status lock") = CodePairing::Waiting;
        let engine = self.clone();
        tokio::spawn(async move { engine.pair_through_hub(code, number).await });
        Ok(())
    }

    /// How the code typed last is doing.
    pub fn code_pairing(&self) -> CodePairing {
        self.code_status.lock().expect("code status lock").clone()
    }

    /// Ends the work for a typed code, unless a newer one was typed since.
    fn settle_code(&self, number: u64, outcome: CodePairing) {
        let mut typed = self.typed.lock().expect("typed lock");
        if typed.as_ref().is_some_and(|typed| typed.number == number) {
            *typed = None;
            *self.code_status.lock().expect("code status lock") = outcome;
        }
    }

    fn still_typed(&self, number: u64) -> bool {
        self.typed.lock().expect("typed lock").as_ref().is_some_and(|typed| typed.number == number && typed.expires > Instant::now())
    }

    /// Where the Task Hub is and this machine's token there, registering first if it has none.
    async fn hub_session(&self) -> Option<(String, String)> {
        let hub_url = self.store.get_setting("hub_url").ok().flatten().filter(|_| self.uses_task_hub())?;
        match self.store.get_setting("hub_token").ok().flatten() {
            Some(token) => Some((hub_url, token)),
            None => self.register(&hub_url).await.ok().map(|token| (hub_url, token)),
        }
    }

    async fn hub_call<T: Serialize>(&self, hub: &(String, String), path: &str, body: &T) -> Result<reqwest::Response> {
        let (url, token) = hub;
        Ok(self.client.post(format!("{url}{path}")).bearer_auth(token).json(body).send().await?)
    }

    async fn join_slot(&self, hub: &(String, String), slot: &str) -> Result<Joined> {
        let response = self.hub_call(hub, &format!("/v1/pairing/{slot}/join"), &json!({})).await?;
        Ok(match response.status() {
            status if status.is_success() => Joined::Heard(response.json().await?),
            reqwest::StatusCode::NOT_FOUND => Joined::NoSuchSlot,
            _ => Joined::Refused(accepted(response, "the Task Hub refused the code").await.err().map(|error| error.to_string()).unwrap_or_default()),
        })
    }

    /// Joins the code's slot on the Task Hub. Without one, or when the Task Hub has no such slot,
    /// the App may come directly instead, so this waits for it until the code runs out. An App on
    /// this computer or network may come directly while the Task Hub is asked, and then the direct
    /// way carries the exchange and settles it.
    async fn pair_through_hub(&self, code: ShortCode, number: u64) {
        let outcome = match self.hub_session().await {
            Some(hub) => match self.join_slot(&hub, &code.slot()).await {
                Ok(Joined::Heard(heard)) => self.exchange_through_hub(&hub, &code, number, heard).await,
                // Already taken directly, so the slot was not this machine's to join.
                Ok(Joined::Refused(_)) if self.joined_directly(number) => None,
                Ok(Joined::Refused(reason)) => Some(CodePairing::Failed { reason: sentence(&reason) }),
                Ok(Joined::NoSuchSlot) | Err(_) => None,
            },
            None => None,
        };
        if let Some(outcome) = outcome {
            self.settle_code(number, outcome);
            return;
        }
        while self.still_typed(number) {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        // Paired directly meanwhile, or another code typed, and that is settled already.
        self.settle_code(number, CodePairing::Failed { reason: NO_APP.into() });
    }

    /// Whether the App's first message for the code typed as `number` came directly.
    fn joined_directly(&self, number: u64) -> bool {
        self.typed.lock().expect("typed lock").as_ref().is_some_and(|typed| typed.number == number && typed.joiner.is_some())
    }

    /// The exchange through the slot. None when the App came directly first, which settles it.
    async fn exchange_through_hub(&self, hub: &(String, String), code: &ShortCode, number: u64, heard: PairingHeard) -> Option<CodePairing> {
        let slot = code.slot();
        let Some(opening) = heard.messages.first() else { return Some(CodePairing::Failed { reason: WRONG_CODE.into() }) };
        let joining = match self.join_exchange(number, opening) {
            Ok(joining) => joining,
            Err(NotJoined::Taken) => return None,
            Err(NotJoined::Failed(reason)) => return Some(CodePairing::Failed { reason }),
        };
        Some(self.finish_through_hub(hub, &slot, number, joining).await)
    }

    async fn finish_through_hub(&self, hub: &(String, String), slot: &str, number: u64, joining: String) -> CodePairing {
        if let Err(error) = self.hub_call(hub, &format!("/v1/pairing/{slot}"), &PairingSay { message: joining }).await {
            return CodePairing::Failed { reason: format!("The Task Hub cannot be reached: {error}") };
        }
        // The App's answer, once it has checked this machine's proof. It closes the slot instead
        // when the code was wrong.
        let answer = loop {
            if !self.still_typed(number) {
                return CodePairing::Failed { reason: NO_APP.into() };
            }
            let request = PairingHear { after: 1, wait: true };
            let heard: Option<PairingHeard> = match self.hub_call(hub, &format!("/v1/pairing/{slot}/hear"), &request).await {
                Ok(response) if response.status().is_success() => response.json().await.ok(),
                _ => None,
            };
            match heard {
                Some(heard) if !heard.messages.is_empty() => break heard.messages[0].clone(),
                Some(heard) if heard.closed => return CodePairing::Failed { reason: WRONG_CODE.into() },
                Some(_) => {}
                None => tokio::time::sleep(unimatrix_protocol::retry_delay()).await,
            }
        };
        match self.trust_answer(number, &answer) {
            Ok((app, done)) => {
                let _ = self.hub_call(hub, &format!("/v1/pairing/{slot}"), &PairingSay { message: done }).await;
                CodePairing::Paired { app }
            }
            Err(reason) => CodePairing::Failed { reason },
        }
    }

    /// Answers the App's first message for the code typed as `number`, once, whichever way it came
    /// first. Gives the message that proves the code.
    fn join_exchange(&self, number: u64, opening: &str) -> std::result::Result<String, NotJoined> {
        let mut typed = self.typed.lock().expect("typed lock");
        let typed = typed.as_mut().filter(|typed| typed.number == number).ok_or_else(|| NotJoined::Failed(NO_APP.to_string()))?;
        if typed.joiner.is_some() {
            return Err(NotJoined::Taken);
        }
        let (joiner, joining) = Joiner::join(&typed.code, opening, self.introduction()).map_err(|_| NotJoined::Failed(WRONG_CODE.to_string()))?;
        typed.joiner = Some(joiner);
        Ok(joining)
    }

    /// Takes the App's answer: once it holds, the App is trusted. Gives its name and the last
    /// message, which tells the App so.
    fn trust_answer(&self, number: u64, answer: &str) -> std::result::Result<(String, String), String> {
        let (app, done, invite) = {
            let typed = self.typed.lock().expect("typed lock");
            let typed = typed.as_ref().filter(|typed| typed.number == number).ok_or_else(|| NO_APP.to_string())?;
            let joiner = typed.joiner.as_ref().ok_or_else(|| NO_APP.to_string())?;
            let (app, done) = joiner.take_answer(answer).map_err(|_| WRONG_CODE.to_string())?;
            (app, done, typed.invite.clone())
        };
        if app.kind != DeviceKind::App || app.keys.signing.is_empty() || app.keys.sealing.is_empty() {
            return Err("Only an App pairs with a machine.".into());
        }
        let identity = AppIdentity { device_name: app.name.chars().take(80).collect(), account_email: String::new() };
        match &invite {
            // Trusted with the invite's projects alone, in the same step: never with more, not even for a moment.
            Some(invite) => self.trust_member(app.id, &app.keys, &identity, invite).map_err(|error| format!("{error:#}"))?,
            None => self.store.add_trusted_app(app.id, &app.keys, &identity, now()).map_err(|error| error.to_string())?,
        }
        tracing::info!("paired with the App on {} by its code{}", identity.device_name, if invite.is_some() { ", for some projects" } else { "" });
        // The Task Hub hears of it at once, so messages pass, and the window shows it.
        self.poke.notify_one();
        self.changed.notify_one();
        Ok((identity.device_name, done))
    }

    /// The App's message for a code typed here, handed over directly. Answered with this
    /// machine's next message, or refused when no such code was typed.
    pub(crate) fn pair_directly(&self, request: DirectPairing) -> std::result::Result<String, (u16, String)> {
        let number = self
            .typed
            .lock()
            .expect("typed lock")
            .as_ref()
            .filter(|typed| typed.expires > Instant::now() && typed.code.slot() == request.slot)
            .map(|typed| typed.number)
            .ok_or((404, "no such code was typed here".to_string()))?;
        match Step::from_text(&request.message) {
            Some(Step::Open { .. }) => self.join_exchange(number, &request.message).map_err(|refused| match refused {
                NotJoined::Taken => (409, "That code is already being used.".to_string()),
                NotJoined::Failed(reason) => (409, reason),
            }),
            Some(Step::Answer { .. }) => match self.trust_answer(number, &request.message) {
                Ok((app, done)) => {
                    self.settle_code(number, CodePairing::Paired { app });
                    Ok(done)
                }
                Err(reason) => {
                    self.settle_code(number, CodePairing::Failed { reason: reason.clone() });
                    Err((403, reason))
                }
            },
            _ => Err((400, "that pairing message cannot be read".to_string())),
        }
    }
}

/// The Task Hub's words as a sentence the window shows: a capital first, a full stop last.
fn sentence(text: &str) -> String {
    let text = text.trim().trim_start_matches("the Task Hub refused the code: ");
    let mut chars = text.chars();
    let mut shown: String = chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default();
    if !shown.ends_with('.') {
        shown.push('.');
    }
    shown
}
