//! Finds Claude Code, Codex and Gemini (`agy`) on the machine, and supervises the
//! processes the Bridge Service starts for them (`agent`).
//!
//! On Windows Codex is usually an npm `.cmd` shim, so it is started through node
//! directly: anything on its command line would otherwise pass through `cmd.exe`.
//! Claude Code and `agy` are programs of their own.

use anyhow::{anyhow, Result};
use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};
use unimatrix_protocol::Harness;

pub(crate) fn valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Puts the folders the makers' installers use at the end of this process's `PATH`, whether or not they are there yet,
/// so a program is found once it is installed, however the Bridge Service was started, and what an agent starts finds
/// it too. The user's own `PATH` comes first and is changed nowhere else.
///
/// Called first in `main`: another thread may read the environment at any time, and changing it then is not safe.
pub fn add_makers_folders() {
    let path = std::env::var_os("PATH");
    std::env::set_var("PATH", with_folders(path.as_deref(), &makers_folders()));
}

/// Where the installers of Claude Code, Codex and Gemini put them, and Homebrew on a Mac.
fn makers_folders() -> Vec<PathBuf> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|folder| folder.is_absolute());
    let mut folders = Vec::new();
    if let Some(home) = var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }) {
        folders.push(home.join(".local").join("bin"));
    }
    if cfg!(windows) {
        if let Some(local) = var("LOCALAPPDATA") {
            folders.push(local.join("Programs").join("OpenAI").join("Codex").join("bin"));
            folders.push(local.join("agy").join("bin"));
        }
    }
    if cfg!(target_os = "macos") {
        folders.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    }
    folders
}

/// `path` as it is, with those of `folders` after it that it does not have yet.
fn with_folders(path: Option<&OsStr>, folders: &[PathBuf]) -> OsString {
    let mut path = path.unwrap_or_default().to_os_string();
    for folder in folders {
        if std::env::split_paths(&path).any(|there| same_folder(&there, folder)) {
            continue;
        }
        // Refused only for a folder whose name no `PATH` can hold.
        let Ok(entry) = std::env::join_paths([folder]) else { continue };
        if !path.is_empty() {
            path.push(if cfg!(windows) { ";" } else { ":" });
        }
        path.push(entry);
    }
    path
}

fn same_folder(one: &Path, other: &Path) -> bool {
    if cfg!(windows) {
        return one.components().map(|part| part.as_os_str().to_ascii_lowercase()).eq(other.components().map(|part| part.as_os_str().to_ascii_lowercase()));
    }
    one == other
}

/// Read at every call, so a program installed meanwhile is found.
fn find_on_path(name: &str) -> Option<PathBuf> {
    find_in(&std::env::var_os("PATH")?, name)
}

fn find_in(path: &OsStr, name: &str) -> Option<PathBuf> {
    let extensions: &[&str] = if cfg!(windows) { &[".exe", ".cmd"] } else { &[""] };
    for dir in std::env::split_paths(path) {
        for extension in extensions {
            let candidate = dir.join(format!("{name}{extension}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// The program to launch, avoiding `cmd.exe` when the harness is an npm shim.
pub fn resolve(harness: Harness) -> Result<(PathBuf, Vec<String>)> {
    let name = harness.as_str();
    let found =
        find_on_path(name).ok_or_else(|| anyhow!("{name} was not found on this machine's PATH"))?;
    let is_shim = found
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("cmd"));
    if is_shim && harness == Harness::Codex {
        if let Some(script) = codex_script(&found) {
            let node = find_on_path("node").ok_or_else(|| anyhow!("node was not found on PATH"))?;
            return Ok((node, vec![script.to_string_lossy().into_owned()]));
        }
    }
    Ok((found, Vec::new()))
}

fn codex_script(shim: &Path) -> Option<PathBuf> {
    let script = shim
        .parent()?
        .join("node_modules")
        .join("@openai")
        .join("codex")
        .join("bin")
        .join("codex.js");
    script.is_file().then_some(script)
}

pub fn is_available(harness: Harness) -> bool {
    resolve(harness).is_ok()
}

/// Kills the agent and everything it started.
pub(crate) struct ProcessTree {
    #[cfg(windows)]
    _job: win32job::Job,
    #[cfg(unix)]
    group: i32,
}

impl ProcessTree {
    #[cfg(windows)]
    pub(crate) fn adopt(child: &tokio::process::Child) -> Result<Self> {
        use anyhow::Context;
        let job = win32job::Job::create().context("creating the job object")?;
        let mut info = job.query_extended_limit_info()?;
        info.limit_kill_on_job_close();
        job.set_extended_limit_info(&info)?;
        let handle = child
            .raw_handle()
            .ok_or_else(|| anyhow!("the agent exited immediately"))?;
        job.assign_process(handle as isize)?;
        Ok(Self { _job: job })
    }

    #[cfg(unix)]
    pub(crate) fn adopt(child: &tokio::process::Child) -> Result<Self> {
        let group = child
            .id()
            .ok_or_else(|| anyhow!("the agent exited immediately"))? as i32;
        Ok(Self { group })
    }
}

#[cfg(unix)]
impl Drop for ProcessTree {
    fn drop(&mut self) {
        // SAFETY: signals only the process group created for this run.
        unsafe {
            libc::kill(-self.group, libc::SIGKILL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn odd_session_ids_are_refused() {
        assert!(valid_session_id("01a1c099-b5b4-7f72-b606-8658764af4bc"));
        assert!(!valid_session_id("x & del /s"));
        assert!(!valid_session_id(""));
    }

    /// A maker's folder is looked in although it was not there when the `PATH` was made, and after the user's own.
    #[test]
    fn a_program_is_found_where_its_installer_puts_it_after_the_users_own_path() {
        let folder = tempfile::tempdir().unwrap();
        let (own, makers) = (folder.path().join("own"), folder.path().join("makers").join("bin"));
        let file = if cfg!(windows) { "claude.exe" } else { "claude" };
        std::fs::create_dir(&own).unwrap();
        let path = with_folders(Some(own.as_os_str()), &[makers.clone()]);
        assert_eq!(find_in(&path, "claude"), None);

        std::fs::create_dir_all(&makers).unwrap();
        std::fs::write(makers.join(file), "").unwrap();
        assert_eq!(find_in(&path, "claude"), Some(makers.join(file)));
        assert_eq!(find_in(&with_folders(None, &[makers.clone()]), "claude"), Some(makers.join(file)), "without a PATH of the user's");

        std::fs::write(own.join(file), "").unwrap();
        assert_eq!(find_in(&path, "claude"), Some(own.join(file)), "the user's own comes first");
        assert_eq!(with_folders(Some(path.as_os_str()), &[makers]), path, "a folder on it already is not put there again");
    }
}
