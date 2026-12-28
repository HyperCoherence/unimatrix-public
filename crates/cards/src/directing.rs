//! A Director's work on the board: the cards it handed out, each to an agent of its own, batch by batch, and where
//! each stands, from waiting in Next to Done and merged. The owner's switch on the Director is the standing approval;
//! each card keeps what it was handed out as, its grant: the brief's fingerprint, the agent program and model, whether
//! it is a check card, its batch and repository, the fix rounds left and how long it may wait, and while it runs
//! beside others, its worktree and branch. A card may name the cards it waits for, in place of the batches before it.
//! The Bridge Service runs the agents. This keeps
//! what it needs to carry on after a restart, and what the board shows of it.

use super::*;
use unimatrix_protocol::{sha256_hex, CardCheck};

/// Waits in Next for its turn.
pub const WAITING: &str = "waiting";
/// Its agent is at work on it, or on a fix.
pub const WORKING: &str = "working";
/// It waits for the Director's verdict: an implementation card whose agent's turn failed, was stopped or left it
/// unfinished, or a check card that ran.
pub const REVIEW: &str = "review";
/// It is through, and in Done: its agent ended its turn well, or the Director gave its verdict.
pub const DONE: &str = "done";
/// It waits for the owner: they stepped in, its fix rounds ran out, or the Director gave no verdict.
pub const OWNERS: &str = "owner";

/// How many times the Director may send an agent back to fix its work on one card.
pub const FIX_ROUNDS: i64 = 2;
/// Implementation corrections requested by a check, separate from review and merge conflicts.
pub const CHECK_FIX_ROUNDS: i64 = 3;
/// The most cards one hand_out takes.
const MOST_AT_ONCE: usize = 20;
/// The most cards of one Director's that run side by side, each in a worktree of its own, while the owner set no other
/// number: see [`CardStore::cards_at_once`].
pub const SIDE_BY_SIDE: usize = 4;

/// A card's branch was merged onto the branch its repository is on.
pub const MERGED: &str = "merged";
/// Merging a card's branch ran into a conflict. The other branches of its batch are merged all the same, and the next batch
/// waits until it is resolved.
pub const CONFLICT: &str = "conflict";
/// Merging a card's branch waits for uncommitted changes in its repository that the merge would overwrite. The other
/// branches of its batch are merged meanwhile.
pub const MERGE_WAITS: &str = "waits";

/// What a card covered before checks noted which check covers each card: nothing starts a check for it.
pub const COVERED_BEFORE: &str = "before";

/// The states a card is the Director's in, as SQL.
pub(crate) const ACTIVE: &str = "('waiting', 'working', 'review')";
/// The states in which a card holds its project's folder: its agent is at work, or it waits for the Director's verdict.
pub(crate) const HELD: &str = "('working', 'review')";

/// Whether the work of the card `$id` is in, as SQL: it was once, which a later fix doesn't take back, or the card is in
/// Done on the board with nothing of it still the Director's, the owner's or to be merged.
macro_rules! is_in {
    ($id:literal) => {
        concat!(
            "(EXISTS (SELECT 1 FROM directed n WHERE n.task_id = ",
            $id,
            " AND n.landed = 1) OR (EXISTS (SELECT 1 FROM tasks g WHERE g.id = ",
            $id,
            " AND g.lane = 'done') AND NOT EXISTS (SELECT 1 FROM directed n WHERE n.task_id = ",
            $id,
            " AND (n.state != 'done' OR (n.branch IS NOT NULL AND COALESCE(n.merge, '') != 'merged')))))"
        )
    };
}
pub(crate) use is_in;

/// The cards the row `d` of `directed` names in its `after` that are not in yet, as SQL: a JSON list of their ids.
macro_rules! still_after {
    () => {
        concat!(
            "(SELECT json_group_array(a.value) FROM json_each(COALESCE(d.after_cards, '[]')) a WHERE NOT ",
            $crate::directing::is_in!("a.value"),
            ")"
        )
    };
}
pub(crate) use still_after;

pub(crate) fn create_table(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS directed (
             task_id TEXT PRIMARY KEY,
             project_id TEXT NOT NULL,
             director_card TEXT NOT NULL,
             position INTEGER NOT NULL,
             harness TEXT,
             model TEXT,
             brief_sha TEXT NOT NULL,
             state TEXT NOT NULL,
             agent_card TEXT,
             start_tree TEXT,
             start_head TEXT,
             fingerprint TEXT,
             fixes_left INTEGER NOT NULL DEFAULT 2,
             round_at INTEGER,
             reported INTEGER NOT NULL DEFAULT 0,
             reminded INTEGER NOT NULL DEFAULT 0,
             crowded INTEGER NOT NULL DEFAULT 0,
             granted_by TEXT NOT NULL,
             expires_at INTEGER NOT NULL,
             created_at INTEGER NOT NULL,
             updated_at INTEGER NOT NULL,
             is_check INTEGER NOT NULL DEFAULT 0,
             check_fixes_left INTEGER NOT NULL DEFAULT 3,
             last_fix_from_check INTEGER NOT NULL DEFAULT 0,
             independent_of TEXT
         );
         CREATE INDEX IF NOT EXISTS directed_by_project ON directed (project_id, state, position);
         CREATE INDEX IF NOT EXISTS directed_by_agent ON directed (agent_card);",
    )?;
    // A check card, whose agent builds and runs the checks rather than change the code. Every card handed out
    // before there were check cards was written to change the code.
    add_column(db, "directed", "is_check", "INTEGER NOT NULL DEFAULT 0")?;
    // Batches: the cards of one run side by side, each in a worktree of its own on a branch of its own, and all are
    // merged before the next batch starts. A card handed out before batches is a batch of its own, in its turn.
    add_column(db, "directed", "batch", "INTEGER")?;
    add_column(db, "directed", "folder", "TEXT")?;
    add_column(db, "directed", "worktree", "TEXT")?;
    add_column(db, "directed", "branch", "TEXT")?;
    add_column(db, "directed", "merge", "TEXT")?;
    add_column(db, "directed", "merge_head", "TEXT")?;
    db.execute_batch("UPDATE directed SET batch = position WHERE batch IS NULL")?;
    // The check card that covers an implementation card, once one does. A card that ended before this was noted is
    // covered already, so no check starts for old work.
    let noted = crate::db::has_column(db, "directed", "covered_by")?;
    add_column(db, "directed", "covered_by", "TEXT")?;
    if !noted {
        db.execute(&format!("UPDATE directed SET covered_by = ?1 WHERE covered_by IS NULL AND is_check = 0 AND state NOT IN {ACTIVE}"), [COVERED_BEFORE])?;
    }
    // A check card whose brief the Bridge Service wrote, and writes again as it starts.
    add_column(db, "directed", "bridge_brief", "INTEGER NOT NULL DEFAULT 0")?;
    // What its check sent it back to fix, until its agent has it, and that check, until it runs again.
    add_column(db, "directed", "fix_text", "TEXT")?;
    add_column(db, "directed", "check_fix", "TEXT")?;
    // Its commits, a line each as `hash subject`, and the files its rounds changed, a line each.
    add_column(db, "directed", "commits", "TEXT")?;
    add_column(db, "directed", "files", "TEXT")?;
    add_column(db, "directed", "allow_fallback", "INTEGER NOT NULL DEFAULT 0")?;
    add_column(db, "directed", "quota_hold", "TEXT")?;
    add_column(db, "directed", "quota_fix", "TEXT")?;
    // The worktree it last had, kept once that is gone.
    add_column(db, "directed", "ran_in", "TEXT")?;
    // The cards it waits for in place of the batches before it, as a JSON list of their ids. None for a card that runs
    // by its batch, as every card from before this does.
    add_column(db, "directed", "after_cards", "TEXT")?;
    let tx = db.unchecked_transaction()?;
    // Its work was in once, merged or done in the repository itself. A later fix doesn't take that back. A card that was
    // done before this was noted has its work in, unless its branch is still to be merged.
    let fresh = !crate::db::has_column(&tx, "directed", "landed")?;
    add_column(&tx, "directed", "landed", "INTEGER NOT NULL DEFAULT 0")?;
    if fresh {
        tx.execute("UPDATE directed SET landed = 1 WHERE state = 'done' AND (branch IS NULL OR merge = 'merged')", [])?;
    }
    let fresh = !crate::db::has_column(&tx, "directed", "check_fixes_left")?;
    add_column(&tx, "directed", "check_fixes_left", "INTEGER NOT NULL DEFAULT 3")?;
    add_column(&tx, "directed", "last_fix_from_check", "INTEGER NOT NULL DEFAULT 0")?;
    add_column(&tx, "directed", "independent_of", "TEXT")?;
    if fresh {
        tx.execute("UPDATE directed SET check_fixes_left = 2, last_fix_from_check = 1 WHERE is_check = 0 AND check_fix IS NOT NULL", [])?;
    }
    // A check card that holds back what comes after it until it is in Done. Checks from before this hold nothing back.
    let fresh = !crate::db::has_column(&tx, "directed", "barrier")?;
    add_column(&tx, "directed", "barrier", "INTEGER NOT NULL DEFAULT 0")?;
    // The Director had a look at a card that is through. One that ended before this was noted had its verdict.
    add_column(&tx, "directed", "looked", "INTEGER NOT NULL DEFAULT 0")?;
    // A card that was through and went back to its agent for a fix: it runs and is merged beside the batches.
    add_column(&tx, "directed", "apart", "INTEGER NOT NULL DEFAULT 0")?;
    // A card changed again since the check that covers it began: the next check covers that.
    add_column(&tx, "directed", "after_check", "INTEGER NOT NULL DEFAULT 0")?;
    if fresh {
        tx.execute(&format!("UPDATE directed SET looked = 1, reported = 1 WHERE state NOT IN {ACTIVE}"), [])?;
        tx.execute("UPDATE directed SET apart = 1 WHERE is_check = 0 AND check_fix IS NOT NULL", [])?;
    }
    normalize_closed(&tx)?;
    tx.commit()?;
    Ok(())
}

/// A card the Director handed out, and where it stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Directed {
    pub task: Uuid,
    pub project: Uuid,
    /// The Director's conversation.
    pub director: Uuid,
    pub title: String,
    pub harness: Option<Harness>,
    pub model: Option<String>,
    pub allow_fallback: bool,
    pub quota_hold: Option<String>,
    pub quota_fix: Option<String>,
    /// A check card: its agent builds the project and runs the checks for the cards before it, and changes no
    /// code. Otherwise an implementation card, whose agent writes code and tests and runs nothing.
    pub check: bool,
    pub state: String,
    /// The conversation of the agent it was handed to, once it started.
    pub agent: Option<Uuid>,
    /// The folder as git saw it when the agent began: a tree of everything in it, and the commit it was on.
    pub start_tree: Option<String>,
    pub start_head: Option<String>,
    /// The folder's tree when the agent's turn ended, which a verdict on it holds to.
    pub fingerprint: Option<String>,
    pub fixes_left: i64,
    /// When its agent began the work under way, or its last round.
    pub round_at: Option<i64>,
    /// The Director was told of its work.
    pub reported: bool,
    /// The Director was reminded once to give its verdict.
    pub reminded: bool,
    /// Something else changed the folder while it was the Director's.
    pub crowded: bool,
    /// The press that let the Director hand work out.
    pub granted_by: String,
    pub expires_at: i64,
    /// The brief it was handed out with, as [`brief_sha`] holds it.
    pub brief_sha: String,
    /// Its batch, as the Card store numbers them for the project: batches run in this order, and the cards of one
    /// side by side. How many cards the batch has, whatever became of them.
    pub batch: i64,
    pub batch_size: i64,
    /// The repository it works in, when the Director named one other than the project's folder.
    pub folder: Option<String>,
    /// The worktree it works in, and its branch there, while it runs side by side with others of its batch.
    pub worktree: Option<String>,
    pub branch: Option<String>,
    /// Whether its branch was merged ([`MERGED`]), ran into a conflict ([`CONFLICT`]) or waits for uncommitted changes
    /// in its repository ([`MERGE_WAITS`]). A card its check sent back keeps [`MERGED`] until it has a worktree again,
    /// which says that it ran in one.
    pub merge: Option<String>,
    /// For a conflict, the commit its repository was on when it came. For a merge that waits, the files it waits for, a
    /// line each, as git names them from the top of the repository; none when git named no reason in a file. An earlier
    /// version kept a tree's hash there, which names no file.
    pub merge_head: Option<String>,
    /// For an implementation card, the check card that covers it, or [`COVERED_BEFORE`].
    pub covered_by: Option<String>,
    /// For a check card, whether the Bridge Service wrote its brief, which it writes again as it starts.
    pub bridge_brief: bool,
    /// What its check sent it back to fix, until its agent has it, and that check card, until it runs again.
    pub fix_text: Option<String>,
    pub check_fix: Option<Uuid>,
    /// Its commits, a line each as `hash subject`, and the files its rounds changed, a line each.
    pub commits: Option<String>,
    pub files: Option<String>,
    pub check_fixes_left: i64,
    pub last_fix_from_check: bool,
    pub independent_of: Option<Uuid>,
    /// For a check card, whether what comes after it waits until it is in Done.
    pub barrier: bool,
    /// The Director had a look at the work, since it was last done.
    pub looked: bool,
    /// It was through once and went back to its agent for a fix: it runs and is merged beside the batches.
    pub apart: bool,
    /// A check has the folder, or waits only for that: no implementation card starts there.
    pub check_waits: bool,
    /// The worktree it last had, also once that is gone: one sent back gets it anew there, where its agent's session
    /// began. None for a card that never had one, or whose last one is from before this was kept.
    pub ran_in: Option<String>,
    /// The cards it waits for in place of the batches before it, and those of them that are not in yet. None for a card
    /// that runs by its batch.
    pub after: Option<Vec<Uuid>>,
    pub still_after: Vec<Uuid>,
}

impl Directed {
    /// Whether it waits to start again with the agent it had: sent back for a fix, or a check to run again.
    pub fn rerun(&self) -> bool {
        self.state == WAITING && self.agent.is_some()
    }

    /// Whether it waits for its first start.
    pub fn unstarted(&self) -> bool {
        self.state == WAITING && self.agent.is_none()
    }

    /// Its commits, as `hash subject`.
    pub fn commit_lines(&self) -> Vec<&str> {
        self.commits.as_deref().unwrap_or_default().lines().map(str::trim).filter(|line| !line.is_empty()).collect()
    }

    /// The files its rounds changed.
    pub fn file_list(&self) -> Vec<&str> {
        self.files.as_deref().unwrap_or_default().lines().map(str::trim).filter(|line| !line.is_empty()).collect()
    }

    /// The uncommitted files in its repository that its merge waits for, when it waits for any.
    pub fn waits_for(&self) -> Vec<String> {
        if self.merge.as_deref() != Some(MERGE_WAITS) {
            return Vec::new();
        }
        self.merge_head.as_deref().unwrap_or_default().lines().filter(|line| !line.is_empty()).map(str::to_string).collect()
    }

    /// Whether its branch is still to be merged.
    pub fn unmerged(&self) -> bool {
        self.branch.is_some() && self.merge.as_deref() != Some(MERGED)
    }

    /// Whether a fix of it is under way: it waits for its agent, is at work, or is not merged yet.
    pub fn on_fix(&self) -> bool {
        matches!(self.state.as_str(), WAITING | WORKING | REVIEW) || (self.state == DONE && (self.unmerged() || self.fix_text.is_some()))
    }

    /// Which round of work its agent is on: including both kinds of fixes.
    pub fn round(&self) -> i64 {
        1 + (FIX_ROUNDS - self.fixes_left) + (CHECK_FIX_ROUNDS - self.check_fixes_left)
    }

    pub fn fix_label(&self) -> String {
        if self.last_fix_from_check {
            format!("check fix round {} of {CHECK_FIX_ROUNDS}", CHECK_FIX_ROUNDS - self.check_fixes_left)
        } else {
            format!("fix round {} of {FIX_ROUNDS}", FIX_ROUNDS - self.fixes_left)
        }
    }

    /// Whether it runs in a worktree of its own: beside other cards of its batch, or while a check has the folder or
    /// waits for it. One that has its worktree stays in it, also once the last card beside it moved to another batch.
    pub fn side_by_side(&self) -> bool {
        (self.batch_size > 1 || self.worktree.is_some() || self.check_waits) && !self.check
    }

    /// The folder its agent works in: its worktree while it has one, else its repository.
    pub fn work_folder<'a>(&'a self, project_folder: &'a str) -> &'a str {
        self.worktree.as_deref().or(self.folder.as_deref()).unwrap_or(project_folder)
    }

    /// The repository its work lands in: the one the Director named, else the project's folder.
    pub fn repository<'a>(&'a self, project_folder: &'a str) -> &'a str {
        self.folder.as_deref().unwrap_or(project_folder)
    }
}

/// One card to hand out, with the agent program and model that carry it out when the Director names them,
/// whether it is a check card, its batch as the Director numbered it in that hand-out, the cards it waits for in place
/// of the batches before it, when the Director names them, and the repository it works in when not the project's folder.
#[derive(Clone, Debug, Default)]
pub struct HandOut {
    pub task: Uuid,
    pub harness: Option<Harness>,
    pub model: Option<String>,
    pub allow_fallback: bool,
    pub quota_hold: Option<String>,
    pub check: bool,
    pub batch: Option<i64>,
    pub after: Option<Vec<Uuid>>,
    pub folder: Option<String>,
}

const COLUMNS: &str = concat!("d.task_id, d.project_id, d.director_card, t.title, d.harness, d.model, d.state, d.agent_card, d.start_tree, d.start_head,
    d.fingerprint, d.fixes_left, d.round_at, d.reported, d.reminded, d.crowded, d.granted_by, d.expires_at, d.brief_sha, d.is_check,
    d.batch, (SELECT COUNT(*) FROM directed b WHERE b.project_id = d.project_id AND b.batch = d.batch), d.folder, d.worktree, d.branch, d.merge, d.merge_head,
    d.covered_by, d.bridge_brief, d.fix_text, d.check_fix, d.commits, d.files, d.allow_fallback, d.quota_hold, d.quota_fix, d.check_fixes_left, d.last_fix_from_check, d.independent_of,
    d.barrier, d.looked, d.apart, EXISTS (SELECT 1 FROM directed k WHERE k.project_id = d.project_id AND k.is_check = 1 AND (k.state IN ('working', 'review')
        OR (k.state = 'waiting' AND NOT EXISTS (SELECT 1 FROM directed c WHERE c.covered_by = k.task_id AND c.is_check = 0 AND (c.state IN ('waiting', 'working', 'review')
            OR (c.state = 'done' AND ((c.branch IS NOT NULL AND COALESCE(c.merge, '') != 'merged') OR c.fix_text IS NOT NULL))))))), d.ran_in,
    d.after_cards, ", still_after!());
const TABLES: &str = "directed d JOIN tasks t ON t.id = d.task_id";

fn id(text: Option<String>) -> Option<Uuid> {
    text.and_then(|text| text.parse().ok())
}

/// A JSON list of card ids, as `after_cards` keeps them.
pub(crate) fn ids(text: &str) -> Vec<Uuid> {
    serde_json::from_str::<Vec<String>>(text).unwrap_or_default().iter().filter_map(|id| id.parse().ok()).collect()
}

/// The same, to keep.
fn ids_text(ids: &[Uuid]) -> String {
    serde_json::Value::from(ids.iter().map(Uuid::to_string).collect::<Vec<_>>()).to_string()
}

fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Directed> {
    Ok(Directed {
        task: id(row.get(0)?).unwrap_or_default(),
        project: id(row.get(1)?).unwrap_or_default(),
        director: id(row.get(2)?).unwrap_or_default(),
        title: row.get(3)?,
        harness: row.get::<_, Option<String>>(4)?.as_deref().and_then(Harness::parse),
        model: row.get(5)?,
        check: row.get(19)?,
        state: row.get(6)?,
        agent: id(row.get(7)?),
        start_tree: row.get(8)?,
        start_head: row.get(9)?,
        fingerprint: row.get(10)?,
        fixes_left: row.get(11)?,
        round_at: row.get(12)?,
        reported: row.get(13)?,
        reminded: row.get(14)?,
        crowded: row.get(15)?,
        granted_by: row.get(16)?,
        expires_at: row.get(17)?,
        brief_sha: row.get(18)?,
        batch: row.get::<_, Option<i64>>(20)?.unwrap_or_default(),
        batch_size: row.get(21)?,
        folder: row.get(22)?,
        worktree: row.get(23)?,
        branch: row.get(24)?,
        merge: row.get(25)?,
        merge_head: row.get(26)?,
        covered_by: row.get(27)?,
        bridge_brief: row.get(28)?,
        fix_text: row.get(29)?,
        check_fix: id(row.get(30)?),
        commits: row.get(31)?,
        files: row.get(32)?,
        allow_fallback: row.get(33)?,
        quota_hold: row.get(34)?,
        quota_fix: row.get(35)?,
        check_fixes_left: row.get(36)?,
        last_fix_from_check: row.get(37)?,
        independent_of: id(row.get(38)?),
        barrier: row.get(39)?,
        looked: row.get(40)?,
        apart: row.get(41)?,
        check_waits: row.get(42)?,
        ran_in: row.get(43)?,
        after: row.get::<_, Option<String>>(44)?.as_deref().map(ids),
        still_after: ids(&row.get::<_, String>(45)?),
    })
}

/// Why the Bridge selected an agent. Repeat the selection under the same lock as close.
#[derive(Clone, Copy)]
pub enum Retirement {
    Board { project: Uuid, led: bool, task: Uuid },
    Research { director: Uuid },
}

impl Retirement {
    pub(crate) fn eligible(self, db: &Connection, agent: &str) -> rusqlite::Result<bool> {
        match self {
            Self::Board { project, led, task } => db.prepare(&through_sql())?.exists(params![project.to_string(), led, agent, task.to_string()]),
            Self::Research { director } => db.prepare(&research_sql())?.exists(params![director.to_string(), agent]),
        }
    }
}

// A direct ask is linked before the post is written. Keep both conversations during that gap. A question put to it that is
// open holds it, and so does an answer to its own that it was not told yet. Its own question, still open, does not.
const IDLE: &str = "c.stage IN ('drafting', 'your_turn') AND COALESCE(c.stepped_in, 0) = 0 AND c.ask = '' AND c.terminal = 0
    AND NOT EXISTS (SELECT 1 FROM messages m WHERE m.card_id = c.id AND m.queued = 1)
    AND NOT EXISTS (SELECT 1 FROM instructions i WHERE i.card_id = c.id AND i.state = 'pending')
    AND NOT EXISTS (SELECT 1 FROM quota_spawns q WHERE q.asker = c.id)
    AND NOT EXISTS (SELECT 1 FROM tasks w WHERE w.card_id = c.id AND w.lane != 'done' AND w.archived_at IS NULL)
    AND NOT EXISTS (SELECT 1 FROM room_ask_cards k LEFT JOIN room_asks a ON a.post_id = k.post_id
        WHERE (k.asked_card = c.id OR k.card_id = c.id) AND (a.state IS NULL OR (k.asked_card = c.id AND a.state = 'open')
               OR (k.card_id = c.id AND a.state != 'open' AND a.reported = 0)))";

/// Whether the row `directed` of a card changed again after its check began, and that check is through: the next one
/// covers it.
fn changed_since(directed: &str) -> String {
    format!("{directed}.after_check = 1 AND NOT EXISTS (SELECT 1 FROM directed k WHERE k.task_id = {directed}.covered_by AND k.state IN {ACTIVE})")
}

/// The cards of the project ?1 that nothing more is expected of, as `finished`, ?2 being whether its Director is on.
/// `terminal` are those done, merged and with no fix to come. One the Director looked at is finished, whatever its check
/// does: a fix brings its agent back from History. One nobody looked at is once its check passed.
fn finished_sql() -> String {
    format!("WITH terminal AS (
        SELECT d.task_id, d.agent_card, d.state, d.is_check, d.looked, CASE WHEN {} THEN NULL ELSE d.covered_by END AS covered_by, t.archived_at
        FROM directed d JOIN tasks t ON t.id = d.task_id AND t.card_id = d.agent_card AND t.project_id = d.project_id
        WHERE d.project_id = ?1 AND (t.lane = 'done' OR (d.is_check = 1 AND t.archived_at IS NOT NULL)) AND d.state = 'done'
          AND (d.branch IS NULL OR d.merge = 'merged')
          AND d.fix_text IS NULL AND d.quota_fix IS NULL AND d.quota_hold IS NULL
    ), finished AS (
        SELECT d.task_id, d.agent_card FROM terminal d
        WHERE d.is_check = 1 OR d.looked = 1
           OR (d.covered_by IS NULL AND (?2 = 0 OR d.archived_at IS NOT NULL))
           OR (d.covered_by IS NOT NULL AND (
               NOT EXISTS (SELECT 1 FROM directed k WHERE k.task_id = d.covered_by)
               OR EXISTS (SELECT 1 FROM terminal k WHERE k.task_id = d.covered_by AND k.is_check = 1)))
    )", changed_since("d"))
}

fn through_sql() -> String {
    format!("{} SELECT f.task_id, c.id FROM finished f JOIN cards c ON c.id = f.agent_card
    WHERE (?3 IS NULL OR c.id = ?3) AND (?4 IS NULL OR f.task_id = ?4) AND {IDLE}
      AND NOT EXISTS (SELECT 1 FROM directed w WHERE w.agent_card = c.id
                      AND w.task_id NOT IN (SELECT task_id FROM finished))", finished_sql())
}

/// What the agent ?3 waits for while the rule above keeps it from History: a row only while it is idle and all its cards
/// are done.
fn waits_sql() -> String {
    format!("{} SELECT CASE WHEN d.branch IS NOT NULL AND COALESCE(d.merge, '') != 'merged' THEN 'merge'
               WHEN d.looked = 0 AND ?2 = 1 THEN 'director' ELSE 'check' END
        FROM directed d JOIN tasks t ON t.id = d.task_id AND t.card_id = d.agent_card AND t.lane = 'done' JOIN cards c ON c.id = d.agent_card
        WHERE d.project_id = ?1 AND c.id = ?3 AND {IDLE}
          AND d.task_id NOT IN (SELECT task_id FROM finished)
          AND ((d.branch IS NOT NULL AND COALESCE(d.merge, '') != 'merged') OR d.task_id IN (SELECT task_id FROM terminal))
          AND NOT EXISTS (SELECT 1 FROM directed w WHERE w.agent_card = c.id AND w.state != 'done')
        ORDER BY d.batch, d.position LIMIT 1", finished_sql())
}

/// Notes on the Card of an agent of a Director's what it waits for before it goes to History, by the rule that sends it
/// there ([`CardStore::through_agents`]). In this order: `merge` until its branch is merged, `director` until the
/// Director had a look at its work, and with the Director off, `check` until its check has passed. Nothing on one at
/// work, one whose card is the owner's or that the owner wrote to, and one that may go.
pub(crate) fn fill(db: &Connection, card: &mut CardView) -> rusqlite::Result<()> {
    if !card.director_agent || !matches!(card.stage(), Stage::Drafting | Stage::YourTurn) {
        return Ok(());
    }
    let led: bool = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM cards WHERE project_id = ?1 AND role = ?2 AND stage <> 'history' AND replaced_by IS NULL)",
        params![card.project_id, DIRECTOR],
        |row| row.get(0),
    )?;
    card.waits_for = db.query_row(&waits_sql(), params![card.project_id, led, card.id], |row| row.get(0)).optional()?;
    Ok(())
}

/// The agents the Director ?1 started to look something up that answered it. One whose own question is open is not through:
/// it may still follow up.
fn research_sql() -> String {
    format!("SELECT c.id FROM cards c JOIN cards parent ON parent.id = c.spawned_by
        WHERE parent.id = ?1 AND parent.role = 'director' AND (?2 IS NULL OR c.id = ?2) AND {IDLE}
          AND NOT EXISTS (SELECT 1 FROM directed d WHERE d.agent_card = c.id)
          AND NOT EXISTS (SELECT 1 FROM task_sessions s WHERE s.card_id = c.id)
          AND NOT EXISTS (SELECT 1 FROM room_ask_cards k JOIN room_asks a ON a.post_id = k.post_id
                          WHERE k.card_id = c.id AND a.state = 'open')
          AND EXISTS (SELECT 1 FROM room_ask_cards k JOIN room_asks a ON a.post_id = k.post_id
                      WHERE k.asked_card = c.id AND k.card_id = ?1 AND a.reported = 1)
          AND NOT EXISTS (SELECT 1 FROM room_ask_cards k JOIN room_asks a ON a.post_id = k.post_id
                          WHERE k.asked_card = c.id AND k.card_id = ?1 AND a.reported = 0)")
}

/// The cards of a project's Director that are not through: waiting, at work or in review, done in a worktree and not
/// merged yet or with a fix to come, or a check card others wait for that waits for the owner, until it is in Done.
const PENDING: &str = "(d.state IN ('waiting', 'working', 'review') OR (d.state = 'done' AND ((d.branch IS NOT NULL AND COALESCE(d.merge, '') != 'merged') OR d.fix_text IS NOT NULL))
    OR (d.is_check = 1 AND d.barrier = 1 AND d.state = 'owner' AND EXISTS (SELECT 1 FROM tasks w WHERE w.id = d.task_id AND w.lane != 'done' AND w.archived_at IS NULL)))";

/// Where a card waiting in a batch stands, as the board shows it: its batch's place among those not through yet, the
/// first being 1, and how many there are. A card that waits for a fix runs beside the batches, in none.
pub(crate) fn batch_place(db: &Connection, task: &str) -> rusqlite::Result<Option<(i64, i64)>> {
    let found: Option<(String, i64)> =
        db.query_row("SELECT project_id, batch FROM directed WHERE task_id = ?1 AND state = 'waiting' AND apart = 0 AND batch IS NOT NULL", [task], |row| Ok((row.get(0)?, row.get(1)?))).optional()?;
    let Some((project, batch)) = found else { return Ok(None) };
    let (place, of) = db.query_row(
        &format!(
            "SELECT COUNT(DISTINCT CASE WHEN d.batch <= ?2 THEN d.batch END), COUNT(DISTINCT d.batch) FROM directed d WHERE d.project_id = ?1 AND d.apart = 0 AND {PENDING}"
        ),
        params![project, batch],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    Ok(Some((place, of)))
}

/// Of the cards not through yet, in batch order, the batch whose turn it is: the first with an implementation card in
/// it. Checks and cards on a fix run beside it. None while that batch comes after a check others wait for, unless its
/// one card was released from that check.
fn current_batch(pending: &[Directed]) -> Option<i64> {
    let mut line = pending.iter().filter(|card| !card.check && !card.apart);
    let next = line.next()?;
    let Some(gate) = pending.iter().find(|card| card.check && card.barrier).filter(|gate| gate.batch < next.batch) else { return Some(next.batch) };
    let released = gate.state == OWNERS && next.independent_of == Some(gate.task) && next.batch == gate.batch + 1 && next.director == gate.director && next.batch_size == 1
        && !line.next().is_some_and(|other| other.batch == next.batch);
    released.then_some(next.batch)
}

/// Whether the waiting `card` may start by the rules, of the cards `pending` that are not through yet, in batch order: a
/// card on a fix at once, a check once the cards it covers are through and those it names in `after` are in, a card with
/// `after` once those are in and no check others wait for comes before it, and any other card once its batch has its
/// turn. Free places and a hold for its quota are for [`turns`] to look at.
fn can_start(card: &Directed, pending: &[Directed]) -> bool {
    if card.check {
        let check = card.task.to_string();
        return card.still_after.is_empty() && !pending.iter().any(|other| !other.check && other.covered_by.as_ref() == Some(&check));
    }
    if card.apart {
        return true;
    }
    if card.after.is_some() {
        return card.still_after.is_empty() && !pending.iter().any(|gate| gate.check && gate.barrier && gate.batch < card.batch && card.independent_of != Some(gate.task));
    }
    Some(card.batch) == current_batch(pending)
}

/// Of the cards not through yet, in batch order, those that wait to start and whose turn it is, a group at a time, with
/// how many of each may start now, where `places` run side by side. Cards on a fix: as many as fit beside those of them at work, those in a worktree
/// first. The batch whose turn it is and the cards with `after` whose cards are in: as many as fit beside those at work or
/// in review, whatever their batch. And one check, once the cards it covers are through.
fn turns(pending: Vec<Directed>, places: usize, locked: bool) -> [(Vec<Directed>, usize); 3] {
    let checking = pending.iter().any(|card| card.check && matches!(card.state.as_str(), WORKING | REVIEW));
    let fixing = pending.iter().filter(|card| !card.check && card.apart && card.state == WORKING).count();
    let running = pending.iter().filter(|card| !card.check && !card.apart && matches!(card.state.as_str(), WORKING | REVIEW)).count();
    // Held cards still count for dependencies and barriers, but use no places. Fixes and repeat checks keep their agents.
    let ready: Vec<bool> = pending.iter()
        .map(|card| card.state == WAITING && !(locked && card.unstarted()) && card.quota_hold.is_none() && can_start(card, &pending))
        .collect();
    let ready = pending.into_iter().zip(ready).filter_map(|(card, ready)| ready.then_some(card));
    let (checks, cards): (Vec<Directed>, Vec<Directed>) = ready.partition(|card| card.check);
    let (mut fixes, line): (Vec<Directed>, Vec<Directed>) = cards.into_iter().partition(|card| card.apart);
    fixes.sort_by_key(|card| card.merge.as_deref() != Some(MERGED) && card.worktree.is_none());
    [(fixes, places.saturating_sub(fixing)), (line, places.saturating_sub(running)), (checks, usize::from(!checking))]
}

/// Of the cards not through yet, in batch order, those that wait for each other, so none of them would ever start: what is
/// left once every card that isn't waiting or that may start is taken out, again and again, as if its work were in.
/// Places and holds for a quota pass, so they don't count.
fn stuck(mut pending: Vec<Directed>) -> Vec<Directed> {
    loop {
        let left: Vec<Uuid> = pending.iter().map(|card| card.task).collect();
        for card in &mut pending {
            card.still_after.retain(|id| left.contains(id));
        }
        let through: Vec<bool> = pending.iter().map(|card| card.state != WAITING || can_start(card, &pending)).collect();
        if !through.contains(&true) {
            return pending;
        }
        pending = pending.into_iter().zip(through).filter_map(|(card, through)| (!through).then_some(card)).collect();
    }
}

/// Refuses a change that leaves cards of `project` waiting for each other.
fn no_circle(db: &Connection, project: &str) -> Result<(), String> {
    let stuck = stuck(pending_of(db, project).map_err(|error| error.to_string())?);
    if stuck.is_empty() {
        return Ok(());
    }
    let titles: Vec<String> = stuck.iter().map(|card| format!("\u{201c}{}\u{201d}", card.title)).collect();
    Err(format!("{} would wait for each other, so none of them would start: give one an after that leaves the other out", titles.join(", ")))
}

/// Refuses the cards `after` that `task` names when it cannot wait for one of them: it has to be an implementation card
/// of `project` whose work is in, or that is on its way as the Director's, as one of `given`, those of the same hand-out,
/// is too.
fn may_wait_for(db: &Connection, project: &str, task: Uuid, after: &[Uuid], given: &[HandOut]) -> Result<(), String> {
    for &id in after {
        if id == task {
            return Err(format!("card {id} names itself in after"));
        }
        let task_id = id.to_string();
        let Some(named) = load_task(db, &task_id).map_err(|error| error.to_string())? else {
            return Err(format!("there is no card {id} on the board to name in after"));
        };
        if named.project_id != project {
            return Err(format!("card {id}, named in after, is not on this project's board"));
        }
        let held = query(db, "d.task_id = ?1", [&task_id]).map_err(|error| error.to_string())?.into_iter().next();
        let here = given.iter().find(|card| card.task == id);
        if here.map_or(held.as_ref().is_some_and(|held| held.check), |card| card.check) {
            return Err(format!("\u{201c}{}\u{201d} is a check card, and after names implementation cards: to hold work back until a check is green, use check with wait", named.title));
        }
        let landed: bool = db.query_row(concat!("SELECT ", is_in!("?1")), [&task_id], |row| row.get(0)).map_err(|error| error.to_string())?;
        if here.is_some() || landed || held.as_ref().is_some_and(|held| matches!(held.state.as_str(), WAITING | WORKING | REVIEW) || (held.state == DONE && held.unmerged())) {
            continue;
        }
        let stands = match held.as_ref().map(|held| held.state.as_str()) {
            Some(OWNERS) => "is with the owner",
            Some("closed") => "was closed with its branch not merged",
            _ => "is neither done nor handed out",
        };
        return Err(format!("\u{201c}{}\u{201d}, named in after, {stands}: hand it out too, or leave it out of after", named.title));
    }
    Ok(())
}

/// Of the cards not through yet, in batch order, those that may start now, where `places` run side by side.
fn next_of(pending: Vec<Directed>, places: usize, locked: bool) -> Vec<Directed> {
    turns(pending, places, locked).into_iter().flat_map(|(waiting, free)| waiting.into_iter().take(free)).collect()
}

/// The cards a check of `director`'s round in `project` would cover, as [`CardStore::round_to_check`] says. Empty while the
/// round is not through.
fn round_through(db: &Connection, project: &str, director: &str) -> rusqlite::Result<Vec<Directed>> {
    uncover_later(db)?;
    if !query(db, &format!("d.project_id = ?1 AND {PENDING} LIMIT 1"), [project])?.is_empty() {
        return Ok(Vec::new());
    }
    query(
        db,
        "d.project_id = ?1 AND d.director_card = ?2 AND d.is_check = 0 AND d.state = 'done' AND d.covered_by IS NULL AND t.archived_at IS NULL ORDER BY d.batch, d.position",
        params![project, director],
    )
}

/// The cards of a project not through yet, in the order their batches run.
fn pending_of(db: &Connection, project: &str) -> rusqlite::Result<Vec<Directed>> {
    query(db, &format!("d.project_id = ?1 AND {PENDING} ORDER BY d.batch, d.position"), [project])
}

fn query(db: &Connection, filter: &str, values: impl rusqlite::Params) -> rusqlite::Result<Vec<Directed>> {
    let mut statement = db.prepare(&format!("SELECT {COLUMNS} FROM {TABLES} WHERE {filter}"))?;
    let rows = statement.query_map(values, from_row)?.collect();
    rows
}

/// The titles of `cards`, each its id where the card is gone.
fn titles_of(db: &Connection, cards: &[Uuid]) -> rusqlite::Result<Vec<String>> {
    cards.iter().map(|card| Ok(db.query_row("SELECT title FROM tasks WHERE id = ?1", [card.to_string()], |row| row.get(0)).optional()?.unwrap_or_else(|| card.to_string()))).collect()
}

/// What a brief is held to once it is handed out.
pub fn brief_sha(brief: &str) -> String {
    sha256_hex(brief.trim().as_bytes())
}

/// Whether a card the owner checked still reads as they checked it: the same title, and the same brief or, for a card
/// that had none then and was not touched by someone who may only plan, any brief written since, such as the one the
/// Director writes for an idea. A brief from an agent no Director started took such a check off as it was written.
pub(crate) fn still_checked(title: &str, brief: &str, checked_title: Option<String>, checked_brief: Option<String>, needs_check: bool) -> bool {
    let (Some(checked_title), Some(checked_brief)) = (checked_title, checked_brief) else { return false };
    checked_title == sha256_hex(title.as_bytes())
        && (checked_brief == sha256_hex(brief.as_bytes()) || (!needs_check && checked_brief == sha256_hex(b"")))
}

/// The card the owner is about to check or uncheck, if they may: on this project's board, neither started nor done,
/// and reading as they read it.
fn checkable(db: &Connection, project: Uuid, check: &CardCheck) -> Result<TaskView, String> {
    let Some(task) = load_task(db, &check.task.to_string()).map_err(|error| error.to_string())? else { return Err("that card is no longer on the board".into()) };
    if task.archived_at.is_some() {
        return Err("that card is no longer on the board".into());
    }
    if task.project_id != project.to_string() {
        return Err("that card is on another project's board".into());
    }
    if !check.checked {
        return Ok(task);
    }
    if matches!(task.lane.as_str(), "in_progress" | "done" | "scheduled") {
        return Err("that card is under way or done already".into());
    }
    if check.title_sha256 != sha256_hex(task.title.as_bytes()) || check.brief_sha256 != sha256_hex(task.brief.as_bytes()) {
        return Err("it changed since you read it. Read it again.".into());
    }
    Ok(task)
}

/// A card the Director handed out goes back to To do, saying why, and is the Director's no more.
fn give_back(db: &Connection, task: &str, why: &str) -> rusqlite::Result<()> {
    let at = now();
    let project: Option<String> = db.query_row("SELECT project_id FROM tasks WHERE id = ?1", [task], |row| row.get(0)).optional()?;
    if let Some(project) = project {
        let position = next_position(db, &project, "todo")?;
        db.execute(
            "UPDATE tasks SET lane = 'todo', position = ?1, problem = ?2, updated_at = ?3 WHERE id = ?4 AND lane IN ('next', 'in_progress') AND archived_at IS NULL",
            params![position, unimatrix_protocol::cut(why, 300), at, task],
        )?;
    }
    forget(db, task)
}

/// A card is the Director's no more: one that never ran is forgotten, and the cards a check that never ran covered
/// are covered no more, so the round's check covers them.
fn forget(db: &Connection, task: &str) -> rusqlite::Result<()> {
    db.execute("UPDATE directed SET independent_of = NULL WHERE independent_of = ?1", [task])?;
    db.execute("DELETE FROM directed WHERE task_id = ?1", [task])?;
    db.execute("UPDATE directed SET covered_by = NULL, after_check = 0 WHERE covered_by = ?1", [task])?;
    Ok(())
}

/// A card that changed again after its check began was not checked as it is now: once that check is through, the next
/// one covers it.
fn uncover_later(db: &Connection) -> rusqlite::Result<()> {
    db.execute(&format!("UPDATE directed SET covered_by = NULL, after_check = 0 WHERE {}", changed_since("directed")), [])?;
    Ok(())
}

/// A card goes to Done on the board.
fn to_done(db: &Connection, task: &str, at: i64) -> rusqlite::Result<()> {
    let project: Option<String> = db.query_row("SELECT project_id FROM tasks WHERE id = ?1", [task], |row| row.get(0)).optional()?;
    let position = project.map(|project| next_position(db, &project, "done")).transpose()?.unwrap_or(1.0);
    db.execute(
        "UPDATE tasks SET lane = 'done', position = ?1, done_at = ?2, problem = NULL, ended = 'done', ended_at = ?2, updated_at = ?2 WHERE id = ?3 AND archived_at IS NULL",
        params![position, at, task],
    )?;
    Ok(())
}

/// A card in Done that the Director sent back waits in Next for its agent, once its branch is merged and its worktree
/// is gone, so both can be made anew.
fn reopen(db: &Connection, task: &str) -> rusqlite::Result<()> {
    let at = now();
    let moved = db.execute(
        "UPDATE directed SET state = 'waiting', fingerprint = NULL, reported = 0, reminded = 0, updated_at = ?1
         WHERE task_id = ?2 AND state = 'done' AND is_check = 0 AND fix_text IS NOT NULL AND worktree IS NULL AND branch IS NULL",
        params![at, task],
    )?;
    if moved > 0 {
        let project: String = db.query_row("SELECT project_id FROM tasks WHERE id = ?1", [task], |row| row.get(0))?;
        db.execute(
            "UPDATE tasks SET lane = 'next', position = ?1, problem = NULL, done_at = NULL, ended = NULL, ended_at = NULL, updated_at = ?2 WHERE id = ?3 AND archived_at IS NULL",
            params![next_position(db, &project, "next")?, at, task],
        )?;
    }
    Ok(())
}

/// A check card, `check` in `batch`, covers the implementation cards of its project before it that no check covers yet.
fn cover(db: &Connection, project: &str, check: &str, batch: i64) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE directed SET covered_by = ?1 WHERE project_id = ?2 AND is_check = 0 AND covered_by IS NULL AND batch < ?3 AND state IN ('waiting', 'working', 'review', 'done')",
        params![check, project, batch],
    )?;
    Ok(())
}

/// A check card of the Director's own, `check`, covers the implementation cards it names in `after` that no check covers
/// yet.
fn cover_named(db: &Connection, check: &str, after: &[Uuid]) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE directed SET covered_by = ?1 WHERE task_id IN (SELECT value FROM json_each(?2)) AND is_check = 0 AND covered_by IS NULL AND state IN ('waiting', 'working', 'review', 'done')",
        params![check, ids_text(after)],
    )?;
    Ok(())
}

/// A card moved on the board by someone other than its agent: one waiting its first start is taken back, and one at
/// work, in review or waiting to start again with its agent is the owner's from now on. One in Done goes back for no fix.
pub(crate) fn moved_by_hand(db: &Connection, task: &str, lane: &str) -> rusqlite::Result<()> {
    if db.query_row("SELECT 1 FROM directed WHERE task_id = ?1 AND state = 'waiting' AND agent_card IS NULL", [task], |_| Ok(())).optional()?.is_some() {
        forget(db, task)?;
    }
    db.execute(
        &format!("UPDATE directed SET state = 'owner', fix_text = NULL, updated_at = ?1 WHERE task_id = ?2 AND (state IN {HELD} OR (state = 'waiting' AND agent_card IS NOT NULL))"),
        params![now(), task],
    )?;
    db.execute("UPDATE directed SET fix_text = NULL WHERE task_id = ?1 AND state = 'done'", [task])?;
    if lane == "done" {
        close_owner(db, task)?;
    }
    Ok(())
}

fn close_owner(db: &Connection, task: &str) -> rusqlite::Result<()> {
    let closed = db.execute(
        "UPDATE directed SET state = CASE WHEN (branch IS NOT NULL OR worktree IS NOT NULL) AND COALESCE(merge, '') != 'merged' THEN 'closed' ELSE 'done' END,
         fix_text = NULL, quota_hold = NULL, quota_fix = NULL, check_fix = NULL, independent_of = NULL, reported = 1, looked = 1,
         covered_by = CASE WHEN is_check = 0 THEN COALESCE(covered_by, ?1) ELSE covered_by END, updated_at = ?2
         WHERE task_id = ?3 AND state = 'owner'", params![COVERED_BEFORE, now(), task])?;
    if closed > 0 {
        db.execute("UPDATE directed SET independent_of = NULL WHERE independent_of = ?1", [task])?;
        db.execute("UPDATE directed SET check_fix = NULL WHERE check_fix = ?1", [task])?;
    }
    Ok(())
}

fn normalize_closed(db: &Connection) -> rusqlite::Result<()> {
    for card in query(db, "d.state = 'owner' AND (t.lane = 'done' OR t.archived_at IS NOT NULL)", [])? {
        close_owner(db, &card.task.to_string())?;
    }
    Ok(())
}

impl CardStore {
    /// Why the owner's check on a card would not be taken, if it would not: so the App says so at once, before the
    /// signed press travels to the Bridge Service, which checks it again.
    pub fn checkable(&self, project: Uuid, check: &CardCheck) -> Result<(), String> {
        let db = self.db.lock().expect("database lock");
        checkable(&db, project, check).map(|_| ())
    }

    /// Checks a card for the Director of `project` to run, or takes the check back, once the Bridge Service has
    /// checked the owner's signature. The check holds while the card reads as they read it.
    pub fn set_check(&self, project: Uuid, check: &CardCheck) -> Result<TaskView, String> {
        let db = self.db.lock().expect("database lock");
        let task = checkable(&db, project, check)?;
        let at = now();
        let done = if check.checked {
            db.execute(
                "UPDATE tasks SET checked_title = ?1, checked_brief = ?2, checked_at = ?3, problem = NULL, updated_at = ?3 WHERE id = ?4",
                params![check.title_sha256, check.brief_sha256, at, task.id],
            )
        } else {
            db.execute("UPDATE tasks SET checked_title = NULL, checked_brief = NULL, checked_at = NULL, updated_at = ?1 WHERE id = ?2", params![at, task.id])
        };
        done.map_err(|error| error.to_string())?;
        let task = load_task(&db, &task.id).map_err(|error| error.to_string())?.expect("still there");
        drop(db);
        self.changed();
        Ok(task)
    }

    /// Hands `cards` out for the Director of `project`, whose conversation is `director`: each goes to Next, after
    /// what it handed out before, to start in turn with an agent of its own. Each must be on this project's board,
    /// in Ideas, To do or Next, with a brief that is not being written, and not handed out already. Its brief is held to
    /// as it is now. One with `after` waits for the cards it names in place of the batches before it. `granted_by` is the
    /// press that switched the Director on; a card not started by `expires_at` goes back to To do.
    pub fn hand_out(&self, project: Uuid, director: Uuid, cards: &[HandOut], granted_by: &str, expires_at: i64) -> Result<Vec<TaskView>, String> {
        if cards.is_empty() {
            return Err("name the cards to hand out".into());
        }
        if cards.len() > MOST_AT_ONCE {
            return Err(format!("hand out at most {MOST_AT_ONCE} cards at once"));
        }
        // Batches are numbered by the Director in each hand-out: every card gets one, or none does, and a check card
        // is a batch of its own.
        let numbered = cards.iter().filter(|card| card.batch.is_some()).count();
        if numbered != 0 && numbered != cards.len() {
            return Err("give every card a batch, or none: without batches the cards run one at a time, in the order given".into());
        }
        if cards.iter().any(|card| card.batch.is_some_and(|batch| batch < 1)) {
            return Err("number the batches from 1".into());
        }
        for card in cards.iter().filter(|card| card.check) {
            if card.batch.is_some() && cards.iter().any(|other| other.task != card.task && other.batch == card.batch) {
                return Err("a check card is a batch of its own: give it a number no other card has".into());
            }
        }
        let store = self.db.lock().expect("database lock");
        // Refused, a hand-out writes nothing.
        let db = store.unchecked_transaction().map_err(|error| error.to_string())?;
        uncover_later(&db).map_err(|error| error.to_string())?;
        let project = project.to_string();
        let mut seen: Vec<Uuid> = Vec::new();
        for card in cards {
            if seen.contains(&card.task) {
                return Err(format!("card {} is named twice", card.task));
            }
            seen.push(card.task);
            let Some(task) = load_task(&db, &card.task.to_string()).map_err(|error| error.to_string())? else {
                return Err(format!("there is no card {} on the board", card.task));
            };
            if task.project_id != project || task.archived_at.is_some() {
                return Err(format!("card {} is not on this project's board", card.task));
            }
            if !matches!(task.lane.as_str(), "ideas" | "todo" | "next") {
                return Err(format!("\u{201c}{}\u{201d} is in {}: hand out cards from Ideas, To do or Next", task.title, task.lane.replace('_', " ")));
            }
            if task.briefing {
                return Err(format!("the brief of \u{201c}{}\u{201d} is being written; hand it out once it is done", task.title));
            }
            if task.brief.trim().is_empty() {
                return Err(format!("\u{201c}{}\u{201d} has no brief: write one with board_update first", task.title));
            }
            if task.needs_check && !task.checked {
                return Err(format!("\u{201c}{}\u{201d} was changed by someone who may only plan, so it needs the owner's check on the board first", task.title));
            }
            let active: Option<String> = db
                .query_row(&format!("SELECT state FROM directed WHERE task_id = ?1 AND (state IN {ACTIVE} OR state = 'closed' OR (state = 'owner' AND branch IS NOT NULL))"), [card.task.to_string()], |row| row.get(0))
                .optional()
                .map_err(|error| error.to_string())?;
            if active.is_some() {
                return Err(format!("\u{201c}{}\u{201d} is handed out already", task.title));
            }
        }
        for card in cards {
            may_wait_for(&db, &project, card.task, card.after.as_deref().unwrap_or_default(), cards)?;
        }
        // A check card alone covers the implementation cards not covered yet: with none left, a check that waits or
        // runs already covers them. One that names its cards in `after` checks what those are.
        if cards.iter().all(|card| card.check) && cards.iter().any(|card| card.after.is_none()) {
            let uncovered: i64 = db
                .query_row(
                    "SELECT COUNT(*) FROM directed WHERE project_id = ?1 AND is_check = 0 AND covered_by IS NULL AND state IN ('waiting', 'working', 'review', 'done')",
                    [&project],
                    |row| row.get(0),
                )
                .map_err(|error| error.to_string())?;
            let running: Option<String> = db
                .query_row(&format!("SELECT t.title FROM {TABLES} WHERE d.project_id = ?1 AND d.is_check = 1 AND d.state IN {ACTIVE}"), [&project], |row| row.get(0))
                .optional()
                .map_err(|error| error.to_string())?;
            if let (0, Some(title)) = (uncovered, running) {
                return Err(format!("\u{201c}{}\u{201d} checks your cards already", title.trim()));
            }
        }
        let at = now();
        let mut position: i64 = db
            .query_row("SELECT COALESCE(MAX(position), 0) FROM directed WHERE project_id = ?1", [&project], |row| row.get(0))
            .map_err(|error| error.to_string())?;
        // This hand-out's batches run after every batch handed out before, in the order of their numbers; without
        // numbers, each card is a batch of its own, in the order given.
        let base: i64 = db
            .query_row("SELECT COALESCE(MAX(MAX(COALESCE(batch, 0)), MAX(position)), 0) FROM directed WHERE project_id = ?1", [&project], |row| row.get(0))
            .map_err(|error| error.to_string())?;
        let mut numbers: Vec<i64> = cards.iter().filter_map(|card| card.batch).collect();
        numbers.sort_unstable();
        numbers.dedup();
        let mut handed = Vec::new();
        let mut checks = Vec::new();
        for (order, card) in cards.iter().enumerate() {
            position += 1;
            let batch = match card.batch {
                Some(number) => base + 1 + numbers.iter().position(|other| *other == number).unwrap_or_default() as i64,
                None => base + 1 + order as i64,
            };
            let task_id = card.task.to_string();
            let task = load_task(&db, &task_id).map_err(|error| error.to_string())?.expect("checked above");
            db.execute("UPDATE directed SET independent_of = NULL WHERE independent_of = ?1", [&task_id]).map_err(|error| error.to_string())?;
            let in_next = if task.lane == "next" { task.position } else { next_position(&db, &project, "next").map_err(|error| error.to_string())? };
            db.execute("UPDATE tasks SET lane = 'next', position = ?1, problem = NULL, updated_at = ?2 WHERE id = ?3", params![in_next, at, task_id])
                .map_err(|error| error.to_string())?;
            db.execute(
                "INSERT OR REPLACE INTO directed (task_id, project_id, director_card, position, harness, model, is_check, brief_sha, state, fixes_left, granted_by, expires_at, created_at, updated_at, batch, folder, allow_fallback, quota_hold, after_cards)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'waiting', ?9, ?10, ?11, ?12, ?12, ?13, ?14, ?15, ?16, ?17)",
                params![
                    task_id, project, director.to_string(), position, card.harness.map(Harness::as_str), card.model, card.check, brief_sha(&task.brief), FIX_ROUNDS, granted_by,
                    expires_at, at, batch, card.folder, card.allow_fallback, card.quota_hold, card.after.as_deref().map(ids_text)
                ],
            )
            .map_err(|error| error.to_string())?;
            if card.check {
                checks.push((batch, task_id));
            }
        }
        // Each check card covers the implementation cards before it that no check covers yet, the first check first, and
        // one with `after` those it names, whatever their batch.
        checks.sort();
        for (batch, check) in checks {
            let covered = match cards.iter().find(|card| card.task.to_string() == check).and_then(|card| card.after.as_deref()) {
                Some(after) => cover_named(&db, &check, after),
                None => cover(&db, &project, &check, batch),
            };
            covered.map_err(|error| error.to_string())?;
        }
        no_circle(&db, &project)?;
        for card in cards {
            handed.push(load_task(&db, &card.task.to_string()).map_err(|error| error.to_string())?.expect("still there"));
        }
        db.commit().map_err(|error| error.to_string())?;
        drop(store);
        self.changed();
        Ok(handed)
    }

    /// The round's cards a check is to cover once it ends: the Director's implementation cards that are done, that no
    /// check covers yet, while nothing of it waits, works or is in review, nor a batch waits to be merged. In the order
    /// they ran. Empty while the round is not through.
    pub fn round_to_check(&self, project: Uuid, director: Uuid) -> anyhow::Result<Vec<Directed>> {
        let db = self.db.lock().expect("database lock");
        Ok(round_through(&db, &project.to_string(), &director.to_string())?)
    }

    /// Hands out a check card the Bridge Service wrote, `task`, for the Director of `project`: at the end of what it
    /// handed out, or with `early`, before the first batch none of whose cards has started, which moves back one place
    /// each. A card that is merged already counts as started. It covers the implementation cards before it that no check covers yet; there must be one. Without `early` the
    /// round must still be through, as [`Self::round_to_check`] found it: a card handed out since then joins the round, and
    /// the check waits for it. It holds nothing back, but with `barrier` every card after it that has not started waits until
    /// it is in Done. Its brief, the Bridge Service's, is written again as it starts. It runs on the project's own agent
    /// program.
    pub fn hand_out_check(&self, project: Uuid, director: Uuid, task: Uuid, early: bool, barrier: bool, granted_by: &str, expires_at: i64) -> Result<Directed, String> {
        let store = self.db.lock().expect("database lock");
        let db = store.unchecked_transaction().map_err(|error| error.to_string())?;
        uncover_later(&db).map_err(|error| error.to_string())?;
        let project = project.to_string();
        let task_id = task.to_string();
        let found = load_task(&db, &task_id).map_err(|error| error.to_string())?.ok_or("that card is not on the board")?;
        if found.project_id != project || found.archived_at.is_some() || found.brief.trim().is_empty() {
            return Err("that card is not on this project's board with a brief".into());
        }
        if db.query_row("SELECT EXISTS(SELECT 1 FROM directed WHERE task_id = ?1 AND (state IN ('waiting','working','review','closed') OR branch IS NOT NULL))",
            [&task_id], |row| row.get::<_, bool>(0)).map_err(|error| error.to_string())? {
            return Err("That card already has unfinished work.".into());
        }
        if let Some(title) = db
            .query_row(&format!("SELECT t.title FROM {TABLES} WHERE d.project_id = ?1 AND d.is_check = 1 AND d.state IN {ACTIVE}"), [&project], |row| row.get::<_, String>(0))
            .optional()
            .map_err(|error| error.to_string())?
        {
            return Err(format!("\u{201c}{}\u{201d} waits or runs already: one check at a time", title.trim()));
        }
        if !early && round_through(&db, &project, &director.to_string()).map_err(|error| error.to_string())?.is_empty() {
            return Err("the round is not through: other work of its came up, so its check waits for that".into());
        }
        let pending = query(&db, &format!("d.project_id = ?1 AND {PENDING} ORDER BY d.batch, d.position"), [&project]).map_err(|error| error.to_string())?;
        let last: i64 = db
            .query_row("SELECT COALESCE(MAX(MAX(COALESCE(batch, 0)), MAX(position)), 0) FROM directed WHERE project_id = ?1", [&project], |row| row.get(0))
            .map_err(|error| error.to_string())?;
        // The first batch none of whose cards has started yet, which the check goes before. Every card of a batch counts,
        // also those merged already, which are pending no more.
        let mut batches: Vec<i64> = pending.iter().filter(|card| !card.apart).map(|card| card.batch).collect();
        batches.dedup();
        let mut unstarted = None;
        for batch in batches {
            let started: bool = db
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM directed WHERE project_id = ?1 AND batch = ?2 AND (state != 'waiting' OR agent_card IS NOT NULL))",
                    params![project, batch],
                    |row| row.get(0),
                )
                .map_err(|error| error.to_string())?;
            if !started {
                unstarted = Some(batch);
                break;
            }
        }
        if early && pending.iter().any(|c| c.independent_of.is_some() && Some(c.batch) == unstarted) {
            return Err("An independent card must stay immediately after its check.".into());
        }
        let batch = match unstarted.filter(|_| early) {
            Some(batch) => batch,
            None => last + 1,
        };
        let covers: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM directed WHERE project_id = ?1 AND is_check = 0 AND covered_by IS NULL AND batch < ?2 AND state IN ('waiting', 'working', 'review', 'done')",
                params![project, batch],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if covers == 0 {
            return Err("nothing you handed out since the last check is done or under way, so there is nothing to check yet".into());
        }
        let at = now();
        if early && unstarted.is_some() {
            db.execute("UPDATE directed SET batch = batch + 1, updated_at = ?1 WHERE project_id = ?2 AND batch >= ?3", params![at, project, batch]).map_err(|error| error.to_string())?;
        }
        let position: i64 = db.query_row("SELECT COALESCE(MAX(position), 0) + 1 FROM directed WHERE project_id = ?1", [&project], |row| row.get(0)).map_err(|error| error.to_string())?;
        db.execute("UPDATE directed SET independent_of = NULL WHERE independent_of = ?1", [&task_id]).map_err(|error| error.to_string())?;
        let in_next = next_position(&db, &project, "next").map_err(|error| error.to_string())?;
        db.execute("UPDATE tasks SET lane = 'next', position = ?1, problem = NULL, updated_at = ?2 WHERE id = ?3", params![in_next, at, task_id]).map_err(|error| error.to_string())?;
        db.execute(
            "INSERT OR REPLACE INTO directed (task_id, project_id, director_card, position, is_check, bridge_brief, brief_sha, state, fixes_left, granted_by, expires_at, created_at, updated_at, batch, barrier)
             VALUES (?1, ?2, ?3, ?4, 1, 1, ?5, 'waiting', ?6, ?7, ?8, ?9, ?9, ?10, ?11)",
            params![task_id, project, director.to_string(), position, brief_sha(&found.brief), FIX_ROUNDS, granted_by, expires_at, at, batch, barrier],
        )
        .map_err(|error| error.to_string())?;
        cover(&db, &project, &task_id, batch).map_err(|error| error.to_string())?;
        if barrier {
            no_circle(&db, &project)?;
        }
        let held = query(&db, "d.task_id = ?1", [&task_id]).map_err(|error| error.to_string())?.into_iter().next().ok_or("the check card is gone")?;
        db.commit().map_err(|error| error.to_string())?;
        drop(store);
        self.changed();
        Ok(held)
    }

    /// The implementation cards a check card covers, in the order they ran.
    pub fn covered_by(&self, check: Uuid) -> anyhow::Result<Vec<Directed>> {
        let db = self.db.lock().expect("database lock");
        Ok(query(&db, "d.covered_by = ?1 AND d.is_check = 0 ORDER BY d.batch, d.position", [check.to_string()])?)
    }

    /// The title and brief of a check card the Bridge Service wrote, written again as it starts: the brief it is held to,
    /// kept whole however long it is.
    pub fn rewrite_check(&self, task: Uuid, title: &str, brief: &str) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        let task_id = task.to_string();
        let brief = brief.trim();
        let mine: Option<i64> = db.query_row("SELECT 1 FROM directed WHERE task_id = ?1 AND state = 'waiting' AND is_check = 1 AND bridge_brief = 1", [&task_id], |row| row.get(0)).optional()?;
        if mine.is_some() {
            db.execute("UPDATE tasks SET title = ?1, brief = ?2, updated_at = ?3 WHERE id = ?4", params![unimatrix_protocol::cut(title.trim(), MAX_TITLE_CHARS), brief, now(), task_id])?;
            db.execute("UPDATE directed SET brief_sha = ?1 WHERE task_id = ?2", params![brief_sha(brief), task_id])?;
        }
        drop(db);
        self.changed();
        Ok(())
    }

    /// What a card's agent did in the round that ended: its commits, a line each as `hash subject`,
    /// and the files it changed, added to those of its earlier rounds.
    pub fn record_work(&self, task: Uuid, commits: &[String], files: &[String]) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        let task_id = task.to_string();
        let (had_commits, had_files): (Option<String>, Option<String>) =
            db.query_row("SELECT commits, files FROM directed WHERE task_id = ?1", [&task_id], |row| Ok((row.get(0)?, row.get(1)?))).optional()?.unwrap_or_default();
        let joined = |had: Option<String>, more: &[String]| {
            let mut all: Vec<String> = had.unwrap_or_default().lines().map(str::to_string).filter(|line| !line.trim().is_empty()).collect();
            for line in more {
                if !all.contains(line) {
                    all.push(line.clone());
                }
            }
            (!all.is_empty()).then(|| all.join("\n"))
        };
        db.execute("UPDATE directed SET commits = ?1, files = ?2 WHERE task_id = ?3", params![joined(had_commits, commits), joined(had_files, files), task_id])?;
        Ok(())
    }

    /// A check card's verdict sends a card it covers back to its own agent, to fix `text`: the card waits in Next to
    /// start again with that agent, on its next fix round, beside the batches and before the check runs again. Its worktree
    /// and branch are gone by then. Its merge stays noted, which says that it ran in a worktree: it gets that anew as it
    /// starts, and any other card works in its repository. One already on a fix stays on that, and the check waits for it:
    /// the words join those its agent is still to have. Returns that round, or None when it has none left, and it waits
    /// for the owner in In progress instead.
    pub fn send_back(&self, task: Uuid, check: Uuid, text: &str, expires_at: i64) -> anyhow::Result<Option<i64>> {
        Ok(self.send_back_all(check, &[(task, text)], expires_at)?[0])
    }

    /// Commit card transitions and checker state together. A stale verdict rolls everything back.
    pub fn check_verdict(&self, check: Uuid, targets: &[(Uuid, &str)], expires_at: i64) -> anyhow::Result<Vec<Option<i64>>> {
        let mut db = self.db.lock().expect("database lock");
        let tx = db.transaction()?;
        let mut rounds = Vec::new();
        anyhow::ensure!(!targets.is_empty(), "Name the failing cards.");
        for &(task, text) in targets {
            rounds.push(Self::send_back_in(&tx, task, check, text, expires_at)?);
        }
        let moved = if rounds.iter().any(Option::is_some) {
            Self::run_again_in(&tx, check, expires_at)?
        } else {
            tx.execute("UPDATE directed SET state = 'owner', updated_at = ?1 WHERE task_id = ?2 AND is_check = 1 AND state = 'review'",
                params![now(), check.to_string()])? > 0
        };
        anyhow::ensure!(moved, "This check is no longer in review.");
        tx.commit()?;
        drop(db);
        self.changed();
        Ok(rounds)
    }

    /// Keep a corrected review possible even if a later target changes during validation.
    /// No fix is spent and no worktree is released unless the whole list succeeds.
    pub fn send_back_all(&self, check: Uuid, targets: &[(Uuid, &str)], expires_at: i64) -> anyhow::Result<Vec<Option<i64>>> {
        let mut db = self.db.lock().expect("database lock");
        let tx = db.transaction()?;
        let mut rounds = Vec::with_capacity(targets.len());
        for &(task, text) in targets {
            rounds.push(Self::send_back_in(&tx, task, check, text, expires_at)?);
        }
        tx.commit()?;
        drop(db);
        self.changed();
        Ok(rounds)
    }

    fn send_back_in(db: &Connection, task: Uuid, check: Uuid, text: &str, expires_at: i64) -> anyhow::Result<Option<i64>> {
        let at = now();
        let task_id = task.to_string();
        let under_way = query(db, "d.task_id = ?1 AND d.covered_by = ?2 AND d.is_check = 0 AND d.agent_card IS NOT NULL AND t.archived_at IS NULL
            AND EXISTS (SELECT 1 FROM directed k WHERE k.task_id = ?2 AND k.is_check = 1 AND k.state = 'review' AND k.director_card = d.director_card)", params![task_id, check.to_string()])?
            .into_iter().next().filter(Directed::on_fix);
        if let Some(card) = under_way {
            let words = card.fix_text.as_deref().map(|had| format!("{had}\n\n{}", text.trim()));
            db.execute("UPDATE directed SET check_fix = ?1, after_check = 0, fix_text = ?2, updated_at = ?3 WHERE task_id = ?4", params![check.to_string(), words, at, task_id])?;
            return Ok(Some(card.round()));
        }
        let project: Option<String> = db.query_row(
            "SELECT t.project_id FROM tasks t JOIN directed d ON d.task_id = t.id
             WHERE t.id = ?1 AND t.archived_at IS NULL AND t.lane = 'done' AND t.card_id = d.agent_card
               AND d.state = 'done' AND d.is_check = 0 AND d.covered_by = ?2 AND d.project_id = t.project_id
               AND (d.merge = 'merged' OR (d.branch IS NULL AND d.worktree IS NULL))
               AND EXISTS (SELECT 1 FROM directed k JOIN tasks c ON c.id = k.task_id
                   WHERE k.task_id = ?2 AND k.is_check = 1 AND k.state = 'review' AND k.project_id = d.project_id
                   AND c.archived_at IS NULL AND k.director_card = d.director_card)",
            params![task_id, check.to_string()], |row| row.get(0),
        ).optional()?;
        let Some(project) = project else {
            anyhow::bail!("Card {task} is missing, archived, reopened or no longer covered. Correct the failure list and review again.");
        };
        let position = next_position(db, &project, "next")?;
        let moved = db.execute(
            "UPDATE directed SET state = 'waiting', check_fixes_left = check_fixes_left - 1, last_fix_from_check = 1, fix_text = ?1, check_fix = ?2, fingerprint = NULL, worktree = NULL, branch = NULL,
                 reported = 0, reminded = 0, expires_at = ?3, updated_at = ?4
             , apart = 1, after_check = 0
             WHERE task_id = ?5 AND state = 'done' AND is_check = 0 AND covered_by = ?2 AND agent_card IS NOT NULL AND check_fixes_left > 0",
            params![text.trim(), check.to_string(), expires_at, at, task_id],
        )?;
        if moved > 0 {
            db.execute(
                "UPDATE tasks SET lane = 'next', position = ?1, problem = NULL, done_at = NULL, ended = NULL, ended_at = NULL, updated_at = ?2 WHERE id = ?3 AND archived_at IS NULL",
                params![position, at, task_id],
            )?;
        } else {
            let gone = db.execute("UPDATE directed SET state = 'owner', updated_at = ?1 WHERE task_id = ?2 AND state = 'done' AND covered_by = ?3 AND check_fixes_left = 0 AND is_check = 0 AND agent_card IS NOT NULL", params![at, task_id, check.to_string()])?;
            anyhow::ensure!(gone > 0, "Stale check target");
            db.execute(
                "UPDATE tasks SET lane = 'in_progress', problem = ?1, done_at = NULL, ended = NULL, ended_at = NULL, updated_at = ?2 WHERE id = ?3 AND archived_at IS NULL",
                params![format!("Its check found a failure, and it has had its {CHECK_FIX_ROUNDS} check fix rounds."), at, task_id],
            )?;
        }
        let left: Option<i64> = db.query_row("SELECT check_fixes_left FROM directed WHERE task_id = ?1", [&task_id], |row| row.get(0)).optional()?;
        Ok((moved > 0).then(|| CHECK_FIX_ROUNDS - left.unwrap_or(0) + 1))
    }

    /// A check card whose failures went back to their cards waits in Next to run again with its agent, once they are
    /// done.
    pub fn run_again(&self, task: Uuid, expires_at: i64) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        let tx = db.unchecked_transaction()?;
        let moved = Self::run_again_in(&tx, task, expires_at)?;
        tx.commit()?;
        drop(db);
        self.changed();
        Ok(moved)
    }

    fn run_again_in(db: &Connection, task: Uuid, expires_at: i64) -> anyhow::Result<bool> {
        let at = now();
        let task_id = task.to_string();
        let project: Option<String> = db.query_row("SELECT project_id FROM tasks WHERE id = ?1", [&task_id], |row| row.get(0)).optional()?;
        let position = match &project {
            Some(project) => next_position(&db, project, "next")?,
            None => 1.0,
        };
        let moved = db.execute(
            "UPDATE directed SET state = 'waiting', fingerprint = NULL, reported = 0, reminded = 0, expires_at = ?1, updated_at = ?2
             WHERE task_id = ?3 AND state = 'review' AND is_check = 1 AND agent_card IS NOT NULL",
            params![expires_at, at, task_id],
        )?;
        if moved > 0 {
            db.execute("UPDATE tasks SET lane = 'next', position = ?1, problem = NULL, updated_at = ?2 WHERE id = ?3 AND archived_at IS NULL", params![position, at, task_id])?;
            // It starts over from all that is there by then.
            db.execute("UPDATE directed SET after_check = 0 WHERE covered_by = ?1", [&task_id])?;
        }
        Ok(moved > 0)
    }

    /// The cards a check card sent back since it last ran, which it is told of as it runs again: they are its no more.
    pub fn take_check_fixes(&self, check: Uuid) -> anyhow::Result<Vec<Directed>> {
        let db = self.db.lock().expect("database lock");
        let check = check.to_string();
        let fixed = query(&db, "d.check_fix = ?1 ORDER BY d.batch, d.position", [&check])?;
        db.execute("UPDATE directed SET check_fix = NULL WHERE check_fix = ?1", [&check])?;
        Ok(fixed)
    }

    /// Where a card waiting its turn stands among its Director's batches not through yet: its batch's place, the first
    /// being 1, and how many there are.
    pub fn batch_place(&self, task: Uuid) -> anyhow::Result<Option<(i64, i64)>> {
        let db = self.db.lock().expect("database lock");
        Ok(batch_place(&db, &task.to_string())?)
    }

    /// A card the Director handed out, whatever became of it.
    pub fn directed(&self, task: Uuid) -> anyhow::Result<Option<Directed>> {
        let db = self.db.lock().expect("database lock");
        Ok(query(&db, "d.task_id = ?1", [task.to_string()])?.into_iter().next())
    }

    /// The card an agent of the Director's was handed, while it is the Director's.
    pub fn directed_by_agent(&self, agent: Uuid) -> anyhow::Result<Option<Directed>> {
        let db = self.db.lock().expect("database lock");
        Ok(query(&db, &format!("d.agent_card = ?1 AND d.state IN {HELD}"), [agent.to_string()])?.into_iter().next())
    }

    /// What a project's Director handed out, in the order it runs: every card still its, then the last few
    /// that were done or went to the owner.
    pub fn directed_of(&self, project: Uuid) -> anyhow::Result<Vec<Directed>> {
        let db = self.db.lock().expect("database lock");
        normalize_closed(&db)?;
        let project = project.to_string();
        let mut all = query(&db, &format!("d.project_id = ?1 AND t.archived_at IS NULL AND (d.state IN {ACTIVE} OR (d.state = 'owner' AND d.is_check = 1)) ORDER BY d.position"), [&project])?;
        let mut ended = query(&db, &format!("d.project_id = ?1 AND d.state NOT IN {ACTIVE} AND NOT (d.state = 'owner' AND d.is_check = 1) AND t.archived_at IS NULL ORDER BY d.updated_at DESC LIMIT 10"), [&project])?;
        ended.reverse();
        ended.append(&mut all);
        Ok(ended)
    }

    /// The cards of a project whose agents' work its Director was not told of yet: those done, and those that wait for
    /// its verdict.
    pub fn unreported(&self, project: Uuid) -> anyhow::Result<Vec<Directed>> {
        let db = self.db.lock().expect("database lock");
        Ok(query(&db, "d.project_id = ?1 AND d.reported = 0 AND t.archived_at IS NULL AND (d.state = 'review' OR (d.state = 'done' AND d.is_check = 0)) ORDER BY d.position", [project.to_string()])?)
    }

    /// Every card that holds its project's folder for the Director, in every project: an agent at work on it, or
    /// one that waits for its verdict.
    pub fn directed_held(&self) -> anyhow::Result<Vec<Directed>> {
        let db = self.db.lock().expect("database lock");
        Ok(query(&db, &format!("d.state IN {HELD} ORDER BY d.position"), params![])?)
    }

    /// The projects with cards still their Director's, whose branches are still to merge or remove, or whose done cards'
    /// agents may still go to History.
    pub fn directing_projects(&self) -> anyhow::Result<Vec<Uuid>> {
        let db = self.db.lock().expect("database lock");
        let mut statement = db.prepare(&format!(
            "SELECT DISTINCT d.project_id FROM directed d WHERE d.state IN {ACTIVE} OR {PENDING} OR (d.merge = 'merged' AND (d.worktree IS NOT NULL OR d.branch IS NOT NULL))
                OR ((d.state = 'done' OR (d.state = 'owner' AND EXISTS (SELECT 1 FROM tasks t WHERE t.id = d.task_id AND t.lane = 'done' AND t.card_id = d.agent_card)))
                    AND EXISTS (SELECT 1 FROM cards c WHERE c.id = d.agent_card AND c.stage != 'history' AND COALESCE(c.stepped_in, 0) = 0))"
        ))?;
        let projects = statement.query_map([], |row| row.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
        Ok(projects.into_iter().filter_map(|id| id.parse().ok()).collect())
    }

    pub fn quota_fix(&self, task: Uuid, words: Option<&str>, reason: Option<&str>) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        db.execute("UPDATE directed SET quota_fix = ?2, quota_hold = ?3 WHERE task_id = ?1 AND (state = 'review' OR (state = 'done' AND merge = ?4))",
            params![task.to_string(), words, reason, CONFLICT])?;
        Ok(())
    }

    pub fn quota_wait(&self, task: Uuid, reason: Option<&str>) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        db.execute("UPDATE directed SET quota_hold = ?2 WHERE task_id = ?1 AND state = 'waiting' AND quota_hold IS NOT ?2", params![task.to_string(), reason])?;
        Ok(())
    }

    pub fn select_route(&self, task: Uuid, harness: Harness, model: Option<&str>) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        Ok(db.execute("UPDATE directed SET harness = ?2, model = ?3, allow_fallback = 0 WHERE task_id = ?1 AND state = 'waiting' AND agent_card IS NULL",
            params![task.to_string(), harness.as_str(), model])? == 1)
    }

    /// The most cards of one Director's that run side by side. Those on a fix are counted by themselves.
    pub fn cards_at_once(&self) -> usize {
        self.cards_at_once.load(Ordering::SeqCst)
    }

    /// Sets it for what starts next. The cards at work carry on, however many they are.
    pub fn set_cards_at_once(&self, cards: usize) {
        self.cards_at_once.store(cards, Ordering::SeqCst);
    }

    /// The cards of a project's Director that may start now, in order. Batches run one after another: the first one
    /// not through yet is the only one that starts cards, and it is through once each of its cards is done or the
    /// owner's and those that ran in a worktree are merged, each as soon as it is done. A card alone in its batch starts once nothing else of the
    /// batch runs; the cards of a larger batch start side by side, at most [`Self::cards_at_once`] at once. A card with `after`
    /// starts once the cards it names are in, whatever the batches do, in one of the same places. Cards on a fix, and a
    /// check whose cards are through, start beside the batches. Cards that waited past their time go back to To do first,
    /// and are returned too.
    pub fn next_directed(&self, project: Uuid, at: i64) -> anyhow::Result<(Vec<Directed>, Vec<Directed>)> {
        let db = self.db.lock().expect("database lock");
        let project = project.to_string();
        let locked = next_locked_in(&db, &project)?;
        // Defer returning a held card until unlock. Its grant still expires at the original time.
        let mut expired = query(&db, "d.project_id = ?1 AND d.state = 'waiting' AND d.quota_hold IS NULL AND d.expires_at < ?2", params![project, at])?;
        if locked {
            expired.retain(|card| !card.unstarted());
        }
        for card in &expired {
            if card.rerun() {
                to_owner_waiting(&db, &card.task.to_string(), Some("The grant expired before the rerun."))?;
            } else {
                give_back(&db, &card.task.to_string(), "It waited too long after the Director handed it out. The Director hands it out again if it is still wanted.")?;
            }
        }
        let pending = pending_of(&db, &project)?;
        drop(db);
        if !expired.is_empty() {
            self.changed();
        }
        Ok((next_of(pending, self.cards_at_once(), locked), expired))
    }

    /// The cards [`Self::next_directed`] would start now, changing nothing: a card that waited too long is still
    /// among them.
    pub fn next_up(&self, project: Uuid) -> anyhow::Result<Vec<Directed>> {
        let db = self.db.lock().expect("database lock");
        let project = project.to_string();
        let locked = next_locked_in(&db, &project)?;
        let pending = pending_of(&db, &project)?;
        Ok(next_of(pending, self.cards_at_once(), locked))
    }

    /// The cards that are done and whose branches wait to be merged, in batch order: each is merged on its own, whatever
    /// the others of its batch do. One that waits for a verdict is not done. Those on a fix are
    /// [`Self::fixes_to_merge`]'s.
    pub fn to_merge(&self, project: Uuid) -> anyhow::Result<Vec<Directed>> {
        let db = self.db.lock().expect("database lock");
        Ok(pending_of(&db, &project.to_string())?.into_iter().filter(|card| !card.check && !card.apart && card.state == DONE && card.unmerged()).collect())
    }

    /// The cards on a fix whose branches wait to be merged, each on its own: no batch waits for one.
    pub fn fixes_to_merge(&self, project: Uuid) -> anyhow::Result<Vec<Directed>> {
        let db = self.db.lock().expect("database lock");
        Ok(pending_of(&db, &project.to_string())?.into_iter().filter(|card| card.apart && card.state == DONE && card.unmerged()).collect())
    }

    /// Reorder a single existing grant. The Director decides independence, the store enforces the boundary.
    pub fn release_independent(&self, project: Uuid, director: Uuid, task: Uuid, check: Uuid) -> anyhow::Result<String> {
        let mut db = self.db.lock().expect("database lock");
        let tx = db.transaction()?;
        let project = project.to_string();
        let current: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM cards WHERE project_id = ?1 AND id = ?2 AND role = 'director' AND stage <> 'history' AND replaced_by IS NULL)",
            params![project, director.to_string()], |row| row.get(0))?;
        anyhow::ensure!(current, "Only the current Director may release work.");
        let pending = pending_of(&tx, &project)?;
        let gate = pending.iter().find(|c| c.check && c.barrier).ok_or_else(|| anyhow::anyhow!("No check holds it back: only one started with wait does."))?;
        anyhow::ensure!(gate.task == check && gate.director == director && gate.state == OWNERS
            && pending.iter().all(|c| c.independent_of.is_none() && (c.check || c.apart || c.batch > gate.batch)),
            "The named check must be the only leading gate with no release pending.");
        let gate_view = load_task(&tx, &check.to_string())?.ok_or_else(|| anyhow::anyhow!("Check missing."))?;
        anyhow::ensure!(gate_view.project_id == project && gate_view.archived_at.is_none() && gate_view.lane != "done", "Check is not live here.");
        let target = pending.iter().find(|c| c.task == task).ok_or_else(|| anyhow::anyhow!("No such waiting card."))?;
        anyhow::ensure!(target.still_after.is_empty(), "It waits for the cards it names in after, which are not in yet.");
        let view = load_task(&tx, &task.to_string())?.ok_or_else(|| anyhow::anyhow!("Card missing."))?;
        anyhow::ensure!(target.director == director && target.batch > gate.batch && !target.check && target.state == WAITING
            && view.card_id.is_none() && target.agent.is_none() && target.worktree.is_none() && target.branch.is_none() && target.covered_by.is_none()
            && target.round() == 1 && target.merge.is_none() && target.check_fix.is_none() && target.fix_text.is_none() && target.quota_hold.is_none() && target.quota_fix.is_none()
            && target.expires_at >= now() && view.project_id == project && view.lane == "next" && view.archived_at.is_none()
            && !view.briefing && !view.brief.trim().is_empty() && target.brief_sha == brief_sha(&view.brief),
            "Only an unchanged, unexpired implementation waiting for its first start can be released.");
        let blocked: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM directed WHERE project_id = ?1 AND batch > ?2 AND batch <= ?3
             AND (is_check = 1 OR state IN ('working', 'review') OR (state = 'done' AND branch IS NOT NULL AND COALESCE(merge, '') != 'merged')
                  OR (state != 'waiting' AND EXISTS (SELECT 1 FROM directed b WHERE b.project_id = ?1 AND b.batch = directed.batch AND b.state = 'waiting'))
                  OR (state = 'waiting' AND (agent_card IS NOT NULL OR worktree IS NOT NULL OR branch IS NOT NULL))))",
            params![project, gate.batch, target.batch], |row| row.get(0))?;
        anyhow::ensure!(!blocked, "Cannot cross another check or a batch that has started.");
        tx.execute("UPDATE directed SET batch = batch + 1 WHERE project_id = ?1 AND batch > ?2", params![project, gate.batch])?;
        tx.execute("UPDATE directed SET batch = ?1, independent_of = ?2, updated_at = ?3 WHERE task_id = ?4",
            params![gate.batch + 1, check.to_string(), now(), task.to_string()])?;
        tx.commit()?;
        drop(db);
        self.changed();
        Ok(format!("Released {} alone after the parked check.", target.title))
    }

    /// A waiting card moves to another batch: `place` is a batch's place as the board shows it, among those not
    /// through yet, the first being 1; one more than the last puts it in a batch of its own after them. It may join a
    /// batch under way, where it takes the next free place, while a card of that batch still waits, works or is in
    /// review, also once others of it are merged. It joins none an agent works on in the repository's folder itself, and
    /// none whose cards are all done and only wait to be merged. A card on a fix is in no batch. A check card stays a batch of its own where it is, and no card moves past
    /// one, so each check covers the cards that run before it. A card with `after` runs by its batch again, also when it is in
    /// that batch already.
    pub fn move_to_batch(&self, task: Uuid, place: i64) -> Result<String, String> {
        let store = self.db.lock().expect("database lock");
        let db = store.unchecked_transaction().map_err(|error| error.to_string())?;
        let task_id = task.to_string();
        let found = query(&db, "d.task_id = ?1", [&task_id]).map_err(|error| error.to_string())?.into_iter().next();
        let Some(card) = found.filter(|card| card.state == WAITING) else { return Err("only a card waiting its turn in Next moves to another batch".into()) };
        if card.independent_of.is_some() {
            return Err("An independent batch stays alone.".into());
        }
        if card.rerun() {
            return Err("it waits to start again with its agent, beside the batches, so it is in none".into());
        }
        let project = card.project.to_string();
        // Places are counted as the board shows them, with this card where it is now.
        let mut batches: Vec<i64> = pending_of(&db, &project).map_err(|error| error.to_string())?.iter().filter(|other| !other.apart).map(|other| other.batch).collect();
        batches.dedup();
        let batch = match usize::try_from(place).ok().filter(|place| *place >= 1) {
            Some(place) if batches.get(place - 1) == Some(&card.batch) => {
                if card.check || card.after.is_none() {
                    return Ok(format!("\u{201c}{}\u{201d} is in batch {place} already.", card.title));
                }
                card.batch
            }
            Some(place) if place <= batches.len() => batches[place - 1],
            Some(place) if place == batches.len() + 1 => {
                let last: i64 = db
                    .query_row("SELECT COALESCE(MAX(batch), 0) FROM directed WHERE project_id = ?1", [&project], |row| row.get(0))
                    .map_err(|error| error.to_string())?;
                last + 1
            }
            _ => return Err(format!("name a batch from 1 to {}, the last for a batch of its own after the others", batches.len() + 1)),
        };
        if card.check {
            return Err("a check card is a batch of its own and stays after the cards it checks".into());
        }
        // Every card of that batch, also those merged already, which the places leave out.
        let joined = query(&db, "d.project_id = ?1 AND d.batch = ?2 AND d.task_id != ?3 AND d.apart = 0", params![project, batch, task_id]).map_err(|error| error.to_string())?;
        if joined.iter().any(|other| other.independent_of.is_some()) {
            return Err("An independent batch stays alone.".into());
        }
        if joined.iter().any(|other| other.check) {
            return Err("a check card is a batch of its own".into());
        }
        let passed: Option<String> = db
            .query_row(
                &format!("SELECT t.title FROM {TABLES} WHERE d.project_id = ?1 AND d.is_check = 1 AND d.batch > ?2 AND d.batch < ?3 ORDER BY d.batch LIMIT 1"),
                params![project, card.batch.min(batch), card.batch.max(batch)],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        if let Some(check) = passed {
            return Err(format!("the check card \u{201c}{}\u{201d} runs between the two batches and covers the cards before it, so no card moves past it", check.trim()));
        }
        let stays = batch == card.batch;
        if !stays && joined.iter().any(|other| matches!(other.state.as_str(), WORKING | REVIEW) && other.worktree.is_none()) {
            return Err("an agent works on that batch in the repository's folder itself, not in a worktree, so no card joins it; pick a later one".into());
        }
        if !stays && !joined.is_empty() && !joined.iter().any(|other| matches!(other.state.as_str(), WAITING | WORKING | REVIEW)) {
            return Err("that batch's work is through and waits to be merged; pick a later one".into());
        }
        db.execute("UPDATE directed SET batch = ?1, after_cards = NULL, updated_at = ?2 WHERE task_id = ?3", params![batch, now(), task_id]).map_err(|error| error.to_string())?;
        no_circle(&db, &project)?;
        db.commit().map_err(|error| error.to_string())?;
        drop(store);
        self.changed();
        Ok(format!("\u{201c}{}\u{201d} is in batch {place} now{}.", card.title, if stays { " and starts with it" } else { "" }))
    }

    /// An implementation card waiting for its first start waits for the cards `after` from now on, in place of the batches
    /// before it, or only for a free place when it names none. It keeps its batch, which a later one still waits for.
    pub fn set_after(&self, task: Uuid, after: &[Uuid]) -> Result<String, String> {
        let store = self.db.lock().expect("database lock");
        let db = store.unchecked_transaction().map_err(|error| error.to_string())?;
        let task_id = task.to_string();
        let found = query(&db, "d.task_id = ?1", [&task_id]).map_err(|error| error.to_string())?.into_iter().next();
        let Some(card) = found.filter(Directed::unstarted) else { return Err("only a card waiting for its first start takes another after".into()) };
        if card.check {
            return Err("a check card keeps the after it was handed out with: move it back to To do and hand it out again".into());
        }
        let project = card.project.to_string();
        may_wait_for(&db, &project, task, after, &[])?;
        db.execute("UPDATE directed SET after_cards = ?1, updated_at = ?2 WHERE task_id = ?3", params![ids_text(after), now(), task_id]).map_err(|error| error.to_string())?;
        no_circle(&db, &project)?;
        let waits = titles_of(&db, after).map_err(|error| error.to_string())?;
        db.commit().map_err(|error| error.to_string())?;
        drop(store);
        self.changed();
        Ok(match waits.is_empty() {
            true => format!("\u{201c}{}\u{201d} waits only for a free place now.", card.title),
            false => format!("\u{201c}{}\u{201d} starts after {} now.", card.title, waits.iter().map(|title| format!("\u{201c}{title}\u{201d}")).collect::<Vec<_>>().join(", ")),
        })
    }

    /// The cards a card waiting for its first start still waits for by its `after`, by title, or by id where the card is
    /// gone: none left when it waits only for a free place. None for a card that runs by its batch.
    pub fn waits_after(&self, task: Uuid) -> anyhow::Result<Option<Vec<String>>> {
        let db = self.db.lock().expect("database lock");
        let Some(card) = query(&db, "d.task_id = ?1", [task.to_string()])?.into_iter().next().filter(|card| card.unstarted() && card.after.is_some()) else { return Ok(None) };
        Ok(Some(titles_of(&db, &card.still_after)?))
    }

    /// A card in a batch of several works in a worktree of its own, on a branch of its own, and so does one that ran in a
    /// worktree and went back for a fix. What became of an earlier branch of its is forgotten: this one is still to
    /// be merged, and neither it nor the worktree is to be removed before. Where the worktree is stays noted once it is
    /// gone.
    pub fn set_worktree(&self, task: Uuid, worktree: &str, branch: &str) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        db.execute(
            "UPDATE directed SET worktree = ?1, ran_in = ?1, branch = ?2, merge = NULL, merge_head = NULL, updated_at = ?3 WHERE task_id = ?4",
            params![worktree, branch, now(), task.to_string()],
        )?;
        Ok(())
    }

    /// A card's branch was merged onto the branch its repository is on: its batch is through once the others are too.
    pub fn merged(&self, task: Uuid) -> anyhow::Result<()> {
        self.set_merge(task, Some(MERGED), None, None)
    }

    /// Merging a card's branch stopped, as `how` says. [`CONFLICT`]: it ran into a conflict with its repository on the
    /// commit `on`, and is tried again once the repository moves on. [`MERGE_WAITS`]: it waits for uncommitted changes
    /// there that the merge would overwrite, to the files `on`, a line each, and is tried again once those are clean.
    /// Either way the other branches of its batch are merged and the next batch waits. The board shows `why` on the card
    /// until it is merged.
    pub fn merge_stopped(&self, task: Uuid, how: &str, on: Option<&str>, why: &str) -> anyhow::Result<()> {
        self.set_merge(task, Some(how), on, Some(why))
    }

    fn set_merge(&self, task: Uuid, how: Option<&str>, head: Option<&str>, why: Option<&str>) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        let at = now();
        let moved = db.execute("UPDATE directed SET merge = ?1, merge_head = ?2, landed = CASE WHEN ?1 = 'merged' THEN 1 ELSE landed END, updated_at = ?3 WHERE task_id = ?4 AND state NOT IN ('closed', 'owner')",
            params![how, head, at, task.to_string()])?;
        if moved == 0 { return Ok(()); }
        db.execute("UPDATE tasks SET problem = ?1, updated_at = ?2 WHERE id = ?3", params![why.map(|why| unimatrix_protocol::cut(why, 300)), at, task.to_string()])?;
        drop(db);
        self.changed();
        Ok(())
    }

    /// The cards of a project whose work was done in a worktree but is not merged yet.
    pub fn unmerged(&self, project: Uuid) -> anyhow::Result<Vec<Directed>> {
        let db = self.db.lock().expect("database lock");
        Ok(query(&db, "d.project_id = ?1 AND d.state = 'done' AND d.branch IS NOT NULL AND COALESCE(d.merge, '') != 'merged' ORDER BY d.position", [project.to_string()])?)
    }

    /// The implementation cards of a project whose work was done in their repository itself, on no branch of their own, and
    /// that committed any of it, in the order of their batches: those done, and those on a fix since.
    pub fn done_in_place(&self, project: Uuid) -> anyhow::Result<Vec<Directed>> {
        let db = self.db.lock().expect("database lock");
        Ok(query(
            &db,
            "d.project_id = ?1 AND d.is_check = 0 AND (d.state = 'done' OR d.landed = 1) AND d.branch IS NULL AND COALESCE(d.merge, '') != 'merged' AND d.commits IS NOT NULL ORDER BY d.batch, d.position",
            [project.to_string()],
        )?)
    }

    /// A card's worktree and branch are gone, as once it is merged: its agent works in its repository from now on, until a
    /// fix has both made anew. One the Director sent back meanwhile waits to start again now.
    pub fn cleaned(&self, task: Uuid) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        db.execute("UPDATE directed SET worktree = NULL, branch = NULL, updated_at = ?1 WHERE task_id = ?2", params![now(), task.to_string()])?;
        reopen(&db, &task.to_string())?;
        Ok(())
    }

    /// The cards of a project whose branches were merged and whose worktrees or branches are still to remove.
    pub fn to_clean(&self, project: Uuid) -> anyhow::Result<Vec<Directed>> {
        let db = self.db.lock().expect("database lock");
        Ok(query(&db, "d.project_id = ?1 AND d.state != 'closed' AND d.merge = 'merged' AND (d.worktree IS NOT NULL OR d.branch IS NOT NULL) ORDER BY d.position", [project.to_string()])?)
    }

    /// The Director sends a card whose branch ran into a conflict back to its agent, to resolve it in its worktree:
    /// the card is at work again, in In progress, on its next fix round. Returns that round, or None when it has
    /// none left.
    pub fn conflict_fix(&self, task: Uuid) -> anyhow::Result<Option<i64>> {
        let db = self.db.lock().expect("database lock");
        let at = now();
        let task_id = task.to_string();
        let moved = db.execute(
            "UPDATE directed SET state = 'working', last_fix_from_check = 0, fixes_left = fixes_left - 1, fingerprint = NULL, merge = NULL, merge_head = NULL, fix_text = NULL, round_at = ?1, reported = 0,
                 reminded = 0, updated_at = ?1
             WHERE task_id = ?2 AND state = 'done' AND merge = 'conflict' AND worktree IS NOT NULL AND fixes_left > 0",
            params![at, task_id],
        )?;
        if moved > 0 {
            db.execute("UPDATE tasks SET lane = 'in_progress', problem = NULL, done_at = NULL, ended = NULL, ended_at = NULL, updated_at = ?1 WHERE id = ?2", params![at, task_id])?;
        }
        let left: Option<i64> = db.query_row("SELECT fixes_left FROM directed WHERE task_id = ?1", [&task_id], |row| row.get(0)).optional()?;
        drop(db);
        self.changed();
        Ok((moved > 0).then(|| FIX_ROUNDS - left.unwrap_or(0) + 1))
    }

    /// A card whose branch was not merged is the owner's from now on, in In progress, saying why: its worktree and
    /// branch are theirs.
    pub fn unmerged_to_owner(&self, task: Uuid, why: &str) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        let at = now();
        let task_id = task.to_string();
        let moved = db.execute("UPDATE directed SET state = 'owner', updated_at = ?1 WHERE task_id = ?2 AND state = 'done' AND COALESCE(merge, '') != 'merged'", params![at, task_id])?;
        if moved > 0 {
            db.execute(
                "UPDATE tasks SET lane = 'in_progress', problem = ?1, done_at = NULL, ended = NULL, ended_at = NULL, updated_at = ?2 WHERE id = ?3 AND archived_at IS NULL",
                params![unimatrix_protocol::cut(why, 300), at, task_id],
            )?;
        }
        drop(db);
        self.changed();
        Ok(moved > 0)
    }

    /// Whether a waiting card may start: it is still in Next with the brief it was handed out with, and it is its turn, as
    /// [`CardStore::next_directed`] says. One whose brief changed goes back to To do, and one that left Next stays
    /// where it was put; either is the Director's no more. One whose batch changed since it was picked to start waits on
    /// for its turn. Returns its brief.
    pub fn ready_directed(&self, task: Uuid) -> Result<String, String> {
        let mut parked = false;
        self.ready_directed_outcome(task, &mut parked)
    }

    /// Set parked only when this readiness check actually handed the waiting rerun to the owner.
    pub fn ready_directed_outcome(&self, task: Uuid, parked: &mut bool) -> Result<String, String> {
        *parked = false;
        let db = self.db.lock().expect("database lock");
        let ready = ready(&db, &task.to_string(), self.cards_at_once(), parked);
        drop(db);
        if ready.is_err() {
            self.changed();
        }
        ready
    }

    /// A waiting card starts with the agent of `agent`, with the folder as it is now: it goes to In progress as that
    /// conversation's work. Returns its brief, which is the one handed out; see [`CardStore::ready_directed`] for one
    /// that may not start. One that may not gives up the worktree made for it, and the conversation made for it goes to
    /// History, so it starts anew when its turn comes.
    pub fn dispatched(&self, task: Uuid, agent: Uuid, start_tree: Option<&str>, start_head: Option<&str>) -> Result<String, String> {
        let mut parked = false;
        self.dispatched_outcome(task, agent, start_tree, start_head, &mut parked)
    }

    /// Include the result of the final readiness check, which may race a board edit.
    pub fn dispatched_outcome(&self, task: Uuid, agent: Uuid, start_tree: Option<&str>, start_head: Option<&str>, parked: &mut bool) -> Result<String, String> {
        *parked = false;
        let db = self.db.lock().expect("database lock");
        let task_id = task.to_string();
        let had = query(&db, "d.task_id = ?1", [&task_id]).map_err(|error| error.to_string())?.first().is_some_and(|card| card.agent == Some(agent));
        let brief = match ready(&db, &task_id, self.cards_at_once(), parked).and_then(|brief| in_its_folder(&db, &task_id, start_head).map(|()| brief)) {
            Ok(brief) => brief,
            Err(why) => {
                db.execute("UPDATE directed SET worktree = NULL, branch = NULL WHERE task_id = ?1 AND state = 'waiting' AND agent_card IS NULL", [&task_id])
                    .map_err(|error| error.to_string())?;
                drop(db);
                // The agent a card starts again with keeps its conversation.
                if !had {
                    self.put_away(agent);
                }
                self.changed();
                return Err(why);
            }
        };
        let harness: Option<String> = db.query_row("SELECT harness FROM directed WHERE task_id = ?1", [&task_id], |row| row.get(0)).map_err(|error| error.to_string())?;
        let at = now();
        db.execute(
            "UPDATE directed SET state = 'working', agent_card = ?1, start_tree = ?2, start_head = ?3, fingerprint = NULL, round_at = ?4, reported = 0, reminded = 0,
                 crowded = 0, fix_text = NULL, updated_at = ?4 WHERE task_id = ?5",
            params![agent.to_string(), start_tree, start_head, at, task_id],
        )
        .map_err(|error| error.to_string())?;
        db.execute(
            "UPDATE tasks SET lane = 'in_progress', card_id = ?1, problem = NULL, done_at = NULL, ended = NULL, ended_at = NULL, updated_at = ?2 WHERE id = ?3",
            params![agent.to_string(), at, task_id],
        )
        .map_err(|error| error.to_string())?;
        record_task_session(&db, &task_id, Some(&agent.to_string()), None, harness.as_deref(), at).map_err(|error| error.to_string())?;
        drop(db);
        self.changed();
        Ok(brief)
    }

    /// A card that was to start did not: it goes back to To do, saying why, and is the Director's no more.
    pub fn not_started(&self, task: Uuid, why: &str) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        let tx = db.unchecked_transaction()?;
        let eligible: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM directed WHERE task_id = ?1
            AND ((state = 'waiting' AND agent_card IS NULL) OR state = 'working') AND check_fix IS NULL)",
            [task.to_string()], |row| row.get(0))?;
        if !eligible { return Ok(false); }
        give_back(&tx, &task.to_string(), why)?;
        tx.commit()?;
        drop(db);
        self.changed();
        Ok(true)
    }

    /// The card an agent was handed by a Director, whatever became of it since.
    pub fn directed_agent(&self, agent: Uuid) -> anyhow::Result<Option<Directed>> {
        let db = self.db.lock().expect("database lock");
        Ok(query(&db, "d.agent_card = ?1 ORDER BY d.updated_at DESC LIMIT 1", [agent.to_string()])?.into_iter().next())
    }

    /// The Director that started a conversation's agent, if a Director did: to hand it a card, or to look something up.
    pub fn director_of_agent(&self, agent: Uuid) -> anyhow::Result<Option<Uuid>> {
        let db = self.db.lock().expect("database lock");
        let found: Option<String> = db
            .query_row("SELECT d.id FROM cards c JOIN cards d ON d.id = c.spawned_by AND d.role = ?2 WHERE c.id = ?1", params![agent.to_string(), DIRECTOR], |row| row.get(0))
            .optional()?;
        Ok(id(found))
    }

    /// The owner wrote to a conversation whose agent a Director started, or stopped it: what it asks from then on
    /// is theirs, also once its card is done.
    pub fn stepped_in(&self, agent: Uuid) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        db.execute("UPDATE cards SET stepped_in = 1 WHERE id = ?1", [agent.to_string()])?;
        Ok(())
    }

    /// Whether the owner stepped in on a conversation, as [`CardStore::stepped_in`] notes.
    pub fn has_stepped_in(&self, agent: Uuid) -> bool {
        let db = self.db.lock().expect("database lock");
        db.query_row("SELECT stepped_in FROM cards WHERE id = ?1", [agent.to_string()], |row| row.get(0)).optional().ok().flatten().unwrap_or(false)
    }

    /// Marks the ask `ask` a conversation waits on as held by `with`, such as `Storefront Director`, who answers it in
    /// the owner's place, or gives it back to the owner with None. The owner may still answer it. False when the
    /// conversation no longer waits on that ask.
    pub fn hold_ask(&self, card: Uuid, ask: &str, with: Option<&str>) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        let waiting: Option<String> = db.query_row("SELECT ask FROM cards WHERE id = ?1", [card.to_string()], |row| row.get(0)).optional()?;
        let matches = waiting.and_then(|waiting| serde_json::from_str::<Ask>(&waiting).ok()).is_some_and(|waiting| waiting.id == ask);
        if matches {
            db.execute("UPDATE cards SET ask_with = ?1, ask_with_id = ?2, updated_at = ?3 WHERE id = ?4", params![with, with.map(|_| ask), now(), card.to_string()])?;
            drop(db);
            self.changed();
        }
        Ok(matches)
    }

    /// Who holds the ask a conversation waits on in the owner's place, if anyone does.
    pub fn ask_holder(&self, card: Uuid) -> anyhow::Result<Option<String>> {
        let db = self.db.lock().expect("database lock");
        Ok(load_card(&db, OWNER, &card.to_string()).ok().and_then(|card| card.ask_with))
    }

    /// The last words of a conversation's agent, if it said any.
    pub fn last_words(&self, card: Uuid) -> anyhow::Result<Option<String>> {
        let db = self.db.lock().expect("database lock");
        Ok(db.query_row("SELECT last_agent_message FROM cards WHERE id = ?1", [card.to_string()], |row| row.get(0)).optional()?.flatten())
    }

    /// A Director proceeded the plan `ask` its agent's conversation waits on, in the owner's place: as the owner's
    /// Proceed does, the plan goes on the board in In progress as that conversation's work, and the conversation is
    /// queued until its work starts. Returns the plan, or why it may not go ahead, such as when it no longer waits on it.
    pub fn proceed_held(&self, card: Uuid, ask: &str) -> Result<String, String> {
        let db = self.db.lock().expect("database lock");
        let found = load_card(&db, OWNER, &card.to_string()).map_err(|_| "its conversation is no longer on this machine".to_string())?;
        let plan = match &found.ask {
            Some(Ask { id, kind: AskKind::Plan { plan } }) if id == ask => plan.clone(),
            Some(Ask { kind: AskKind::Plan { .. }, .. }) => return Err("it waits on a newer plan now".into()),
            _ => return Err("it no longer waits on that plan".into()),
        };
        if found.terminal {
            return Err("its session is open in a terminal on the machine".into());
        }
        add_proceeded(&db, &found, &plan).map_err(|error| error.to_string())?;
        // A turn under way carries it out where it is, as Claude Code's does. Otherwise it waits for the folder.
        let stage = if found.stage() == Stage::Running { Stage::Running } else { Stage::Queued };
        db.execute(
            "UPDATE cards SET stage = ?1, outcome = NULL, ask = '', ask_with = NULL, ask_with_id = NULL, updated_at = ?2 WHERE id = ?3",
            params![stage.as_str(), now(), found.id],
        )
        .map_err(|error| error.to_string())?;
        drop(db);
        self.changed();
        Ok(plan)
    }

    /// Terminal board work the Director looked at, or whose check can no longer send it back. Work sent back later
    /// brings its agent out of History. The owner's Done resolves the handoff for History only. It never changes the
    /// verdict or counts as a passed check.
    pub fn through_agents(&self, project: Uuid, led: bool) -> anyhow::Result<Vec<(Uuid, Uuid)>> {
        let db = self.db.lock().expect("database lock");
        normalize_closed(&db)?;
        uncover_later(&db)?;
        let mut statement = db.prepare(&through_sql())?;
        let rows = statement.query_map(params![project.to_string(), led, Option::<String>::None, Option::<String>::None], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
        Ok(rows.filter_map(Result::ok).filter_map(|(task, agent)| Some((task.parse().ok()?, agent.parse().ok()?))).collect())
    }

    /// Called at the end of the Director turn that received the answer.
    pub fn answered_research(&self, director: Uuid) -> anyhow::Result<Vec<Uuid>> {
        let db = self.db.lock().expect("database lock");
        let mut statement = db.prepare(&research_sql())?;
        let rows = statement.query_map(params![director.to_string(), Option::<String>::None], |row| row.get::<_, String>(0))?;
        Ok(rows.filter_map(Result::ok).filter_map(|id| id.parse().ok()).collect())
    }

    /// How many agents a Director started to look something up are still on its questions: one with several open is one.
    pub fn research_open(&self, director: Uuid) -> anyhow::Result<usize> {
        let db = self.db.lock().expect("database lock");
        let open: i64 = db.query_row(
            "SELECT COUNT(DISTINCT k.asked_card) FROM room_asks a JOIN room_ask_cards k ON k.post_id = a.post_id JOIN cards c ON c.id = k.asked_card
             WHERE k.card_id = ?1 AND a.state = 'open' AND c.spawned_by = ?1",
            [director.to_string()],
            |row| row.get(0),
        )?;
        Ok(open.max(0) as usize)
    }

    /// How many of a Director's questions to agents outside rooms it still waits on: those open, and those that ended
    /// but whose ending it was not told yet, so none drops out between an agent's answer and the Director hearing it. An
    /// open one put to an agent in History counts no more, since nobody is left to answer it; one that ended counts until
    /// it is told, also once its agent went to History, as one that answered or was closed does.
    pub fn director_asks_pending(&self, director: Uuid) -> anyhow::Result<usize> {
        let db = self.db.lock().expect("database lock");
        let pending: i64 = db.query_row(
            "SELECT COUNT(*) FROM room_asks a JOIN room_ask_cards k ON k.post_id = a.post_id JOIN cards c ON c.id = k.asked_card
             WHERE k.card_id = ?1 AND ((a.state = 'open' AND c.stage != 'history') OR (a.state != 'open' AND a.reported = 0))",
            [director.to_string()],
            |row| row.get(0),
        )?;
        Ok(pending.max(0) as usize)
    }

    /// How many agents a Director started to look something up since `since`: those it started, but not those
    /// its cards were handed to.
    pub fn research_since(&self, director: Uuid, since: i64) -> anyhow::Result<usize> {
        let db = self.db.lock().expect("database lock");
        let started: i64 = db.query_row(
            "SELECT COUNT(*) FROM cards WHERE spawned_by = ?1 AND created_at >= ?2 AND id NOT IN (SELECT agent_card FROM directed WHERE agent_card IS NOT NULL)",
            params![director.to_string(), since],
            |row| row.get(0),
        )?;
        Ok(started.max(0) as usize)
    }
}

/// Whether a waiting card may start, where `places` run side by side, and its brief: see [`CardStore::ready_directed`].
fn ready(db: &Connection, task_id: &str, places: usize, parked: &mut bool) -> Result<String, String> {
    let sha: Option<String> = db
        .query_row("SELECT brief_sha FROM directed WHERE task_id = ?1 AND state = 'waiting'", [task_id], |row| row.get(0))
        .optional()
        .map_err(|error| error.to_string())?;
    let Some(sha) = sha else { return Err("it is no longer waiting to start".into()) };
    // A card that waits to start again with its agent has done work already: it is never given back, but the owner's.
    let rerun = db.query_row("SELECT 1 FROM directed WHERE task_id = ?1 AND agent_card IS NOT NULL", [task_id], |_| Ok(())).optional().map_err(|error| error.to_string())?.is_some();
    let found = load_task(db, task_id).map_err(|error| error.to_string())?;
    let Some(found) = found.filter(|found| found.lane == "next" && found.archived_at.is_none()) else {
        if rerun {
            *parked = to_owner_waiting(db, task_id, None).map_err(|error| error.to_string())?;
            return Err("it is no longer in Next, so it is the owner's".into());
        }
        forget(db, task_id).map_err(|error| error.to_string())?;
        return Err("it is no longer in Next".into());
    };
    // Read again at both readiness checks, including the one that takes the card after setting up its folder.
    let locked = next_locked_in(db, &found.project_id).map_err(|error| error.to_string())?;
    if locked && !rerun {
        return Err(NEXT_LOCKED.into());
    }
    if brief_sha(&found.brief) != sha {
        if rerun {
            *parked = to_owner_waiting(db, task_id, Some("Its brief changed while it waited to start again, so it is yours.")).map_err(|error| error.to_string())?;
            return Err("its brief changed while it waited to start again, so it waits for the owner".into());
        }
        give_back(db, task_id, "Its brief changed after the Director handed it out, so it did not start.").map_err(|error| error.to_string())?;
        return Err("its brief changed after you handed it out, so it did not start and is back in To do".into());
    }
    if found.needs_check && !found.checked {
        if rerun {
            *parked = to_owner_waiting(db, task_id, Some("It was changed by someone who may only plan, so it waits for your check.")).map_err(|error| error.to_string())?;
            return Err("it was changed by someone who may only plan, so it waits for the owner".into());
        }
        give_back(db, task_id, "It was changed by someone who may only plan and needs your check on the board before the Director can run it.").map_err(|error| error.to_string())?;
        return Err("it was changed by someone who may only plan, so it did not start and is back in To do until the owner checks it".into());
    }
    // The Bridge Service picks several cards at once and starts them one by one, so a card may have moved meanwhile.
    let turns = turns(pending_of(db, &found.project_id).map_err(|error| error.to_string())?, places, locked);
    if !turns.iter().any(|(waiting, free)| *free > 0 && waiting.iter().any(|card| card.task.to_string() == task_id)) {
        return Err("its batch changed as it was about to start, so it waits for its turn there".into());
    }
    Ok(found.brief)
}

/// Whether a card about to start works where its batch has it work. One picked to start alone, in its repository's
/// folder on the commit `start_head`, does not once another card joined its batch or a check waits for the folder: it
/// starts in a worktree instead, at the next look. A batch in a folder with no commit has no worktrees.
fn in_its_folder(db: &Connection, task_id: &str, start_head: Option<&str>) -> Result<(), String> {
    let card = query(db, "d.task_id = ?1", [task_id]).map_err(|error| error.to_string())?.into_iter().next();
    if start_head.is_some() && card.is_some_and(|card| card.side_by_side() && !card.rerun() && card.worktree.is_none()) {
        return Err("another card joined its batch, or a check waits for the folder, as it was about to start, so it starts in a worktree of its own".into());
    }
    Ok(())
}

/// A card that waited to start again with its agent is the owner's, in In progress, saying `why` when there is one.
fn to_owner_waiting(db: &Connection, task_id: &str, why: Option<&str>) -> rusqlite::Result<bool> {
    let at = now();
    if db.execute("UPDATE directed SET state = 'owner', fix_text = NULL, updated_at = ?1 WHERE task_id = ?2 AND state = 'waiting' AND agent_card IS NOT NULL", params![at, task_id])? == 0 {
        return Ok(false);
    }
    db.execute(
        "UPDATE tasks SET lane = CASE WHEN lane = 'next' THEN 'in_progress' ELSE lane END, problem = COALESCE(?1, problem), updated_at = ?2 WHERE id = ?3 AND archived_at IS NULL",
        params![why, at, task_id],
    )?;
    Ok(true)
}

impl CardStore {
    /// An implementation card's agent ended its turn well: the card is through and goes to Done, with the folder's tree
    /// `fingerprint` as its agent left it. The Director hears of it and has a look, and nothing waits for that.
    pub fn finished(&self, task: Uuid, fingerprint: Option<&str>) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        let tx = db.unchecked_transaction()?;
        let at = now();
        let task_id = task.to_string();
        let moved = tx.execute(
            "UPDATE directed SET state = 'done', fingerprint = ?1, reported = 0, reminded = 0, looked = 0, landed = CASE WHEN branch IS NULL THEN 1 ELSE landed END, updated_at = ?2
             WHERE task_id = ?3 AND state = 'working' AND is_check = 0",
            params![fingerprint, at, task_id],
        )?;
        if moved > 0 {
            to_done(&tx, &task_id, at)?;
        }
        tx.commit()?;
        drop(db);
        self.changed();
        Ok(moved > 0)
    }

    /// The Director had a look at a card that is through.
    pub fn looked(&self, task: Uuid) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        db.execute("UPDATE directed SET looked = 1, reported = 1, updated_at = ?1 WHERE task_id = ?2 AND state = 'done'", params![now(), task.to_string()])?;
        drop(db);
        self.changed();
        Ok(())
    }

    /// The Director had a look at a card in Done and sends it back to its own agent, to fix `text`, on its next fix round.
    /// It runs beside the batches, where it ran before: its branch is merged on its own first when it is not yet, and then
    /// it waits in Next to start again (see [`Self::cleaned`]). Work after its check began belongs to the next check.
    /// Returns that round, or None when it has none left and stays in Done.
    pub fn review_fix(&self, task: Uuid, text: &str, expires_at: i64) -> anyhow::Result<Option<i64>> {
        let db = self.db.lock().expect("database lock");
        let tx = db.unchecked_transaction()?;
        let task_id = task.to_string();
        let moved = tx.execute(
            "UPDATE directed SET fixes_left = fixes_left - 1, last_fix_from_check = 0, apart = 1, fix_text = ?1, looked = 1, reported = 1, expires_at = ?2, updated_at = ?3,
                 after_check = CASE WHEN covered_by IS NULL OR EXISTS (SELECT 1 FROM directed k WHERE k.task_id = directed.covered_by AND k.state = 'waiting') THEN 0 ELSE 1 END
             WHERE task_id = ?4 AND state = 'done' AND is_check = 0 AND agent_card IS NOT NULL AND fix_text IS NULL AND fixes_left > 0 AND COALESCE(merge, '') != 'conflict'
               AND EXISTS (SELECT 1 FROM tasks t WHERE t.id = directed.task_id AND t.lane = 'done' AND t.archived_at IS NULL AND t.card_id = directed.agent_card)",
            params![text.trim(), expires_at, now(), task_id],
        )?;
        reopen(&tx, &task_id)?;
        let left: Option<i64> = tx.query_row("SELECT fixes_left FROM directed WHERE task_id = ?1", [&task_id], |row| row.get(0)).optional()?;
        tx.commit()?;
        drop(db);
        self.changed();
        Ok((moved > 0).then(|| FIX_ROUNDS - left.unwrap_or(0) + 1))
    }

    /// A card's work waits for the Director's verdict, held to the folder's tree `fingerprint`: a check card that ran, or
    /// an implementation card whose turn failed, was stopped or left it unfinished.
    pub fn to_review(&self, task: Uuid, fingerprint: Option<&str>) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        let moved = db.execute(
            "UPDATE directed SET state = 'review', fingerprint = ?1, reported = 0, reminded = 0, updated_at = ?2 WHERE task_id = ?3 AND state = 'working'",
            params![fingerprint, now(), task.to_string()],
        )?;
        drop(db);
        self.changed();
        Ok(moved > 0)
    }

    /// The folder changed after the Director was told: its verdict holds to the tree it was told of now.
    pub fn refingerprint(&self, task: Uuid, fingerprint: Option<&str>) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        db.execute("UPDATE directed SET fingerprint = ?1, updated_at = ?2 WHERE task_id = ?3 AND state = 'review'", params![fingerprint, now(), task.to_string()])?;
        Ok(())
    }

    /// The Director was told of the work on these cards.
    pub fn reported(&self, tasks: &[Uuid]) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        for task in tasks {
            db.execute("UPDATE directed SET reported = 1, updated_at = ?1 WHERE task_id = ?2", params![now(), task.to_string()])?;
        }
        Ok(())
    }

    /// The Director was reminded to give its verdict on a card.
    pub fn reminded(&self, task: Uuid) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        db.execute("UPDATE directed SET reminded = 1, updated_at = ?1 WHERE task_id = ?2", params![now(), task.to_string()])?;
        Ok(())
    }

    /// The Director gave a card in review its done: the card goes to Done. A check of the Director's own making built what its
    /// brief says, which may leave out work that was merged since: unless it names its cards in `after`, they are covered no
    /// more, so the round's check still comes for them.
    pub fn review_done(&self, task: Uuid) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        let tx = db.unchecked_transaction()?;
        let at = now();
        let task_id = task.to_string();
        let moved = tx.execute(
            "UPDATE directed SET state = 'done', looked = 1, reported = 1, landed = CASE WHEN branch IS NULL THEN 1 ELSE landed END, updated_at = ?1 WHERE task_id = ?2 AND state = 'review'",
            params![at, task_id],
        )?;
        if moved > 0 {
            to_done(&tx, &task_id, at)?;
            tx.execute(
                "UPDATE directed SET covered_by = NULL, after_check = 0
                 WHERE covered_by = ?1 AND EXISTS (SELECT 1 FROM directed k WHERE k.task_id = ?1 AND k.is_check = 1 AND k.bridge_brief = 0 AND k.after_cards IS NULL)",
                [&task_id],
            )?;
        }
        tx.commit()?;
        drop(db);
        self.changed();
        Ok(moved > 0)
    }

    /// The Director sends the agent back to fix its work. Returns the round the agent is on now, or None when the
    /// card has no fix round left.
    pub fn fix_round(&self, task: Uuid) -> anyhow::Result<Option<i64>> {
        let db = self.db.lock().expect("database lock");
        let at = now();
        let moved = db.execute(
            "UPDATE directed SET state = 'working', last_fix_from_check = 0, fixes_left = fixes_left - 1, fingerprint = NULL, round_at = ?1, reported = 0, reminded = 0, updated_at = ?1
             WHERE task_id = ?2 AND state = 'review' AND fixes_left > 0",
            params![at, task.to_string()],
        )?;
        let left: Option<i64> = db.query_row("SELECT fixes_left FROM directed WHERE task_id = ?1", [task.to_string()], |row| row.get(0)).optional()?;
        drop(db);
        self.changed();
        Ok((moved > 0).then(|| FIX_ROUNDS - left.unwrap_or(0) + 1))
    }

    /// Only the review that received a reminder can be handed over for a missing verdict.
    pub fn missed_verdict(&self, task: Uuid) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        let moved = db.execute("UPDATE directed SET state = 'owner', updated_at = ?1 WHERE task_id = ?2 AND state = 'review' AND reminded = 1 AND reported = 1",
            params![now(), task.to_string()])?;
        drop(db);
        if moved > 0 { self.changed(); }
        Ok(moved > 0)
    }

    /// A late fix verdict cannot take over a round another reviewer already started.
    pub fn exhausted_review(&self, task: Uuid) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        let moved = db.execute("UPDATE directed SET state = 'owner', updated_at = ?1 WHERE task_id = ?2 AND state = 'review' AND fixes_left = 0",
            params![now(), task.to_string()])?;
        drop(db);
        if moved > 0 { self.changed(); }
        Ok(moved > 0)
    }

    /// A card's work waits for the owner from now on, in In progress, as its agent left it.
    pub fn to_owner(&self, task: Uuid) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        let moved = db.execute(&format!("UPDATE directed SET state = 'owner', updated_at = ?1 WHERE task_id = ?2 AND state IN {HELD}"), params![now(), task.to_string()])?;
        drop(db);
        self.changed();
        Ok(moved > 0)
    }

    /// The owner wrote to an agent of the Director's, or stopped it: its card is theirs from now on. Returns the
    /// card as it was, if it was the Director's.
    pub fn step_in(&self, agent: Uuid) -> anyhow::Result<Option<Directed>> {
        let waiting = {
            let db = self.db.lock().expect("database lock");
            let found = query(&db, "d.agent_card = ?1 AND d.state = 'waiting'", [agent.to_string()])?.into_iter().next();
            if let Some(held) = &found {
                to_owner_waiting(&db, &held.task.to_string(), None)?;
            }
            found
        };
        if let Some(held) = waiting {
            self.changed();
            return Ok(Some(held));
        }
        let Some(held) = self.directed_by_agent(agent)? else { return Ok(None) };
        self.to_owner(held.task)?;
        Ok(Some(held))
    }

    /// A card that cannot start again with its agent waits for the owner, in In progress, saying why.
    pub fn rerun_to_owner(&self, task: Uuid, why: &str) -> anyhow::Result<bool> {
        let db = self.db.lock().expect("database lock");
        let moved = to_owner_waiting(&db, &task.to_string(), Some(&unimatrix_protocol::cut(why, 300)))?;
        drop(db);
        self.changed();
        Ok(moved)
    }

    /// Something else changes the folder a card works in while it is at work or in review: the report on it says so.
    /// A card in a worktree of its own shares that with nothing, so it never is.
    pub fn crowded_task(&self, task: Uuid) -> anyhow::Result<()> {
        let db = self.db.lock().expect("database lock");
        db.execute(&format!("UPDATE directed SET crowded = 1 WHERE task_id = ?1 AND worktree IS NULL AND state IN {HELD}"), [task.to_string()])?;
        Ok(())
    }

    /// The project's Director was switched off: its cards not started go back to To do, and those at work or in
    /// review are the owner's. Returns the ones that were at work or in review.
    pub fn stop_directing(&self, project: Uuid) -> anyhow::Result<Vec<Directed>> {
        let db = self.db.lock().expect("database lock");
        let project = project.to_string();
        let waiting = query(&db, "d.project_id = ?1 AND d.state = 'waiting'", [&project])?;
        for card in &waiting {
            if card.rerun() {
                to_owner_waiting(&db, &card.task.to_string(), Some("The Director was switched off before it started again."))?;
            } else {
                give_back(&db, &card.task.to_string(), "The Director was switched off before it started.")?;
            }
        }
        db.execute("UPDATE directed SET fix_text = NULL WHERE project_id = ?1 AND state = 'done'", [&project])?;
        let held = query(&db, &format!("d.project_id = ?1 AND d.state IN {HELD}"), [&project])?;
        db.execute(&format!("UPDATE directed SET state = 'owner', updated_at = ?1 WHERE project_id = ?2 AND state IN {HELD}"), params![now(), project])?;
        drop(db);
        self.changed();
        Ok(held)
    }
}
