//! On a Mac the service is a launchd LaunchAgent, so it runs while its user is logged in, where
//! Claude Code's sign-in lives in the login keychain. `service install` writes the agent's plist
//! from the shell it is run in, so its PATH finds `claude`, `codex` and `agy` as that shell does, and
//! starts it; `service uninstall` stops it and takes the plist away. On Linux, systemd runs the
//! service from the package's unit instead.

/// The agent's name in launchd, and its plist's file name.
pub const LABEL: &str = "com.octagoninteractive.unimatrix.bridge-server";

/// What the service keeps from the shell that installs it: where the agents are, the first Task Hub,
/// another data folder, and a sign-in an agent has only in a variable.
pub const KEPT: [&str; 14] = [
    "PATH",
    "UNIMATRIX_HUB",
    "UNIMATRIX_BRIDGE_DATA",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "OPENAI_API_KEY",
    "CODEX_API_KEY",
    // Gemini's sign-in without its Google login: a Gemini API key, or Google Cloud's own credentials.
    "GEMINI_API_KEY",
    "AGY_ADC_AUTH",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GOOGLE_CLOUD_PROJECT",
    "GOOGLE_CLOUD_QUOTA_PROJECT",
    "GOOGLE_CLOUD_LOCATION",
    // Kept for agents that start Claude Code themselves with --dangerously-skip-permissions as root.
    // The service's own conversations never do: Full access is the service allowing each step.
    "IS_SANDBOX",
];

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The LaunchAgent's plist: `program run`, started at login and again if it stops, with `kept`
/// as its environment and its output in `log`.
pub fn plist(program: &str, kept: &[(String, String)], log: &str) -> String {
    let environment: String = kept
        .iter()
        .map(|(name, value)| format!("\t\t<key>{}</key>\n\t\t<string>{}</string>\n", escaped(name), escaped(value)))
        .collect();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{label}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{program}</string>
		<string>run</string>
	</array>
	<key>EnvironmentVariables</key>
	<dict>
{environment}	</dict>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<true/>
	<key>ProcessType</key>
	<string>Background</string>
	<key>StandardOutPath</key>
	<string>{log}</string>
	<key>StandardErrorPath</key>
	<string>{log}</string>
</dict>
</plist>
"#,
        label = LABEL,
        program = escaped(program),
        log = escaped(log),
    )
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{plist, KEPT, LABEL};
    use anyhow::{anyhow, bail, Context, Result};
    use std::{
        io::Write,
        os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        path::{Path, PathBuf},
        process::Command,
    };

    fn home() -> Result<PathBuf> {
        std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| anyhow!("HOME is not set"))
    }

    /// The user's LaunchAgent, or the system's LaunchDaemon, which starts at boot as root.
    fn plist_path(system: bool) -> Result<PathBuf> {
        Ok(if system { PathBuf::from("/Library/LaunchDaemons") } else { home()?.join("Library/LaunchAgents") }.join(format!("{LABEL}.plist")))
    }

    /// The user's own log, or the system service's, which is never in the home folder of whoever
    /// typed the command.
    pub fn log_path(system: bool) -> Result<PathBuf> {
        Ok(if system { PathBuf::from("/Library/Logs") } else { home()?.join("Library/Logs") }.join("UniMatrix/bridge-server.log"))
    }

    /// The program's file, or the nearest folder above it, that someone other than root can write
    /// to: what they put there, the system service would run as root.
    fn writable_by_others(program: &Path) -> Option<&Path> {
        program.ancestors().find(|path| {
            std::fs::metadata(path).is_ok_and(|about| {
                // Group 0 is root's own, wheel.
                let others = if about.gid() == 0 { 0o002 } else { 0o022 };
                about.uid() != 0 || about.mode() & others != 0
            })
        })
    }

    /// Writes the plist readable by its owner only from its first byte, since it may hold a sign-in,
    /// and puts it in place whole.
    fn write_private(path: &Path, text: &str) -> Result<()> {
        let fresh = path.with_extension("plist.new");
        // What an interrupted install left, whose rights may be others.
        let _ = std::fs::remove_file(&fresh);
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&fresh)
            .and_then(|mut file| file.write_all(text.as_bytes()))
            .and_then(|()| std::fs::rename(&fresh, path));
        if written.is_err() {
            let _ = std::fs::remove_file(&fresh);
        }
        written.with_context(|| format!("writing {}", path.display()))
    }

    fn domain(system: bool) -> String {
        // SAFETY: getuid cannot fail.
        if system { "system".to_string() } else { format!("gui/{}", unsafe { libc::getuid() }) }
    }

    fn launchctl(arguments: &[&str]) -> Result<std::process::Output> {
        Command::new("launchctl").args(arguments).output().context("running launchctl")
    }

    /// Writes the plist from this shell and starts the service. `system` makes it a LaunchDaemon,
    /// run as root at boot, which only root may install.
    pub fn install(system: bool) -> Result<String> {
        // SAFETY: getuid cannot fail.
        if system && unsafe { libc::getuid() } != 0 {
            bail!("A system service is installed as root: sudo -H unimatrix-bridge-server service install --system");
        }
        let program = std::env::current_exe()?.canonicalize()?;
        if let Some(path) = writable_by_others(&program).filter(|_| system) {
            eprintln!(
                "Warning: someone other than root can write to {}, and so change what this service runs as root. Install the programs in a folder only root can write to, such as /usr/local/bin.",
                path.display()
            );
        }
        let program = program.to_string_lossy().into_owned();
        let names: Vec<&str> = KEPT.iter().copied().chain(system.then_some("HOME")).collect();
        let kept: Vec<(String, String)> =
            names.iter().filter_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()).map(|value| (name.to_string(), value))).collect();
        let (path, log) = (plist_path(system)?, log_path(system)?);
        std::fs::create_dir_all(path.parent().expect("a folder"))?;
        let logs = log.parent().expect("a folder");
        std::fs::create_dir_all(logs)?;
        if system {
            // Every account can look in /Library/Logs, and what root's service says is root's to read.
            std::fs::set_permissions(logs, std::fs::Permissions::from_mode(0o700))?;
        }
        write_private(&path, &plist(&program, &kept, &log.to_string_lossy()))?;
        let target = format!("{}/{LABEL}", domain(system));
        let _ = launchctl(&["bootout", &target]);
        let started = launchctl(&["bootstrap", &domain(system), &path.to_string_lossy()])?;
        if !started.status.success() {
            let why = if system { "" } else { " Is this user logged in? A Mac without a screen needs automatic login, or a system service (--system)." };
            bail!("launchd did not start it: {}.{why}", String::from_utf8_lossy(&started.stderr).trim());
        }
        let names: Vec<&str> = kept.iter().map(|(name, _)| name.as_str()).collect();
        let kind = if system { "a LaunchDaemon, started at boot as root" } else { "a LaunchAgent" };
        Ok(format!("Installed {program} as {kind}, keeping {}. Its log: {}", names.join(", "), log.display()))
    }

    pub fn uninstall(system: bool) -> Result<String> {
        let path = plist_path(system)?;
        let _ = launchctl(&["bootout", &format!("{}/{LABEL}", domain(system))]);
        if path.exists() {
            std::fs::remove_file(&path)?;
        }
        let when = if system { "at boot" } else { "at login" };
        Ok(format!("The service is stopped and will not start {when}. Its data folder stays."))
    }

    /// What launchd says about the service: whether it runs, its process and its last exit.
    pub fn status(system: bool) -> Result<String> {
        let shown = launchctl(&["print", &format!("{}/{LABEL}", domain(system))])?;
        if !shown.status.success() {
            let how = if system { "sudo -H unimatrix-bridge-server service install --system" } else { "unimatrix-bridge-server service install" };
            return Ok(format!("Not installed. Run: {how}"));
        }
        let text = String::from_utf8_lossy(&shown.stdout);
        let lines: Vec<&str> = text
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with("state =") || line.starts_with("pid =") || line.starts_with("last exit code ="))
            .collect();
        Ok(format!("{}\nplist: {}\nlog: {}", lines.join("\n"), plist_path(system)?.display(), log_path(system)?.display()))
    }
}

#[cfg(target_os = "macos")]
pub use mac::{install, log_path, status, uninstall};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plist_runs_the_service_with_the_shells_path_and_escapes_what_it_keeps() {
        let kept = vec![("PATH".to_string(), "/Users/dev/.local/bin:/usr/bin".to_string()), ("UNIMATRIX_HUB".to_string(), "http://hub.local/?a=1&b=<2>".to_string())];
        let written = plist("/usr/local/bin/unimatrix-bridge-server", &kept, "/Users/dev/Library/Logs/UniMatrix/bridge-server.log");
        assert!(written.contains("<string>com.octagoninteractive.unimatrix.bridge-server</string>"));
        assert!(written.contains("<string>/usr/local/bin/unimatrix-bridge-server</string>\n\t\t<string>run</string>"));
        assert!(written.contains("<key>PATH</key>\n\t\t<string>/Users/dev/.local/bin:/usr/bin</string>"));
        assert!(written.contains("http://hub.local/?a=1&amp;b=&lt;2&gt;"), "{written}");
        assert!(written.contains("<key>KeepAlive</key>\n\t<true/>") && written.contains("<key>RunAtLoad</key>\n\t<true/>"));
        assert!(KEPT.contains(&"CLAUDE_CODE_OAUTH_TOKEN") && KEPT.contains(&"IS_SANDBOX"));
        assert!(KEPT.contains(&"GOOGLE_CLOUD_PROJECT") && KEPT.contains(&"GOOGLE_APPLICATION_CREDENTIALS"));
    }
}
