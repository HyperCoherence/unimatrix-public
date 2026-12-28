//! The control socket: `control.sock` in the data folder, which only the user the
//! service runs as can reach. A command sends one request as a line of JSON and
//! reads one line back, `{"ok": …}` or `{"error": "…"}`.

use crate::control::{Control, Request};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

pub const SOCKET: &str = "control.sock";
const LOCK: &str = "server.lock";
pub const NOT_RUNNING: &str =
    "The Bridge Service is not running. Start it with: systemctl --user start unimatrix-bridge-server";

/// Holds the data folder for this process, so a second service on the same folder,
/// which would be the same machine twice, refuses to start.
#[derive(Debug)]
pub struct Held {
    _file: std::fs::File,
}

pub fn hold(data: &Path) -> Result<Held> {
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(data.join(LOCK))?;
    use std::os::fd::AsRawFd;
    // SAFETY: flock on a descriptor this process owns; released when the file closes.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        bail!("a Bridge Service already runs on {}", data.display());
    }
    Ok(Held { _file: file })
}

/// Opens the socket, replacing one left behind by a service that stopped.
pub fn listen(data: &Path) -> Result<(tokio::net::UnixListener, PathBuf)> {
    let path = data.join(SOCKET);
    let _ = std::fs::remove_file(&path);
    let listener = tokio::net::UnixListener::bind(&path).with_context(|| format!("opening {}", path.display()))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    Ok((listener, path))
}

/// Answers commands for as long as the service runs.
pub async fn serve(listener: tokio::net::UnixListener, control: Arc<Control>) {
    // SAFETY: getuid cannot fail.
    let me = unsafe { libc::getuid() };
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(error) => {
                tracing::warn!("a command could not connect: {error}");
                continue;
            }
        };
        if stream.peer_cred().map(|peer| peer.uid()).ok() != Some(me) {
            tracing::warn!("refused a command from another user");
            continue;
        }
        let control = control.clone();
        tokio::spawn(async move {
            let (read, mut write) = stream.into_split();
            let mut line = String::new();
            if tokio::io::BufReader::new(read).read_line(&mut line).await.is_err() {
                return;
            }
            let answer = match serde_json::from_str::<Request>(&line) {
                Ok(request) => control.handle(request).await,
                Err(error) => Err(anyhow!("not a request this version knows: {error}")),
            };
            let reply = match answer {
                Ok(value) => json!({ "ok": value }),
                Err(error) => json!({ "error": format!("{error:#}") }),
            };
            let _ = write.write_all(format!("{reply}\n").as_bytes()).await;
        });
    }
}

/// Sends one request to the running service and returns its answer.
pub fn ask(data: &Path, request: &Request) -> Result<Value> {
    let mut stream = std::os::unix::net::UnixStream::connect(data.join(SOCKET)).map_err(|_| anyhow!(NOT_RUNNING))?;
    writeln!(stream, "{}", serde_json::to_string(request)?)?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    let reply: Value = serde_json::from_str(&line).context("the service's answer could not be read")?;
    if let Some(error) = reply.get("error").and_then(Value::as_str) {
        bail!("{error}");
    }
    Ok(reply["ok"].clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use unimatrix_bridge_core::{keep_private, Engine};

    #[tokio::test]
    async fn a_command_reaches_the_running_service_and_only_its_user_can_open_the_socket() {
        let data = tempfile::tempdir().unwrap();
        assert!(keep_private(data.path()).unwrap());
        let _held = hold(data.path()).unwrap();
        assert!(hold(data.path()).unwrap_err().to_string().contains("already runs"), "one service per data folder");

        assert_eq!(ask(data.path(), &Request::Status).unwrap_err().to_string(), NOT_RUNNING);
        let engine = Engine::open(data.path()).unwrap();
        let (listener, path) = listen(data.path()).unwrap();
        tokio::spawn(serve(listener, Arc::new(Control::new(engine))));
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(data.path()).unwrap().permissions().mode() & 0o777, 0o700);

        let folder = tempfile::tempdir().unwrap();
        let dir = data.path().to_path_buf();
        let request = Request::AddProject { folder: folder.path().to_string_lossy().into_owned(), name: Some("Game".into()), agent: None, access: None };
        let added = tokio::task::spawn_blocking(move || ask(&dir, &request)).await.unwrap().unwrap();
        assert_eq!(added["name"], "Game");
        let dir = data.path().to_path_buf();
        let refused = tokio::task::spawn_blocking(move || ask(&dir, &Request::RemoveProject { project: "Nothing".into() })).await.unwrap();
        assert_eq!(refused.unwrap_err().to_string(), "no project is called Nothing");
    }
}
