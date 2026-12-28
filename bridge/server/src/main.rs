//! `unimatrix-bridge-server`: the Bridge Service without a window, for a Linux server
//! or a Mac without a screen. `run` is the service, which systemd starts as a user
//! service on Linux and launchd as a LaunchAgent on a Mac (`service install`); every
//! other command asks the running service over its control socket and prints the
//! answer. Setup for an agent: `docs/install-bridge-server.md`.

// Everything but the arguments and the printing is for Linux and the Mac.
#![cfg_attr(not(unix), allow(dead_code))]

mod control;
mod service;
#[cfg(unix)]
mod socket;

use anyhow::{anyhow, bail, Result};
use control::Request;
use serde_json::Value;
use std::path::PathBuf;
use unimatrix_bridge_core::{Number, CARDS_AT_ONCE, LONGEST_BRIEF, LOOKUPS_AT_ONCE};

const USAGE: &str = "\
usage: unimatrix-bridge-server <command> [--json]

  run                                  the service itself, as systemd or launchd starts it
  status                               this machine, its Task Hub, the agents it finds, its Apps
  projects
  project add <folder> [--name <name>] [--agent claude|codex|agy] [--access edit_folder|full_access]
  project change <project> [--name <name>] [--agent claude|codex|agy] [--access edit_folder|full_access]
  project remove <project>
  pair <code>                          pairs with the App showing that code, such as D4S1-DFR4
    [--project <project>=plan|proceed|allow]...
                                       lets it in to those projects only, each with its role
    [--name <name>]                    the name its words go out under (its App's own when left out)
  pair                                 shows a QR code for a phone to scan instead
  pair --wait                          waits until that QR code is used or runs out
  apps
  app remove <app>
  hub <address> | hub on | hub off     the Task Hub this machine uses
  local-network on|off                 whether Apps on this network may reach it directly
  voice on|off                         hears voice messages and says agents' lines (downloads about 1 GB)
  voice model phonon|neutts            speaking model: Phonon 40M (default) or NeuTTS Mini 1
  voice quality 4-bit|8-bit            Phonon weights: 4-bit (q4k, default) or 8-bit (q8)
  voices                               custom voices on this machine
  voice add <wav> --name <name> [--text <words>] [--lang en|de|fr|es|pt] --consent
                                       clones a 5 to 8 second WAV into a voice of your own
  voice remove <name-or-id>            removes a custom voice
  agent claude|codex|agy on|off        whether the Apps may give this machine's projects that agent
  usage-floor 0..100                   minimum remaining quota for automatic starts (10 by default, 0 disables)
  cards-at-once 1..20 | default        how many of the cards a Director hands out are worked on at once (4 by default)
  lookups-at-once 1..20 | default      how many agents a Director may have looking something up at once (5 by default)
  longest-brief 20000..200000 | default
                                       how many characters a card's brief may have (100000 by default)
  agents-at-once <number> | any        how many agents may work in one project at once (any by default)
  name <name> | name --reset           what the Apps call this machine, or the computer's name again
  service install|uninstall|status     on a Mac, run it as a LaunchAgent at login (systemd does on Linux)
    [--system]                         as root, a LaunchDaemon started at boot without a login
  --version

--json prints the service's answer as it is.";

/// What the arguments ask for.
#[derive(Debug, PartialEq)]
enum Command {
    Run,
    /// `install`, `uninstall` or `status` of the launchd service on a Mac, and whether it is the
    /// system's, started at boot as root, rather than the user's.
    Service(String, bool),
    Ask(Request),
    /// Pairs with the App showing a short code, and waits until that is settled: to do everything, or with
    /// the name and the projects, each as `project=role`, it is let in to.
    PairWithCode(String, Option<String>, Vec<String>),
    WaitForPairing,
    Version,
    Help,
}

fn parse(arguments: Vec<String>) -> Result<(Command, bool)> {
    let json = arguments.iter().any(|argument| argument == "--json");
    let mut words: Vec<String> = arguments.into_iter().filter(|argument| argument != "--json").collect();
    let options = take_options(&mut words)?;
    let option = |name: &str| options.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone());
    let every = |name: &str| options.iter().filter(|(key, _)| key == name).map(|(_, value)| value.clone()).collect::<Vec<_>>();
    let allow_only = |allowed: &[&str]| -> Result<()> {
        match options.iter().find(|(key, _)| !allowed.contains(&key.as_str())) {
            Some((key, _)) => bail!("--{key} does not go with this command\n\n{USAGE}"),
            None => Ok(()),
        }
    };
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let switch = |word: &str| match word {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err(anyhow!("on or off, not {word}")),
    };
    let command = match words.as_slice() {
        ["project", "add", ..] | ["project", "change", ..] => allow_only(&["name", "agent", "access"]),
        ["voice", "add", ..] => allow_only(&["name", "text", "lang", "consent"]),
        ["pair"] => allow_only(&["wait"]),
        ["pair", ..] => allow_only(&["name", "project"]),
        ["name"] => allow_only(&["reset"]),
        ["service", _] => allow_only(&["system"]),
        _ => allow_only(&[]),
    }
    .and_then(|()| {
        Ok(match words.as_slice() {
            [] | ["help"] | ["--help"] | ["-h"] => Command::Help,
            ["--version"] | ["version"] => Command::Version,
            ["run"] => Command::Run,
            ["service", action @ ("install" | "uninstall" | "status")] => Command::Service(action.to_string(), option("system").is_some()),
            ["name"] if option("reset").is_some() => Command::Ask(Request::Name { name: String::new() }),
            ["name", name] => Command::Ask(Request::Name { name: name.to_string() }),
            ["status"] => Command::Ask(Request::Status),
            ["projects"] => Command::Ask(Request::Projects),
            ["project", "add", folder] => Command::Ask(Request::AddProject {
                folder: folder.to_string(),
                name: option("name"),
                agent: option("agent"),
                access: option("access"),
            }),
            ["project", "change", project] => Command::Ask(Request::ChangeProject {
                project: project.to_string(),
                name: option("name"),
                agent: option("agent"),
                access: option("access"),
            }),
            ["project", "remove", project] => Command::Ask(Request::RemoveProject { project: project.to_string() }),
            ["pair"] if option("wait").is_some() => Command::WaitForPairing,
            ["pair"] => Command::Ask(Request::Pair),
            ["pair", ..] if option("name").is_some() && every("project").is_empty() => bail!("--name goes with --project: someone let in to everything goes by their App's name"),
            ["pair", code] => Command::PairWithCode(code.to_string(), option("name"), every("project")),
            // Typed with a space between its halves, as `pair D4S1 DFR4`.
            ["pair", first, second] => Command::PairWithCode(format!("{first}{second}"), option("name"), every("project")),
            ["apps"] => Command::Ask(Request::Apps),
            ["app", "remove", app] => Command::Ask(Request::RemoveApp { app: app.to_string() }),
            ["hub", "on"] => Command::Ask(Request::TaskHub { on: true }),
            ["hub", "off"] => Command::Ask(Request::TaskHub { on: false }),
            ["hub", address] => Command::Ask(Request::Hub { address: address.to_string() }),
            ["local-network", word] => Command::Ask(Request::LocalNetwork { on: switch(word)? }),
            ["voices"] => Command::Ask(Request::Voices),
            ["voice", "model", model] => match *model {
                "neutts" | "phonon" => Command::Ask(Request::VoiceModel { model: model.to_string() }),
                _ => bail!("voice model is neutts or phonon, not {model}"),
            },
            ["voice", "quality", quality] => Command::Ask(Request::VoiceQuality { quality: quality.to_string() }),
            ["voice", "add", wav] => {
                let Some(name) = option("name") else {
                    bail!("voice add needs --name <name>");
                };
                if option("consent").is_none() {
                    bail!("voice add requires --consent to confirm you have the speaker's explicit consent");
                }
                let lang = option("lang");
                if let Some(ref lang) = lang {
                    if unimatrix_protocol::spoken_lang(lang).is_none() {
                        bail!("--lang is en, de, fr, es or pt, not {lang}");
                    }
                }
                Command::Ask(Request::AddVoice {
                    wav: wav.to_string(),
                    name,
                    text: option("text"),
                    lang,
                    consent: true,
                })
            }
            ["voice", "remove", voice] => Command::Ask(Request::RemoveVoice { voice: voice.to_string() }),
            ["voice", word] => Command::Ask(Request::Voice { on: switch(word)? }),
            ["agent", agent, word] => Command::Ask(Request::Agent { agent: agent.to_string(), on: switch(word)? }),
            ["usage-floor", value] => match value.parse::<u8>() {
                Ok(percent @ 0..=100) => Command::Ask(Request::UsageFloor { percent }),
                _ => bail!("a whole number from 0 to 100"),
            },
            ["cards-at-once", word] => Command::Ask(Request::CardsAtOnce { cards: number(word, &CARDS_AT_ONCE)? }),
            ["lookups-at-once", word] => Command::Ask(Request::LookupsAtOnce { lookups: number(word, &LOOKUPS_AT_ONCE)? }),
            ["longest-brief", word] => Command::Ask(Request::LongestBrief { characters: number(word, &LONGEST_BRIEF)? }),
            ["agents-at-once", "any"] => Command::Ask(Request::AgentsAtOnce { cap: None }),
            ["agents-at-once", count] => match count.parse::<usize>() {
                Ok(cap) if cap > 0 => Command::Ask(Request::AgentsAtOnce { cap: Some(cap) }),
                _ => bail!("a number from 1, or any, not {count}"),
            },
            _ => bail!("{USAGE}"),
        })
    })?;
    Ok((command, json))
}

/// The number `word` sets the setting `of` to, or None for `default`, the usual one.
fn number(word: &str, of: &Number) -> Result<Option<usize>> {
    if word == "default" {
        return Ok(None);
    }
    match word.parse() {
        Ok(value) if of.takes(value) => Ok(Some(value)),
        _ => bail!("a whole number from {} to {}, or default, not {word}", of.from, of.to),
    }
}

/// Takes `--name <value>` and the like out of the words. `--wait` takes no value.
fn take_options(words: &mut Vec<String>) -> Result<Vec<(String, String)>> {
    let mut options = Vec::new();
    let mut index = 0;
    while index < words.len() {
        let Some(key) = words[index].strip_prefix("--").map(str::to_string) else {
            index += 1;
            continue;
        };
        if key == "version" || key == "help" {
            index += 1;
            continue;
        }
        words.remove(index);
        if matches!(key.as_str(), "wait" | "reset" | "system" | "consent") {
            options.push((key, String::new()));
            continue;
        }
        if index >= words.len() {
            bail!("--{key} needs a value");
        }
        options.push((key, words.remove(index)));
    }
    Ok(options)
}

/// Where the service keeps its data: the same folder as the Bridge Service with a
/// window on Linux, so it is the same machine either way.
fn data_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("UNIMATRIX_BRIDGE_DATA").filter(|dir| !dir.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    let home = || std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| anyhow!("HOME is not set"));
    // Where the Bridge Service with a window keeps it on a Mac.
    if cfg!(target_os = "macos") {
        return Ok(home()?.join("Library/Application Support/com.octagoninteractive.unimatrix.bridge"));
    }
    let base = match std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|dir| dir.is_absolute()) {
        Some(base) => base,
        None => PathBuf::from(std::env::var_os("HOME").ok_or_else(|| anyhow!("HOME is not set"))?).join(".local/share"),
    };
    Ok(base.join("com.octagoninteractive.unimatrix.bridge"))
}

fn main() {
    let outcome = parse(std::env::args().skip(1).collect()).and_then(|(command, json)| match command {
        Command::Help => {
            println!("{USAGE}");
            Ok(true)
        }
        Command::Version => {
            println!("unimatrix-bridge-server {}", unimatrix_version::version());
            Ok(true)
        }
        command => on_this_platform(command, json),
    });
    match outcome {
        Ok(true) => {}
        Ok(false) => std::process::exit(1),
        Err(error) => {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
    }
}

#[cfg(not(unix))]
fn on_this_platform(_: Command, _: bool) -> Result<bool> {
    bail!("unimatrix-bridge-server runs on Linux and macOS. On Windows, use the Bridge Service with its window.")
}

/// Runs the command. `false` when it did not get what it was for, such as a code that ran out.
#[cfg(unix)]
fn on_this_platform(command: Command, json: bool) -> Result<bool> {
    let data = data_dir()?;
    match command {
        Command::Run => run(data).map(|()| true),
        Command::Service(action, system) => service_command(&action, system, &data),
        Command::WaitForPairing => wait_for_pairing(&data, json),
        Command::PairWithCode(code, name, projects) => pair_with_code(&data, &code, name, projects, json),
        Command::Ask(mut request) => {
            if let Request::AddVoice { ref mut wav, .. } = request {
                let path = std::path::Path::new(wav.as_str());
                if !path.is_absolute() {
                    if let Ok(cwd) = std::env::current_dir() {
                        *wav = cwd.join(path).to_string_lossy().into_owned();
                    }
                }
            }
            let shown = describe(&request);
            let answer = socket::ask(&data, &request)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&answer)?);
            } else {
                println!("{}", shown(&answer));
                if matches!(request, Request::Pair) && std::io::IsTerminal::is_terminal(&std::io::stdout()) {
                    if let Some(qr) = answer["code"].as_str().and_then(qr_code) {
                        println!("\n{qr}");
                    }
                }
            }
            Ok(true)
        }
        Command::Help | Command::Version => Ok(true),
    }
}

/// The launchd service on a Mac. Installing waits until the new service answers.
#[cfg(target_os = "macos")]
fn service_command(action: &str, system: bool, data: &std::path::Path) -> Result<bool> {
    let said = match action {
        "install" => {
            let said = service::install(system)?;
            let answered = (0..40).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(500));
                socket::ask(data, &Request::Status).is_ok()
            });
            if !answered {
                bail!("{said}\nIt did not answer within 20 seconds; its log says why: {}", service::log_path(system)?.display());
            }
            format!("{said}\nIt is running.")
        }
        "uninstall" => service::uninstall(system)?,
        _ => service::status(system)?,
    };
    println!("{said}");
    Ok(true)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn service_command(_: &str, _: bool, _: &std::path::Path) -> Result<bool> {
    bail!("On Linux, systemd runs the service: systemctl --user enable --now unimatrix-bridge-server")
}

#[cfg(unix)]
fn run(data: PathBuf) -> Result<()> {
    use std::sync::Arc;
    use unimatrix_bridge_core::Engine;
    // First, while this is the only thread: it changes the environment, which others may read at any time.
    unimatrix_bridge_core::harness::add_makers_folders();
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .with_writer(std::io::stderr)
        .init();
    if !unimatrix_bridge_core::keep_private(&data)? {
        tracing::warn!("other accounts on this computer may be able to read {}: its drive keeps no access rights", data.display());
    }
    let _held = socket::hold(&data)?;
    tokio::runtime::Runtime::new()?.block_on(async move {
        let engine = Engine::open(&data)?;
        engine.keep_speech_model_in(data.join("speech"));
        engine.voice_on_when_new()?;
        // A new machine on a server is reached through the Task Hub only, since a cloud server's
        // network is nobody's own: `local-network on` lets Apps on the same network in directly.
        if engine.status().hub_url.is_none() && engine.projects()?.is_empty() && engine.trusted_apps()?.is_empty() {
            engine.set_local_network(false)?;
        }
        // A server has nobody to press Connect, so it links to the Task Hub when it starts.
        control::link_to_hub(&engine)?;
        tracing::info!(machine = %engine.machine_id(), version = %unimatrix_version::version(), data = %data.display(), "Bridge Service started");
        let (listener, socket_path) = socket::listen(&data)?;
        tokio::spawn(socket::serve(listener, Arc::new(control::Control::new(engine.clone()))));
        let direct = engine.clone();
        tokio::spawn(async move {
            if let Err(error) = direct.serve_directly(Default::default()).await {
                tracing::warn!("Apps cannot reach this machine directly: {error:#}");
            }
        });
        let mut stop = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! {
            _ = engine.clone().run_forever() => {}
            _ = stop.recv() => tracing::info!("stopping"),
            _ = tokio::signal::ctrl_c() => tracing::info!("stopping"),
        }
        let _ = std::fs::remove_file(socket_path);
        Ok(())
    })
}

/// Waits for the last code's outcome, checking once a second.
#[cfg(unix)]
fn wait_for_pairing(data: &std::path::Path, json: bool) -> Result<bool> {
    loop {
        let answer = socket::ask(data, &Request::Pairing)?;
        let state = answer["state"].as_str().unwrap_or_default();
        if state == "waiting" {
            std::thread::sleep(std::time::Duration::from_secs(1));
            continue;
        }
        if json {
            println!("{}", serde_json::to_string_pretty(&answer)?);
        } else {
            println!("{}", pairing_outcome(&answer));
        }
        return Ok(state == "paired");
    }
}

/// Pairs with the App showing `code`, checking once a second until that is settled: paired, or why not.
#[cfg(unix)]
fn pair_with_code(data: &std::path::Path, code: &str, name: Option<String>, projects: Vec<String>, json: bool) -> Result<bool> {
    let mut answer = socket::ask(data, &Request::PairWith { code: code.to_string(), name, projects })?;
    if !json {
        println!("Waiting for the App showing {code}");
    }
    while answer["state"] == "waiting" {
        std::thread::sleep(std::time::Duration::from_secs(1));
        answer = socket::ask(data, &Request::CodePairing)?;
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&answer)?);
    } else {
        println!("{}", code_outcome(&answer));
    }
    Ok(answer["state"] == "paired")
}

/// What became of a short code typed here.
fn code_outcome(answer: &Value) -> String {
    match answer["state"].as_str().unwrap_or_default() {
        "paired" => format!("Paired with {}.", answer["app"].as_str().unwrap_or("an App")),
        "failed" => answer["reason"].as_str().unwrap_or("The App could not pair.").to_string(),
        _ => "No code was typed since the service started.".into(),
    }
}

fn pairing_outcome(answer: &Value) -> String {
    match answer["state"].as_str().unwrap_or_default() {
        "paired" => match answer["app"].as_object() {
            Some(app) => format!("Paired with {}.", app.get("device_name").and_then(Value::as_str).unwrap_or("an App")),
            None => "Paired again with an App that was already paired.".into(),
        },
        "refused" => format!("{}. Run pair for a new code.", answer["reason"].as_str().unwrap_or("An App could not pair")),
        "expired" => "The code ran out before an App used it. Run pair for a new one.".into(),
        _ => "No code has been made since the service started. Run pair first.".into(),
    }
}

/// How to print the answer to `request`.
fn describe(request: &Request) -> fn(&Value) -> String {
    match request {
        Request::Status
        | Request::Hub { .. }
        | Request::TaskHub { .. }
        | Request::LocalNetwork { .. }
        | Request::Voice { .. }
        | Request::VoiceModel { .. }
        | Request::VoiceQuality { .. }
        | Request::Name { .. }
        | Request::Agent { .. }
        | Request::UsageFloor { .. }
        | Request::CardsAtOnce { .. }
        | Request::LookupsAtOnce { .. }
        | Request::LongestBrief { .. }
        | Request::AgentsAtOnce { .. } => status_text,
        Request::Voices => voices_text,
        Request::AddVoice { .. } => added_voice_text,
        Request::RemoveVoice { .. } => |voice| format!("Removed {} ({})", text(&voice["name"]), text(&voice["id"])),
        Request::Projects => projects_text,
        Request::AddProject { .. } => |project| format!("Added {}", project_line(project)),
        Request::ChangeProject { .. } => |project| format!("Changed {}", project_line(project)),
        Request::RemoveProject { .. } => |project| format!("Removed {}", project_line(project)),
        Request::Pair => |shown| {
            format!(
                "Scan this QR code with the UniMatrix App on a phone, under Settings. It works once, for {} minutes.\nWithout a camera, show a code in the App and run: unimatrix-bridge-server pair <code>",
                shown["expires_in_secs"].as_u64().unwrap_or(600).div_ceil(60)
            )
        },
        Request::Pairing => pairing_outcome,
        Request::PairWith { .. } | Request::CodePairing => code_outcome,
        Request::Apps => apps_text,
        Request::RemoveApp { .. } => |app| format!("Removed {}", text(&app["device_name"])),
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn project_line(project: &Value) -> String {
    format!("{}: {}, {}, {}", text(&project["name"]), text(&project["harness"]), text(&project["access"]), text(&project["folder"]))
}

fn status_text(answer: &Value) -> String {
    let status = &answer["status"];
    let on = |value: &Value| if value.as_bool() == Some(false) { "Off" } else { "On" };
    let hub = text(&status["hub_url"]);
    let task_hub = if status["task_hub"] == false {
        "Off".to_string()
    } else if status["connected"] == true {
        format!("Online, {hub}")
    } else if hub.is_empty() {
        "Not linked".to_string()
    } else if let Some(error) = status["last_error"].as_str() {
        format!("Not reached, {hub}: {error}")
    } else {
        format!("Waiting, {hub}")
    };
    let voice = &status["voice_messages"];
    let model = voice["model"].as_str().unwrap_or("phonon");
    let quality = if voice["quality"].as_str() == Some("q8") { "8-bit" } else { "4-bit" };
    let model_label = if model == "phonon" { format!("Phonon 40M, {quality}") } else { "NeuTTS Mini 1".to_string() };
    let voice = match (
        voice["downloading"].as_u64(),
        voice["voice_downloading"].as_u64(),
        voice["error"].as_str(),
        voice["voice_error"].as_str(),
        voice["fallback_reason"].as_str(),
    ) {
        (Some(done), ..) => format!("Downloading the voice models, {done}% ({model_label})"),
        (None, _, Some(error), _, _) => format!("Off: {error}"),
        _ if voice["on"].as_bool() != Some(true) => "Off".to_string(),
        (None, Some(done), None, _, Some(reason)) => format!("Downloading {model_label}, {done}% ({reason})"),
        (None, Some(done), None, _, None) => format!("Downloading {model_label}, {done}%"),
        (None, None, None, Some(error), Some(reason)) => format!("{reason} ({error})"),
        (None, None, None, Some(error), None) => format!("Hears, but can't speak: {error}"),
        (None, None, None, None, Some(reason)) => reason.to_string(),
        _ => format!("On ({model_label})"),
    };
    // Where each agent is found, and whether the Apps may give projects that agent.
    let found = |agent: &str| {
        let switched_off = status["agents"].as_array().into_iter().flatten().any(|offer| offer["harness"] == agent && offer["found"] == true && offer["offered"] == false);
        match answer["agents"][agent].as_str() {
            Some(program) if switched_off => format!("Off, {program}"),
            Some(program) => program.to_string(),
            None => "Not found on this service's PATH".to_string(),
        }
    };
    let mut lines = vec![
        format!("UniMatrix Bridge Service {}", text(&status["version"])),
        format!("Machine         {} ({})", text(&status["machine_name"]), text(&status["machine_id"])),
        format!("Task Hub        {task_hub}"),
        format!("Local network   {}", on(&status["local_network"])),
        format!("Voice           {voice}"),
        format!("Claude Code     {}", found("claude")),
        format!("Codex           {}", found("codex")),
        format!("Gemini          {}", found("agy")),
        format!("Usage floor     {}%", status["usage_floor_percent"]),
        format!("Cards at once   {}", status["cards_at_once"]),
        format!("Look-ups        {} at once", status["lookups_at_once"]),
        format!("Longest brief   {} characters", status["longest_brief"]),
        format!("Agents at once  {}", status["agents_at_once"].as_u64().map_or("Any".to_string(), |cap| cap.to_string())),
        format!("Projects        {}", answer["projects"]),
        format!("Agents running  {}", answer["running_agents"]),
        format!("Apps paired     {}", answer["apps"]),
    ];
    if let Some(refused) = status["pairing_error"].as_str() {
        lines.push(format!("Pairing         {refused}"));
    }
    lines.join("\n")
}

/// Rows of columns, each as wide as its widest cell.
fn table(header: &[&str], rows: Vec<Vec<String>>) -> String {
    let mut widths: Vec<usize> = header.iter().map(|title| title.len()).collect();
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let line = |cells: Vec<String>| {
        let padded: Vec<String> = cells.iter().zip(&widths).map(|(cell, width)| format!("{cell:<width$}")).collect();
        padded.join("  ").trim_end().to_string()
    };
    std::iter::once(line(header.iter().map(|title| title.to_string()).collect())).chain(rows.into_iter().map(line)).collect::<Vec<_>>().join("\n")
}

fn projects_text(answer: &Value) -> String {
    let projects = answer.as_array().cloned().unwrap_or_default();
    if projects.is_empty() {
        return "No projects yet. Add one with: unimatrix-bridge-server project add <folder>".into();
    }
    let rows = projects
        .iter()
        .map(|project| {
            let state = if project["busy"] == true { "working" } else { "" };
            vec![text(&project["name"]).into(), text(&project["harness"]).into(), text(&project["access"]).into(), text(&project["folder"]).into(), state.into()]
        })
        .collect();
    table(&["NAME", "AGENT", "ACCESS", "FOLDER", ""], rows)
}

fn apps_text(answer: &Value) -> String {
    let apps = answer.as_array().cloned().unwrap_or_default();
    if apps.is_empty() {
        return "No App is paired yet. Show a code in the App and run: unimatrix-bridge-server pair <code>".into();
    }
    let rows = apps
        .iter()
        .map(|app| {
            let id = text(&app["app_id"]);
            // An owner may do everything; someone invited reaches their projects, each with its role.
            let reaches = match app["projects"].as_array().filter(|projects| app["owner"] == false && !projects.is_empty()) {
                Some(projects) => projects.iter().map(|row| format!("{}={}", text(&row["project"]), text(&row["role"]))).collect::<Vec<_>>().join(" "),
                None => "everything".to_string(),
            };
            vec![id.chars().take(8).collect(), text(&app["device_name"]).into(), text(&app["name"]).into(), reaches, text(&app["version"]).into()]
        })
        .collect();
    table(&["ID", "DEVICE", "NAME", "REACHES", "VERSION"], rows)
}

fn voices_text(answer: &Value) -> String {
    let voices = answer.as_array().cloned().unwrap_or_default();
    if voices.is_empty() {
        return "No custom voices yet. Add one with: unimatrix-bridge-server voice add <wav> --name <name> --consent".into();
    }
    let rows = voices
        .iter()
        .map(|voice| vec![text(&voice["id"]).into(), text(&voice["name"]).into(), text(&voice["lang"]).into()])
        .collect();
    table(&["ID", "NAME", "LANGUAGE"], rows)
}

fn added_voice_text(answer: &Value) -> String {
    let voice = if answer.get("voice").is_some() { &answer["voice"] } else { answer };
    let mut lines = vec![format!("Added {} ({}, {})", text(&voice["name"]), text(&voice["id"]), text(&voice["lang"]))];
    if answer["auto_transcribed"] == true {
        let words = text(&voice["transcript"]);
        if !words.is_empty() {
            lines.push(format!("Words: {words}"));
        }
    }
    if let Some(warnings) = voice["warnings"].as_array() {
        for warning in warnings.iter().filter_map(Value::as_str) {
            lines.push(format!("Warning: {warning}"));
        }
    }
    lines.join("\n")
}

/// The pairing code as a QR code a phone can scan off the terminal.
fn qr_code(code: &str) -> Option<String> {
    use qrcode::render::unicode::Dense1x2;
    let qr = qrcode::QrCode::new(code.as_bytes()).ok()?;
    Some(qr.render::<Dense1x2>().dark_color(Dense1x2::Light).light_color(Dense1x2::Dark).quiet_zone(true).build())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn the_arguments_name_one_request() {
        let parsed = |line: &str| parse(words(line)).unwrap();
        assert_eq!(parsed(""), (Command::Help, false));
        assert_eq!(parsed("--version"), (Command::Version, false));
        assert_eq!(parsed("run"), (Command::Run, false));
        assert_eq!(parsed("service install"), (Command::Service("install".into(), false), false));
        assert_eq!(parsed("service install --system"), (Command::Service("install".into(), true), false));
        assert_eq!(parsed("name Build-box"), (Command::Ask(Request::Name { name: "Build-box".into() }), false));
        assert_eq!(parsed("name --reset"), (Command::Ask(Request::Name { name: String::new() }), false));
        assert!(parse(words("service restart")).is_err());
        assert_eq!(parsed("status --json"), (Command::Ask(Request::Status), true));
        assert_eq!(
            parsed("project add /srv/game --agent codex --name Game"),
            (Command::Ask(Request::AddProject { folder: "/srv/game".into(), name: Some("Game".into()), agent: Some("codex".into()), access: None }), false)
        );
        assert_eq!(
            parsed("project change Game --access full_access"),
            (Command::Ask(Request::ChangeProject { project: "Game".into(), name: None, agent: None, access: Some("full_access".into()) }), false)
        );
        assert_eq!(parsed("pair"), (Command::Ask(Request::Pair), false));
        assert_eq!(parsed("pair --wait"), (Command::WaitForPairing, false));
        assert_eq!(parsed("pair D4S1-DFR4"), (Command::PairWithCode("D4S1-DFR4".into(), None, vec![]), false));
        assert_eq!(parsed("pair d4s1 dfr4 --json"), (Command::PairWithCode("d4s1dfr4".into(), None, vec![]), true));
        assert_eq!(
            parsed("pair D4S1-DFR4 --project Game=plan --name Anna --project Site=allow"),
            (Command::PairWithCode("D4S1-DFR4".into(), Some("Anna".into()), vec!["Game=plan".into(), "Site=allow".into()]), false)
        );
        assert_eq!(parsed("hub off"), (Command::Ask(Request::TaskHub { on: false }), false));
        assert_eq!(parsed("hub http://10.0.0.2:8787"), (Command::Ask(Request::Hub { address: "http://10.0.0.2:8787".into() }), false));
        assert_eq!(parsed("local-network off"), (Command::Ask(Request::LocalNetwork { on: false }), false));
        assert_eq!(parsed("voice on"), (Command::Ask(Request::Voice { on: true }), false));
        assert_eq!(parsed("voice model neutts"), (Command::Ask(Request::VoiceModel { model: "neutts".into() }), false));
        assert_eq!(parsed("voice model phonon"), (Command::Ask(Request::VoiceModel { model: "phonon".into() }), false));
        assert_eq!(parsed("voice quality 8-bit"), (Command::Ask(Request::VoiceQuality { quality: "8-bit".into() }), false));
        assert_eq!(parsed("voices"), (Command::Ask(Request::Voices), false));
        assert_eq!(
            parsed("voice add /tmp/robin.wav --name Robin --consent"),
            (Command::Ask(Request::AddVoice { wav: "/tmp/robin.wav".into(), name: "Robin".into(), text: None, lang: None, consent: true }), false)
        );
        assert_eq!(
            parsed("voice add /tmp/narrator.wav --name Narrator --text Hallo --lang de --consent"),
            (Command::Ask(Request::AddVoice { wav: "/tmp/narrator.wav".into(), name: "Narrator".into(), text: Some("Hallo".into()), lang: Some("de".into()), consent: true }), false)
        );
        assert_eq!(parsed("voice remove Robin"), (Command::Ask(Request::RemoveVoice { voice: "Robin".into() }), false));
        assert_eq!(parsed("agent codex off"), (Command::Ask(Request::Agent { agent: "codex".into(), on: false }), false));
        for percent in [0, 10, 100] {
            assert_eq!(parsed(&format!("usage-floor {percent}")), (Command::Ask(Request::UsageFloor { percent }), false));
        }
        for bad in ["-1", "101", "1.5"] {
            assert!(parse(words(&format!("usage-floor {bad}"))).unwrap_err().to_string().contains("0 to 100"));
        }
        let asked = |line: &str| parsed(line).0;
        for (word, value) in [("1", Some(1)), ("20", Some(20)), ("default", None)] {
            assert_eq!(asked(&format!("cards-at-once {word}")), Command::Ask(Request::CardsAtOnce { cards: value }));
            assert_eq!(asked(&format!("lookups-at-once {word}")), Command::Ask(Request::LookupsAtOnce { lookups: value }));
        }
        for (word, value) in [("20000", Some(20_000)), ("200000", Some(200_000)), ("default", None)] {
            assert_eq!(asked(&format!("longest-brief {word}")), Command::Ask(Request::LongestBrief { characters: value }));
        }
        for (bad, range) in [("cards-at-once 0", "1 to 20"), ("lookups-at-once 21", "1 to 20"), ("longest-brief 19999", "20000 to 200000"), ("longest-brief any", "20000 to 200000")] {
            assert!(parse(words(bad)).unwrap_err().to_string().contains(range), "{bad}");
        }
        assert_eq!(parsed("agents-at-once 3"), (Command::Ask(Request::AgentsAtOnce { cap: Some(3) }), false));
        assert_eq!(parsed("agents-at-once any"), (Command::Ask(Request::AgentsAtOnce { cap: None }), false));
        assert_eq!(parsed("app remove 1a2b"), (Command::Ask(Request::RemoveApp { app: "1a2b".into() }), false));

        let refused = |line: &str| parse(words(line)).unwrap_err().to_string();
        assert!(refused("project add").starts_with("usage"));
        assert!(refused("project add /srv/game --name").contains("--name needs a value"));
        assert!(refused("status --name x").contains("does not go with this command"));
        assert!(refused("voice maybe").contains("on or off"));
        assert!(refused("voice model pocket").contains("neutts or phonon"));
        assert!(refused("voice add /tmp/robin.wav --name Robin").contains("--consent"));
        assert!(refused("voice add /tmp/robin.wav --consent").contains("--name"));
        assert!(refused("voice add /tmp/robin.wav --name Robin --lang jp --consent").contains("--lang is en, de, fr, es or pt"));
        assert!(refused("pair D4S1-DFR4 --name Anna").contains("--name goes with --project"));
        assert!(refused("pair --project Game=plan").contains("does not go with this command"));
        assert!(refused("agents-at-once 0").starts_with("a number from 1"));
    }

    #[test]
    fn what_a_command_prints_says_what_the_service_answered() {
        let status = json!({
            "status": { "version": "0.2.26 (abc1234)", "machine_name": "build-box", "machine_id": "b09e", "task_hub": true, "connected": true,
                        "hub_url": "https://unimatrix-eu.identivero.com", "local_network": false, "voice_messages": { "on": false },
                        "agents": [{ "harness": "claude", "found": true, "offered": true }, { "harness": "codex", "found": false, "offered": false },
                                   { "harness": "agy", "found": true, "offered": false }] },
            "agents": { "claude": "/home/dev/.local/bin/claude", "codex": null, "agy": "/home/dev/.local/bin/agy" },
            "projects": 1, "running_agents": 0, "apps": 1,
        });
        let shown = status_text(&status);
        assert!(shown.contains("Task Hub        Online, https://unimatrix-eu.identivero.com"), "{shown}");
        assert!(shown.contains("Local network   Off"));
        assert!(shown.contains("Claude Code     /home/dev/.local/bin/claude"));
        assert!(shown.contains("Codex           Not found on this service's PATH"));
        assert!(shown.contains("Gemini          Off, /home/dev/.local/bin/agy"), "switched off: {shown}");
        assert!(shown.contains("Voice           Off\n"), "{shown}");

        let voice = |fields: Value| {
            let mut status = status.clone();
            status["status"]["voice_messages"] = fields;
            status_text(&status)
        };
        assert!(voice(json!({ "on": true, "downloading": null, "error": null, "voice_error": null })).contains("Voice           On (Phonon 40M, 4-bit)\n"));
        assert!(voice(json!({ "on": true, "downloading": null, "error": null, "voice_error": null, "model": "neutts", "quality": "q4k" })).contains("Voice           On (NeuTTS Mini 1)\n"));
        assert!(voice(json!({ "on": true, "downloading": null, "error": null, "voice_error": null, "model": "phonon", "quality": "q4k" })).contains("Voice           On (Phonon 40M, 4-bit)\n"));
        let mute = voice(json!({ "on": true, "downloading": null, "error": null, "voice_error": "The speaking voice could not be downloaded.", "model": "neutts", "quality": "q4k" }));
        assert!(mute.contains("Voice           Hears, but can't speak: The speaking voice could not be downloaded.\n"), "{mute}");

        let voices = json!([{ "id": "custom-1", "name": "Robin", "lang": "en" }]);
        assert_eq!(voices_text(&voices), "ID        NAME   LANGUAGE\ncustom-1  Robin  en");
        assert!(voices_text(&json!([])).starts_with("No custom voices yet"));
        let added = added_voice_text(&json!({
            "voice": { "id": "custom-1", "name": "Robin", "lang": "en", "transcript": "Hello from the studio.", "warnings": ["The recording is noisy."] },
            "auto_transcribed": true
        }));
        assert!(added.contains("Added Robin (custom-1, en)") && added.contains("Words: Hello from the studio.") && added.contains("Warning: The recording is noisy."), "{added}");

        let projects = json!([{ "name": "Game", "harness": "claude", "access": "edit_folder", "folder": "/srv/game", "busy": true }]);
        assert_eq!(projects_text(&projects), "NAME  AGENT   ACCESS       FOLDER\nGame  claude  edit_folder  /srv/game  working");
        assert!(projects_text(&json!([])).starts_with("No projects yet"));

        assert_eq!(pairing_outcome(&json!({ "state": "paired", "app": { "device_name": "Pixel 9" } })), "Paired with Pixel 9.");
        assert_eq!(code_outcome(&json!({ "state": "paired", "app": "Pixel 9" })), "Paired with Pixel 9.");
        assert_eq!(code_outcome(&json!({ "state": "failed", "reason": "That code didn't work." })), "That code didn't work.");
        assert!(pairing_outcome(&json!({ "state": "expired" })).starts_with("The code ran out"));
        assert!(qr_code("ABCD-EFGH").unwrap().lines().count() > 10);
    }
}
