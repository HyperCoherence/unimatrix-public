//! The UniMatrix App's Tauri shell, the same on a PC and a phone. All protocol,
//! pairing, signing, Rooms, Files and voice logic lives in `unimatrix-client`.

use serde::Serialize;
use serde_json::Value;
use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};
use tauri::{AppHandle, Emitter, Manager, State};
use unimatrix_client::{
    files,
    link::{Link, HUB_OFF},
    pairing::{self, CodeView},
    rooms, ClientConfig, ClientCore, CommandResult, ConfirmPrompt, SessionInfo,
};
use unimatrix_protocol::Schedule;
use uuid::Uuid;

mod alerts;
mod updates;

type SharedClient = Arc<ClientCore>;

#[tauri::command]
fn watch_activity(state: State<'_, SharedClient>, on: bool) {
    state.watch_activity(on);
}

#[tauri::command]
fn session_info(state: State<'_, SharedClient>) -> SessionInfo {
    state.session_info(cfg!(mobile))
}

#[tauri::command]
fn set_name(state: State<'_, SharedClient>, name: String) -> CommandResult<String> {
    state.set_name(name)
}

#[tauri::command]
fn set_model(state: State<'_, SharedClient>, harness: String, model: String) -> CommandResult<()> {
    state.set_model(harness, model)
}

#[tauri::command]
fn set_effort(state: State<'_, SharedClient>, harness: String, effort: String) -> CommandResult<()> {
    state.set_effort(harness, effort)
}

#[cfg(mobile)]
async fn confirm_owner(app: &AppHandle, prompt: ConfirmPrompt) -> CommandResult<()> {
    use tauri_plugin_biometric::{AuthOptions, BiometricExt};
    let label = match prompt.action.as_str() {
        "proceed" => "Proceed",
        "permit" => "Allow",
        "trust" => "Trust",
        "access" => "Auto-approve",
        "schedule" => "Schedule",
        "invite" => "Invite",
        "person" => "Save",
        _ => "Send",
    };
    let reason = if cfg!(target_os = "ios") { format!("{label}: {}", prompt.place) } else { prompt.place };
    let options = AuthOptions {
        allow_device_credential: true,
        title: Some(label.to_string()),
        cancel_title: Some("Cancel".to_string()),
        ..Default::default()
    };
    let app = app.clone();
    let asked = tauri::async_runtime::spawn_blocking(move || app.biometric().authenticate(reason, options)).await;
    match asked {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) if error.to_string().contains("passcodeNotSet") || error.to_string().contains("biometryNotEnrolled") => {
            Err("Set up a screen lock on this phone to send work from it.".to_string())
        }
        _ => Err("Not sent.".to_string()),
    }
}

#[cfg(not(mobile))]
async fn confirm_owner(_app: &AppHandle, _prompt: ConfirmPrompt) -> CommandResult<()> {
    Ok(())
}

#[tauri::command]
async fn set_task_hub(state: State<'_, SharedClient>, on: bool) -> CommandResult<()> {
    state.set_task_hub(on).await
}

#[tauri::command]
async fn set_hub_url(state: State<'_, SharedClient>, url: String) -> CommandResult<()> {
    state.set_hub_url(url).await
}

#[tauri::command]
async fn api(state: State<'_, SharedClient>, method: String, path: String, body: Option<Value>) -> CommandResult<Value> {
    state.api(method, path, body).await
}

#[tauri::command]
async fn files_list(app: AppHandle, state: State<'_, SharedClient>) -> CommandResult<Value> {
    let listed = state.cards("GET", "/v1/images", None).await.unwrap_or(Value::Array(Vec::new()));
    let files = state.files.list(&listed);
    tauri::async_runtime::spawn(async move {
        let state = app.state::<SharedClient>();
        let Ok(access) = state.reach().await else { return };
        if state.files.pass(&files::Machines { link: &state.link, access }).await {
            let _ = app.emit("files", ());
        }
    });
    Ok(files)
}

#[tauri::command]
async fn file_get(
    state: State<'_, SharedClient>,
    card: String,
    id: String,
    which: String,
    about: Option<files::About>,
    off: Option<String>,
) -> CommandResult<files::Shown> {
    state.file_get(card, id, which, about, off).await
}

/// A text file sent with a message or a post, for the page to open.
#[tauri::command]
async fn sent_file_get(state: State<'_, SharedClient>, card: Uuid, id: Uuid) -> CommandResult<Value> {
    state.sent_file(card, id).await
}

#[tauri::command]
fn kept(state: State<'_, SharedClient>) -> Option<Value> {
    state.kept()
}

#[tauri::command]
async fn show_code(state: State<'_, SharedClient>) -> CommandResult<CodeView> {
    pairing::show_code(state.inner().clone()).await
}

#[tauri::command]
fn code_state(state: State<'_, SharedClient>) -> Option<CodeView> {
    pairing::code_state(&state)
}

#[tauri::command]
async fn recording_start(state: State<'_, SharedClient>, id: u32, project_id: Uuid) -> CommandResult<u32> {
    Ok(state.recording_start(id, project_id).await)
}

#[tauri::command]
async fn recording_add(state: State<'_, SharedClient>, id: u32, audio: String) -> CommandResult<()> {
    state.recording_add(id, audio).await
}

#[tauri::command]
async fn recording_finish(state: State<'_, SharedClient>, id: u32) -> CommandResult<String> {
    state.recording_finish(id).await
}

#[tauri::command]
async fn recording_cancel(state: State<'_, SharedClient>, id: u32) -> CommandResult<()> {
    state.recording_cancel(id).await;
    Ok(())
}

#[tauri::command]
async fn voice_speak(state: State<'_, SharedClient>, project_id: Uuid, text: String, voice: Option<String>, lang: Option<String>) -> CommandResult<Value> {
    state.voice_speak_in(project_id, text, voice, lang).await
}

#[tauri::command]
fn voice_moved(state: State<'_, SharedClient>) -> bool {
    state.voice_moved()
}

#[tauri::command]
async fn pair_machine(app: AppHandle, state: State<'_, SharedClient>, code: String) -> CommandResult<String> {
    let core = state.inner().clone();
    core.pair_machine_with_nearby(code, || async {
        let _ = may_look_nearby(&app, &core).await;
    })
    .await
}

#[tauri::command]
async fn send_instruction(
    app: AppHandle,
    state: State<'_, SharedClient>,
    card_id: Uuid,
    action: String,
    text: String,
    project_name: String,
    machine_name: String,
    // The SHA-256 of each whiteboard picture sent with a message, kept on its machine first.
    attachments: Option<Vec<String>>,
    // How many of the conversation's newest messages the answer brings. All of them when it is not said.
    last: Option<u32>,
) -> CommandResult<Value> {
    state
        .send_instruction_for_part(card_id, action, text, project_name, machine_name, attachments.unwrap_or_default(), last, |prompt| confirm_owner(&app, prompt))
        .await
}

#[tauri::command]
async fn room_save(
    state: State<'_, SharedClient>,
    room_id: Option<Uuid>,
    name: String,
    members: Vec<rooms::RoomSeat>,
    closed: bool,
) -> CommandResult<Value> {
    state.room_save(room_id, name, members, closed).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn room_post(
    state: State<'_, SharedClient>,
    room_id: Uuid,
    text: String,
    to: Vec<String>,
    transcribed: bool,
    stop: bool,
    pictures: Option<Vec<rooms::NewPicture>>,
    files: Option<Vec<rooms::NewFile>>,
) -> CommandResult<Value> {
    let (pictures, files) = (pictures.unwrap_or_default(), files.unwrap_or_default());
    if stop || (pictures.is_empty() && files.is_empty()) {
        state.room_post(room_id, text, to, transcribed, stop).await
    } else {
        state.room_post_with_files(room_id, text, to, transcribed, pictures, files).await
    }
}

#[tauri::command]
async fn set_access(
    app: AppHandle,
    state: State<'_, SharedClient>,
    project_id: Uuid,
    machine_id: Uuid,
    project_name: String,
    machine_name: String,
    access: String,
) -> CommandResult<()> {
    state
        .set_access_with_confirm(project_id, machine_id, project_name, machine_name, access, |prompt| confirm_owner(&app, prompt))
        .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn invite_person(
    app: AppHandle,
    state: State<'_, SharedClient>,
    machine_id: Uuid,
    machine_name: String,
    project_name: String,
    code: String,
    name: String,
    projects: HashMap<Uuid, String>,
) -> CommandResult<Value> {
    state
        .invite_person_with_confirm(machine_id, machine_name, project_name, code, name, projects, |prompt| confirm_owner(&app, prompt))
        .await
}

#[tauri::command]
async fn people(state: State<'_, SharedClient>, machine_id: Uuid, machine_name: String, pairing: bool) -> CommandResult<Value> {
    state.people(machine_id, machine_name, pairing).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn set_person(
    app: AppHandle,
    state: State<'_, SharedClient>,
    machine_id: Uuid,
    machine_name: String,
    app_id: Uuid,
    shown_as: String,
    name: Option<String>,
    projects: HashMap<Uuid, String>,
) -> CommandResult<Value> {
    state
        .set_person_with_confirm(machine_id, machine_name, app_id, shown_as, name, projects, |prompt| confirm_owner(&app, prompt))
        .await
}

#[tauri::command]
async fn set_harness(
    state: State<'_, SharedClient>,
    project_id: Uuid,
    machine_id: Uuid,
    project_name: String,
    machine_name: String,
    harness: String,
) -> CommandResult<()> {
    state.set_harness(project_id, machine_id, project_name, machine_name, harness).await
}

#[tauri::command]
async fn set_next_locked(
    state: State<'_, SharedClient>,
    project_id: Uuid,
    machine_id: Uuid,
    project_name: String,
    machine_name: String,
    locked: bool,
) -> CommandResult<()> {
    state.set_next_locked(project_id, machine_id, project_name, machine_name, locked).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn set_card_check(
    state: State<'_, SharedClient>,
    project_id: Uuid,
    machine_id: Uuid,
    project_name: String,
    machine_name: String,
    task_id: Uuid,
    title: String,
    brief: String,
    checked: bool,
) -> CommandResult<()> {
    state.set_card_check(project_id, machine_id, project_name, machine_name, task_id, title, brief, checked).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn set_schedule(
    app: AppHandle,
    state: State<'_, SharedClient>,
    project_id: Uuid,
    machine_id: Uuid,
    project_name: String,
    machine_name: String,
    harness: String,
    task_id: Uuid,
    brief: String,
    schedule: Schedule,
    run_now: bool,
) -> CommandResult<Value> {
    state
        .set_schedule_with_confirm(project_id, machine_id, project_name, machine_name, harness, task_id, brief, schedule, run_now, |prompt| {
            confirm_owner(&app, prompt)
        })
        .await
}

#[cfg(target_os = "android")]
mod phone {
    use tauri::{
        plugin::{Builder, PluginHandle, TauriPlugin},
        Manager, Wry,
    };

    pub struct Push(pub PluginHandle<Wry>);
    pub struct Nearby(pub PluginHandle<Wry>);
    pub struct Screen(pub PluginHandle<Wry>);

    pub fn plugins() -> [TauriPlugin<Wry>; 3] {
        [native("push", "PushPlugin", Push), native("nearby", "NearbyPlugin", Nearby), native("screen", "ScreenPlugin", Screen)]
    }

    fn native<T: Send + Sync + 'static>(name: &'static str, class: &'static str, keep: fn(PluginHandle<Wry>) -> T) -> TauriPlugin<Wry> {
        Builder::new(name)
            .setup(move |app, api| {
                let handle = api.register_android_plugin("com.octagoninteractive.unimatrix.app", class)?;
                app.manage(keep(handle));
                Ok(())
            })
            .build()
    }

    pub async fn ask<T: serde::de::DeserializeOwned + Send + 'static>(app: &tauri::AppHandle, command: &'static str, args: serde_json::Value) -> Option<T> {
        run(app.try_state::<Push>()?.0.clone(), command, args).await
    }

    pub async fn ask_nearby<T: serde::de::DeserializeOwned + Send + 'static>(app: &tauri::AppHandle, command: &'static str) -> Option<T> {
        run(app.try_state::<Nearby>()?.0.clone(), command, serde_json::json!({})).await
    }

    pub async fn ask_screen<T: serde::de::DeserializeOwned + Send + 'static>(app: &tauri::AppHandle, command: &'static str, args: serde_json::Value) -> Option<T> {
        run(app.try_state::<Screen>()?.0.clone(), command, args).await
    }

    async fn run<T: serde::de::DeserializeOwned + Send + 'static>(handle: PluginHandle<Wry>, command: &'static str, args: serde_json::Value) -> Option<T> {
        tauri::async_runtime::spawn_blocking(move || handle.run_mobile_plugin::<T>(command, args).ok()).await.ok().flatten()
    }
}

#[derive(Serialize)]
struct AlertsState {
    alerts: &'static str,
    error: Option<String>,
}

#[tauri::command]
async fn push_register(app: AppHandle, state: State<'_, SharedClient>, ask: Option<bool>) -> CommandResult<AlertsState> {
    #[cfg(target_os = "android")]
    {
        use serde::Deserialize;
        #[derive(Deserialize)]
        struct Token {
            #[serde(default)]
            allowed: bool,
            token: Option<String>,
            error: Option<String>,
        }
        let unavailable = |error: &str| -> CommandResult<AlertsState> { Ok(AlertsState { alerts: "unavailable", error: Some(error.to_string()) }) };
        if state.snapshot().hub_off {
            return unavailable(HUB_OFF);
        }
        let Some(answer) = phone::ask::<Token>(&app, "token", serde_json::json!({ "ask": ask.unwrap_or(false) })).await else {
            return unavailable("The phone did not say whether it can show notifications.");
        };
        let Some(token) = answer.token else {
            return unavailable(answer.error.as_deref().unwrap_or("The phone's push service gave no address."));
        };
        let given = state.call("PUT", "/v1/push", Some(serde_json::json!({ "kind": "fcm", "token": token }))).await?;
        if !given["delivers"].as_bool().unwrap_or(false) {
            return unavailable("The Task Hub cannot wake phones.");
        }
        return Ok(AlertsState { alerts: if answer.allowed { "on" } else { "off" }, error: None });
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, state, ask, HUB_OFF);
        let error = cfg!(target_os = "ios").then(|| "This iPhone version shows no notifications yet.".to_string());
        Ok(AlertsState { alerts: "unavailable", error })
    }
}

#[tauri::command]
async fn keep_awake(app: AppHandle, on: bool) -> CommandResult<()> {
    #[cfg(target_os = "android")]
    phone::ask_screen::<serde_json::Value>(&app, "awake", serde_json::json!({ "on": on })).await;
    #[cfg(target_os = "ios")]
    app.run_on_main_thread(move || {
        if let Some(main) = objc2::MainThreadMarker::new() {
            objc2_ui_kit::UIApplication::sharedApplication(main).setIdleTimerDisabled(on);
        }
    })
    .map_err(|error| error.to_string())?;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let _ = (app, on);
    Ok(())
}

#[tauri::command]
async fn full_screen(app: AppHandle, on: bool) -> CommandResult<()> {
    #[cfg(target_os = "android")]
    phone::ask_screen::<serde_json::Value>(&app, "fullScreen", serde_json::json!({ "on": on })).await;
    #[cfg(not(target_os = "android"))]
    let _ = (app, on);
    Ok(())
}

#[cfg(not(target_os = "ios"))]
fn find_nearby(link: &Link) {
    static STARTED: std::sync::Once = std::sync::Once::new();
    let link = link.clone();
    STARTED.call_once(move || {
        tauri::async_runtime::spawn(link.find_nearby());
    });
}

#[tauri::command]
async fn allow_nearby(app: AppHandle, state: State<'_, SharedClient>) -> CommandResult<bool> {
    Ok(may_look_nearby(&app, &state).await)
}

async fn may_look_nearby(app: &AppHandle, state: &ClientCore) -> bool {
    #[cfg(target_os = "android")]
    {
        use serde::Deserialize;
        #[derive(Deserialize)]
        struct Allowed {
            allowed: bool,
        }
        let allowed = phone::ask_nearby::<Allowed>(app, "allow").await.is_some_and(|answer| answer.allowed);
        if allowed {
            find_nearby(&state.link);
        }
        return allowed;
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, state);
        false
    }
}

#[tauri::command]
fn notify(app: AppHandle, alert: unimatrix_protocol::Alert) -> CommandResult<()> {
    #[cfg(desktop)]
    {
        use tauri_plugin_notification::NotificationExt;
        let notice = alerts::notice(&alert.shortened());
        let body = if notice.text.trim().is_empty() { notice.summary } else { format!("{}\n{}", notice.summary, notice.text) };
        app.notification().builder().title(notice.title).body(body).show().map_err(|error| error.to_string())?;
    }
    #[cfg(mobile)]
    let _ = (app, alert);
    Ok(())
}

#[tauri::command]
async fn push_opened(app: AppHandle) -> Option<serde_json::Value> {
    #[cfg(target_os = "android")]
    {
        use serde::Deserialize;
        #[derive(Deserialize)]
        struct Opened {
            card: Option<Uuid>,
            #[serde(default)]
            asking: String,
        }
        let opened = phone::ask::<Opened>(&app, "opened", serde_json::json!({})).await?;
        return opened.card.map(|card| serde_json::json!({ "card": card, "asking": opened.asking }));
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        None
    }
}

#[cfg(target_os = "linux")]
fn allow_microphone(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    use gtk::glib::Cast;
    use webkit2gtk::{PermissionRequestExt, SettingsExt, UserMediaPermissionRequest, UserMediaPermissionRequestExt, WebViewExt};
    window.with_webview(|webview| {
        let view = webview.inner();
        if let Some(settings) = WebViewExt::settings(&view) {
            settings.set_enable_media_stream(true);
        }
        view.connect_permission_request(|_, request| {
            let microphone = request
                .downcast_ref::<UserMediaPermissionRequest>()
                .is_some_and(|media| media.is_for_audio_device() && !media.is_for_video_device());
            if microphone {
                request.allow();
            }
            microphone
        });
    })
}

#[cfg(windows)]
#[path = "../../../shared-ui/webview_failure.rs"]
mod webview_failure;

#[cfg(windows)]
fn watch_page(window: &tauri::WebviewWindow, dir: &std::path::Path) {
    use std::io::Write;
    use webview_failure::{Failure, INTERVAL};

    let path = dir.join("app.log");
    let log = move |line: String| {
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(file, "{:?} {line}", std::time::SystemTime::now());
        }
    };
    let app = window.app_handle().clone();
    // The limit must survive the very restart it guards.
    let stamp = dir.join("webview-restart");
    webview_failure::watch(window, log.clone(), move |failure, core| {
        if failure == Failure::Renderer {
            let result = unsafe { core.Reload() };
            log(format!("WebView2 reload: {result:?}"));
            return;
        }
        match std::fs::metadata(&stamp).and_then(|m| m.modified()) {
            Ok(time) if time.elapsed().unwrap_or_default() < INTERVAL => {
                log("WebView2 restart limit reached".into());
                return;
            }
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                log(format!("WebView2 restart skipped: {error}"));
                return;
            }
            _ => {}
        }
        if let Err(error) = std::fs::write(&stamp, b"restart") {
            log(format!("WebView2 restart skipped: {error}"));
            return;
        }
        log("WebView2 browser exited, App restart requested".into());
        app.request_restart();
    });
}

#[cfg(windows)]
fn allow_microphone(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    use webview2_com::{Microsoft::Web::WebView2::Win32::*, PermissionRequestedEventHandler};
    window.with_webview(|webview| unsafe {
        let Ok(core) = webview.controller().CoreWebView2() else { return };
        let mut token = Default::default();
        let _ = core.add_PermissionRequested(
            &PermissionRequestedEventHandler::create(Box::new(|_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
                args.PermissionKind(&mut kind)?;
                if kind == COREWEBVIEW2_PERMISSION_KIND_MICROPHONE {
                    args.SetState(COREWEBVIEW2_PERMISSION_STATE_ALLOW)?;
                }
                Ok(())
            })),
            &mut token,
        );
    })
}

fn data_dir(app: &AppHandle) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let dir = match std::env::var_os("UNIMATRIX_APP_DATA") {
        Some(dir) => PathBuf::from(dir),
        None => app.path().app_data_dir()?,
    };
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

#[cfg(desktop)]
const WINDOW_STATE: tauri_plugin_window_state::StateFlags = tauri_plugin_window_state::StateFlags::SIZE
    .union(tauri_plugin_window_state::StateFlags::POSITION)
    .union(tauri_plugin_window_state::StateFlags::MAXIMIZED);

#[cfg(desktop)]
fn restore_window(window: &tauri::WebviewWindow) {
    use tauri_plugin_window_state::{AppHandleExt, WindowExt};
    if saved_window_damaged(window) {
        let _ = window.app_handle().save_window_state(WINDOW_STATE);
    } else {
        let _ = window.restore_state(WINDOW_STATE);
    }
    let _ = keep_on_screen(window);
    window.state::<WindowKept>().maximized.store(window.is_maximized().unwrap_or_default(), std::sync::atomic::Ordering::SeqCst);
}

#[cfg(desktop)]
fn saved_window_damaged(window: &tauri::WebviewWindow) -> bool {
    use tauri_plugin_window_state::AppHandleExt;
    let app = window.app_handle();
    let Ok(dir) = app.path().app_config_dir() else { return false };
    let Some(saved) = std::fs::read_to_string(dir.join(app.filename())).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()) else {
        return false;
    };
    let main = &saved["main"];
    let within = |key: &str, low: i64, high: i64| main[key].as_i64().is_some_and(|value| (low..=high).contains(&value));
    !main.is_null() && !(within("width", 1, 32_767) && within("height", 1, 32_767) && within("x", -32_767, 32_767) && within("y", -32_767, 32_767))
}

#[cfg(desktop)]
fn keep_on_screen(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    let Some(first) = window.config().app.windows.first() else { return Ok(()) };
    if window.is_maximized()? {
        return Ok(());
    }
    let inner = window.inner_size()?.to_logical::<f64>(window.scale_factor()?);
    let small = inner.width + 1.0 < first.min_width.unwrap_or_default() || inner.height + 1.0 < first.min_height.unwrap_or_default();
    let (at, size) = (window.outer_position()?, window.outer_size()?);
    let monitors = window.available_monitors()?;
    let on_a_screen = |x: i32, y: i32| {
        monitors.iter().any(|monitor| {
            let (from, room) = (monitor.position(), monitor.size());
            x >= from.x && y >= from.y && x < from.x + room.width as i32 && y < from.y + room.height as i32
        })
    };
    let (left, right) = (at.x + 64, at.x + size.width as i32 - 64);
    let (top, bottom) = (at.y + 16, at.y + size.height as i32 - 16);
    let seen = on_a_screen(left, top) && on_a_screen(right, top) && on_a_screen(left, bottom) && on_a_screen(right, bottom);
    if small || !seen {
        if let Some(main) = window.primary_monitor()? {
            window.set_position(*main.position())?;
        }
        window.set_size(tauri::LogicalSize::new(first.width, first.height))?;
        window.center()?;
    }
    Ok(())
}

#[cfg(desktop)]
#[derive(Default)]
struct WindowKept {
    maximized: std::sync::atomic::AtomicBool,
    changes: std::sync::atomic::AtomicU64,
    page_hidden: std::sync::atomic::AtomicBool,
}

#[cfg(desktop)]
fn window_keeper() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    use std::sync::atomic::Ordering;
    use tauri_plugin_window_state::AppHandleExt;
    tauri::plugin::Builder::new("window-keeper")
        .setup(|app, _| {
            app.manage(WindowKept::default());
            Ok(())
        })
        .on_window_ready(|window| {
            let this = window.clone();
            window.on_window_event(move |event| match event {
                tauri::WindowEvent::CloseRequested { .. } => {
                    if this.is_minimized().unwrap_or_default() && this.state::<WindowKept>().maximized.load(Ordering::SeqCst) {
                        let _ = this.hide();
                        let _ = this.maximize();
                    }
                }
                tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_) => {
                    let minimized = this.is_minimized().unwrap_or_default();
                    show_page(&this, !minimized);
                    if minimized {
                        return;
                    }
                    let kept = this.state::<WindowKept>();
                    kept.maximized.store(this.is_maximized().unwrap_or_default(), Ordering::SeqCst);
                    let change = kept.changes.fetch_add(1, Ordering::SeqCst) + 1;
                    let window = this.clone();
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        if window.state::<WindowKept>().changes.load(Ordering::SeqCst) != change {
                            return;
                        }
                        let app = window.app_handle().clone();
                        let _ = app.clone().run_on_main_thread(move || {
                            if !window.is_minimized().unwrap_or_default() {
                                let _ = app.save_window_state(WINDOW_STATE);
                            }
                        });
                    });
                }
                _ => {}
            });
        })
        .build()
}

#[cfg(desktop)]
fn show_page(window: &tauri::Window, shown: bool) {
    use std::sync::atomic::Ordering;
    if !cfg!(windows) {
        return;
    }
    let hidden = !shown;
    if window.state::<WindowKept>().page_hidden.swap(hidden, Ordering::SeqCst) == hidden {
        return;
    }
    for webview in window.webviews() {
        let _ = if shown { webview.show() } else { webview.hide() };
        if shown && window.is_focused().unwrap_or_default() {
            let _ = webview.set_focus();
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[allow(unused_mut)]
    let mut builder = tauri::Builder::default();
    #[cfg(desktop)]
    if std::env::var_os("UNIMATRIX_APP_DATA").is_none() {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }));
    }
    #[cfg(desktop)]
    {
        let mut window_state = tauri_plugin_window_state::Builder::new().with_state_flags(WINDOW_STATE).skip_initial_state("main");
        if let Some(dir) = std::env::var_os("UNIMATRIX_APP_DATA") {
            window_state = window_state.with_filename(PathBuf::from(dir).join(tauri_plugin_window_state::DEFAULT_FILENAME).to_string_lossy());
        }
        builder = builder.plugin(window_keeper()).plugin(window_state.build()).plugin(tauri_plugin_notification::init());
    }
    #[cfg(mobile)]
    {
        builder = builder.plugin(tauri_plugin_barcode_scanner::init()).plugin(tauri_plugin_biometric::init());
    }
    #[cfg(target_os = "android")]
    for plugin in phone::plugins() {
        builder = builder.plugin(plugin);
    }
    builder
        .setup(|app| {
            #[cfg(windows)]
            let dir = data_dir(app.handle())?;
            #[cfg(any(windows, target_os = "linux"))]
            if let Some(window) = app.get_webview_window("main") {
                #[cfg(windows)]
                watch_page(&window, &dir);
                allow_microphone(&window)?;
            }
            if let Some(window) = app.get_webview_window("main") {
                #[cfg(desktop)]
                restore_window(&window);
                window.show()?;
            }
            #[cfg(not(windows))]
            let dir = data_dir(app.handle())?;
            let core = Arc::new(ClientCore::open(&dir, ClientConfig::unimatrix_app()).map_err(|e| -> Box<dyn std::error::Error> { e.into() })?);
            #[cfg(desktop)]
            find_nearby(&core.link);
            app.manage(core.clone());
            #[cfg(desktop)]
            updates::start(app.handle(), core.clone());

            let hub_handle = app.handle().clone();
            tauri::async_runtime::spawn(core.clone().listen_hub(move || {
                let _ = hub_handle.emit("changed", ());
            }));
            let activity_handle = app.handle().clone();
            tauri::async_runtime::spawn(core.clone().listen_activity(move |activity| {
                let _ = activity_handle.emit("activity", activity);
            }));
            let direct_handle = app.handle().clone();
            tauri::async_runtime::spawn(core.clone().listen_directly(move || {
                let _ = direct_handle.emit("changed", ());
            }));
            tauri::async_runtime::spawn(async move {
                let _ = core.machines().await;
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            session_info,
            watch_activity,
            set_task_hub,
            set_hub_url,
            api,
            kept,
            pair_machine,
            show_code,
            code_state,
            send_instruction,
            room_save,
            room_post,
            set_access,
            set_harness,
            set_next_locked,
            set_card_check,
            invite_person,
            people,
            set_person,
            set_schedule,
            set_model,
            set_effort,
            set_name,
            recording_start,
            recording_add,
            recording_finish,
            recording_cancel,
            voice_speak,
            voice_moved,
            push_register,
            push_opened,
            keep_awake,
            full_screen,
            notify,
            updates::update_state,
            updates::set_update_check,
            updates::download_update,
            updates::install_update,
            updates::notify_update,
            allow_nearby,
            files_list,
            file_get,
            sent_file_get
        ])
        .build(tauri::generate_context!())
        .expect("the App failed to start")
        .run(|_app, _event| {
            #[cfg(mobile)]
            if let tauri::RunEvent::Resumed = _event {
                let _ = _app.emit("resumed", ());
            }
        });
}
