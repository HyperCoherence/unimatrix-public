//! Whether a newer UniMatrix is out. The window is usually in the tray, so the notification is shown
//! from here rather than by the page.

use crate::{text, CommandResult};
use serde_json::Value;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_notification::NotificationExt;
use unimatrix_bridge_core::Engine;
use unimatrix_updates::Updates;

/// Starts looking for updates, while the Task Hub is on. A Bridge Service with a data folder of its
/// own is a test's or a second one, and leaves that to the usual one.
pub fn start(app: &AppHandle, engine: Engine) {
    if !unimatrix_updates::runs_here(unimatrix_updates::KEY) || std::env::var_os("UNIMATRIX_BRIDGE_DATA").is_some() {
        return;
    }
    let Some(folder) = unimatrix_updates::folder() else { return };
    let handle = app.clone();
    let updates = Updates::new(folder, move || engine.status().task_hub, move || notify(&handle));
    app.manage(updates.clone());
    tauri::async_runtime::spawn(async move { updates.run().await });
}

/// The version offered now, if one is.
pub fn offered(app: &AppHandle) -> Option<String> {
    Some(app.try_state::<Updates>()?.view().offer?.version)
}

/// Shows the notification for the version offered, unless this computer had one for it already.
fn notify(app: &AppHandle) {
    let Some(updates) = app.try_state::<Updates>() else { return };
    let Some(offer) = updates.view().offer else { return };
    if !updates.claim(&offer.version) {
        return;
    }
    let title = format!("UniMatrix {} is available", offer.version);
    if let Err(error) = app.notification().builder().title(title).body(offer.note).show() {
        tracing::warn!("the notification for {} was not shown: {error}", offer.version);
    }
}

fn updates(app: &AppHandle) -> CommandResult<State<'_, Updates>> {
    app.try_state::<Updates>().ok_or_else(|| "This Bridge Service does not look for updates.".to_string())
}

/// The switch and the newer version, if one is out, or null where this program does not look for one.
#[tauri::command]
pub fn update_state(app: AppHandle) -> Option<Value> {
    serde_json::to_value(updates(&app).ok()?.view()).ok()
}

/// Switches the look for updates on or off, for the App on this computer too.
#[tauri::command]
pub fn set_update_check(app: AppHandle, on: bool) -> CommandResult<()> {
    updates(&app)?.set_on(on).map_err(text)
}

/// Starts downloading the newer version into the Downloads folder. `update_state` says how far it is.
#[tauri::command]
pub fn download_update(app: AppHandle) -> CommandResult<()> {
    let updates = updates(&app)?.inner().clone();
    let folder = app.path().download_dir().map_err(text)?;
    tauri::async_runtime::spawn(async move { updates.download(&folder).await });
    Ok(())
}

/// Opens the installer downloaded, once it was checked again. Windows asks for permission meanwhile.
#[tauri::command]
pub async fn install_update(app: AppHandle) -> CommandResult<()> {
    let updates = updates(&app)?.inner().clone();
    updates.install().await;
    Ok(())
}
