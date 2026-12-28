# Installing UniMatrix

## Downloads

The downloads for Windows, the Mac and Linux are on **[hypercoherence.com/unimatrix](https://hypercoherence.com/unimatrix)**. The Android App is on **[Google Play](https://play.google.com/store/apps/details?id=com.octagoninteractive.unimatrix.app)**. The iPhone App is not out yet. To build UniMatrix yourself, see [Building from source](development.md#building-from-source).

| File | For |
| --- | --- |
| `UniMatrix-Setup-<version>-x64.exe` | Windows. Installs the App, the Bridge Service, and the Task Hub, each selectable on its own. |
| `UniMatrix_<version>_aarch64.dmg` | The App on a Mac with Apple Silicon. |
| `UniMatrix-Bridge-Service_<version>_aarch64.dmg` | The Bridge Service on a Mac with Apple Silicon. |
| `unimatrix-bridge-server-<version>-macos-arm64.tar.gz` | The Bridge Service on a Mac without a screen, run as a LaunchAgent or as root at boot (see [On a server](#on-a-server)). |
| `unimatrix_<version>_amd64.deb` or `unimatrix-<version>-1.x86_64.rpm` | The App on Linux. |
| `unimatrix-bridge_<version>_amd64.deb` or `unimatrix-bridge-<version>-1.x86_64.rpm` | The Bridge Service on Linux. |
| `unimatrix-bridge-server_<version>-1_amd64.deb` or `unimatrix-bridge-server-<version>-linux-x86_64.tar.gz` | The Bridge Service on a Linux server without a screen (see [On a server](#on-a-server)). |
| `unimatrix-hub_<version>-1_amd64.deb` or `unimatrix-hub-<version>-linux-x86_64.tar.gz` | The Task Hub on Linux (see [Hosting the Task Hub](hosting-task-hub.md)). |

`https://unimatrix-cdn.hypercoherence.com/releases/latest.json` lists the newest version's files with their addresses, sizes and SHA-256 checksums. [Step 2 of the server guide](install-bridge-server.md#2-get-the-files) downloads and checks one from a shell.

### Platform notes

- **Windows** asks for administrator permission once. The installer lets phones on private networks reach the Bridge Service so Windows does not prompt separately, and installs WebView2 on computers without it. Installing a newer version over an older one closes the programs it replaces and restarts the ones that were running. Closing the Bridge Service ends the agents it runs. Until the installer is signed, Windows SmartScreen warns about it: choose **More info**, then **Run anyway**.
- **Linux**: the App keeps its keys in files in its own data folder, readable by your user only, since it does not use the system keyring yet. The Bridge Service shows its tray icon through AppIndicator, which GNOME needs an extension for.
- **Mac**: Apple Silicon only. The App and the Bridge Service are sealed but not notarized by Apple, so macOS stops each of them the first time: try to open it once, then choose **Open Anyway** under **System Settings → Privacy & Security**. The headless files are unsigned. If macOS stops them, clear their quarantine with `xattr -dr com.apple.quarantine <file>`. The App keeps its keys in files in its own data folder, as on Linux, since an App without an Apple developer certificate would prompt for the Keychain password after every update.
- **Android**: a phone with a build signed by another key (such as one built on your own computer) must uninstall that first, and pair again.

## Agent programs

The Bridge Service runs Claude Code, Codex and Gemini (`agy`), and needs at least one of them. At its first start, until there is a project, it lists the three while one of them is missing or not signed in. Later the same buttons are in its Settings.

- **Install** runs the maker's own installer, as its documentation says to. None of the three needs Node or administrator rights.

  | Program | Windows, in PowerShell | Mac and Linux, in a shell |
  | --- | --- | --- |
  | Claude Code | `irm https://claude.ai/install.ps1 \| iex` | `curl -fsSL https://claude.ai/install.sh \| bash` |
  | Codex | `irm https://chatgpt.com/codex/install.ps1 \| iex` | `curl -fsSL https://chatgpt.com/codex/install.sh \| sh` |
  | Gemini | `irm https://antigravity.google/cli/install.ps1 \| iex` | `curl -fsSL https://antigravity.google/cli/install.sh \| bash` |

- **Where it lands:** on a Mac and on Linux in `~/.local/bin`. On Windows, Claude Code is `%USERPROFILE%\.local\bin\claude.exe`, Codex `%LOCALAPPDATA%\Programs\OpenAI\Codex\bin\codex.exe` and Gemini `%LOCALAPPDATA%\agy\bin\agy.exe`. The Bridge Service looks there by itself, after the folders on your own `PATH`, and on a Mac in Homebrew's folders too, so a program installed while it runs is found without a restart.
- **Sign in** has the program open its own sign-in in your browser. Press it again if you closed the tab.
- **In a terminal on Windows,** `claude` may not be found after that, since its installer does not put its folder on your `PATH`. [Claude Code's setup page](https://code.claude.com/docs/en/setup) says how to add it.

The headless `unimatrix-bridge-server` installs nothing and signs in to nothing: [its guide](install-bridge-server.md) has the steps. What a press on Install trusts is in [Security](security.md#installing-an-agent-program).

## Task Hub address

Both the App and the Bridge Service use the hosted Task Hub at `https://unimatrix-eu.identivero.com` unless another address is entered under **Settings** in the Bridge Service and **Settings → Task Hub** in the App. It is configured as `DEFAULT_HUB` in `shared-ui/dom.js` and in the App's and server's native code.

To run your own Task Hub, install its package, or start it from the source code with `docker compose up -d --build` at `http://localhost:8787` (see [Hosting the Task Hub](hosting-task-hub.md)). You can also switch the Task Hub off entirely on a local network (see [Security & Pairing](security.md#without-the-task-hub)).

## On a server

A Linux server or a Mac without a screen runs `unimatrix-bridge-server`, the headless Bridge Service:

- On **Linux**, it runs as a systemd user service.
- On **macOS**, `unimatrix-bridge-server service install` writes a LaunchAgent from the shell it is run in, keeping that shell's `PATH`, so it runs while its user is logged in (automatic login on a headless Mac), where Claude Code's sign-in lives. Running `service install --system` as root writes a LaunchDaemon that starts at boot with nobody logged in; its commands then run with `sudo -H`. Full access works as root too, since the Bridge Service allows each step itself and never starts Claude Code with `--dangerously-skip-permissions` (which Claude Code refuses as root).

Use `unimatrix-bridge-server name <name>` to give the machine a name other than its hostname (matching **Name** in the desktop Bridge Service's Settings). Apps show the updated name on their next refresh, and an instruction signed for the old name is refused once.

Manage the running service through subcommands listed by `unimatrix-bridge-server help`, including `status`, `project add <folder>`, `pair`, and `local-network off`. Each command talks to the running service over `control.sock` in its data folder (accessible only by its user), since pairing codes and live conversations live inside the running service.

The headless server runs as the user signed in to Claude Code, Codex, or Gemini, shares the same data folder as the windowed Linux Bridge Service (so the two packages conflict), and connects to the Task Hub named by `UNIMATRIX_HUB` in `~/.config/unimatrix-bridge-server/env` (where its `PATH` also goes) or the hosted default. A new server starts with **Local network** off, since a cloud server's network is not private.

For a complete, self-contained installation walkthrough designed for an agent on the server to follow, see [`install-bridge-server.md`](install-bridge-server.md) (also shipped inside the server package at `/usr/share/doc/unimatrix-bridge-server/`).

Secrets cannot be stored on a headless server yet, and its requests are answered in the App only so an agent there cannot approve its own requests.

## Shared project folders (SMB / NFS)

Because each Bridge Service works directly on project folders available to its machine, you can host repositories on a shared **SMB or NFS network share** so any of your Windows, macOS, or Linux machines can open and run the same codebase without copying files around.

Keep two boundaries in mind when using a network share:
- **Local boards and history:** each Bridge Service stores its own board cards and conversation history in its local `cards.db` (not inside the shared folder), so adding a shared folder on a second machine starts a fresh board and history on that machine.
- **One writer at a time:** each Bridge Service serializes edits among its own conversations, but does not coordinate locks with another machine's Bridge Service—avoid running approved file-editing turns against the same shared folder from two machines simultaneously. For coordinated multi-machine work, use [Rooms](rooms.md).

## Data folders, backups, and updating

- **Conversations and board:** a machine's Cards live in `cards.db` inside the Bridge Service's data folder (`%APPDATA%\com.octagoninteractive.unimatrix.bridge` on Windows). That file is the only copy, so include it in your backups. `bridge.log` beside it records what the Bridge Service does and what it refuses.
- **Worktrees:** a Director's agents work side by side in `worktrees/` inside the data folder. If another drive has more room, choose it under **Worktrees** in the Bridge Service's Settings: each project's own drive, on Windows, or a folder you pick ([what can be picked](director.md#batches)). UniMatrix's folder there is `unimatrix-` and 8 characters, such as `D:\unimatrix-1a2b3c4d`. Each worktree is removed once its work is merged. That folder itself stays, also after you choose another place or uninstall. You can delete it once no card is at work there or waits to be merged, one you took over included.
- **Speech models:** voice models live in `speech/` inside the Bridge Service's local data folder (`%LOCALAPPDATA%\com.octagoninteractive.unimatrix.bridge` on Windows) so roaming profiles do not copy them. **Voice** is on from the start, so a new Bridge Service downloads them at its first start, about 1 GB. Switching it off in the Bridge Service's Settings, or with `unimatrix-bridge-server voice off`, deletes them. A machine that ran an earlier version keeps Voice as it was.
- **Updating together:** the App, Bridge Service, and Task Hub share message and instruction formats, so update them together. The App's **Settings** shows the version of each component (see [Versions](development.md#versions)).
- **Hearing of a new version:** on Windows, an icon beside the window's buttons says when one is out, and downloads its installer when you press it (see [Updates](using-unimatrix.md#updates)). Google Play updates the Android App. On a Mac and on Linux, look at [the website](https://hypercoherence.com/unimatrix).
- **Re-pairing from older builds:** an App and machine exchange keys when they pair. An App paired before sealed messages were introduced must pair again.
