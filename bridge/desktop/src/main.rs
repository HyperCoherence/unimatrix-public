//! The Bridge Service desktop program: a window and tray icon over the core engine.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::Serialize;
use std::{collections::HashMap, path::PathBuf};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, State, WindowEvent,
};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use unimatrix_bridge_core::{
    harness,
    setup::{self, AgentSetup, Setup},
    CodePairing, CustomVoice, Engine, Invite, PairingView, Person, Project, Role, Secret, SpokenAudio, Status, TrustedApp, VoiceListItem, VoiceSamplePreview,
};
use unimatrix_protocol::{Access, Harness, Permit};
use uuid::Uuid;

mod updates;

type CommandResult<T> = Result<T, String>;

fn text<E: std::fmt::Display>(error: E) -> String {
    error.to_string()
}

#[derive(Serialize)]
struct ProjectRow {
    #[serde(flatten)]
    project: Project,
    busy: bool,
    harness_found: bool,
    /// The agent program its Director is on, while it has one switched on.
    director: Option<Harness>,
    /// How many of its cards are scheduled.
    scheduled: usize,
    /// The names of the open rooms its agent on this machine is in, but for the machine's own.
    rooms: Vec<String>,
}

#[tauri::command]
fn list_projects(engine: State<'_, Engine>) -> CommandResult<Vec<ProjectRow>> {
    let mut stops = engine.stops_with_projects();
    Ok(engine
        .projects()
        .map_err(text)?
        .into_iter()
        .map(|project| {
            let (scheduled, rooms) = stops.remove(&project.id).unwrap_or_default();
            ProjectRow {
                busy: engine.is_busy(project.id),
                harness_found: harness::is_available(project.harness),
                director: engine.director_harness(project.id),
                scheduled,
                rooms,
                project,
            }
        })
        .collect())
}

fn parse_choice(harness: &str, access: &str) -> CommandResult<(Harness, Access)> {
    Ok((
        Harness::parse(harness).ok_or("unknown harness")?,
        Access::parse(access).ok_or("unknown access level")?,
    ))
}

#[tauri::command]
fn add_project(
    engine: State<'_, Engine>,
    name: String,
    folder: String,
    harness: String,
    access: String,
) -> CommandResult<Project> {
    let (harness, access) = parse_choice(&harness, &access)?;
    engine.add_project(&name, &folder, harness, access).map_err(text)
}

#[tauri::command]
fn update_project(
    engine: State<'_, Engine>,
    id: Uuid,
    name: String,
    harness: String,
    access: String,
) -> CommandResult<()> {
    let (harness, access) = parse_choice(&harness, &access)?;
    engine.update_project(id, &name, harness, access).map_err(text)
}

/// Switches a project's Director on with an agent program, moves it to another, or switches it off with none.
/// Async, because a Director switched on or moved starts its session, which runs on the async runtime.
#[tauri::command]
async fn set_director(engine: State<'_, Engine>, id: Uuid, harness: Option<String>) -> CommandResult<()> {
    let program = match harness.as_deref() {
        None | Some("") => None,
        Some(name) => Some(Harness::parse(name).ok_or("unknown harness")?),
    };
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.set_director_here(id, program)).await.map_err(text)?.map_err(text)
}

#[tauri::command]
fn remove_project(engine: State<'_, Engine>, id: Uuid) -> CommandResult<()> {
    engine.remove_project(id).map_err(text)
}

#[tauri::command]
async fn pick_folder(app: AppHandle) -> Option<String> {
    app.dialog()
        .file()
        .blocking_pick_folder()
        .map(|path| path.to_string())
}

#[tauri::command]
fn status(engine: State<'_, Engine>) -> Status {
    engine.status()
}

/// The name the Apps call this machine. Empty goes back to the computer's name.
#[tauri::command]
fn set_machine_name(engine: State<'_, Engine>, name: String) -> CommandResult<()> {
    engine.set_machine_name(&name).map_err(text)
}

#[tauri::command]
fn set_hub_url(engine: State<'_, Engine>, url: String) -> CommandResult<()> {
    engine.set_hub_url(&url).map_err(text)
}

/// Off, this machine never calls the Task Hub and only Apps on this computer or network reach it.
#[tauri::command]
fn set_task_hub(engine: State<'_, Engine>, on: bool) -> CommandResult<()> {
    engine.set_task_hub(on).map_err(text)
}

/// Off, only Apps on this computer reach this machine.
#[tauri::command]
fn set_local_network(engine: State<'_, Engine>, on: bool) -> CommandResult<()> {
    engine.set_local_network(on).map_err(text)
}

/// Changing the floor can release queued starts on the runtime.
#[tauri::command]
async fn set_usage_floor_percent(engine: State<'_, Engine>, percent: u8) -> CommandResult<()> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.set_usage_floor_percent(percent)).await.map_err(text)?.map_err(text)
}

/// How many of the cards a Director hands out are worked on side by side. None goes back to the usual number, here and in
/// the two after it. Async, because a higher number starts the cards that waited, on the async runtime.
#[tauri::command]
async fn set_cards_at_once(engine: State<'_, Engine>, cards: Option<usize>) -> CommandResult<()> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.set_cards_at_once(cards)).await.map_err(text)?.map_err(text)
}

/// How many agents a Director may have looking something up at once.
#[tauri::command]
fn set_lookups_at_once(engine: State<'_, Engine>, lookups: Option<usize>) -> CommandResult<()> {
    engine.set_lookups_at_once(lookups).map_err(text)
}

/// How many characters a card's brief may have.
#[tauri::command]
fn set_longest_brief(engine: State<'_, Engine>, characters: Option<usize>) -> CommandResult<()> {
    engine.set_longest_brief(characters).map_err(text)
}

/// Where new worktrees go: None for UniMatrix's own folder, `project_drive`, or the whole path of a folder, which is tried
/// as it is set. Off the main thread, since a drive may take a moment to answer.
#[tauri::command]
async fn set_worktrees_in(engine: State<'_, Engine>, place: Option<String>) -> CommandResult<()> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.set_worktrees_in(place.as_deref())).await.map_err(text)?.map_err(text)
}

/// How many conversations may change one project's folder at once. None, or 0, lets any number. Async, because
/// a higher number starts the work that waited, which runs on the async runtime.
#[tauri::command]
async fn set_agents_at_once(engine: State<'_, Engine>, cap: Option<usize>) -> CommandResult<()> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.set_agents_at_once(cap)).await.map_err(text)?.map_err(text)
}

#[tauri::command]
async fn model_choices(engine: State<'_, Engine>) -> CommandResult<Vec<serde_json::Value>> {
    Ok(engine.model_choices().await)
}

#[tauri::command]
async fn set_model_default(engine: State<'_, Engine>, harness: String, model: String) -> CommandResult<()> {
    engine.set_model_default(Harness::parse(&harness).ok_or("unknown agent")?, &model).await.map_err(text)
}

/// This machine's default reasoning for an agent program, for conversations that name none. Empty clears it.
#[tauri::command]
async fn set_effort_default(engine: State<'_, Engine>, harness: String, effort: String) -> CommandResult<()> {
    engine.set_effort_default(Harness::parse(&harness).ok_or("unknown agent")?, &effort).await.map_err(text)
}

/// Offers an agent program to this machine's projects, which the Apps then let the user pick, or stops offering it.
#[tauri::command]
fn set_agent_offered(engine: State<'_, Engine>, harness: String, on: bool) -> CommandResult<()> {
    let harness = Harness::parse(&harness).ok_or("unknown agent")?;
    engine.set_agent_offered(harness, on).map_err(text)
}

/// Voice on downloads the speech model and the picked speaking model and keeps them loaded; off deletes them
/// (leaving the owner's own voices untouched). Async, because the download runs on the async runtime.
#[tauri::command]
async fn set_voice_messages(engine: State<'_, Engine>, on: bool) -> CommandResult<()> {
    engine.set_voice_messages(on).map_err(text)
}

/// Switches the speaking voice model between Phonon 40M (`phonon`, default) and NeuTTS Mini 1 (`neutts`).
/// Async, because switching while Voice is on downloads the picked model on the async runtime if needed.
#[tauri::command]
async fn set_voice_model(engine: State<'_, Engine>, model: String) -> CommandResult<()> {
    let model = unimatrix_bridge_core::VoiceModel::parse(&model).ok_or("voice model is neutts or phonon")?;
    engine.set_voice_model(model).map_err(text)
}

/// Switches Phonon weights between 4-bit (`q4k`, default) and 8-bit (`q8`). Async, because switching
/// while Voice is on with Phonon downloads the chosen weights on the async runtime.
#[tauri::command]
async fn set_voice_quality(engine: State<'_, Engine>, quality: String) -> CommandResult<()> {
    let quality = unimatrix_bridge_core::VoiceQuality::parse(&quality).ok_or("voice quality is q4k or q8")?;
    engine.set_voice_quality(quality).map_err(text)
}

#[tauri::command]
async fn pick_voice_file(app: AppHandle) -> Option<String> {
    app.dialog()
        .file()
        .add_filter("WAV audio", &["wav"])
        .blocking_pick_file()
        .map(|path| path.to_string())
}

#[tauri::command]
fn list_builtin_voices(engine: State<'_, Engine>) -> Vec<VoiceListItem> {
    engine.voice_list().into_iter().filter(|voice| !voice.custom).collect()
}

#[tauri::command]
fn list_custom_voices(engine: State<'_, Engine>) -> Vec<CustomVoice> {
    engine.custom_voices()
}

#[tauri::command]
async fn transcribe_voice_file(engine: State<'_, Engine>, path: String) -> CommandResult<VoiceSamplePreview> {
    engine.transcribe_voice_sample(std::path::Path::new(&path)).await.map_err(text)
}

#[tauri::command]
async fn add_custom_voice(
    engine: State<'_, Engine>,
    path: String,
    name: String,
    transcript: String,
    lang: String,
    consent: bool,
) -> CommandResult<CustomVoice> {
    engine.add_custom_voice(std::path::Path::new(&path), &name, &transcript, &lang, consent).await.map_err(text)
}

#[tauri::command]
async fn update_custom_voice(
    engine: State<'_, Engine>,
    id: String,
    name: String,
    transcript: String,
    lang: String,
) -> CommandResult<CustomVoice> {
    engine.update_custom_voice(&id, &name, &transcript, &lang).await.map_err(text)
}

#[tauri::command]
async fn remove_custom_voice(engine: State<'_, Engine>, id: String) -> CommandResult<CustomVoice> {
    engine.remove_custom_voice(&id).await.map_err(text)
}

#[tauri::command]
async fn preview_voice(engine: State<'_, Engine>, id: String) -> CommandResult<SpokenAudio> {
    engine.preview_voice(&id).await.map_err(text)
}

#[tauri::command]
async fn read_custom_voice_recording(engine: State<'_, Engine>, id: String) -> CommandResult<SpokenAudio> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.custom_voice_recording(&id)).await.map_err(text)?.map_err(text)
}

/// Pairs with the App showing this short code: to do everything, or with an invite only to the projects it
/// names, each with its role. What comes of it is in `code_pairing`. Async, because the pairing runs on the
/// async runtime.
#[tauri::command]
async fn pair_with_code(engine: State<'_, Engine>, code: String, invite: Option<Invite>) -> CommandResult<()> {
    match invite {
        Some(invite) => engine.invite(&code, invite).map_err(text),
        None => engine.pair_with_code(&code).map_err(text),
    }
}

/// Everyone paired with this machine: its owners, then the people invited to single projects.
#[tauri::command]
fn people(engine: State<'_, Engine>) -> CommandResult<Vec<Person>> {
    engine.people().map_err(text)
}

/// Changes what someone invited reaches, and the name they go by. With no project left they are removed.
#[tauri::command]
fn set_person(engine: State<'_, Engine>, app_id: Uuid, name: Option<String>, projects: HashMap<Uuid, Role>) -> CommandResult<bool> {
    engine.set_person(app_id, name.as_deref(), projects).map_err(text)
}

#[tauri::command]
fn code_pairing(engine: State<'_, Engine>) -> CodePairing {
    engine.code_pairing()
}

/// A QR code for a phone to scan, with the long code in it.
#[tauri::command]
fn start_pairing(engine: State<'_, Engine>) -> PairingView {
    engine.start_pairing()
}

#[tauri::command]
fn current_pairing(engine: State<'_, Engine>) -> Option<PairingView> {
    engine.current_pairing()
}

#[tauri::command]
fn trusted_apps(engine: State<'_, Engine>) -> CommandResult<Vec<TrustedApp>> {
    engine.trusted_apps().map_err(text)
}

#[tauri::command]
fn revoke_app(engine: State<'_, Engine>, app_id: Uuid) -> CommandResult<()> {
    engine.revoke_app(app_id).map_err(text)
}

/// The secrets the agents may ask for, without their values. A value comes back only to this
/// window, one secret at a time, when the user presses Show (`reveal_secret`).
#[tauri::command]
fn list_secrets(engine: State<'_, Engine>) -> CommandResult<Vec<Secret>> {
    engine.secrets().map_err(text)
}

/// Adds a secret, or changes the one called `was`. An empty value keeps the one it has.
#[tauri::command]
fn save_secret(engine: State<'_, Engine>, was: Option<String>, secret: Secret, value: Option<String>) -> CommandResult<()> {
    let value = value.filter(|value| !value.is_empty());
    engine.save_secret(was.as_deref(), &secret, value.as_deref()).map_err(text)
}

/// One secret's value, for the secret sheet's Show. Proxy only too: that keeps it from agents, not from the user.
#[tauri::command]
fn reveal_secret(engine: State<'_, Engine>, name: String) -> CommandResult<String> {
    engine.reveal_secret(&name).map_err(text)
}

#[tauri::command]
fn remove_secret(engine: State<'_, Engine>, name: String) -> CommandResult<()> {
    engine.remove_secret(&name).map_err(text)
}

/// The requests for secrets that wait for the user on this machine.
#[tauri::command]
fn secret_requests(engine: State<'_, Engine>) -> CommandResult<Vec<serde_json::Value>> {
    engine.secret_requests().map_err(text)
}

/// What became of the requests for secrets on this machine, newest first. Never a value.
#[tauri::command]
fn secret_log(engine: State<'_, Engine>) -> Vec<serde_json::Value> {
    engine.secret_log(200)
}

/// The permissions given that still hold on this machine, for Allowed now. Never a value.
#[tauri::command]
fn secret_grants(engine: State<'_, Engine>) -> Vec<serde_json::Value> {
    engine.secret_grants()
}

/// Take back pressed here: the permission ends now, and the agent has to ask again.
#[tauri::command]
fn take_back_secret(engine: State<'_, Engine>, card: Uuid, name: String) -> CommandResult<()> {
    engine.take_back_secret(card, &name, "on this PC").map_err(text)
}

/// Deny, Always or Allow pressed here, at the machine that keeps the secret.
#[tauri::command]
fn answer_request(engine: State<'_, Engine>, card: Uuid, ask: String, allow: bool, always: bool) -> CommandResult<()> {
    engine.permit_here(card, Permit { ask, allow, always }).map_err(text)
}

#[derive(Serialize)]
struct TerminalAgent {
    harness: Harness,
    /// The program is on this machine.
    found: bool,
    /// It has the `unimatrix` MCP server at this machine's present address.
    added: bool,
}

/// Claude Code, Codex and Gemini, and whether agents started in a terminal can ask for secrets.
#[tauri::command]
fn terminal_agents(engine: State<'_, Engine>) -> Vec<TerminalAgent> {
    Harness::ALL
        .into_iter()
        .map(|harness| TerminalAgent { harness, found: harness::is_available(harness), added: engine.vault_added(harness) })
        .collect()
}

/// Adds the `unimatrix` MCP server to the user's own Claude Code, Codex or Gemini. Runs their CLI, so off the main thread.
#[tauri::command]
async fn add_to_agent(engine: State<'_, Engine>, harness: String) -> CommandResult<()> {
    let harness = Harness::parse(&harness).ok_or("unknown agent")?;
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.add_vault_to(harness)).await.map_err(text)?.map_err(text)
}

/// Which agent programs are missing, being installed or not signed in. Async, because the programs are asked behind the
/// answer, on the async runtime. This window alone reaches these four commands, and no App or agent.
#[tauri::command]
async fn agent_setup(setup: State<'_, Setup>) -> CommandResult<Vec<AgentSetup>> {
    Ok(setup.view())
}

/// Runs the maker's own installer for a program that is missing. Async, because it runs on the async runtime.
#[tauri::command]
async fn install_agent(setup: State<'_, Setup>, harness: String) -> CommandResult<()> {
    setup.install(Harness::parse(&harness).ok_or("unknown agent")?);
    Ok(())
}

/// Has a program open its own sign-in in the browser. Async, because it runs on the async runtime.
#[tauri::command]
async fn sign_in_agent(setup: State<'_, Setup>, harness: String) -> CommandResult<()> {
    setup.sign_in(Harness::parse(&harness).ok_or("unknown agent")?);
    Ok(())
}

/// Opens the maker's page on installing a program by hand, or on signing in to it.
#[tauri::command]
fn open_agent_page(harness: String, sign_in: bool) -> CommandResult<()> {
    let harness = Harness::parse(&harness).ok_or("unknown agent")?;
    setup::open_page(harness, sign_in).map_err(|error| format!("{error:#}"))
}

#[tauri::command]
fn autostart_enabled(app: AppHandle) -> CommandResult<bool> {
    app.autolaunch().is_enabled().map_err(text)
}

#[tauri::command]
fn set_autostart(app: AppHandle, enabled: bool) -> CommandResult<()> {
    if enabled {
        app.autolaunch().enable().map_err(text)
    } else {
        app.autolaunch().disable().map_err(text)
    }
}

fn data_dir(app: &AppHandle) -> Result<PathBuf, Box<dyn std::error::Error>> {
    if let Some(dir) = std::env::var_os("UNIMATRIX_BRIDGE_DATA") {
        return Ok(PathBuf::from(dir));
    }
    Ok(app.path().app_data_dir()?)
}

const LOG_KEEP_BYTES: u64 = 1_000_000;

/// The Bridge Service has no console when it runs from the tray, so what it does
/// and what it refuses is written to `bridge.log` in its data folder. The file
/// from before the last start is kept beside it once it has grown large.
fn start_logging(dir: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join("bridge.log");
    if std::fs::metadata(&path).is_ok_and(|file| file.len() > LOG_KEEP_BYTES) {
        let _ = std::fs::rename(&path, dir.join("bridge.previous.log"));
    }
    let file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    tracing_subscriber::fmt()
        .with_env_filter("info")
        .with_ansi(false)
        .with_writer(std::sync::Mutex::new(file))
        .init();
    log_panics();
    Ok(())
}

/// A panic is written to the log as well, with what it said, where and on which thread. The usual message goes
/// to a console the Bridge Service does not have, and a panic it cannot unwind from closes it at once, which
/// left nothing in the log that said why.
fn log_panics() {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let at = info.location().map(ToString::to_string).unwrap_or_default();
        tracing::error!(thread = thread.name().unwrap_or("unnamed"), at = %at, "panicked: {}", info.payload_as_str().unwrap_or("(no text)"));
        usual(info);
    }));
}

#[cfg(windows)]
#[path = "../../../shared-ui/webview_failure.rs"]
mod webview_failure;
#[cfg(windows)]
mod recovery;

fn show_window(app: &AppHandle) {
    #[cfg(windows)]
    recovery::open(app);
    #[cfg(not(windows))]
    present(app);
}

fn present(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        PAGE_HIDDEN.store(true, std::sync::atomic::Ordering::SeqCst);
        show_page(&window.as_ref().window(), true);
        let _ = window.set_focus();
    }
}

/// Into the tray: the window goes, and its page stops drawing.
fn hide_window(window: &tauri::Window) {
    show_page(window, false);
    let _ = window.hide();
}

/// Whether the window's page is hidden, so it changes only when the window does.
static PAGE_HIDDEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Shows or hides the window's page with the window. WebView2 is not told when its window is hidden or
/// minimised, and would go on animating unseen, such as a running agent's dot, using the GPU all day.
/// The web views of other systems see it for themselves.
fn show_page(window: &tauri::Window, shown: bool) {
    use std::sync::atomic::Ordering;
    if !cfg!(windows) {
        return;
    }
    let hidden = !shown;
    if PAGE_HIDDEN.load(Ordering::SeqCst) == hidden {
        return;
    }
    for webview in window.webviews() {
        let result = if shown { webview.show() } else { webview.hide() };
        if let Err(error) = result {
            tracing::warn!(%error, shown, "WebView2 visibility failed");
            return;
        }
        PAGE_HIDDEN.store(hidden, Ordering::SeqCst);
        if shown && window.is_focused().unwrap_or_default() {
            let _ = webview.set_focus();
        }
    }
}

/// What the tray icon's tooltip says: the program and its version, whether Apps can reach
/// it, how many Project Agents are running, and the newer version, if one is out.
fn tray_text(engine: &Engine, update: Option<&str>) -> String {
    let status = engine.status();
    let reach = if !status.task_hub {
        if status.local_network { "On this Wi-Fi only" } else { "On this computer only" }
    } else if status.connected {
        "Online"
    } else if status.hub_url.is_some() {
        "Waiting for the Task Hub"
    } else {
        "Not connected"
    };
    let work = match engine.running_agents() {
        0 => String::new(),
        1 => " · 1 agent running".to_string(),
        many => format!(" · {many} agents running"),
    };
    tray_lines(&status.version, &format!("{reach}{work}"), update)
}

/// The tooltip's lines. Windows shows fewer than 128 UTF-16 units of them, so where they would not all
/// fit, as in a build that carries its whole commit, the version goes without the commit.
fn tray_lines(version: &str, state: &str, update: Option<&str>) -> String {
    let news = update.map(|update| format!("\n{update} is available")).unwrap_or_default();
    let lines = |version: &str| format!("UniMatrix Bridge Service {version}\n{state}{news}");
    let whole = lines(version);
    if whole.encode_utf16().count() < 128 {
        return whole;
    }
    lines(version.split(' ').next().unwrap_or(version))
}

/// Quits, but asks first while a Project Agent is running, since quitting stops it.
fn quit(app: &AppHandle) {
    let running = app.state::<Engine>().running_agents();
    if running == 0 {
        app.exit(0);
        return;
    }
    let message = if running == 1 {
        "A Project Agent is running. Quitting stops it, and its task fails.".to_string()
    } else {
        format!("{running} Project Agents are running. Quitting stops them, and their tasks fail.")
    };
    let handle = app.clone();
    app.dialog()
        .message(message)
        .title("Quit the Bridge Service?")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom("Quit".to_string(), "Keep running".to_string()))
        .show(move |confirmed| {
            if confirmed {
                handle.exit(0);
            }
        });
}

fn main() {
    // First, while this is the only thread: it changes the environment, which others may read at any time.
    harness::add_makers_folders();
    let mut builder = tauri::Builder::default();
    // A separate data folder is a separate machine, so it may run beside the normal one.
    if std::env::var_os("UNIMATRIX_BRIDGE_DATA").is_none() {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _, _| show_window(app)));
    }
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, None))
        .setup(|app| {
            let dir = data_dir(app.handle())?;
            // The keys are in its database, so the folder is closed to other accounts before anything goes in.
            #[cfg(unix)]
            let private = unimatrix_bridge_core::keep_private(&dir);
            start_logging(&dir)?;
            #[cfg(unix)]
            match private {
                Ok(true) => {}
                Ok(false) => tracing::warn!("other accounts on this computer may be able to read {}: its drive keeps no access rights", dir.display()),
                Err(error) => tracing::warn!("other accounts on this computer may be able to read {}: {error}", dir.display()),
            }
            let engine = Engine::open(&dir)?;
            if std::env::var_os("UNIMATRIX_BRIDGE_DATA").is_none() {
                engine.keep_speech_model_in(app.path().app_local_data_dir()?.join("speech"));
                // Not for a second copy with a data folder of its own, which would download 1 GB again.
                engine.voice_on_when_new()?;
            }
            tracing::info!(machine = %engine.machine_id(), version = %unimatrix_version::version(), "Bridge Service started");
            app.manage(engine.clone());
            let offers = engine.clone();
            app.manage(Setup::new(&dir, move || {
                if let Err(error) = offers.look_for_agents() {
                    tracing::warn!("the Apps were not told of a program installed: {error:#}");
                }
            }));
            let direct = engine.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(error) = direct.serve_directly(Default::default()).await {
                    tracing::warn!("Apps cannot reach this machine directly: {error:#}");
                }
            });
            tauri::async_runtime::spawn(engine.clone().run_forever());
            updates::start(app.handle(), engine.clone());

            let open = MenuItem::with_id(app, "open", "Open Bridge Service", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit Bridge Service", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &quit_item])?;
            let mut tray = TrayIconBuilder::with_id("main")
                .tooltip(tray_text(&engine, None))
                .menu(&menu)
                // A click opens the window, and the menu is on the right button.
                .show_menu_on_left_click(false)
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                        show_window(tray.app_handle());
                    }
                })
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => show_window(app),
                    "quit" => quit(app),
                    _ => {}
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;
            // The tooltip follows the state, so a look at the tray says whether Apps reach this machine.
            let (watched, handle) = (engine.clone(), app.handle().clone());
            std::thread::spawn(move || {
                let mut shown = String::new();
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(3));
                    let text = tray_text(&watched, updates::offered(&handle).as_deref());
                    if text == shown {
                        continue;
                    }
                    if let Some(tray) = handle.tray_by_id("main") {
                        if tray.set_tooltip(Some(&text)).is_ok() {
                            shown = text;
                        }
                    }
                }
            });
            // On Windows it starts in the tray, once there is a project for it to look after.
            // Until then the window opens, since setting it up is the only thing to do. Elsewhere
            // the tray icon may not show, as GNOME needs an extension for it, so the window opens.
            let nothing_set_up = engine.projects().map(|projects| projects.is_empty()).unwrap_or(true);
            #[cfg(windows)]
            if let Some(window) = app.get_webview_window("main") {
                recovery::watch(&window);
            }
            if cfg!(not(windows)) || nothing_set_up {
                present(app.handle());
            } else if let Some(window) = app.get_webview_window("main") {
                // WebView2 starts its page showing even in a hidden window, so it is hidden here.
                show_page(&window.as_ref().window(), false);
            }
            Ok(())
        })
        .on_window_event(|window, event| match event {
            // Closing the window must not stop any agents.
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                hide_window(window);
            }
            // Minimised, the page stops drawing too, and comes back with the window.
            WindowEvent::Resized(_) => {
                show_page(window, window.is_visible().unwrap_or(true) && !window.is_minimized().unwrap_or_default());
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            list_projects,
            secret_requests,
            secret_log,
            secret_grants,
            take_back_secret,
            answer_request,
            add_project,
            update_project,
            set_director,
            remove_project,
            pick_folder,
            status,
            set_hub_url,
            set_machine_name,
            set_task_hub,
            set_local_network,
            set_usage_floor_percent,
            set_cards_at_once,
            set_lookups_at_once,
            set_longest_brief,
            set_worktrees_in,
            set_agents_at_once,
            set_agent_offered,
            model_choices,
            set_model_default,
            set_effort_default,
            set_voice_messages,
            set_voice_model,
            set_voice_quality,
            pick_voice_file,
            list_builtin_voices,
            list_custom_voices,
            transcribe_voice_file,
            add_custom_voice,
            update_custom_voice,
            remove_custom_voice,
            preview_voice,
            read_custom_voice_recording,
            pair_with_code,
            code_pairing,
            start_pairing,
            current_pairing,
            list_secrets,
            save_secret,
            reveal_secret,
            remove_secret,
            terminal_agents,
            add_to_agent,
            agent_setup,
            install_agent,
            sign_in_agent,
            open_agent_page,
            trusted_apps,
            revoke_app,
            people,
            set_person,
            autostart_enabled,
            set_autostart,
            updates::update_state,
            updates::set_update_check,
            updates::download_update,
            updates::install_update
        ])
        .build(tauri::generate_context!())
        .expect("the Bridge Service failed to start")
        .run(|_, _event| {
            // Destroying the last window during recovery must leave the engine and tray alive.
            #[cfg(windows)]
            if let tauri::RunEvent::ExitRequested { code: None, api, .. } = _event {
                api.prevent_exit();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// What the log is written to here.
    struct Written(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Written {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// A panic is in the log with what it said and where, whether or not anything catches it.
    #[test]
    fn a_panic_is_written_to_the_log() {
        let written = Arc::new(Mutex::new(Vec::new()));
        let log = written.clone();
        let subscriber = tracing_subscriber::fmt().with_ansi(false).with_writer(move || Written(log.clone())).finish();
        log_panics();
        tracing::subscriber::with_default(subscriber, || {
            let _ = std::panic::catch_unwind(|| panic!("the Director could not start"));
        });
        let text = String::from_utf8(written.lock().unwrap().clone()).unwrap();
        assert!(text.contains("ERROR") && text.contains("panicked: the Director could not start"), "{text}");
        assert!(text.contains("main.rs:"), "where it panicked: {text}");
    }

    /// Windows shows fewer than 128 UTF-16 units of a tooltip, so the line about an update has to fit too.
    #[test]
    fn the_tray_text_with_an_update_fits_windows() {
        let state = "Waiting for the Task Hub · 128 agents running";
        let text = tray_lines("0.7.1500 (1a2b3c4d)", state, Some("0.7.1501"));
        assert_eq!(text, format!("UniMatrix Bridge Service 0.7.1500 (1a2b3c4d)\n{state}\n0.7.1501 is available"));
        assert!(text.encode_utf16().count() < 128, "{text}");
        // A build that carries its whole commit keeps the news and leaves the commit out.
        let long = tray_lines(&format!("0.7.1500 ({})", "1a2b3c4d".repeat(5)), state, Some("0.7.1501"));
        assert_eq!(long, format!("UniMatrix Bridge Service 0.7.1500\n{state}\n0.7.1501 is available"));
        assert!(long.encode_utf16().count() < 128, "{long}");
        // Without an update the tooltip is the two lines it was.
        assert_eq!(tray_lines("0.7.150 (1a2b3c4)", "Online", None), "UniMatrix Bridge Service 0.7.150 (1a2b3c4)\nOnline");
    }
}
