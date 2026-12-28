//! Notification wording and opening sealed push alerts sent by a paired machine.

use crate::link::PairedMachine;
use serde::Serialize;
use std::path::{Path, PathBuf};
use unimatrix_protocol::{seal::open, Alert, Envelope, Sealed, SealingKey};
use uuid::Uuid;

/// An alert older than this is not news any more.
const STALE_AFTER_MS: i64 = 24 * 60 * 60 * 1000;

/// A notification, worded for the user.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Notice {
    /// The Card's title.
    pub title: String,
    /// Where it is and what it needs, such as "UniMatrix · Your turn".
    pub summary: String,
    /// What the Project Agent last wrote, or why the work failed.
    pub text: String,
    pub card: Uuid,
    /// What the alert is about, such as `secret`, so a tap opens the right place.
    pub asking: Option<String>,
}

pub fn notice(alert: &Alert) -> Notice {
    let needs = match alert.asking.as_deref() {
        Some("plan") => "Wants to proceed",
        Some("question") => "Asks you",
        Some("permission") => "Asks to run something",
        Some("secret") => "Asks for a secret",
        Some("used_secret") => "Used a secret",
        Some("answer") => "Answered you",
        Some("room") => "Stopped in a room",
        // How a board task this turn carried out ended. Work left open is simply the user's turn.
        Some("done") => "Done",
        Some("unfinished") => "Couldn't finish",
        _ => "Your turn",
    };
    Notice {
        title: alert.title.clone(),
        summary: format!("{} · {needs}", alert.project),
        text: alert.text.clone(),
        card: alert.card_id,
        asking: alert.asking.clone(),
    }
}

/// Opens an alert pushed to this device. `None` when it is not for this client, was
/// not written by a machine it paired with, or is old. `sealing_key` reads the
/// client's key from where it keeps its secrets.
pub fn open_pushed(data_dir: &Path, sealed: &str, sealing_key: impl Fn(&Path) -> Option<String>) -> Option<Notice> {
    let message: Sealed = serde_json::from_str(sealed).ok()?;
    let dir = app_folder(data_dir)?;
    let session: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("session.json")).ok()?).ok()?;
    let app_id: Uuid = session["app_id"].as_str()?.parse().ok()?;
    let sealing = SealingKey::from_hex(&sealing_key(&dir)?)?;
    let machines: Vec<PairedMachine> = serde_json::from_str(&std::fs::read_to_string(dir.join("machines.json")).ok()?).ok()?;
    let machine = machines.iter().find(|machine| machine.id == message.from)?;
    let opened = open(&message, app_id, &sealing, &machine.signing).ok()?;
    // A machine numbers its messages by its clock, so an alert sent again much later is recognised.
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64);
    if now_ms - opened.counter > STALE_AFTER_MS {
        return None;
    }
    match Envelope::from_bytes(&opened.body)? {
        Envelope::Alert(alert) => Some(notice(&alert)),
        _ => None,
    }
}

/// The client's data folder. Mobile platforms may hand over the parent folder, so
/// check the folder itself or one level down.
fn app_folder(data_dir: &Path) -> Option<PathBuf> {
    if data_dir.join("session.json").is_file() {
        return Some(data_dir.to_path_buf());
    }
    std::fs::read_dir(data_dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.join("session.json").is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use unimatrix_protocol::{generate_key, public_key_hex, seal::seal, Counter};

    fn alert(stage: &str, outcome: Option<&str>) -> Alert {
        Alert {
            card_id: Uuid::new_v4(),
            title: "Login bug".into(),
            project: "UniMatrix".into(),
            stage: stage.into(),
            outcome: outcome.map(str::to_string),
            text: "Fixed. Commit it?".into(),
            asking: None,
            room_id: None,
        }
    }

    #[test]
    fn the_notice_says_what_the_card_needs() {
        let shown = notice(&alert("your_turn", None));
        assert_eq!((shown.title.as_str(), shown.summary.as_str(), shown.text.as_str()), ("Login bug", "UniMatrix · Your turn", "Fixed. Commit it?"));
        let asking = |what: &str| notice(&Alert { asking: Some(what.into()), ..alert("your_turn", None) }).summary;
        assert_eq!(asking("plan"), "UniMatrix · Wants to proceed");
        assert_eq!(asking("question"), "UniMatrix · Asks you");
        assert_eq!(asking("permission"), "UniMatrix · Asks to run something");
        assert_eq!(asking("secret"), "UniMatrix · Asks for a secret");
        assert_eq!(asking("used_secret"), "UniMatrix · Used a secret");
    }

    #[test]
    fn a_board_task_says_how_it_ended() {
        let ended = |how: Option<&str>| notice(&Alert { asking: how.map(str::to_string), text: "Both are in place.".into(), ..alert("your_turn", None) });
        let done = ended(Some("done"));
        assert_eq!((done.summary.as_str(), done.text.as_str(), done.asking.as_deref()), ("UniMatrix · Done", "Both are in place.", Some("done")));
        assert_eq!(ended(Some("unfinished")).summary, "UniMatrix · Couldn't finish");
        assert_eq!(ended(None).summary, "UniMatrix · Your turn");
    }

    #[test]
    fn a_pushed_alert_opens_only_with_this_apps_keys_from_a_paired_machine() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("app_data");
        std::fs::create_dir_all(&dir).unwrap();
        let (app_id, sealing) = (Uuid::new_v4(), SealingKey::generate());
        std::fs::write(dir.join("session.json"), serde_json::json!({ "app_id": app_id }).to_string()).unwrap();
        std::fs::write(dir.join("test-sealing-key"), sealing.to_hex()).unwrap();
        let key = |dir: &Path| std::fs::read_to_string(dir.join("test-sealing-key")).ok();
        let (machine_id, machine_key) = (Uuid::new_v4(), generate_key());
        let machine = PairedMachine { id: machine_id, name: "DESK".into(), signing: public_key_hex(&machine_key), sealing: String::new() };
        std::fs::write(dir.join("machines.json"), serde_json::to_string(&[machine]).unwrap()).unwrap();

        let sent = alert("your_turn", None);
        let push = |signer: &ed25519_dalek::SigningKey, counter: i64| {
            let mut message = seal(machine_id, signer, app_id, &sealing.public_hex(), counter, &Envelope::Alert(sent.clone()).to_bytes()).unwrap();
            message.alert = true;
            serde_json::to_string(&message).unwrap()
        };
        let shown = open_pushed(root.path(), &push(&machine_key, Counter::default().next()), key).unwrap();
        assert_eq!((shown.card, shown.summary.as_str()), (sent.card_id, "UniMatrix · Your turn"));

        assert_eq!(open_pushed(root.path(), &push(&generate_key(), Counter::default().next()), key), None);
        assert_eq!(open_pushed(root.path(), &push(&machine_key, Counter::default().next() - STALE_AFTER_MS - 1), key), None);
        assert_eq!(open_pushed(root.path(), "not a message", key), None);
    }
}
