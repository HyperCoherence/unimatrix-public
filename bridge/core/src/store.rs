//! Durable local state. Everything needed to survive a restart lives here.

use anyhow::{anyhow, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{path::Path, sync::Mutex};
use unimatrix_protocol::{Access, AppIdentity, DeviceKeys, Harness};
use uuid::Uuid;

/// How much older than the newest one a sealed message may be and still be
/// accepted, in the App's milliseconds.
pub const COUNTER_WINDOW_MS: i64 = 30_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Project {
    pub id: Uuid,
    pub name: String,
    pub folder: String,
    pub harness: Harness,
    pub access: Access,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrustedApp {
    pub app_id: Uuid,
    pub public_key: String,
    /// The key answers for this App are sealed to.
    pub sealing_key: String,
    pub added_at: i64,
    pub device_name: String,
    pub account_email: String,
    /// The App's version, as its latest message said. Empty until one has.
    #[serde(default)]
    pub version: String,
    /// An owner may do everything on this machine. Every App paired before people existed is one.
    /// Any other App is a member, paired with some of the projects only (`app_projects`).
    #[serde(default = "owner_by_default")]
    pub owner: bool,
    /// The name the owner gave a member when inviting them, which their words go out under.
    #[serde(default)]
    pub given_name: String,
}

fn owner_by_default() -> bool {
    true
}

/// A member's projects, each with the role the owner gave them there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberProject {
    pub app_id: Uuid,
    pub project_id: Uuid,
    pub role: String,
}

/// A secret the user keeps on this machine for the Project Agents. Its value is
/// never part of this: it is stored apart, protected, and read by the vault alone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Secret {
    pub name: String,
    /// Ask me: each use waits for the user's Allow. Otherwise Tell me: the user is told of it.
    pub ask: bool,
    /// Proxy only: the agent never gets the value, and the Bridge Service adds it to
    /// what the agent sends to this one address.
    #[serde(default)]
    pub proxy: Option<SecretProxy>,
    /// The projects whose agents may see it. `None` for every project.
    #[serde(default)]
    pub projects: Option<Vec<Uuid>>,
    /// When it was last used, and by which project.
    #[serde(default)]
    pub used_at: Option<i64>,
    #[serde(default)]
    pub used_by: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretProxy {
    /// Where requests go, such as `https://openrouter.ai/api/v1`.
    pub address: String,
    /// The header the value goes in, and what comes before the value, such as `Authorization: Bearer`.
    pub header: String,
}

impl Secret {
    pub fn visible_to(&self, project: Uuid) -> bool {
        self.projects.as_ref().is_none_or(|projects| projects.contains(&project))
    }
}

/// How many rows of the secrets' log are kept, and how close together a repeated use is counted
/// on the row before it, in seconds.
const SECRET_LOG_KEPT: i64 = 1_000;
const SECRET_LOG_MERGE: i64 = 600;

/// What became of a request for a secret.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretOutcome {
    /// An agent asked, and the request waits for the user.
    Asked,
    AllowedTurn,
    AllowedConversation,
    Denied,
    /// The agent stopped waiting, or was stopped.
    Withdrawn,
    /// A Tell me secret, the first time in a conversation.
    Used,
    /// The value was fetched from the conversation's address.
    HandedOver,
    /// A request went through the proxy with the value added.
    SentThrough,
    Refused,
    /// The user ended a permission before it ran out, under Allowed now.
    TakenBack,
}

impl SecretOutcome {
    const ALL: [SecretOutcome; 10] = [
        SecretOutcome::Asked,
        SecretOutcome::AllowedTurn,
        SecretOutcome::AllowedConversation,
        SecretOutcome::Denied,
        SecretOutcome::Withdrawn,
        SecretOutcome::Used,
        SecretOutcome::HandedOver,
        SecretOutcome::SentThrough,
        SecretOutcome::Refused,
        SecretOutcome::TakenBack,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            SecretOutcome::Asked => "asked",
            SecretOutcome::AllowedTurn => "allowed_turn",
            SecretOutcome::AllowedConversation => "allowed_conversation",
            SecretOutcome::Denied => "denied",
            SecretOutcome::Withdrawn => "withdrawn",
            SecretOutcome::Used => "used",
            SecretOutcome::HandedOver => "handed_over",
            SecretOutcome::SentThrough => "sent_through",
            SecretOutcome::Refused => "refused",
            SecretOutcome::TakenBack => "taken_back",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|outcome| outcome.as_str() == text)
    }

    /// Whether the conversation has the value from here on, or leave to fetch it.
    pub fn gives(self) -> bool {
        matches!(self, SecretOutcome::AllowedTurn | SecretOutcome::AllowedConversation | SecretOutcome::Used | SecretOutcome::HandedOver)
    }

    /// Uses that come many at a time, such as every request through the proxy, are counted on one row.
    fn repeats(self) -> bool {
        matches!(self, SecretOutcome::HandedOver | SecretOutcome::SentThrough | SecretOutcome::Refused)
    }
}

/// One row of the secrets' log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretUse {
    pub at: i64,
    pub name: String,
    pub project: Option<Uuid>,
    pub card: Option<Uuid>,
    pub what: SecretOutcome,
    /// The agent's reason when it asked, or why it was refused.
    pub why: String,
    /// Who acted: the agent, such as "Claude Code in a terminal", or who answered, such as "this PC".
    pub by: String,
    pub count: i64,
}

/// Names a secret as an environment variable would be named, so it reads the
/// same in a URL, a shell and the tool's answers.
pub fn valid_secret_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && name.len() <= 64
}

#[derive(Clone, Debug)]
pub struct ActiveRun {
    pub instruction_id: Uuid,
    pub card_id: Uuid,
}

/// Takes an App out of those trusted here, with what was kept for it. That it was removed stays known, with the number of
/// its newest message.
fn remove_app(tx: &Connection, app: &str) -> Result<()> {
    tx.execute(
        "INSERT OR REPLACE INTO removed_apps (app_id, last_counter, at) SELECT app_id, last_counter, ?2 FROM trusted_apps WHERE app_id = ?1",
        params![app, crate::engine::now()],
    )?;
    tx.execute("DELETE FROM trusted_apps WHERE app_id = ?1", [app])?;
    tx.execute("DELETE FROM seen_counters WHERE app_id = ?1", [app])?;
    tx.execute("DELETE FROM app_projects WHERE app_id = ?1", [app])?;
    Ok(())
}

/// An App just paired that was removed here before goes on from the number it had then, so that none of its messages from
/// before is accepted again. That number and not this machine's time, since an App numbers them by its own clock.
fn paired_again(tx: &Connection, app: &str) -> Result<()> {
    tx.execute(
        "UPDATE trusted_apps SET last_counter = MAX(trusted_apps.last_counter, removed.last_counter),
             counter_floor = MAX(trusted_apps.counter_floor, removed.last_counter)
         FROM removed_apps AS removed WHERE trusted_apps.app_id = ?1 AND removed.app_id = ?1",
        [app],
    )?;
    tx.execute("DELETE FROM removed_apps WHERE app_id = ?1", [app])?;
    Ok(())
}

pub struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        let conn = Connection::open(path).context("opening the Bridge Service database")?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS projects (
                 id TEXT PRIMARY KEY, name TEXT NOT NULL, folder TEXT NOT NULL UNIQUE,
                 harness TEXT NOT NULL, access TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS trusted_apps (
                 app_id TEXT PRIMARY KEY, public_key TEXT NOT NULL, added_at INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS used_instructions (id TEXT PRIMARY KEY);
             CREATE TABLE IF NOT EXISTS card_sessions (
                 session_id TEXT PRIMARY KEY, card_id TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS card_answers (
                 card_id TEXT PRIMARY KEY, sha256 TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS active_runs (
                 instruction_id TEXT PRIMARY KEY, card_id TEXT NOT NULL);
             -- How far into its session file each Card has read, so what is said
             -- there outside UniMatrix, such as in a terminal, reaches the Card.
             CREATE TABLE IF NOT EXISTS session_cursors (
                 card_id TEXT PRIMARY KEY, path TEXT NOT NULL, offset INTEGER NOT NULL);
             -- The numbers of an App's recent sealed messages, so each is accepted once.
             CREATE TABLE IF NOT EXISTS seen_counters (
                 app_id TEXT NOT NULL, counter INTEGER NOT NULL, PRIMARY KEY (app_id, counter));
             -- The secrets the agents may ask for. `value` is protected for this user
             -- (DPAPI on Windows) and never leaves the vault.
             CREATE TABLE IF NOT EXISTS secrets (
                 name TEXT PRIMARY KEY, value BLOB NOT NULL, ask INTEGER NOT NULL,
                 address TEXT, header TEXT, projects TEXT,
                 used_at INTEGER, used_by TEXT);
             -- What became of every request for a secret, for the user to look back on.
             -- `project` and `card` are ids; `count` is how often a use repeated close together.
             CREATE TABLE IF NOT EXISTS secret_log (
                 id INTEGER PRIMARY KEY AUTOINCREMENT, at INTEGER NOT NULL, name TEXT NOT NULL,
                 project TEXT, card TEXT, what TEXT NOT NULL, why TEXT NOT NULL DEFAULT '',
                 by TEXT NOT NULL DEFAULT '', count INTEGER NOT NULL DEFAULT 1);
             -- The conversations that were ever given a secret, which only an owner may write in. Kept for good, while
             -- the log keeps its newest rows only.
             CREATE TABLE IF NOT EXISTS secret_cards (card TEXT PRIMARY KEY);
             -- The projects a member's App may reach, each with its role there: plan, proceed or allow.
             CREATE TABLE IF NOT EXISTS app_projects (
                 app_id TEXT NOT NULL, project_id TEXT NOT NULL, role TEXT NOT NULL,
                 PRIMARY KEY (app_id, project_id));
             -- The Apps removed here and not paired again, each with the number of its newest message.
             CREATE TABLE IF NOT EXISTS removed_apps (
                 app_id TEXT PRIMARY KEY, last_counter INTEGER NOT NULL, at INTEGER NOT NULL);",
        )?;
        // Those the log still names from before `secret_cards` existed, or from an older version run since.
        let gives: Vec<String> = SecretOutcome::ALL.into_iter().filter(|what| what.gives()).map(|what| format!("'{}'", what.as_str())).collect();
        conn.execute(
            &format!("INSERT OR IGNORE INTO secret_cards (card) SELECT DISTINCT card FROM secret_log WHERE card IS NOT NULL AND what IN ({})", gives.join(", ")),
            [],
        )?;
        let adopted: i64 = conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('card_sessions') WHERE name = 'adopted'",
            [],
            |row| row.get(0),
        )?;
        if adopted == 0 {
            // Set for a session that started outside UniMatrix and was made a Card later.
            conn.execute_batch("ALTER TABLE card_sessions ADD COLUMN adopted INTEGER NOT NULL DEFAULT 0")?;
        }
        // Apps paired before these existed are kept, with the details left blank.
        // One without a sealing key cannot be answered and has to pair again.
        let added = [
            ("device_name", "TEXT NOT NULL DEFAULT ''"),
            ("account_email", "TEXT NOT NULL DEFAULT ''"),
            ("sealing_key", "TEXT NOT NULL DEFAULT ''"),
            ("last_counter", "INTEGER NOT NULL DEFAULT 0"),
            ("version", "TEXT NOT NULL DEFAULT ''"),
            // The name the person using the App last signed a press with, and when, for what the machine
            // tells an agent on its own about them, such as at a scheduled run.
            ("person", "TEXT NOT NULL DEFAULT ''"),
            ("person_at", "INTEGER NOT NULL DEFAULT 0"),
            // Every App paired before people on one project existed may do everything, as it could.
            ("owner", "INTEGER NOT NULL DEFAULT 1"),
            ("given_name", "TEXT NOT NULL DEFAULT ''"),
        ];
        for (column, definition) in added {
            let present: i64 = conn.query_row(
                "SELECT COUNT(*) FROM pragma_table_info('trusted_apps') WHERE name = ?1",
                [column],
                |row| row.get(0),
            )?;
            if present == 0 {
                conn.execute_batch(&format!("ALTER TABLE trusted_apps ADD COLUMN {column} {definition}"))?;
            }
        }
        let has_floor: i64 = conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('trusted_apps') WHERE name = 'counter_floor'",
            [],
            |row| row.get(0),
        )?;
        if has_floor == 0 {
            // Numbers accepted before `seen_counters` existed were not kept, so none
            // up to the newest of them is accepted again.
            conn.execute_batch(
                "ALTER TABLE trusted_apps ADD COLUMN counter_floor INTEGER NOT NULL DEFAULT 0;
                 UPDATE trusted_apps SET counter_floor = last_counter;",
            )?;
        }
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn db(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().expect("store lock is not poisoned")
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .db()
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                [key],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.db().execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    pub fn delete_setting(&self, key: &str) -> Result<()> {
        self.db().execute("DELETE FROM settings WHERE key = ?1", [key])?;
        Ok(())
    }

    pub fn projects(&self) -> Result<Vec<Project>> {
        let db = self.db();
        let mut statement =
            db.prepare("SELECT id, name, folder, harness, access FROM projects ORDER BY name")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        let mut projects = Vec::new();
        for row in rows {
            let (id, name, folder, harness, access) = row?;
            // A project for an agent program a later version knows is left out, rather than every project.
            let Some(harness) = Harness::parse(&harness) else {
                tracing::warn!("project {name} is for {harness}, which this version does not know");
                continue;
            };
            projects.push(Project {
                id: id.parse()?,
                name,
                folder,
                harness,
                access: Access::parse(&access).ok_or_else(|| anyhow!("unknown access {access}"))?,
            });
        }
        Ok(projects)
    }

    pub fn project(&self, id: Uuid) -> Result<Option<Project>> {
        Ok(self.projects()?.into_iter().find(|p| p.id == id))
    }

    pub fn add_project(
        &self,
        name: &str,
        folder: &str,
        harness: Harness,
        access: Access,
    ) -> Result<Project> {
        let project = Project {
            id: Uuid::new_v4(),
            name: name.to_string(),
            folder: folder.to_string(),
            harness,
            access,
        };
        self.db()
            .execute(
                "INSERT INTO projects (id, name, folder, harness, access) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    project.id.to_string(),
                    project.name,
                    project.folder,
                    harness.as_str(),
                    access.as_str()
                ],
            )
            .map_err(|error| match error {
                rusqlite::Error::SqliteFailure(_, Some(ref text)) if text.contains("UNIQUE") => {
                    anyhow!("that folder is already registered")
                }
                other => other.into(),
            })?;
        Ok(project)
    }

    pub fn update_project(
        &self,
        id: Uuid,
        name: &str,
        harness: Harness,
        access: Access,
    ) -> Result<()> {
        let changed = self.db().execute(
            "UPDATE projects SET name = ?2, harness = ?3, access = ?4 WHERE id = ?1",
            params![id.to_string(), name, harness.as_str(), access.as_str()],
        )?;
        if changed == 0 {
            return Err(anyhow!("project not found"));
        }
        Ok(())
    }

    pub fn remove_project(&self, id: Uuid) -> Result<()> {
        self.db()
            .execute("DELETE FROM projects WHERE id = ?1", [id.to_string()])?;
        Ok(())
    }

    pub fn trusted_apps(&self) -> Result<Vec<TrustedApp>> {
        let db = self.db();
        let mut statement = db.prepare(
            "SELECT app_id, public_key, sealing_key, added_at, device_name, account_email, version, owner, given_name FROM trusted_apps ORDER BY added_at",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                (row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, i64>(3)?),
                (row.get::<_, String>(4)?, row.get::<_, String>(5)?, row.get::<_, String>(6)?, row.get::<_, bool>(7)?, row.get::<_, String>(8)?),
            ))
        })?;
        let mut apps = Vec::new();
        for row in rows {
            let ((app_id, public_key, sealing_key, added_at), (device_name, account_email, version, owner, given_name)) = row?;
            apps.push(TrustedApp {
                app_id: app_id.parse()?,
                public_key,
                sealing_key,
                added_at,
                device_name,
                account_email,
                version,
                owner,
                given_name,
            });
        }
        Ok(apps)
    }

    /// Every member's projects with their roles, or one App's.
    pub fn member_projects(&self, app_id: Option<Uuid>) -> Result<Vec<MemberProject>> {
        let db = self.db();
        let mut statement = db.prepare("SELECT app_id, project_id, role FROM app_projects WHERE ?1 IS NULL OR app_id = ?1 ORDER BY app_id, project_id")?;
        let rows = statement.query_map([app_id.map(|id| id.to_string())], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?)))?;
        let mut found = Vec::new();
        for row in rows {
            let (app, project, role) = row?;
            if let (Ok(app_id), Ok(project_id)) = (app.parse(), project.parse()) {
                found.push(MemberProject { app_id, project_id, role });
            }
        }
        Ok(found)
    }

    /// Whether anyone but an owner may reach this project.
    pub fn project_shared(&self, project: Uuid) -> Result<bool> {
        Ok(self.db().query_row("SELECT 1 FROM app_projects WHERE project_id = ?1 LIMIT 1", [project.to_string()], |_| Ok(())).optional()?.is_some())
    }

    /// Trusts an App the owner invited, as a member of `projects` only, each with its role, in one step: it is
    /// never trusted with more, not even for a moment. An App already paired here as an owner, or under other
    /// keys, is refused, so an invite can never take an owner's place or a member's. A member invited again keeps
    /// the projects it had, with the invite's roles on the ones it names.
    pub fn add_member(
        &self,
        app_id: Uuid,
        keys: &DeviceKeys,
        identity: &AppIdentity,
        given_name: &str,
        projects: &[(Uuid, &str)],
        added_at: i64,
    ) -> Result<()> {
        if projects.is_empty() {
            return Err(anyhow!("an invite needs at least one project"));
        }
        let mut db = self.db();
        let tx = db.transaction()?;
        let app = app_id.to_string();
        let known: Option<(bool, DeviceKeys)> = tx
            .query_row("SELECT owner, public_key, sealing_key FROM trusted_apps WHERE app_id = ?1", [&app], |row| {
                Ok((row.get(0)?, DeviceKeys { signing: row.get(1)?, sealing: row.get(2)? }))
            })
            .optional()?;
        match known {
            Some((true, _)) => return Err(anyhow!("That App is already paired here and may do everything.")),
            // Its ID and its signing key are no secret, and an invite doesn't prove that the key is the App's: with another
            // sealing key beside them, what is meant for this member could be read elsewhere. Only an App paired before
            // there were sealing keys has none yet.
            Some((false, kept)) if kept.signing != keys.signing || (!kept.sealing.is_empty() && kept.sealing != keys.sealing) => {
                return Err(anyhow!("That App is already paired here under other keys."))
            }
            // Invited again, as to another project: what it reached stays, and an empty name keeps the one given before.
            Some((false, _)) => {
                tx.execute(
                    "UPDATE trusted_apps SET sealing_key = ?2, device_name = ?3, given_name = CASE WHEN ?4 = '' THEN given_name ELSE ?4 END WHERE app_id = ?1",
                    params![app, keys.sealing, identity.device_name, given_name],
                )?;
            }
            None => {
                tx.execute(
                    "INSERT INTO trusted_apps (app_id, public_key, sealing_key, added_at, device_name, account_email, owner, given_name)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7)",
                    params![app, keys.signing, keys.sealing, added_at, identity.device_name, identity.account_email, given_name],
                )?;
                paired_again(&tx, &app)?;
            }
        }
        for (project, role) in projects {
            tx.execute(
                "INSERT INTO app_projects (app_id, project_id, role) VALUES (?1, ?2, ?3) ON CONFLICT (app_id, project_id) DO UPDATE SET role = excluded.role",
                params![app, project.to_string(), role],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Changes a member's name and projects. With no projects left, the App is removed: it is no longer
    /// trusted at all. Returns whether it is still paired. An owner is never changed here.
    pub fn set_member(&self, app_id: Uuid, given_name: Option<&str>, projects: &[(Uuid, &str)]) -> Result<bool> {
        let mut db = self.db();
        let tx = db.transaction()?;
        let app = app_id.to_string();
        let owner: Option<bool> = tx.query_row("SELECT owner FROM trusted_apps WHERE app_id = ?1", [&app], |row| row.get(0)).optional()?;
        match owner {
            None => return Err(anyhow!("That App is no longer paired here.")),
            Some(true) => return Err(anyhow!("That App may do everything here. Remove it in the Bridge Service to change that.")),
            Some(false) => {}
        }
        if projects.is_empty() {
            remove_app(&tx, &app)?;
            tx.commit()?;
            return Ok(false);
        }
        tx.execute("DELETE FROM app_projects WHERE app_id = ?1", [&app])?;
        for (project, role) in projects {
            tx.execute("INSERT INTO app_projects (app_id, project_id, role) VALUES (?1, ?2, ?3)", params![app, project.to_string(), role])?;
        }
        if let Some(name) = given_name {
            tx.execute("UPDATE trusted_apps SET given_name = ?2 WHERE app_id = ?1", params![app, name])?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Takes a project away from every member, as when it is removed. Returns the members left with none,
    /// which are removed with it.
    pub fn forget_project_members(&self, project: Uuid) -> Result<Vec<Uuid>> {
        let mut db = self.db();
        let tx = db.transaction()?;
        tx.execute("DELETE FROM app_projects WHERE project_id = ?1", [project.to_string()])?;
        let left: Vec<String> = {
            let mut statement = tx.prepare("SELECT app_id FROM trusted_apps WHERE owner = 0 AND app_id NOT IN (SELECT app_id FROM app_projects)")?;
            let rows = statement.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
            rows
        };
        for app in &left {
            remove_app(&tx, app)?;
        }
        tx.commit()?;
        Ok(left.iter().filter_map(|app| app.parse().ok()).collect())
    }

    pub fn trusted_app(&self, app_id: Uuid) -> Result<Option<TrustedApp>> {
        Ok(self.trusted_apps()?.into_iter().find(|app| app.app_id == app_id))
    }

    pub fn trusted_app_key(&self, app_id: Uuid) -> Result<Option<String>> {
        Ok(self.trusted_app(app_id)?.map(|app| app.public_key))
    }

    pub fn add_trusted_app(
        &self,
        app_id: Uuid,
        keys: &DeviceKeys,
        identity: &AppIdentity,
        added_at: i64,
    ) -> Result<()> {
        // Paired to do everything: an App that was a member until now is one no longer.
        let mut db = self.db();
        let tx = db.transaction()?;
        let app = app_id.to_string();
        tx.execute(
            "INSERT INTO trusted_apps (app_id, public_key, sealing_key, added_at, device_name, account_email, owner)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1)
             ON CONFLICT(app_id) DO UPDATE SET public_key = excluded.public_key, sealing_key = excluded.sealing_key,
                 device_name = excluded.device_name, account_email = excluded.account_email, owner = 1",
            params![app, keys.signing, keys.sealing, added_at, identity.device_name, identity.account_email],
        )?;
        tx.execute("DELETE FROM app_projects WHERE app_id = ?1", [&app])?;
        paired_again(&tx, &app)?;
        tx.commit()?;
        Ok(())
    }

    /// Accepts a sealed message's number once. This is what stops a message
    /// being used twice. An App numbers its messages by its clock in
    /// milliseconds, and they reach this machine by more than one way (the
    /// Task Hub, or directly), so a message may arrive after a newer one. One
    /// up to `COUNTER_WINDOW_MS` older than the newest is still accepted if its
    /// number has not been seen; anything older is refused.
    pub fn accept_counter(&self, app_id: Uuid, counter: i64) -> Result<bool> {
        let mut db = self.db();
        let app = app_id.to_string();
        let tx = db.transaction()?;
        let known: Option<(i64, i64)> = tx
            .query_row("SELECT last_counter, counter_floor FROM trusted_apps WHERE app_id = ?1", [&app], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()?;
        let Some((newest, floor)) = known else { return Ok(false) };
        let accepted = if counter > newest {
            tx.execute("UPDATE trusted_apps SET last_counter = ?2 WHERE app_id = ?1", params![app, counter])?;
            tx.execute("INSERT OR IGNORE INTO seen_counters (app_id, counter) VALUES (?1, ?2)", params![app, counter])?;
            tx.execute(
                "DELETE FROM seen_counters WHERE app_id = ?1 AND counter <= ?2",
                params![app, counter - COUNTER_WINDOW_MS],
            )?;
            true
        } else if counter < newest && counter > (newest - COUNTER_WINDOW_MS).max(floor) {
            // The newest was accepted the other way, so it is the one number never kept here.
            tx.execute("INSERT OR IGNORE INTO seen_counters (app_id, counter) VALUES (?1, ?2)", params![app, counter])? == 1
        } else {
            false
        };
        tx.commit()?;
        Ok(accepted)
    }

    /// Remembers the name an App's latest checked press was signed with.
    pub fn set_person(&self, app_id: Uuid, name: &str, at: i64) -> Result<()> {
        self.db().execute(
            "UPDATE trusted_apps SET person = ?2, person_at = ?3 WHERE app_id = ?1",
            params![app_id.to_string(), name, at],
        )?;
        Ok(())
    }

    /// The name an App's presses were last signed with, if any were.
    pub fn person_of(&self, app_id: Uuid) -> Result<Option<String>> {
        let name: Option<String> = self
            .db()
            .query_row("SELECT person FROM trusted_apps WHERE app_id = ?1", [app_id.to_string()], |row| row.get(0))
            .optional()?;
        Ok(name.filter(|name| !name.is_empty()))
    }

    /// The name an owner's App signed a press with most recently, if one has. A member's never: what the
    /// machine says on its own about the person here is about its owner.
    pub fn latest_person(&self) -> Result<Option<String>> {
        Ok(self
            .db()
            .query_row("SELECT person FROM trusted_apps WHERE person <> '' AND owner = 1 ORDER BY person_at DESC LIMIT 1", [], |row| row.get(0))
            .optional()?)
    }

    /// Whether an agent in this conversation was ever given a secret's value, which then may be in what it knows.
    pub fn card_given_secret(&self, card: Uuid) -> Result<bool> {
        Ok(self.db().query_row("SELECT 1 FROM secret_cards WHERE card = ?1", [card.to_string()], |_| Ok(())).optional()?.is_some())
    }

    pub fn set_app_version(&self, app_id: Uuid, version: &str) -> Result<()> {
        self.db().execute("UPDATE trusted_apps SET version = ?2 WHERE app_id = ?1", params![app_id.to_string(), version])?;
        Ok(())
    }

    pub fn revoke_app(&self, app_id: Uuid) -> Result<()> {
        let mut db = self.db();
        let tx = db.transaction()?;
        remove_app(&tx, &app_id.to_string())?;
        tx.commit()?;
        Ok(())
    }

    /// Whether this App was paired here, and was removed and not paired again.
    pub fn app_removed(&self, app_id: Uuid) -> Result<bool> {
        Ok(self.db().query_row("SELECT 1 FROM removed_apps WHERE app_id = ?1", [app_id.to_string()], |_| Ok(())).optional()?.is_some())
    }

    pub fn is_instruction_used(&self, id: Uuid) -> Result<bool> {
        Ok(self
            .db()
            .query_row(
                "SELECT 1 FROM used_instructions WHERE id = ?1",
                [id.to_string()],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// Records the instruction as used, so it can never run a second time.
    pub fn mark_instruction_used(&self, id: Uuid) -> Result<()> {
        self.db().execute(
            "INSERT OR IGNORE INTO used_instructions (id) VALUES (?1)",
            [id.to_string()],
        )?;
        Ok(())
    }

    /// Makes sure an instruction that was withdrawn before it arrived can never
    /// run here. It was never collected, so there is nothing to acknowledge.
    pub fn void_instruction(&self, id: Uuid) -> Result<()> {
        self.db().execute(
            "INSERT OR IGNORE INTO used_instructions (id) VALUES (?1)",
            [id.to_string()],
        )?;
        Ok(())
    }

    /// Remembers which Card a session was started for. The first Card keeps it.
    pub fn record_session(&self, session_id: &str, card_id: Uuid) -> Result<()> {
        self.db().execute(
            "INSERT OR IGNORE INTO card_sessions (session_id, card_id) VALUES (?1, ?2)",
            [session_id, &card_id.to_string()],
        )?;
        Ok(())
    }

    pub fn session_card(&self, session_id: &str) -> Result<Option<Uuid>> {
        Ok(self.session_owner(session_id)?.map(|(card, _)| card))
    }

    /// Records a session that started outside UniMatrix as belonging to the Card made from it.
    pub fn record_adopted_session(&self, session_id: &str, card_id: Uuid) -> Result<()> {
        self.db().execute(
            "INSERT OR IGNORE INTO card_sessions (session_id, card_id, adopted) VALUES (?1, ?2, 1)",
            [session_id, &card_id.to_string()],
        )?;
        Ok(())
    }

    /// The Card a session belongs to, and whether it started outside UniMatrix.
    pub fn session_owner(&self, session_id: &str) -> Result<Option<(Uuid, bool)>> {
        let found: Option<(String, bool)> = self
            .db()
            .query_row(
                "SELECT card_id, adopted FROM card_sessions WHERE session_id = ?1",
                [session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(match found {
            Some((card_id, adopted)) => Some((card_id.parse()?, adopted)),
            None => None,
        })
    }

    pub fn session_cursor(&self, card_id: Uuid) -> Result<Option<(String, u64)>> {
        Ok(self
            .db()
            .query_row(
                "SELECT path, offset FROM session_cursors WHERE card_id = ?1",
                [card_id.to_string()],
                |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as u64)),
            )
            .optional()?)
    }

    pub fn set_session_cursor(&self, card_id: Uuid, path: &str, offset: u64) -> Result<()> {
        self.db().execute(
            "INSERT INTO session_cursors (card_id, path, offset) VALUES (?1, ?2, ?3)
             ON CONFLICT(card_id) DO UPDATE SET path = excluded.path, offset = excluded.offset",
            params![card_id.to_string(), path, offset as i64],
        )?;
        Ok(())
    }

    /// Remembers the latest message the Project Agent wrote on a Card, by its hash.
    pub fn record_answer(&self, card_id: Uuid, sha256: &str) -> Result<()> {
        self.db().execute(
            "INSERT INTO card_answers (card_id, sha256) VALUES (?1, ?2)
             ON CONFLICT(card_id) DO UPDATE SET sha256 = excluded.sha256",
            [&card_id.to_string(), sha256],
        )?;
        Ok(())
    }

    /// The hash of the latest message written on a Card, if this machine has
    /// recorded one. Cards from before this was recorded have none.
    pub fn last_answer(&self, card_id: Uuid) -> Result<Option<String>> {
        Ok(self
            .db()
            .query_row(
                "SELECT sha256 FROM card_answers WHERE card_id = ?1",
                [card_id.to_string()],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn add_active_run(&self, instruction_id: Uuid, card_id: Uuid) -> Result<()> {
        self.db().execute(
            "INSERT OR REPLACE INTO active_runs (instruction_id, card_id) VALUES (?1, ?2)",
            [instruction_id.to_string(), card_id.to_string()],
        )?;
        Ok(())
    }

    pub fn remove_active_run(&self, instruction_id: Uuid) -> Result<()> {
        self.db().execute(
            "DELETE FROM active_runs WHERE instruction_id = ?1",
            [instruction_id.to_string()],
        )?;
        Ok(())
    }

    /// The secrets, without their values, by name.
    pub fn secrets(&self) -> Result<Vec<Secret>> {
        let db = self.db();
        let mut statement = db.prepare("SELECT name, ask, address, header, projects, used_at, used_by FROM secrets ORDER BY name")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, bool>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<i64>>(5)?,
                row.get::<_, Option<String>>(6)?,
            ))
        })?;
        let mut secrets = Vec::new();
        for row in rows {
            let (name, ask, address, header, projects, used_at, used_by) = row?;
            secrets.push(Secret {
                name,
                ask,
                proxy: address.map(|address| SecretProxy { address, header: header.unwrap_or_default() }),
                projects: projects.map(|projects| serde_json::from_str(&projects)).transpose()?,
                used_at,
                used_by,
            });
        }
        Ok(secrets)
    }

    /// A secret's value as stored, still protected.
    pub fn secret_value(&self, name: &str) -> Result<Option<Vec<u8>>> {
        Ok(self.db().query_row("SELECT value FROM secrets WHERE name = ?1", [name], |row| row.get(0)).optional()?)
    }

    /// Adds a secret, or changes the one called `was`. Without a new value, a
    /// changed secret keeps the one it had.
    pub fn save_secret(&self, was: Option<&str>, secret: &Secret, value: Option<&[u8]>) -> Result<()> {
        if !valid_secret_name(&secret.name) {
            return Err(anyhow!("a name has letters, digits and underscores only, such as OPENROUTER_API_KEY"));
        }
        let projects = secret.projects.as_ref().map(serde_json::to_string).transpose()?;
        let (address, header) = match &secret.proxy {
            Some(proxy) => (Some(proxy.address.as_str()), Some(proxy.header.as_str())),
            None => (None, None),
        };
        let mut db = self.db();
        let tx = db.transaction()?;
        let kept: Option<Vec<u8>> = match was {
            Some(was) => tx.query_row("SELECT value FROM secrets WHERE name = ?1", [was], |row| row.get(0)).optional()?,
            None => None,
        };
        let Some(value) = value.map(<[u8]>::to_vec).or(kept) else {
            return Err(anyhow!("a new secret needs its value"));
        };
        if was != Some(secret.name.as_str()) {
            let taken: bool = tx.query_row("SELECT COUNT(*) > 0 FROM secrets WHERE name = ?1", [&secret.name], |row| row.get(0))?;
            if taken {
                return Err(anyhow!("there is already a secret called {}", secret.name));
            }
        }
        if let Some(was) = was {
            tx.execute("DELETE FROM secrets WHERE name = ?1", [was])?;
        }
        tx.execute(
            "INSERT INTO secrets (name, value, ask, address, header, projects, used_at, used_by) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![secret.name, value, secret.ask, address, header, projects, secret.used_at, secret.used_by],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn remove_secret(&self, name: &str) -> Result<()> {
        self.db().execute("DELETE FROM secrets WHERE name = ?1", [name])?;
        Ok(())
    }

    pub fn note_secret_used(&self, name: &str, project: &str, at: i64) -> Result<()> {
        self.db().execute("UPDATE secrets SET used_at = ?1, used_by = ?2 WHERE name = ?3", params![at, project, name])?;
        Ok(())
    }

    /// Writes what became of a request for a secret. A use that repeats for the same
    /// conversation, secret and outcome within `SECRET_LOG_MERGE` seconds adds to the
    /// row before it. True when a row was added rather than counted. A conversation given a value is
    /// kept as such in the same step.
    pub fn log_secret(&self, entry: &SecretUse) -> Result<bool> {
        let mut db = self.db();
        let tx = db.transaction()?;
        let card = entry.card.map(|card| card.to_string());
        if let Some(card) = card.as_ref().filter(|_| entry.what.gives()) {
            tx.execute("INSERT OR IGNORE INTO secret_cards (card) VALUES (?1)", [card])?;
        }
        if entry.what.repeats() {
            let counted = tx.execute(
                "UPDATE secret_log SET count = count + 1, at = ?1
                 WHERE id = (SELECT MAX(id) FROM secret_log WHERE name = ?2 AND card IS ?3 AND what = ?4)
                 AND at >= ?5",
                params![entry.at, entry.name, card, entry.what.as_str(), entry.at - SECRET_LOG_MERGE],
            )?;
            if counted > 0 {
                tx.commit()?;
                return Ok(false);
            }
        }
        tx.execute(
            "INSERT INTO secret_log (at, name, project, card, what, why, by, count) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1)",
            params![entry.at, entry.name, entry.project.map(|project| project.to_string()), card, entry.what.as_str(), entry.why, entry.by],
        )?;
        tx.execute("DELETE FROM secret_log WHERE id <= (SELECT MAX(id) FROM secret_log) - ?1", [SECRET_LOG_KEPT])?;
        tx.commit()?;
        Ok(true)
    }

    /// The newest `limit` rows of the log, newest first.
    pub fn secret_log(&self, limit: usize) -> Result<Vec<SecretUse>> {
        let db = self.db();
        let mut statement = db.prepare("SELECT at, name, project, card, what, why, by, count FROM secret_log ORDER BY id DESC LIMIT ?1")?;
        let rows = statement.query_map([limit as i64], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, i64>(7)?,
            ))
        })?;
        let mut listed = Vec::new();
        for row in rows {
            let (at, name, project, card, what, why, by, count) = row?;
            let Some(what) = SecretOutcome::parse(&what) else { continue };
            listed.push(SecretUse {
                at,
                name,
                project: project.and_then(|project| project.parse().ok()),
                card: card.and_then(|card| card.parse().ok()),
                what,
                why,
                by,
                count,
            });
        }
        Ok(listed)
    }

    pub fn active_runs(&self) -> Result<Vec<ActiveRun>> {
        let db = self.db();
        let mut statement = db.prepare("SELECT instruction_id, card_id FROM active_runs")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut runs = Vec::new();
        for row in rows {
            let (instruction_id, card_id) = row?;
            runs.push(ActiveRun {
                instruction_id: instruction_id.parse()?,
                card_id: card_id.parse()?,
            });
        }
        Ok(runs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An App paired before people could be invited may do everything still.
    #[test]
    fn apps_paired_before_people_existed_stay_owners() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("b.db");
        let app = Uuid::new_v4();
        {
            let db = Connection::open(&path).unwrap();
            db.execute_batch("CREATE TABLE trusted_apps (app_id TEXT PRIMARY KEY, public_key TEXT NOT NULL, added_at INTEGER NOT NULL);").unwrap();
            db.execute("INSERT INTO trusted_apps (app_id, public_key, added_at) VALUES (?1, 'aa', 1)", [app.to_string()]).unwrap();
        }
        let store = Store::open(&path).unwrap();
        let found = store.trusted_app(app).unwrap().unwrap();
        assert!(found.owner && found.given_name.is_empty());
        assert!(store.member_projects(None).unwrap().is_empty());
        store.revoke_app(app).unwrap();
        assert!(store.trusted_app(app).unwrap().is_none());
    }

    #[test]
    fn a_secret_keeps_its_value_when_changed_without_one_and_lists_without_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("b.db")).unwrap();
        let project = Uuid::new_v4();
        let mut secret = Secret { name: "DEMO_KEY".into(), ask: true, proxy: None, projects: Some(vec![project]), used_at: None, used_by: None };
        assert!(store.save_secret(None, &secret, None).is_err(), "a new secret needs a value");
        store.save_secret(None, &secret, Some(b"sealed")).unwrap();
        assert!(store.save_secret(None, &secret, Some(b"other")).is_err(), "the name is taken");
        secret.name = "RENAMED_KEY".into();
        secret.proxy = Some(SecretProxy { address: "https://example.test/v1".into(), header: "Authorization: Bearer".into() });
        store.save_secret(Some("DEMO_KEY"), &secret, None).unwrap();
        assert_eq!(store.secret_value("RENAMED_KEY").unwrap().as_deref(), Some(&b"sealed"[..]));
        assert_eq!(store.secret_value("DEMO_KEY").unwrap(), None);
        assert_eq!(store.secrets().unwrap(), vec![secret.clone()]);
        assert!(secret.visible_to(project) && !secret.visible_to(Uuid::new_v4()));
        store.note_secret_used("RENAMED_KEY", "Storefront", 7).unwrap();
        assert_eq!(store.secrets().unwrap()[0].used_by.as_deref(), Some("Storefront"));
        assert!(store.save_secret(None, &Secret { name: "no spaces".into(), ..secret }, Some(b"x")).is_err());
        store.remove_secret("RENAMED_KEY").unwrap();
        assert!(store.secrets().unwrap().is_empty());
    }

    #[test]
    fn a_folder_can_only_be_registered_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("b.db")).unwrap();
        store
            .add_project("a", "D:/x", Harness::Claude, Access::EditFolder)
            .unwrap();
        let error = store
            .add_project("b", "D:/x", Harness::Codex, Access::EditFolder)
            .unwrap_err();
        assert_eq!(error.to_string(), "that folder is already registered");
    }

    #[test]
    fn a_message_that_comes_after_a_newer_one_is_accepted_once_if_it_is_recent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("b.db");
        let store = Store::open(&path).unwrap();
        let app = Uuid::new_v4();
        let keys = DeviceKeys { signing: "key".into(), sealing: "seal".into() };
        store.add_trusted_app(app, &keys, &AppIdentity::default(), 1).unwrap();
        let newest = 1_000_000;
        assert!(store.accept_counter(app, newest).unwrap());
        // Sent earlier the other way, and arriving now.
        assert!(store.accept_counter(app, newest - 40).unwrap());
        assert!(!store.accept_counter(app, newest - 40).unwrap());
        assert!(!store.accept_counter(app, newest).unwrap());
        // Too old to tell apart from a copy.
        assert!(!store.accept_counter(app, newest - COUNTER_WINDOW_MS).unwrap());
        // What was seen survives a restart.
        drop(store);
        let store = Store::open(&path).unwrap();
        assert!(!store.accept_counter(app, newest - 40).unwrap());
        assert!(store.accept_counter(app, newest - 39).unwrap());
        // Once the newest moves on, what falls out of the window is refused, seen or not.
        assert!(store.accept_counter(app, newest + COUNTER_WINDOW_MS).unwrap());
        assert!(!store.accept_counter(app, newest).unwrap());
        assert!(!store.accept_counter(app, newest - 41).unwrap());
        assert!(store.accept_counter(app, newest + 5).unwrap());
        // A removed App's messages are accepted no more.
        store.revoke_app(app).unwrap();
        assert!(!store.accept_counter(app, newest + COUNTER_WINDOW_MS + 1).unwrap());
    }

    #[test]
    fn numbers_accepted_before_the_window_existed_are_not_accepted_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("b.db");
        let app = Uuid::new_v4();
        {
            let old = Connection::open(&path).unwrap();
            old.execute_batch(
                "CREATE TABLE trusted_apps (app_id TEXT PRIMARY KEY, public_key TEXT NOT NULL, added_at INTEGER NOT NULL,
                     device_name TEXT NOT NULL DEFAULT '', account_email TEXT NOT NULL DEFAULT '',
                     sealing_key TEXT NOT NULL DEFAULT '', last_counter INTEGER NOT NULL DEFAULT 0);",
            )
            .unwrap();
            old.execute("INSERT INTO trusted_apps (app_id, public_key, added_at, last_counter) VALUES (?1, 'k', 1, 500)", [
                app.to_string(),
            ])
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert!(!store.accept_counter(app, 499).unwrap());
        assert!(store.accept_counter(app, 600).unwrap());
        assert!(!store.accept_counter(app, 450).unwrap());
        assert!(store.accept_counter(app, 550).unwrap());
    }

    #[test]
    fn projects_survive_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("b.db");
        let id = Store::open(&path)
            .unwrap()
            .add_project("a", "D:/x", Harness::Codex, Access::FullAccess)
            .unwrap()
            .id;
        let project = Store::open(&path).unwrap().project(id).unwrap().unwrap();
        assert_eq!(project.harness, Harness::Codex);
        assert_eq!(project.access, Access::FullAccess);
    }

    #[test]
    fn gemini_projects_read_back_and_an_unknown_agent_hides_only_its_own_project() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("b.db")).unwrap();
        let gemini = store.add_project("g", "D:/g", Harness::Agy, Access::EditFolder).unwrap();
        let other = store.add_project("o", "D:/o", Harness::Claude, Access::EditFolder).unwrap();
        assert_eq!(store.project(gemini.id).unwrap().unwrap().harness, Harness::Agy);
        // As an older version reads a project a newer one added.
        store.db().execute("UPDATE projects SET harness = 'later' WHERE id = ?1", [gemini.id.to_string()]).unwrap();
        let listed: Vec<Uuid> = store.projects().unwrap().into_iter().map(|project| project.id).collect();
        assert_eq!(listed, vec![other.id]);
    }
}

#[cfg(test)]
mod identity_tests {
    use super::*;

    #[test]
    fn apps_paired_before_identities_existed_are_kept_and_can_be_named_by_pairing_again() {
        let path = std::env::temp_dir().join(format!("unimatrix-bridge-{}.db", Uuid::new_v4()));
        let app = Uuid::new_v4();
        {
            let old = Connection::open(&path).unwrap();
            old.execute_batch(
                "CREATE TABLE trusted_apps (app_id TEXT PRIMARY KEY, public_key TEXT NOT NULL, added_at INTEGER NOT NULL);",
            )
            .unwrap();
            old.execute(
                "INSERT INTO trusted_apps (app_id, public_key, added_at) VALUES (?1, 'key', 7)",
                [app.to_string()],
            )
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        let before = store.trusted_apps().unwrap();
        assert_eq!((before[0].device_name.as_str(), before[0].public_key.as_str()), ("", "key"));

        let identity = AppIdentity { device_name: "DESK".into(), account_email: "a@b.c".into() };
        let keys = DeviceKeys { signing: "key".into(), sealing: "seal".into() };
        store.add_trusted_app(app, &keys, &identity, 9).unwrap();
        // A message number from an App is accepted once.
        assert!(store.accept_counter(app, 5).unwrap());
        assert!(!store.accept_counter(app, 5).unwrap());
        assert!(store.accept_counter(app, 6).unwrap());
        assert!(!store.accept_counter(Uuid::new_v4(), 1).unwrap());
        let after = store.trusted_apps().unwrap();
        assert_eq!(after.len(), 1);
        assert_eq!((after[0].device_name.as_str(), after[0].account_email.as_str()), ("DESK", "a@b.c"));
        drop(store);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_secrets_log_counts_repeated_uses_and_keeps_each_decision() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("b.db")).unwrap();
        let card = Uuid::new_v4();
        let entry = |at: i64, what: SecretOutcome| SecretUse {
            at,
            name: "DEMO_KEY".into(),
            project: None,
            card: Some(card),
            what,
            why: String::new(),
            by: "Claude Code".into(),
            count: 1,
        };
        assert!(store.log_secret(&entry(100, SecretOutcome::Asked)).unwrap());
        assert!(store.log_secret(&entry(101, SecretOutcome::Asked)).unwrap(), "a decision is never counted on another");
        assert!(store.log_secret(&entry(102, SecretOutcome::SentThrough)).unwrap());
        assert!(!store.log_secret(&entry(200, SecretOutcome::SentThrough)).unwrap(), "close together, it is counted");
        assert!(store.log_secret(&entry(200 + SECRET_LOG_MERGE + 1, SecretOutcome::SentThrough)).unwrap(), "long after, it is a row of its own");
        let mut other = entry(300, SecretOutcome::SentThrough);
        other.card = None;
        assert!(store.log_secret(&other).unwrap(), "another conversation's use is its own");

        let log = store.secret_log(10).unwrap();
        let what: Vec<(SecretOutcome, i64)> = log.iter().map(|row| (row.what, row.count)).collect();
        assert_eq!(what, [
            (SecretOutcome::SentThrough, 1),
            (SecretOutcome::SentThrough, 1),
            (SecretOutcome::SentThrough, 2),
            (SecretOutcome::Asked, 1),
            (SecretOutcome::Asked, 1),
        ]);
        assert_eq!(log[2].at, 200, "a counted use moves the row's time");
    }
}
