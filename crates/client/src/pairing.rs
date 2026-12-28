//! Pairing with the short code a client shows, such as `D4S1-DFR4`, which the user types on
//! the machine: in its Bridge Service's window, or with `unimatrix-bridge-server pair`.
//!
//! The code's slot is opened on the Task Hub, and the same first message is offered directly to the
//! machines on this computer or network, in case the machine does not use the Task Hub. Whichever
//! answers first runs the exchange in `unimatrix_protocol::pairing`.

use crate::{link, now, ClientCore, CommandResult};
use serde::Serialize;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use unimatrix_protocol::{
    device_name,
    pairing::{DeviceKind, Introduction, Opener, PairingHear, PairingHeard, PairingSay, ShortCode},
};

/// How often the machines on this computer and network are offered the code's first message.
const OFFER_EVERY: Duration = Duration::from_millis(1500);
const WRONG_CODE: &str = "That code didn't match. Type this one instead.";

/// The code on screen and how pairing with it goes, as the UI polls it.
#[derive(Clone, Debug, Serialize)]
pub struct CodeView {
    pub code: String,
    pub expires_in: i64,
    /// `waiting`, `paired`, `failed` or `expired`.
    pub state: &'static str,
    /// The machine it paired with.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// Why it did not pair, or, while it waits, why it waits without the Task Hub.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The code shown last.
pub struct Shown {
    number: u64,
    code: ShortCode,
    expires_at: i64,
    state: &'static str,
    machine: Option<String>,
    error: Option<String>,
}

impl Shown {
    pub(crate) fn view(&self) -> CodeView {
        let expired = self.state == "waiting" && now() >= self.expires_at;
        CodeView {
            code: self.code.to_string(),
            expires_in: (self.expires_at - now()).max(0),
            state: if expired { "expired" } else { self.state },
            machine: self.machine.clone(),
            error: self.error.clone(),
        }
    }
}

/// Why a code could not be opened on the Task Hub.
enum Opened {
    Yes,
    /// Another device holds that slot now, so another code is made.
    Taken,
    /// The Task Hub cannot be reached or refused; the code still works directly.
    No(Option<String>),
}

/// Shows a new code in place of any before it, and starts waiting for the machine it is typed on.
pub async fn show_code(core: Arc<ClientCore>) -> CommandResult<CodeView> {
    let (hub, problem) = match core.hub().await {
        Ok(hub) => (hub, None),
        Err(reason) => (None, Some(reason)),
    };
    for _ in 0..5 {
        let code = ShortCode::generate();
        let me = Introduction { kind: DeviceKind::App, id: core.app_id()?, name: device_name(), keys: core.link.keys() };
        let (opener, opening) = Opener::new(code.clone(), me, now());
        let opened = match &hub {
            Some(hub) => open_slot(&core, hub, &code.slot(), &opening).await,
            None => Opened::No(None),
        };
        if matches!(opened, Opened::Taken) {
            continue;
        }
        let error = match &opened {
            Opened::No(Some(reason)) if problem.is_none() => Some(reason.clone()),
            _ => problem.clone(),
        };
        let number = {
            let mut shown = core.code.lock().expect("code lock");
            let number = shown.as_ref().map_or(1, |shown| shown.number + 1);
            *shown = Some(Shown {
                number,
                code: code.clone(),
                expires_at: opener.expires_at(),
                state: "waiting",
                machine: None,
                error,
            });
            number
        };
        let hub = hub.clone().filter(|_| matches!(opened, Opened::Yes));
        let view = core.code.lock().expect("code lock").as_ref().map(Shown::view).expect("just shown");
        tokio::spawn(wait_for_machine(core, number, opener, opening, hub));
        return Ok(view);
    }
    Err("The Task Hub is busy. Try again in a moment.".to_string())
}

/// The code on screen and how pairing with it goes. None before one is shown.
pub fn code_state(core: &ClientCore) -> Option<CodeView> {
    core.code.lock().expect("code lock").as_ref().map(Shown::view)
}

async fn open_slot(core: &ClientCore, hub: &link::Hub, slot: &str, opening: &str) -> Opened {
    let body = serde_json::to_value(PairingSay { message: opening.to_string() }).expect("a message serialises");
    match core.call_at(&hub.url, Some(&hub.token), "PUT", &format!("/v1/pairing/{slot}"), Some(body)).await {
        Ok(_) => Opened::Yes,
        Err(reason) if reason.contains("taken") => Opened::Taken,
        Err(reason) => Opened::No(Some(reason)),
    }
}

fn settle(core: &ClientCore, number: u64, state: &'static str, machine: Option<String>, error: Option<String>) {
    let mut shown = core.code.lock().expect("code lock");
    if let Some(shown) = shown.as_mut().filter(|shown| shown.number == number) {
        (shown.state, shown.machine, shown.error) = (state, machine, error);
    }
}

fn still_shown(core: &ClientCore, number: u64) -> bool {
    core.code.lock().expect("code lock").as_ref().is_some_and(|shown| shown.number == number && shown.state == "waiting")
}

enum Way {
    Hub(link::Hub),
    Direct(String),
}

async fn wait_for_machine(core: Arc<ClientCore>, number: u64, mut opener: Opener, opening: String, hub: Option<link::Hub>) {
    let slot = opener.code().slot();
    let close = |hub: Option<link::Hub>| {
        let (core, slot) = (core.clone(), slot.clone());
        async move {
            if let Some(hub) = hub {
                let _ = core.call_at(&hub.url, Some(&hub.token), "DELETE", &format!("/v1/pairing/{slot}"), None).await;
            }
        }
    };
    let (found, mut first) = tokio::sync::mpsc::channel::<Option<(Way, String)>>(2);
    let over = Arc::new(AtomicBool::new(false));
    if let Some(hub) = hub.clone() {
        let (core, slot, found, over) = (core.clone(), slot.clone(), found.clone(), over.clone());
        tokio::spawn(async move {
            while !over.load(Ordering::SeqCst) {
                match hear(&core, &hub, &slot, 0).await {
                    Some(heard) if !heard.messages.is_empty() => {
                        let _ = found.send(Some((Way::Hub(hub.clone()), heard.messages[0].clone()))).await;
                        return;
                    }
                    Some(heard) if heard.closed => {
                        let _ = found.send(None).await;
                        return;
                    }
                    Some(_) => {}
                    None => tokio::time::sleep(unimatrix_protocol::retry_delay()).await,
                }
            }
        });
    }
    {
        let (core, slot, opening, found, over) = (core.clone(), slot.clone(), opening.clone(), found.clone(), over.clone());
        tokio::spawn(async move {
            while !over.load(Ordering::SeqCst) {
                if let Some((address, joining)) = core.link.offer_directly(&slot, &opening).await {
                    let _ = found.send(Some((Way::Direct(address), joining))).await;
                    return;
                }
                tokio::time::sleep(OFFER_EVERY).await;
            }
        });
    }
    let heard = loop {
        if !still_shown(&core, number) || !opener.open(now()) {
            break None;
        }
        tokio::select! {
            heard = first.recv() => break heard.flatten(),
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
    };
    over.store(true, Ordering::SeqCst);
    let Some((way, joining)) = heard else {
        close(hub.clone()).await;
        settle(&core, number, "expired", None, None);
        return;
    };
    let answer = match opener.take_join(&joining, now()) {
        Ok(answer) => answer,
        Err(error) => {
            close(hub).await;
            let shown = if error == unimatrix_protocol::pairing::PairingError::Expired { "expired" } else { "failed" };
            settle(&core, number, shown, None, Some(WRONG_CODE.into()));
            return;
        }
    };
    // Before the answer hands over this App's keys.
    let refused = opener.joiner().and_then(|machine| core.link.admits(machine.id, &machine.keys).err());
    if let Some(error) = refused {
        close(hub).await;
        settle(&core, number, "failed", None, Some(error));
        return;
    }
    let done = match &way {
        Way::Hub(hub) => {
            let said = serde_json::to_value(PairingSay { message: answer }).expect("a message serialises");
            let _ = core.call_at(&hub.url, Some(&hub.token), "POST", &format!("/v1/pairing/{slot}"), Some(said)).await;
            let mut done = None;
            for _ in 0..4 {
                match hear(&core, hub, &slot, 1).await {
                    Some(heard) if !heard.messages.is_empty() => {
                        done = Some(heard.messages[0].clone());
                        break;
                    }
                    Some(heard) if heard.closed => break,
                    _ => {}
                }
            }
            done
        }
        Way::Direct(address) => core.link.answer_directly(address, &slot, &answer).await.ok(),
    };
    close(hub).await;
    let machine = match done.as_deref().map(|done| opener.take_done(done)) {
        Some(Ok(machine)) if machine.kind == DeviceKind::Machine => machine,
        Some(Ok(_)) => {
            settle(&core, number, "failed", None, Some("That code was typed in an App. Type it in the Bridge Service.".into()));
            return;
        }
        _ => {
            settle(&core, number, "failed", None, Some("The machine stopped answering. Type this code instead.".into()));
            return;
        }
    };
    let paired = link::PairedMachine { id: machine.id, name: machine.name.clone(), signing: machine.keys.signing, sealing: machine.keys.sealing };
    if let Err(error) = core.link.remember(paired) {
        settle(&core, number, "failed", None, Some(error));
        return;
    }
    core.name_machines().await;
    settle(&core, number, "paired", Some(machine.name), None);
}

async fn hear(core: &ClientCore, hub: &link::Hub, slot: &str, after: usize) -> Option<PairingHeard> {
    let body = serde_json::to_value(PairingHear { after, wait: true }).expect("a request serialises");
    let heard = core.call_at(&hub.url, Some(&hub.token), "POST", &format!("/v1/pairing/{slot}/hear"), Some(body)).await.ok()?;
    serde_json::from_value(heard).ok()
}
