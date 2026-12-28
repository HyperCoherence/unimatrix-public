//! The Task Hub's database: devices, and which devices each one takes messages from. It holds
//! nothing about anyone's work, no messages (those wait in memory, `mail.rs`), and no people:
//! no names, emails or passwords.

use super::*;

pub(crate) fn open_database(path: &str) -> rusqlite::Result<Connection> {
    let mut db = Connection::open(path)?;
    db.set_prepared_statement_cache_capacity(64);
    db.execute_batch(
        "PRAGMA journal_mode = WAL;
         CREATE TABLE IF NOT EXISTS machines (
             id TEXT PRIMARY KEY, public_key TEXT NOT NULL, name TEXT NOT NULL,
             token_hash TEXT NOT NULL, last_seen INTEGER NOT NULL,
             pairing_id TEXT, pairing_expires INTEGER);
         CREATE TABLE IF NOT EXISTS pairing_claims (
             id INTEGER PRIMARY KEY AUTOINCREMENT, machine_id TEXT NOT NULL, app_id TEXT NOT NULL,
             app_public_key TEXT NOT NULL, mac TEXT NOT NULL, delivered INTEGER NOT NULL DEFAULT 0);
         -- Who each device takes messages from, as it says itself: a machine its Apps and the
         -- other machines of its rooms, an App its machines. A message passes only between two
         -- devices that name each other.
         CREATE TABLE IF NOT EXISTS links (
             owner_id TEXT NOT NULL, peer_id TEXT NOT NULL, PRIMARY KEY (owner_id, peer_id));
         -- Every call from a device looks it up by one of these.
         CREATE INDEX IF NOT EXISTS machines_token ON machines (token_hash);
         CREATE INDEX IF NOT EXISTS machines_pairing ON machines (pairing_id);
         CREATE INDEX IF NOT EXISTS pairing_claims_machine ON pairing_claims (machine_id);
         CREATE INDEX IF NOT EXISTS links_peer ON links (peer_id);
         -- Messages on their way were stored here once. Now they wait in memory.
         DROP TABLE IF EXISTS relay;
         -- A claim that has been handed to its machine is of no further use.
         DELETE FROM pairing_claims WHERE delivered = 1;",
    )?;
    add_column(&db, "pairing_claims", "device_name", "TEXT NOT NULL DEFAULT ''")?;
    add_column(&db, "pairing_claims", "account_email", "TEXT NOT NULL DEFAULT ''")?;
    add_column(&db, "pairing_claims", "app_sealing_key", "TEXT NOT NULL DEFAULT ''")?;
    add_column(&db, "machines", "sealing_key", "TEXT NOT NULL DEFAULT ''")?;
    add_column(&db, "machines", "version", "TEXT NOT NULL DEFAULT ''")?;
    add_column(&db, "machines", "os", "TEXT NOT NULL DEFAULT ''")?;
    if drop_accounts(&mut db)? {
        // So the emails and password hashes leave the files, not only the tables: the database,
        // and the write-ahead log that VACUUM writes through.
        db.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")?;
        tracing::info!("accounts dropped: Apps now register with their own keys, and every pairing stays");
    }
    db.execute_batch(
        "-- An App registers as a machine does: its key, and the token it calls with.
         CREATE TABLE IF NOT EXISTS apps (
             id TEXT PRIMARY KEY, public_key TEXT NOT NULL, token_hash TEXT NOT NULL, created_at INTEGER NOT NULL);
         CREATE INDEX IF NOT EXISTS apps_token ON apps (token_hash);
         -- Where an App's phone is woken: its push service, and its address there.
         CREATE TABLE IF NOT EXISTS push_tokens (
             app_id TEXT PRIMARY KEY, kind TEXT NOT NULL, token TEXT NOT NULL, updated_at INTEGER NOT NULL);",
    )?;
    Ok(db)
}

/// Brings a database from when the Task Hub had accounts up to date, and says whether it did. The
/// accounts and their sign-ins go. What the machines said they trust stays, and so do the phones'
/// push addresses. The Apps register again with their own keys, under the ids the machines know.
fn drop_accounts(db: &mut Connection) -> rusqlite::Result<bool> {
    let had = ["accounts", "sessions", "app_links"].into_iter().any(|table| table_exists(db, table).unwrap_or(false))
        || has_column(db, "machines", "account_id")?
        || has_column(db, "apps", "account_id")?
        || has_column(db, "push_tokens", "account_id")?;
    if !had {
        return Ok(false);
    }
    let tx = db.transaction()?;
    tx.execute_batch("DROP TABLE IF EXISTS accounts; DROP TABLE IF EXISTS sessions;")?;
    if has_column(&tx, "machines", "account_id")? {
        tx.execute_batch("DROP INDEX IF EXISTS machines_account; ALTER TABLE machines DROP COLUMN account_id;")?;
    }
    // An App was known only by its account. It has no key here yet, so it registers anew.
    if has_column(&tx, "apps", "account_id")? {
        tx.execute_batch("DROP TABLE apps;")?;
    }
    if has_column(&tx, "push_tokens", "account_id")? {
        tx.execute_batch(
            "CREATE TABLE push_tokens_kept (
                 app_id TEXT PRIMARY KEY, kind TEXT NOT NULL, token TEXT NOT NULL, updated_at INTEGER NOT NULL);
             INSERT INTO push_tokens_kept SELECT app_id, kind, token, updated_at FROM push_tokens;
             DROP TABLE push_tokens;
             ALTER TABLE push_tokens_kept RENAME TO push_tokens;",
        )?;
    }
    // Each machine's own word on which Apps it trusts carries over.
    if table_exists(&tx, "app_links")? {
        tx.execute_batch(
            "INSERT OR IGNORE INTO links (owner_id, peer_id) SELECT machine_id, app_id FROM app_links;
             DROP TABLE app_links;",
        )?;
    }
    tx.commit()?;
    Ok(true)
}

/// One row, or none. The statement is prepared once and kept, which matters
/// for the lookups every call makes.
pub(crate) fn row<T>(
    db: &Connection,
    query: &str,
    values: impl rusqlite::Params,
    read: impl FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> rusqlite::Result<Option<T>> {
    db.prepare_cached(query)?.query_row(values, read).optional()
}

/// Brings a database from an earlier version up to date. Existing rows are kept.
pub(crate) fn add_column(db: &Connection, table: &str, column: &str, definition: &str) -> rusqlite::Result<()> {
    if !has_column(db, table, column)? {
        db.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"))?;
    }
    Ok(())
}

fn has_column(db: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    let present: i64 = db.query_row(
        "SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name = ?2",
        params![table, column],
        |row| row.get(0),
    )?;
    Ok(present > 0)
}

pub(crate) fn table_exists(db: &Connection, table: &str) -> rusqlite::Result<bool> {
    let found: i64 = db.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [table],
        |row| row.get(0),
    )?;
    Ok(found > 0)
}

/// The devices `owner` takes messages from, as it last said.
pub(crate) fn links_of(db: &Connection, owner: &str) -> rusqlite::Result<HashSet<String>> {
    db.prepare_cached("SELECT peer_id FROM links WHERE owner_id = ?1")?.query_map([owner], |row| row.get(0))?.collect()
}

/// Replaces what `owner` takes messages from, unless it said the same before. Says whether it wrote.
pub(crate) fn set_links(db: &mut Connection, owner: &str, peers: &HashSet<String>) -> rusqlite::Result<bool> {
    if links_of(db, owner)? == *peers {
        return Ok(false);
    }
    let tx = db.transaction()?;
    tx.execute("DELETE FROM links WHERE owner_id = ?1", [owner])?;
    for peer in peers {
        tx.execute("INSERT INTO links (owner_id, peer_id) VALUES (?1, ?2)", params![owner, peer])?;
    }
    tx.commit()?;
    Ok(true)
}

/// Whether two machines are both paired with one App: an App that each of them names, and that
/// names each of them. A room's machines are, since the App that made the room holds them all, so
/// one that missed the room's record still hears of it from the others.
pub(crate) fn share_an_app(db: &Connection, one: &str, other: &str) -> rusqlite::Result<bool> {
    Ok(db
        .prepare_cached(
            "SELECT 1 FROM links mine
             JOIN apps ON apps.id = mine.peer_id
             JOIN links back ON back.owner_id = mine.peer_id AND back.peer_id = mine.owner_id
             JOIN links theirs ON theirs.owner_id = ?2 AND theirs.peer_id = mine.peer_id
             JOIN links named ON named.owner_id = mine.peer_id AND named.peer_id = ?2
             WHERE mine.owner_id = ?1 LIMIT 1",
        )?
        .query_row(params![one, other], |_| Ok(()))
        .optional()?
        .is_some()
        && one != other)
}

/// Whether two devices name each other, which is what lets a message pass between them.
pub(crate) fn paired(db: &Connection, one: &str, other: &str) -> rusqlite::Result<bool> {
    let both: i64 = db.prepare_cached(
        "SELECT COUNT(*) FROM links WHERE (owner_id = ?1 AND peer_id = ?2) OR (owner_id = ?2 AND peer_id = ?1)",
    )?
    .query_row(params![one, other], |row| row.get(0))?;
    Ok(one != other && both == 2)
}

/// Devices that never paired are kept for seven days before pruning.
pub(crate) const UNPAIRED_TTL_SECONDS: i64 = 7 * 24 * 3600;
/// Devices with a one-sided link (such as legacy upgrades or partially synced pairings)
/// are kept for ninety days from the machine's last activity.
pub(crate) const ONE_SIDED_LINK_TTL_SECONDS: i64 = 90 * 24 * 3600;

/// Removes devices that never paired, along with stale links, push tokens, and expired claims.
/// Mutually paired devices are never removed.
pub(crate) fn prune_unpaired(db: &mut Connection, now: i64) -> rusqlite::Result<()> {
    let unpaired_cutoff = now - UNPAIRED_TTL_SECONDS;
    let linked_cutoff = now - ONE_SIDED_LINK_TTL_SECONDS;
    let tx = db.transaction()?;

    // Keep a machine if mutually linked, seen within 7 days, or has any link and seen within 90 days.
    let stale_machines: Vec<String> = {
        let mut statement = tx.prepare(
            "SELECT id FROM machines
             WHERE last_seen < ?1
               AND NOT EXISTS (
                   SELECT 1 FROM links a JOIN links b
                   ON a.owner_id = b.peer_id AND a.peer_id = b.owner_id
                   WHERE a.owner_id = machines.id
               )
               AND NOT (
                   last_seen >= ?2
                   AND EXISTS (SELECT 1 FROM links l WHERE l.owner_id = machines.id OR l.peer_id = machines.id)
               )",
        )?;
        let rows = statement.query_map(params![unpaired_cutoff, linked_cutoff], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for id in &stale_machines {
        tx.execute("DELETE FROM links WHERE owner_id = ?1", [id])?;
        tx.execute("DELETE FROM pairing_claims WHERE machine_id = ?1", [id])?;
        tx.execute("DELETE FROM machines WHERE id = ?1", [id])?;
    }

    // Keep an App if mutually linked, created within 7 days, or named by a machine seen within 90 days.
    let stale_apps: Vec<String> = {
        let mut statement = tx.prepare(
            "SELECT id FROM apps
             WHERE created_at < ?1
               AND NOT EXISTS (
                   SELECT 1 FROM links a JOIN links b
                   ON a.owner_id = b.peer_id AND a.peer_id = b.owner_id
                   WHERE a.owner_id = apps.id
               )
               AND NOT EXISTS (
                   SELECT 1 FROM links l JOIN machines m
                   ON m.id = l.owner_id
                   WHERE l.peer_id = apps.id AND m.last_seen >= ?2
               )",
        )?;
        let rows = statement.query_map(params![unpaired_cutoff, linked_cutoff], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for id in &stale_apps {
        tx.execute("DELETE FROM links WHERE owner_id = ?1", [id])?;
        tx.execute("DELETE FROM push_tokens WHERE app_id = ?1", [id])?;
        tx.execute("DELETE FROM apps WHERE id = ?1", [id])?;
    }

    // Drop pairing claims whose machine is gone or whose pairing code has expired.
    tx.execute(
        "DELETE FROM pairing_claims
         WHERE NOT EXISTS (SELECT 1 FROM machines m WHERE m.id = pairing_claims.machine_id)
            OR EXISTS (
                SELECT 1 FROM machines m
                WHERE m.id = pairing_claims.machine_id
                  AND (m.pairing_expires IS NULL OR m.pairing_expires < ?1)
            )",
        [now],
    )?;

    tx.commit()?;
    Ok(())
}
