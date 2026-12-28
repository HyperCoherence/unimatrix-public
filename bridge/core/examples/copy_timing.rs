//! Times how long the Bridge takes to make an image's thumbnail and display copy, one at a time,
//! on a copy of an images folder (`images/<card>/<id>.<ext>`). Sidecars already there are removed first.
//!
//! ```text
//! cargo run --release -p unimatrix-bridge-core --example copy_timing -- <images folder>
//! ```

use std::time::Instant;
use unimatrix_bridge_core::images::{copy, Rendition};
use uuid::Uuid;

fn main() {
    let root = std::path::PathBuf::from(std::env::args().nth(1).expect("usage: copy_timing <images folder>"));
    let mut times: Vec<(f64, f64)> = Vec::new();
    for card in std::fs::read_dir(&root).unwrap().flatten() {
        let Ok(card_id) = card.file_name().to_string_lossy().parse::<Uuid>() else { continue };
        let files: Vec<_> = std::fs::read_dir(card.path()).unwrap().flatten().map(|file| (file.path(), file.file_name().to_string_lossy().into_owned())).collect();
        for (path, name) in &files {
            if name.matches('.').count() > 1 {
                let _ = std::fs::remove_file(path);
            }
        }
        for (_, name) in files.iter().filter(|(_, name)| name.matches('.').count() == 1) {
            let Some(Ok(id)) = name.split('.').next().map(str::parse::<Uuid>) else { continue };
            let started = Instant::now();
            copy(&root, card_id, id, Rendition::Thumb);
            let thumb = started.elapsed().as_secs_f64() * 1000.0;
            let started = Instant::now();
            copy(&root, card_id, id, Rendition::Display);
            let display = started.elapsed().as_secs_f64() * 1000.0;
            println!("{name}\t{thumb:.0} ms\t{display:.0} ms");
            times.push((thumb, display));
        }
    }
    let median = |mut values: Vec<f64>| {
        values.sort_by(f64::total_cmp);
        values[values.len() / 2]
    };
    println!(
        "{} images: thumbnail median {:.0} ms, display median {:.0} ms, display largest {:.0} ms",
        times.len(),
        median(times.iter().map(|t| t.0).collect()),
        median(times.iter().map(|t| t.1).collect()),
        times.iter().map(|t| t.1).fold(0.0, f64::max)
    );
}
