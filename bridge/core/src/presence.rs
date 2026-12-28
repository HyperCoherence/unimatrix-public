//! Live online presence for clients paired with this machine (`/v1/presence`).
//!
//! Kept strictly in memory with a short TTL (`PRESENCE_TTL`) so offline clients
//! vanish automatically. Visibility obeys the same trust boundary as `people.rs`:
//! - Owners see every online client and which room (`project_id`) they are viewing.
//! - Invited members see only owners and peers who share at least one project with
//!   them; if a peer is viewing a project not shared with the viewer, `project_id`
//!   and `card_id` are redacted to `None` so they appear in the building lobby.

use super::{now, people::Grant, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// How long a client counts as online after its last heartbeat.
pub const PRESENCE_TTL: Duration = Duration::from_secs(35);

const MAX_TAG_CHARS: usize = 24;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvatarStyle {
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub accessory: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct PresenceUpdate {
    #[serde(default)]
    pub project_id: Option<Uuid>,
    #[serde(default)]
    pub card_id: Option<Uuid>,
    #[serde(default)]
    pub activity: String,
    #[serde(default)]
    pub avatar: AvatarStyle,
    #[serde(default)]
    pub client: String,
}

#[derive(Clone, Debug)]
pub(crate) struct PresenceEntry {
    pub(crate) seen: Instant,
    pub(crate) seen_at: i64,
    pub(crate) project_id: Option<Uuid>,
    pub(crate) card_id: Option<Uuid>,
    pub(crate) activity: String,
    pub(crate) avatar: AvatarStyle,
    pub(crate) client: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerPresence {
    pub app_id: Uuid,
    pub name: String,
    pub owner: bool,
    pub project_id: Option<Uuid>,
    pub card_id: Option<Uuid>,
    pub activity: String,
    pub avatar: AvatarStyle,
    pub client: String,
    pub seen_at: i64,
}

fn tidy_tag(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '#' | '-' | '_' | ' '))
        .take(MAX_TAG_CHARS)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

impl Engine {
    /// Handles `POST /v1/presence`: records the caller's live heartbeat and returns
    /// the filtered peer list visible to the caller.
    pub(crate) fn update_presence(&self, app: Uuid, body: Option<&Value>) -> (u16, Value) {
        let update: PresenceUpdate = body
            .and_then(|value| serde_json::from_value(value.clone()).ok())
            .unwrap_or_default();
        let grant = self.grant(app);
        let (project_id, card_id) = match (&grant, update.project_id) {
            (Grant::Owner, pid) => (pid, pid.and(update.card_id)),
            (Grant::Member(member), Some(pid)) if member.projects.contains_key(&pid) => (Some(pid), update.card_id),
            (Grant::Member(_), _) => (None, None),
        };
        let entry = PresenceEntry {
            seen: Instant::now(),
            seen_at: now(),
            project_id,
            card_id,
            activity: tidy_tag(&update.activity, "browsing"),
            avatar: AvatarStyle {
                color: tidy_tag(&update.avatar.color, ""),
                accessory: tidy_tag(&update.avatar.accessory, ""),
            },
            client: tidy_tag(&update.client, "unimatrix"),
        };
        {
            let mut map = self.presence.lock().expect("presence lock");
            map.retain(|_, existing| existing.seen.elapsed() <= PRESENCE_TTL);
            map.insert(app, entry);
        }
        let peers = self.visible_presence(app);
        (200, json!({ "ok": true, "peers": peers }))
    }

    /// Handles `GET /v1/presence`: returns live peers visible to `viewer`.
    pub(crate) fn get_presence(&self, viewer: Uuid) -> (u16, Value) {
        (200, serde_json::to_value(self.visible_presence(viewer)).unwrap_or_else(|_| Value::Array(Vec::new())))
    }

    pub(crate) fn visible_presence(&self, viewer: Uuid) -> Vec<PeerPresence> {
        let snapshot: Vec<(Uuid, PresenceEntry)> = {
            let mut map = self.presence.lock().expect("presence lock");
            map.retain(|_, existing| existing.seen.elapsed() <= PRESENCE_TTL);
            map.iter().map(|(id, entry)| (*id, entry.clone())).collect()
        };
        let viewer_grant = self.grant(viewer);
        let mut peers = Vec::new();
        for (peer_id, entry) in snapshot {
            let Ok(Some(trusted)) = self.store.trusted_app(peer_id) else {
                continue;
            };
            let peer_grant = self.grant(peer_id);
            let (visible, project_id, card_id) = match (&viewer_grant, &peer_grant) {
                (Grant::Owner, _) => (true, entry.project_id, entry.card_id),
                (Grant::Member(_), _) if peer_id == viewer => (true, entry.project_id, entry.card_id),
                (Grant::Member(viewer_member), Grant::Owner) => {
                    let shared_room = entry.project_id.filter(|pid| viewer_member.projects.contains_key(pid));
                    (true, shared_room, shared_room.and(entry.card_id))
                }
                (Grant::Member(viewer_member), Grant::Member(peer_member)) => {
                    let overlap = peer_member.projects.keys().any(|pid| viewer_member.projects.contains_key(pid));
                    if !overlap {
                        (false, None, None)
                    } else {
                        let shared_room = entry.project_id.filter(|pid| viewer_member.projects.contains_key(pid));
                        (true, shared_room, shared_room.and(entry.card_id))
                    }
                }
            };
            if !visible {
                continue;
            }
            let name = match &peer_grant {
                Grant::Owner => self
                    .store
                    .person_of(peer_id)
                    .ok()
                    .flatten()
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| {
                        let dev = trusted.device_name.trim();
                        if dev.is_empty() { "Owner".to_string() } else { dev.to_string() }
                    }),
                Grant::Member(member) => member.name.clone(),
            };
            peers.push(PeerPresence {
                app_id: peer_id,
                name,
                owner: trusted.owner,
                project_id,
                card_id,
                activity: entry.activity,
                avatar: entry.avatar,
                client: entry.client,
                seen_at: entry.seen_at,
            });
        }
        peers.sort_by(|a, b| (!a.owner).cmp(&(!b.owner)).then_with(|| a.name.cmp(&b.name)).then_with(|| a.app_id.cmp(&b.app_id)));
        peers
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::people::{Invite, Role};
    use std::collections::HashMap;
    use unimatrix_protocol::{generate_key, public_key_hex, Access, AppIdentity, DeviceKeys, Harness, SealingKey};

    fn fake_keys() -> DeviceKeys {
        DeviceKeys { signing: public_key_hex(&generate_key()), sealing: SealingKey::generate().public_hex() }
    }

    fn identity(device: &str) -> AppIdentity {
        AppIdentity { device_name: device.to_string(), account_email: String::new() }
    }

    #[test]
    fn presence_respects_owner_and_member_project_boundaries() {
        let dir = tempfile::tempdir().unwrap();
        let proj_a_dir = dir.path().join("proj-a");
        let proj_b_dir = dir.path().join("proj-b");
        std::fs::create_dir_all(&proj_a_dir).unwrap();
        std::fs::create_dir_all(&proj_b_dir).unwrap();

        let engine = Engine::open(dir.path()).unwrap();
        let proj_a = engine.store.add_project("Alpha", &proj_a_dir.to_string_lossy(), Harness::Claude, Access::EditFolder).unwrap();
        let proj_b = engine.store.add_project("Beta", &proj_b_dir.to_string_lossy(), Harness::Claude, Access::EditFolder).unwrap();

        let owner_app = Uuid::new_v4();
        let robin_app = Uuid::new_v4();
        let sam_app = Uuid::new_v4();
        engine.store.add_trusted_app(owner_app, &fake_keys(), &identity("Owner PC"), now()).unwrap();
        engine
            .trust_member(
                robin_app,
                &fake_keys(),
                &identity("Robin Laptop"),
                &Invite { name: "Robin".into(), projects: HashMap::from([(proj_a.id, Role::Plan)]) },
            )
            .unwrap();
        engine
            .trust_member(
                sam_app,
                &fake_keys(),
                &identity("Sam Laptop"),
                &Invite { name: "Sam".into(), projects: HashMap::from([(proj_b.id, Role::Plan)]) },
            )
            .unwrap();

        // Owner is in Beta; Robin is in Alpha; Sam is in Beta.
        let (status, _) = engine.update_presence(
            owner_app,
            Some(&json!({ "project_id": proj_b.id, "activity": "reviewing", "avatar": { "color": "#3b82f6" }, "client": "playful" })),
        );
        assert_eq!(status, 200);
        let (status, _) = engine.update_presence(
            robin_app,
            Some(&json!({ "project_id": proj_a.id, "activity": "typing", "avatar": { "color": "#10b981" }, "client": "playful" })),
        );
        assert_eq!(status, 200);
        let (status, _) = engine.update_presence(
            sam_app,
            Some(&json!({ "project_id": proj_b.id, "activity": "browsing", "client": "playful" })),
        );
        assert_eq!(status, 200);

        // Owner sees all three with exact rooms.
        let owner_view = engine.visible_presence(owner_app);
        assert_eq!(owner_view.len(), 3);
        assert_eq!(owner_view.iter().find(|p| p.app_id == owner_app).unwrap().project_id, Some(proj_b.id));
        assert_eq!(owner_view.iter().find(|p| p.app_id == robin_app).unwrap().project_id, Some(proj_a.id));

        // Robin (only on Alpha) sees Owner (in lobby, because Beta is not shared with Robin) and self (in Alpha),
        // and does NOT see Sam (who shares no projects with Robin).
        let robin_view = engine.visible_presence(robin_app);
        assert_eq!(robin_view.len(), 2);
        let owner_for_robin = robin_view.iter().find(|p| p.app_id == owner_app).unwrap();
        assert_eq!(owner_for_robin.project_id, None, "private project room must be redacted to lobby");
        assert!(robin_view.iter().all(|p| p.app_id != sam_app), "unshared member must stay hidden");

        // Expired entries vanish automatically.
        engine.presence.lock().unwrap().get_mut(&sam_app).unwrap().seen = Instant::now() - PRESENCE_TTL - Duration::from_secs(1);
        assert_eq!(engine.visible_presence(owner_app).len(), 2);
    }
}
