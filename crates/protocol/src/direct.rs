//! The direct way between an App and a machine, beside the Task Hub.
//!
//! An App hands a machine the same sealed messages it would leave at the Task
//! Hub, and gets the answer back in the same call. This way is trusted no more
//! than the Task Hub: only an App paired with the machine can write a message
//! the machine opens, and only that App can open the answer.
//!
//! An App on the same computer finds the machine from a file in
//! [`discovery_dir`]. One on the same network finds it by mDNS, as
//! [`SERVICE_TYPE`] under a name made up each time the machine starts, so
//! the announcement does not follow the computer from network to network.
//! The App asks each address which machine it is.
//!
//! An App can also pair here, with the code on the machine's screen, when
//! there is no Task Hub between them: [`PAIR`].

use crate::DeviceKeys;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// What a machine announces itself as on the network.
pub const SERVICE_TYPE: &str = "_unimatrix._tcp.local.";
/// Takes a sealed message (POST) and answers with a sealed one. A GET says
/// which machine listens here, so an App can tell its addresses apart.
pub const PATH: &str = "/v1/direct";
/// A sealed request for this path waits until something on the machine
/// changes, and is answered with `Envelope::Changed`, or with an unchanged
/// `Envelope::Response` after a while. On this path `since` and `revision`
/// count the machine's changes since it started, not the Card store's revision.
pub const CHANGES: &str = "/v1/changes";
/// Sealed GET with an optional {generation, seq} position. Waits for new activity.
pub const WATCH_ACTIVITY: &str = "/v1/activity/watch";
pub const ACTIVITY_CAPABILITY: &str = "activity-watch";
/// Takes a `PairingClaimRequest` (POST) for the code the machine is showing,
/// and answers with a `PairingClaimResponse`, as the Task Hub would.
pub const PAIR: &str = "/v1/direct/pair";
/// Takes a [`crate::pairing::DirectPairing`] (POST) for an App's short code that was typed on the
/// machine, and answers with the machine's next message of the exchange in a
/// [`crate::pairing::PairingSay`]. A machine with no such code typed answers 404.
pub const CODE_PAIR: &str = "/v1/direct/pairing";

/// Where a machine listens and which keys it has. Written to the discovery
/// file, and answered to a GET of [`PATH`]. The keys let an App find the
/// machine showing a pairing code. They are public, and the code vouches for them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectPort {
    pub machine_id: Uuid,
    pub port: u16,
    #[serde(default)]
    pub keys: DeviceKeys,
    /// What the machine can do beyond answering Apps, such as [`crate::rooms::CAPABILITY`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
}

/// The folder where a machine writes how an App on the same computer reaches
/// it. `None` where no machine runs, such as on a phone. `UNIMATRIX_DIRECT_DIR`
/// puts it elsewhere, so machines run for a test find one another and nobody else.
pub fn discovery_dir() -> Option<PathBuf> {
    if cfg!(any(target_os = "android", target_os = "ios")) {
        return None;
    }
    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    if let Some(dir) = var("UNIMATRIX_DIRECT_DIR") {
        return Some(dir);
    }
    if cfg!(windows) {
        return var("LOCALAPPDATA").map(|dir| dir.join("UniMatrix").join("direct"));
    }
    if cfg!(target_os = "macos") {
        return var("HOME").map(|home| home.join("Library/Application Support/UniMatrix/direct"));
    }
    var("XDG_RUNTIME_DIR")
        .map(|dir| dir.join("unimatrix-direct"))
        .or_else(|| var("HOME").map(|home| home.join(".local/share/UniMatrix/direct")))
}

pub fn discovery_file(dir: &Path, machine: Uuid) -> PathBuf {
    dir.join(format!("{machine}.json"))
}

/// The machine's port on this computer, if it has written one.
pub fn read_discovery_file(dir: &Path, machine: Uuid) -> Option<u16> {
    let text = std::fs::read_to_string(discovery_file(dir, machine)).ok()?;
    let port: DirectPort = serde_json::from_str(&text).ok()?;
    (port.machine_id == machine).then_some(port.port)
}

/// Every machine on this computer that has written how to reach it.
pub fn read_discovery_files(dir: &Path) -> Vec<DirectPort> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|entry| {
            let machine: Uuid = entry.path().file_stem()?.to_str()?.parse().ok()?;
            let port: DirectPort = serde_json::from_str(&std::fs::read_to_string(entry.path()).ok()?).ok()?;
            (port.machine_id == machine).then_some(port)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_discovery_file_names_its_machine() {
        let dir = std::env::temp_dir().join(format!("unimatrix-direct-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let (machine, other) = (Uuid::new_v4(), Uuid::new_v4());
        assert_eq!(read_discovery_file(&dir, machine), None);
        let text = serde_json::to_string(&DirectPort { machine_id: machine, port: 4100, keys: DeviceKeys::default(), capabilities: vec![] }).unwrap();
        std::fs::write(discovery_file(&dir, machine), &text).unwrap();
        assert_eq!(read_discovery_file(&dir, machine), Some(4100));
        // A file that says it is another machine's is not believed.
        std::fs::write(discovery_file(&dir, other), &text).unwrap();
        assert_eq!(read_discovery_file(&dir, other), None);
        let all = read_discovery_files(&dir);
        assert_eq!(all.iter().map(|port| port.machine_id).collect::<Vec<_>>(), vec![machine]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
