//! A Bridge Service without a window, set up for trying rooms between machines on one computer.
//! Everything it keeps is in the data folder it is given, so it never touches the Bridge Service
//! installed here. Machines run for one test find each other through `UNIMATRIX_DIRECT_DIR`.
//!
//! ```text
//! cargo run -p unimatrix-bridge-core --example room_machine -- <data folder> [--name NAME]
//!     [--hub URL] [--direct] [--local-network off] [--project FOLDER=NAME=claude|codex|agy]...
//! ```
//!
//! It writes its machine id to `machine.txt` and a pairing code to `code.txt` in the data folder,
//! and runs until it is stopped. The direct way in listens on this computer only.

use std::path::PathBuf;
use unimatrix_bridge_core::{DirectOptions, Engine};
use unimatrix_protocol::{direct, Access, Harness};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).with_writer(std::io::stderr).init();
    let mut args = std::env::args().skip(1);
    let data = PathBuf::from(args.next().ok_or_else(|| anyhow::anyhow!("usage: room_machine <data folder> [options]"))?);
    std::fs::create_dir_all(&data)?;
    let engine = Engine::open(&data)?;
    let (mut hub, mut serve, mut network, mut projects) = (None, false, true, Vec::new());
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--name" => engine.set_machine_name(&args.next().unwrap_or_default())?,
            "--hub" => hub = args.next(),
            "--direct" => serve = true,
            "--local-network" => network = args.next().as_deref() != Some("off"),
            "--project" => projects.push(args.next().unwrap_or_default()),
            other => anyhow::bail!("unknown option {other}"),
        }
    }
    match &hub {
        Some(url) => {
            engine.set_task_hub(true)?;
            engine.set_hub_url(url)?;
        }
        None => engine.set_task_hub(false)?,
    }
    engine.set_local_network(network)?;
    let known: Vec<String> = engine.projects()?.into_iter().map(|project| project.folder).collect();
    for project in projects {
        let mut parts = project.splitn(3, '=');
        let (folder, name, agent) = (parts.next().unwrap_or_default(), parts.next().unwrap_or("Project"), parts.next().unwrap_or("claude"));
        let folder = std::fs::canonicalize(folder)?.to_string_lossy().trim_start_matches(r"\\?\").to_string();
        if known.contains(&folder) {
            continue;
        }
        let harness = Harness::parse(agent).ok_or_else(|| anyhow::anyhow!("{agent} is not claude, codex or agy"))?;
        engine.add_project(name, &folder, harness, Access::EditFolder)?;
    }
    if serve {
        engine.serve_directly(DirectOptions { port: 0, network: false, discovery_dir: direct::discovery_dir() }).await?;
    }
    let pairing = engine.start_pairing();
    std::fs::write(data.join("machine.txt"), engine.machine_id().to_string())?;
    std::fs::write(data.join("code.txt"), &pairing.code)?;
    tracing::info!(machine = %engine.machine_id(), name = %engine.machine_name(), "room machine started");
    engine.run_forever().await;
    Ok(())
}
