//! The machine's projects, as an App lists them.

use super::*;

#[derive(Serialize)]
pub(crate) struct ProjectView {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) harness: String,
    /// What the project's agents may do after Proceed: `full_access` with auto-approve on, otherwise `edit_folder`.
    pub(crate) access: String,
    pub(crate) busy: bool,
    /// Whether it has a Director. Left out by a machine from before Directors, which an App then offers none on.
    pub(crate) director: bool,
    pub(crate) machine_id: String,
    pub(crate) machine_name: String,
    pub(crate) last_seen: i64,
    pub(crate) online: bool,
    /// The agent programs its machine offers, which an App lets the user switch it between.
    /// Left out by a machine from before, whose projects keep the agent its Bridge Service gave them.
    pub(crate) agent_choices: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) offered: Option<Vec<String>>,
    /// Its presence tells the App this machine can hold new starts in Next.
    pub(crate) next_locked: bool,
}

pub(crate) async fn list_projects(State(store): State<CardStore>) -> ApiResult<Json<Vec<ProjectView>>> {
    let db = store.db.lock().expect("database lock");
    let mut statement = db.prepare(
        "SELECT p.id, p.name, p.harness, p.access, p.busy, m.id, m.name, m.last_seen, m.offered, p.director,
                EXISTS (SELECT 1 FROM next_locks WHERE project_id = p.id)
         FROM projects p JOIN machines m ON m.id = p.machine_id
         WHERE m.account_id = ?1 ORDER BY m.name, p.name",
    )?;
    let projects = statement
        .query_map([OWNER], |row| {
            let last_seen: i64 = row.get(7)?;
            let offered: Option<String> = row.get(8)?;
            Ok(ProjectView {
                id: row.get(0)?,
                name: row.get(1)?,
                harness: row.get(2)?,
                access: row.get(3)?,
                busy: row.get(4)?,
                director: row.get(9)?,
                next_locked: row.get(10)?,
                machine_id: row.get(5)?,
                machine_name: row.get(6)?,
                last_seen,
                online: now() - last_seen <= OFFLINE_AFTER_SECONDS,
                agent_choices: true,
                offered: offered.map(|names| names.split(',').filter(|name| !name.is_empty()).map(str::to_string).collect()),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(projects))
}
