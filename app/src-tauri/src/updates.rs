//! Whether a newer UniMatrix is out, on a computer. A phone gets its updates from its store, so
//! there `update_state` answers null and the rest refuses.

use serde_json::Value;
use tauri::AppHandle;
use unimatrix_client::CommandResult;

#[cfg(desktop)]
mod here {
    use super::*;
    use std::sync::Arc;
    use tauri::{Emitter, Manager, State};
    use tauri_plugin_notification::NotificationExt;
    use unimatrix_client::ClientCore;
    use unimatrix_updates::Updates;

    /// Starts looking for updates, while the Task Hub is on. An App with a data folder of its own is
    /// a test's or a second one, and leaves that to the usual one.
    pub fn start(app: &AppHandle, core: Arc<ClientCore>) {
        if !unimatrix_updates::runs_here(unimatrix_updates::KEY) || std::env::var_os("UNIMATRIX_APP_DATA").is_some() {
            return;
        }
        let Some(folder) = unimatrix_updates::folder() else { return };
        let handle = app.clone();
        let updates = Updates::new(folder, move || !core.snapshot().hub_off, move || {
            let _ = handle.emit("update", ());
        });
        app.manage(updates.clone());
        tauri::async_runtime::spawn(async move { updates.run().await });
    }

    fn updates(app: &AppHandle) -> CommandResult<State<'_, Updates>> {
        app.try_state::<Updates>().ok_or_else(|| "This App does not look for updates.".to_string())
    }

    pub fn state(app: &AppHandle) -> Option<Value> {
        serde_json::to_value(updates(app).ok()?.view()).ok()
    }

    pub fn set_check(app: &AppHandle, on: bool) -> CommandResult<()> {
        updates(app)?.set_on(on).map_err(|error| error.to_string())
    }

    pub fn download(app: &AppHandle) -> CommandResult<()> {
        let updates = updates(app)?.inner().clone();
        let folder = app.path().download_dir().map_err(|error| error.to_string())?;
        tauri::async_runtime::spawn(async move { updates.download(&folder).await });
        Ok(())
    }

    pub async fn install(app: &AppHandle) -> CommandResult<()> {
        let updates = updates(app)?.inner().clone();
        updates.install().await;
        Ok(())
    }

    pub fn notify(app: &AppHandle) -> CommandResult<()> {
        let updates = updates(app)?;
        let Some(offer) = updates.view().offer else { return Ok(()) };
        if !updates.claim(&offer.version) {
            return Ok(());
        }
        let title = format!("UniMatrix {} is available", offer.version);
        app.notification().builder().title(title).body(offer.note).show().map_err(|error| error.to_string())
    }
}

#[cfg(mobile)]
mod here {
    use super::*;

    const REFUSED: &str = "This phone's store updates the App.";

    pub fn state(_app: &AppHandle) -> Option<Value> {
        None
    }

    pub fn set_check(_app: &AppHandle, _on: bool) -> CommandResult<()> {
        Err(REFUSED.to_string())
    }

    pub fn download(_app: &AppHandle) -> CommandResult<()> {
        Err(REFUSED.to_string())
    }

    pub async fn install(_app: &AppHandle) -> CommandResult<()> {
        Err(REFUSED.to_string())
    }

    pub fn notify(_app: &AppHandle) -> CommandResult<()> {
        Err(REFUSED.to_string())
    }
}

#[cfg(desktop)]
pub use here::start;

/// The switch and the newer version, if one is out, or null where this App does not look for one.
#[tauri::command]
pub fn update_state(app: AppHandle) -> Option<Value> {
    here::state(&app)
}

/// Switches the look for updates on or off, for the Bridge Service on this computer too.
#[tauri::command]
pub fn set_update_check(app: AppHandle, on: bool) -> CommandResult<()> {
    here::set_check(&app, on)
}

/// Starts downloading the newer version into the Downloads folder. `update_state` says how far it is.
#[tauri::command]
pub fn download_update(app: AppHandle) -> CommandResult<()> {
    here::download(&app)
}

/// Opens the installer downloaded, once it was checked again. Windows asks for permission meanwhile.
#[tauri::command]
pub async fn install_update(app: AppHandle) -> CommandResult<()> {
    here::install(&app).await
}

/// Shows the notification for the newer version, unless this computer had one for it already.
#[tauri::command]
pub fn notify_update(app: AppHandle) -> CommandResult<()> {
    here::notify(&app)
}
