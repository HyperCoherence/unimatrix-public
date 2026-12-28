//! Works out the version the programs are built as, and the commit they are
//! built from, so every build can be told apart by its number.
//!
//! The number is the release from `[workspace.package]` in the workspace's
//! `Cargo.toml`, with its last part counting the commits since that line was
//! last changed, as `packaging/version.sh` prints it. The public repository
//! has one commit for each release and nothing to count, so a file named
//! `VERSION` at the top of the source says the number there. Where there is no
//! Git checkout, as in the Task Hub's Docker build, `UNIMATRIX_VERSION` and
//! `UNIMATRIX_COMMIT` say them, and the Release workflow sets both. What they
//! say goes before the file.

use std::{path::Path, process::Command};

fn main() {
    println!("cargo:rerun-if-env-changed=UNIMATRIX_VERSION");
    println!("cargo:rerun-if-env-changed=UNIMATRIX_COMMIT");
    let given = |name: &str| std::env::var(name).ok().map(|value| value.trim().to_string()).filter(|value| !value.is_empty());
    let root = git(None, &["rev-parse", "--show-toplevel"]);
    if let Some(root) = &root {
        watch(root);
    }
    if let Some(commit) = given("UNIMATRIX_COMMIT").or_else(|| git(None, &["rev-parse", "--short=7", "HEAD"])) {
        println!("cargo:rustc-env=UNIMATRIX_COMMIT={commit}");
    }
    let number = given("UNIMATRIX_VERSION")
        .or_else(version_file)
        .or_else(|| root.as_deref().and_then(build_number))
        .unwrap_or_else(|| std::env::var("CARGO_PKG_VERSION").expect("Cargo sets the package version"));
    println!("cargo:rustc-env=UNIMATRIX_NUMBER={number}");
}

/// The version in the file `VERSION` at the top of the source, which only the public repository has.
fn version_file() -> Option<String> {
    let path = format!("{}/../../VERSION", std::env::var("CARGO_MANIFEST_DIR").ok()?);
    let version = std::fs::read_to_string(&path).ok()?.trim().to_string();
    // Only while it exists: a file that does not would make Cargo run this every time.
    println!("cargo:rerun-if-changed={path}");
    (!version.is_empty()).then_some(version)
}

fn git(dir: Option<&str>, args: &[&str]) -> Option<String> {
    let mut command = Command::new("git");
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    let output = command.args(args).output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?.trim().to_string();
    (output.status.success() && !text.is_empty()).then_some(text)
}

/// The release, with the commits since it was set as its last part.
fn build_number(root: &str) -> Option<String> {
    let set_in = git(Some(root), &["log", "-1", "--format=%H", "-G", "^version = ", "--", "Cargo.toml"])?;
    let since = git(Some(root), &["rev-list", "--count", &format!("{set_in}..HEAD")])?;
    let part = |name: &str| std::env::var(name).ok();
    Some(format!("{}.{}.{since}", part("CARGO_PKG_VERSION_MAJOR")?, part("CARGO_PKG_VERSION_MINOR")?))
}

/// Builds again whenever another commit is checked out, or the release changes:
/// when HEAD moves to another branch, the branch it is on moves, or Cargo.toml changes.
fn watch(root: &str) {
    let mut watched = vec!["HEAD".to_string(), "packed-refs".to_string()];
    watched.extend(git(None, &["symbolic-ref", "-q", "HEAD"]));
    let mut paths: Vec<String> = watched.iter().filter_map(|name| git(None, &["rev-parse", "--git-path", name])).collect();
    paths.push(format!("{root}/Cargo.toml"));
    for path in paths {
        // A file that does not exist would make Cargo run this every time.
        if Path::new(&path).exists() {
            println!("cargo:rerun-if-changed={path}");
        }
    }
}
