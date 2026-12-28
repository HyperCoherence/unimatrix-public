//! A Bridge Service without a window, for trying an App against it, such as the
//! phone App in an emulator. Everything it keeps is in the data folder it is
//! given, so it never touches the Bridge Service installed on this computer.
//!
//! ```text
//! cargo run -p unimatrix-bridge-core --example machine -- <data folder> <Task Hub address> [<project folder>...]
//! ```
//!
//! Each folder becomes a Claude Code project, once. It prints a QR code's pairing code for a
//! phone to scan, takes the code an App shows when it is typed here and Enter pressed, and keeps
//! running until it is stopped.

use std::path::{Path, PathBuf};
use unimatrix_bridge_core::Engine;
use unimatrix_protocol::{Access, Harness};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let usage = "usage: machine <data folder> <Task Hub address> [<project folder>...]";
    let data = PathBuf::from(args.next().ok_or_else(|| anyhow::anyhow!(usage))?);
    let hub = args.next().ok_or_else(|| anyhow::anyhow!(usage))?;
    std::fs::create_dir_all(&data)?;
    // What goes wrong, such as an alert the Task Hub refused, is said on stderr; stdout keeps the pairing.
    let _ = tracing_subscriber::fmt().with_writer(std::io::stderr).try_init();

    let engine = Engine::open(&data)?;
    engine.set_hub_url(&hub)?;
    let known: Vec<String> = engine.projects()?.into_iter().map(|project| project.folder).collect();
    for folder in args {
        let folder = std::fs::canonicalize(&folder)?.to_string_lossy().trim_start_matches(r"\\?\").to_string();
        if known.contains(&folder) {
            continue;
        }
        let name = Path::new(&folder).file_name().map_or("Project".into(), |name| name.to_string_lossy().to_string());
        engine.add_project(&name, &folder, Harness::Claude, Access::EditFolder)?;
    }

    let pairing = engine.start_pairing();
    std::fs::write(data.join("pairing.svg"), &pairing.qr_svg)?;
    println!("machine {}", engine.machine_id());
    println!("pairing code {}", pairing.code);
    println!("its QR code is in {}", data.join("pairing.svg").display());
    println!("or type the code the App shows, and press Enter");
    let typing = engine.clone();
    tokio::spawn(async move {
        let mut lines = tokio::io::AsyncBufReadExt::lines(tokio::io::BufReader::new(tokio::io::stdin()));
        while let Ok(Some(line)) = lines.next_line().await {
            if line.trim().is_empty() {
                continue;
            }
            if let Err(error) = typing.pair_with_code(&line) {
                println!("{error}");
                continue;
            }
            while typing.code_pairing() == unimatrix_bridge_core::CodePairing::Waiting {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            }
            println!("{:?}", typing.code_pairing());
        }
    });
    engine.run_forever().await;
    Ok(())
}
