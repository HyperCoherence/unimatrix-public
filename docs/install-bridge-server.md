# Installing the UniMatrix Bridge Service on a Linux server or a Mac

This guide is for an AI agent working on a Linux server or a Mac without a screen, installing the UniMatrix Bridge Service for the person it works for. On a Mac, start with **On a Mac** below. Do the steps in order. Each one gives the commands, what they should print, and when to stop and ask the person.

Each command block stands on its own, so it works in a tool that starts a new shell for every command.

## What you are installing

UniMatrix lets a person talk to their coding agents (Claude Code, Codex or Gemini, which is Antigravity's `agy`) from the UniMatrix App, on a phone or desktop. The **Bridge Service** is the part that runs on the machine where the work happens:
- It holds a list of **projects**, each a folder with its agent.
- It starts Claude Code, Codex or Gemini for each conversation, and passes messages between them and the App.
- It also shows the App the Claude Code, Codex and Gemini sessions started in a terminal in those folders.

It reaches the App through a **Task Hub**: the hosted one, `https://unimatrix-eu.identivero.com`, unless the person runs their own. Everything between them is sealed, and the Task Hub can't read it. An App can only send work after it has been **paired** with this machine, using a one-time code.

On a server it is the program `unimatrix-bridge-server`:
- `unimatrix-bridge-server run` is the service. On Linux systemd keeps it running as a user service; on a Mac launchd does, as a LaunchAgent, or as a LaunchDaemon run as root.
- Every other command asks the running service and prints its answer (see Commands at the end). Add `--json` to any of them for the raw answer.

## Ask the person before you start, or when the step says so

- **Which version** to install, if they want an earlier one. Otherwise take the newest release (step 2).
- **Whether they run their own Task Hub**, and its address if so (step 4).
- **Which user** should run it, if you are root (step 1).
- **The sudo password**, if `sudo` asks for one. Never guess it.
- **Whether Apps on the same network should reach this machine directly**, which is off until they ask for it (step 6).
- **Which folders become projects**, which agent each uses, and which access level (step 7).
- **The pairing code comes from them**: their App shows it (step 8).

## Never

- Run the service as root without the person agreeing.
- Give a project `full_access` unless the person asked for it.
- Delete the data folder: `~/.local/share/com.octagoninteractive.unimatrix.bridge` on Linux, `~/Library/Application Support/com.octagoninteractive.unimatrix.bridge` on a Mac. It is this machine's identity, and deleting it unpairs every App.
- Pick a model anywhere. The person does that in the App.
- Restart or stop the service while `status` shows agents running, unless the person agrees. Stopping it ends their work.

## On a Mac

`uname -s` prints `Darwin` on a Mac. Then do steps **M1 to M5** here instead of steps 1 to 5, and go on with step 6. Steps 6 and 11 have a Mac part too.

### M1. Check the Mac

```sh
uname -m; sw_vers -productVersion; whoami
command -v claude; command -v codex; command -v agy; true
```

| Check | Good | Otherwise |
|---|---|---|
| `uname -m` | `arm64` | Stop. The Mac builds are for Apple Silicon (M1 and later) only. Tell the person. |
| `sw_vers -productVersion` | 12 or later | Stop and tell the person the system is too old. |
| `whoami` | The user who owns the project folders and is signed in to Claude Code, Codex or Gemini | If it is `root`, ask the person whether the service should run as root. If so, M5 has a system service for it. |
| `command -v` | A path for at least one of `claude`, `codex` and `agy` | Neither found: ask the person which agent to install. Install it and sign in as this user before going on. |

**The service runs while this user is logged in to the Mac,** as a LaunchAgent. That's also where Claude Code keeps its sign-in: in the login keychain, which is only open in a logged-in session. An SSH session alone isn't enough. Ask the person whether the Mac stays logged in. On a Mac without a screen, that means automatic login, in System Settings, Users & Groups. If nobody stays logged in, the service can run as root instead, started at boot: see **Without a logged-in user** in M5.

On a Mac, Claude Code's sign-in is in the Keychain, so only a sign-in kept in a variable shows here. This prints names, never a value:

```sh
ls ~/.codex/auth.json 2>/dev/null; env | grep -oE '^(ANTHROPIC_API_KEY|CLAUDE_CODE_OAUTH_TOKEN|OPENAI_API_KEY|CODEX_API_KEY|GEMINI_API_KEY|AGY_ADC_AUTH)='; true
```

- **A variable is listed:** M4 hands it on to the service, once the person agrees.
- **Otherwise**, if you are that agent and run as this user, carry on: the first message in step 9 shows whether the service can use the sign-in. If not, ask the person whether the agent is signed in for this user.

### M2. Get the files

A Mac without a screen needs one file, the Bridge Service as a background service. Its key in the release is `macos-arm64-bridge-server-tar`, and its programs are unsigned for now. The App, and the Bridge Service with a window for a Mac someone sits at, are on `https://hypercoherence.com/unimatrix` and not needed here.

This reads what the newest release has, downloads the tarball into `~/unimatrix-install` and compares its SHA-256:

```sh
key=macos-arm64-bridge-server-tar
mkdir -p ~/unimatrix-install && cd ~/unimatrix-install && curl -fsSL -o latest.json https://unimatrix-cdn.hypercoherence.com/releases/latest.json && python3 -c '
import json, sys
release = json.loads(json.load(open("latest.json"))["signed"])
file = release["files"].get(sys.argv[1]) or sys.exit("This release has no " + sys.argv[1])
print(release["version"], file["url"], file["sha256"])
' "$key" > wanted.txt && read -r version url sha256 < wanted.txt && curl -fL -O "$url" && echo "$sha256  ${url##*/}" | shasum -a 256 -c - && echo "Version $version"
```

It must end with `unimatrix-bridge-server-<version>-macos-arm64.tar.gz: OK` and `Version <version>`, which is the `<version>` in M3. Install nothing before that. If it ends otherwise, the table in step 2 says what to do.

**If `python3` is missing or fails,** as it does on a Mac without Apple's developer tools, there is no need to install them. The first command prints the tarball's `url` and `sha256`. Put them in the second, with the last part of the `url` as the file name:

```sh
tr -d '\\' < ~/unimatrix-install/latest.json | grep -o '"macos-arm64-bridge-server-tar":{[^}]*}'
```

```sh
cd ~/unimatrix-install && curl -fL -O '<url>' && echo '<sha256>  <file name>' | shasum -a 256 -c -
```

### M3. Install

```sh
cd ~/unimatrix-install && tar -xzf unimatrix-bridge-server-<version>-macos-arm64.tar.gz && cd unimatrix-bridge-server-<version>-macos-arm64 && xattr -dr com.apple.quarantine . 2>/dev/null; sudo mkdir -p /usr/local/bin && sudo install -m 755 unimatrix-bridge-server unimatrix-speech unimatrix-voice /usr/local/bin/
```

```sh
unimatrix-bridge-server --version
```

- `--version` prints `unimatrix-bridge-server <version> (<commit>)`.
- **Without sudo**, install into `~/bin` instead: `mkdir -p ~/bin && install -m 755 unimatrix-bridge-server unimatrix-speech unimatrix-voice ~/bin/`. Then call it as `~/bin/unimatrix-bridge-server` wherever this guide says `unimatrix-bridge-server`.
- **If macOS says it cannot be opened** or its developer cannot be verified, the files are still marked as downloaded. Remove the mark: `xattr -dr com.apple.quarantine /usr/local/bin/unimatrix-bridge-server /usr/local/bin/unimatrix-speech /usr/local/bin/unimatrix-voice`.
- The three programs must sit in the same folder, because the service looks for the other two beside itself: `unimatrix-speech` hears recordings, and `unimatrix-voice` speaks with NeuTTS Mini 1.
- **If `/Applications/UniMatrix Bridge Service.app` exists,** the Bridge Service with a window is installed. Both use the same data folder and are the same machine, so stop and ask the person whether to replace it. If they say yes, quit it from its menu-bar icon first.

### M4. Settings for the service

The service takes its settings from the shell that installs it in M5:
- **`PATH`**, so it finds `claude`, `codex` and `agy` as that shell does;
- **`UNIMATRIX_HUB`**, the person's own Task Hub, if they run one;
- **a sign-in variable**, if step M1 found one and the person agreed.

So run M5 from a shell where `command -v claude` works, with any of these set in the same command. The service's file is readable by this user only.

### M5. Start it

```sh
unimatrix-bridge-server service install
```

With the person's own Task Hub: `UNIMATRIX_HUB=https://hub.example.com unimatrix-bridge-server service install`.

It prints `Installed … as a LaunchAgent, keeping PATH …`, then `It is running.` once the service answers. Then:

```sh
unimatrix-bridge-server status
```

`status` prints what step 5 shows. Its **Local network** says `Off`, as on any new server.

| Problem | What to do |
|---|---|
| `launchd did not start it … Is this user logged in?` | The user has no session on the Mac itself. Ask the person to log in on it, or to switch on automatic login, then run M5 again. |
| `It did not answer within 20 seconds` | Read its log: `tail -n 50 ~/Library/Logs/UniMatrix/bridge-server.log`, or with `--system` `sudo tail -n 50 /Library/Logs/UniMatrix/bridge-server.log`. |
| `Not found on this service's PATH` for the agent the person uses | Run M5 again from a shell where `command -v claude` works. It replaces the service. |
| `unimatrix-bridge-server service status` | Shows whether launchd runs it, its process, and its last exit. |

#### Without a logged-in user: a system service, as root

Only if the person wants the service to run as root, such as for an agent that looks after the Mac itself. It starts at boot, with nobody logged in:

```sh
sudo -H env "PATH=$PATH" unimatrix-bridge-server service install --system
```

- It writes `/Library/LaunchDaemons/com.octagoninteractive.unimatrix.bridge-server.plist`, readable by root only, and prints `Installed … as a LaunchDaemon, started at boot as root`.
- **If it warns that someone other than root can write to a path,** the service still starts, but whoever can write there can change what runs as root. Install both programs in `/usr/local/bin` as in M3, see that only root can write to the path it names, and run the command again.
- **Every other command then needs `sudo -H`**, such as `sudo -H unimatrix-bridge-server status`. macOS `sudo` keeps the caller's `HOME` without `-H`, and the command would look for the wrong data folder.
- Root's data is in `/var/root/Library/Application Support/com.octagoninteractive.unimatrix.bridge/` and its log in `/Library/Logs/UniMatrix/bridge-server.log`, readable by root only.
- **Root has no login keychain,** so Claude Code needs root's own sign-in in a variable, such as `CLAUDE_CODE_OAUTH_TOKEN` from `claude setup-token`. Put it in the same command: `sudo -H env "PATH=$PATH" CLAUDE_CODE_OAUTH_TOKEN=… unimatrix-bridge-server service install --system`.
- **Full access works as root.** The service never starts Claude Code with `--dangerously-skip-permissions`, which Claude Code refuses as root: Full access is the service allowing each step itself. `IS_SANDBOX` is not needed for it.
- `service status --system` and `service uninstall --system` go with it, both with `sudo -H`.

Then go on with **step 6**.

---

## 1. Check the machine

First `uname -s`. It prints `Linux` here, so carry on with these steps. If it prints `Darwin`, this is a Mac: do steps M1 to M5 in **On a Mac** above instead of steps 1 to 5.

```sh
uname -m; ldd --version | head -n 1; whoami
systemctl --user status --no-pager | head -n 3
command -v claude; command -v codex; command -v agy; true
```

| Check | Good | Otherwise |
|---|---|---|
| `uname -m` | `x86_64` | Stop. Releases are built for x86_64 only. Tell the person. |
| `ldd --version` | glibc **2.35** or newer (Ubuntu 22.04, Debian 12 and later) | Stop and tell the person the system is too old. |
| `whoami` | The user who owns the project folders and is signed in to Claude Code, Codex or Gemini | If it is `root`, stop and ask: carry on as root, or create a user and sign in to the agent as that user? |
| `systemctl --user status` | A line `State: running` | `Failed to connect to bus`: there is no user manager in this shell. Log in over SSH as that user rather than with `su`, or ask the person. |
| `command -v` | A path for at least one of `claude`, `codex` and `agy` | Neither found: ask the person which agent to install. Install it and sign in as this user before going on. |

The agent must be signed in as **this** user, because the service starts it with this user's sign-in. Find out how. This prints only names, never a value:

```sh
ls ~/.claude/.credentials.json ~/.codex/auth.json 2>/dev/null; env | grep -oE '^(ANTHROPIC_API_KEY|CLAUDE_CODE_OAUTH_TOKEN|OPENAI_API_KEY|CODEX_API_KEY|GEMINI_API_KEY|AGY_ADC_AUTH)='; true
```

- **A file is listed** (`~/.claude/.credentials.json` for Claude Code, `~/.codex/auth.json` for Codex): the service uses it as it is. Gemini keeps its Google sign-in in the system's keyring or its own files, which this check doesn't look for; with `GEMINI_API_KEY` it also needs `"modelProvider": "gemini"` in `~/.gemini/antigravity-cli/settings.json`.
- **Only a variable is listed**: the sign-in comes from your shell, and the service won't have it. Step 4 hands it on, once the person agrees.
- **Neither, and you are that agent, running as this user:** the sign-in is somewhere this check doesn't look, such as the agent's own settings. Carry on. The first message in step 9 shows whether the service can use it.
- **Neither, otherwise:** ask the person whether the agent is signed in for this user. If they say it is, carry on, and the first message in step 9 shows whether the service can use it. If it isn't, they sign in before you go on, for example with `claude` or `claude setup-token` for Claude Code, or by running `agy` once for Gemini.

## 2. Get the files

`https://unimatrix-cdn.hypercoherence.com/releases/latest.json` describes the newest release. It has the address and the SHA-256 of every file, each under a key. This machine needs one of them:

| Key | For |
|---|---|
| `linux-x64-bridge-server-deb` | Debian and Ubuntu |
| `linux-x64-bridge-server-tar` | Other distributions |

This downloads the file into `~/unimatrix-install` and compares its SHA-256. For the tarball, put its key in the first line:

```sh
key=linux-x64-bridge-server-deb
mkdir -p ~/unimatrix-install && cd ~/unimatrix-install && curl -fsSL -o latest.json https://unimatrix-cdn.hypercoherence.com/releases/latest.json && python3 -c '
import json, sys
release = json.loads(json.load(open("latest.json"))["signed"])
file = release["files"].get(sys.argv[1]) or sys.exit("This release has no " + sys.argv[1])
print(release["version"], file["url"], file["sha256"])
' "$key" > wanted.txt && read -r version url sha256 < wanted.txt && curl -fL -O "$url" && echo "$sha256  ${url##*/}" | sha256sum -c - && echo "Version $version"
```

It must end with `<file name>: OK` and `Version <version>`, which is the `<version>` in step 3. Install nothing before that.

| It ends with | What to do |
|---|---|
| `curl: (22) … 404` and nothing else | Nothing has been released yet. Stop and tell the person. |
| `FAILED` | The file is damaged or not the released one. Delete it and run the block once more. If it fails again, stop and tell the person. |
| `This release has no …` | Check the key in the first line. If it is right, stop and tell the person. |
| An error from `python3`, or that it is not found | Read the file by eye, as below. |

**Without `python3`:** the first command prints the `url` and the `sha256` for a key. Put them in the second, with the last part of the `url` as the file name. It must say `OK`.

```sh
tr -d '\\' < ~/unimatrix-install/latest.json | grep -o '"linux-x64-bridge-server-deb":{[^}]*}'
```

```sh
cd ~/unimatrix-install && curl -fL -O '<url>' && echo '<sha256>  <file name>' | sha256sum -c -
```

If the first command prints nothing, open `latest.json` itself. The text in `signed` is JSON of its own, with its quotes written as `\"`: `version` is near its start, and `files` has a `url`, a `size` and a `sha256` for each key.

**For an earlier version,** which the person names with its commit, put `releases/<version>-<commit>/manifest.json` in the address in place of `releases/latest.json`. A 404 then means that there is no such release.

## 3. Install

**Debian or Ubuntu:**

```sh
cd ~/unimatrix-install && sudo apt-get update && sudo apt-get install -y ./unimatrix-bridge-server_<version>-1_amd64.deb
```

```sh
unimatrix-bridge-server --version
```

`--version` prints `unimatrix-bridge-server <version> (<commit>)`.

If apt says the package conflicts with `unimatrix-bridge`, the Bridge Service with a window is installed. Both are the same machine, so stop and ask the person whether to replace it. Answering yes keeps its projects and pairings, since they live in the same data folder.

**Other distributions,** from the tarball:

```sh
cd ~/unimatrix-install && tar -xzf unimatrix-bridge-server-<version>-linux-x86_64.tar.gz && cd unimatrix-bridge-server-<version>-linux-x86_64 && sudo install -m 755 unimatrix-bridge-server unimatrix-speech unimatrix-voice /usr/bin/ && sudo install -m 644 unimatrix-bridge-server.service /usr/lib/systemd/user/
```

The three programs must sit in the same folder, because the service looks for the other two beside itself: `unimatrix-speech` hears recordings, and `unimatrix-voice` speaks with NeuTTS Mini 1.

## 4. Settings for the service

A user service doesn't get the PATH your shell has. It also looks in `~/.local/bin`, and on a Mac in Homebrew's folders, so a PATH of its own is needed only for a program elsewhere, such as `codex` in an npm or nvm folder. For one of those, give it yours, from a shell where `command -v codex` works:

```sh
mkdir -p ~/.config/unimatrix-bridge-server && (umask 077; printf 'PATH=%s\n' "$PATH" > ~/.config/unimatrix-bridge-server/env)
```

**If step 1 found the sign-in only in a variable,** ask the person whether the service may keep a copy in this file. The file is readable by this user only. With their yes, copy it across without printing it, here for `CLAUDE_CODE_OAUTH_TOKEN`:

```sh
printf 'CLAUDE_CODE_OAUTH_TOKEN=%s\n' "$CLAUDE_CODE_OAUTH_TOKEN" >> ~/.config/unimatrix-bridge-server/env
```

**If the person runs their own Task Hub,** add its address too, before the first start, so the service never calls the hosted one. An `http://` address is fine for a Task Hub on this machine or the local network.

```sh
printf 'UNIMATRIX_HUB=%s\n' 'https://hub.example.com' >> ~/.config/unimatrix-bridge-server/env
```

To check it without printing a value:

```sh
cut -d= -f1 ~/.config/unimatrix-bridge-server/env; ls -l ~/.config/unimatrix-bridge-server/env
```

It lists `PATH` and the names you added, and the file is `-rw-------`.

`UNIMATRIX_HUB` only counts while no Task Hub is set. To change it later, use `unimatrix-bridge-server hub <address>`.

## 5. Start it

```sh
systemctl --user daemon-reload && systemctl --user enable --now unimatrix-bridge-server && sudo loginctl enable-linger "$USER"
```

Linger keeps the service running when nobody is logged in, and starts it when the machine boots. `loginctl show-user "$USER" -p Linger` prints `Linger=yes` once it is on.

```sh
unimatrix-bridge-server status
```

`status` should print something like:

```
UniMatrix Bridge Service <version> (<commit>)
Machine         build-box (5f0c2a8e-…)
Task Hub        Online, https://unimatrix-eu.identivero.com
Local network   Off
Voice           Downloading the voice models, 3% (Phonon 40M, 4-bit)
Claude Code     /home/dev/.local/bin/claude
Codex           Not found on this service's PATH
Gemini          Not found on this service's PATH
Projects        0
Agents running  0
Apps paired     0
```

- **Machine** is this computer's name, which is how the App names it.
- **Task Hub** says `Waiting` until the first check-in, which takes a few seconds. If it says `Not reached` straight after the start, run `status` again 10 seconds later before treating it as a fault.
- **Voice** is on from the start and downloads about 1 GB. On a machine with less than 4 GB of memory, or if the person doesn't want it, do step 10 now.
- **Claude Code**, **Codex** and **Gemini** are where the service itself finds them. It may differ from your shell.

| Problem | What to do |
|---|---|
| `The Bridge Service is not running` | `systemctl --user status unimatrix-bridge-server --no-pager` and `journalctl --user -u unimatrix-bridge-server -n 50 --no-pager` say why. |
| `Not found on this service's PATH` for the agent the person uses | From a shell where `command -v claude` works, replace only the PATH line, keeping the others: `sed -i '/^PATH=/d' ~/.config/unimatrix-bridge-server/env && printf 'PATH=%s\n' "$PATH" >> ~/.config/unimatrix-bridge-server/env`, then `systemctl --user restart unimatrix-bridge-server`. |
| `Task Hub` says `Not reached, <address>: …` and stays so | Check this machine reaches that address: `curl -fsS <address>/v1/version` should print `{"version":…}`. If it is the wrong address, `unimatrix-bridge-server hub <address>`. |
| `a Bridge Service already runs on …` in the journal | Another copy uses the same data folder. Find it with `pgrep -a unimatrix-bridge`, and ask the person before stopping it. |

## 6. Network

Apps reach this machine through the Task Hub. A new server starts with **Local network** off: it listens on this computer only and doesn't announce itself, because on a cloud or public server the network is nobody's own.

On a server in the person's own home or office, Apps on the same network can reach it directly, which is quicker and keeps working when the internet is down. Only if the person wants that:

```sh
unimatrix-bridge-server local-network on
```

`local-network off` closes it again.

To check it is off on Linux, run `ss -ltnp | grep unimatrix`. It lists two ports, one for Apps on this computer and one for agents asking for secrets. In the fourth column, Local Address, each must start with `127.0.0.1`. The fifth column, Peer Address, always reads `0.0.0.0:*` for a listening port and tells you nothing here.

On a Mac, check with `lsof -nP -iTCP -sTCP:LISTEN | grep unimatrix` instead: each address it lists must start with `127.0.0.1`.

## 7. Projects

Ask the person:
1. **Which folders** should be projects. Each must already exist. Clone a repository first if needed.
2. **Which agent** works in each: `claude` (Claude Code, the default), `codex` or `agy` (Gemini).
3. **Which access level** each project gets:
   - `edit_folder` (default): the agent may change files in its folder. It asks in the App before running anything outside that.
   - `full_access`: the agent runs what it needs without asking. Only when the person says so.

Either way, every turn starts read-only. The agent shows its plan in the App, and the person presses **Proceed** before it changes anything.

If a folder brings [commands that an agent program runs by itself as it starts](security.md#a-projects-own-start-up-commands), the App asks the person to **Trust** them or **Leave off** at the first conversation there. No command here answers that.

```sh
unimatrix-bridge-server project add /home/dev/storefront --name Storefront --agent claude --access edit_folder
```

```sh
unimatrix-bridge-server projects
```

```
NAME        AGENT   ACCESS       FOLDER
Storefront  claude  edit_folder  /home/dev/storefront
```

To change one later: `project change <name> --name … --agent … --access …`. To take one off: `project remove <name>`.

## 8. Pair the person's App

The App shows a code of two groups of four, such as `D4S1-DFR4`: on its first screen, and in **Settings** above the machines. Ask the person for it, then:

```sh
unimatrix-bridge-server pair D4S1-DFR4
```

It waits until the App has paired, up to five minutes, and prints the outcome. The code works once, for five minutes, and the App shows a new one when it is used or runs out, so ask for the one on screen now. If your tool cuts commands off sooner, run it in the background, or run `unimatrix-bridge-server apps` every half minute until the App is listed.

| `pair <code>` prints | Meaning |
|---|---|
| `Paired with <device>.` | Done. |
| `That code didn't work…` | It was mistyped or used. Ask for the code the App shows now and run `pair` with it. |
| `No App showed that code…` | Check it with the person. The App and this machine must use the same Task Hub, or be on the same network with Local network on. |

A phone can scan a QR code instead: `unimatrix-bridge-server pair`, with no code, prints one in the terminal, which the App scans under **Settings** with **Scan QR code**. Then `pair --wait` waits for it, up to 10 minutes.

`apps` then lists the App:

```
ID        DEVICE   VERSION
bd2a56f4  Pixel 9
```

VERSION stays empty until the App's first message to this machine.

## 9. Check

On this machine, `status` shows `Apps paired     1` and `apps` lists the App. That is all the server can see.

The Apps show this machine by its computer name, the `Machine` line of `status`. If the person wants another, `unimatrix-bridge-server name "Build box"` gives it one, and `name --reset` goes back to the computer's name. The App shows the new name at its next refresh.

The rest only shows in the App, so ask the person:
- **Settings** lists this machine, by the name `status` gives, as **Online**.
- **Home** shows its projects.
- **History**, under Conversations, lists Claude Code, Codex or Gemini sessions started in a terminal in those folders over the last 30 days.

Last, ask the person to start a conversation with one of the projects in the App and send one message. While the agent works, `status` shows `Agents running  1`, and the App shows its reply. If nothing comes back, `journalctl --user -u unimatrix-bridge-server -n 50 --no-pager` says why. Often the agent isn't signed in for the service (steps 1 and 4).

## 10. Voice

The person can talk to the agents instead of typing, and hear them answer. Voice is on from the start, and recordings are turned into text on this machine.

At its first start the service downloads a 941 MB speech model and Phonon (60 MB), which says agents' lines for the Apps, into the data folder. It keeps both loaded: about 1 GB of memory, up to 2 GB while a short recording is turned into text, and up to about 5 GB for one of several minutes. `status` shows the download's progress, then `On (Phonon 40M, 4-bit)`.

On a machine with less than 4 GB of memory, or if the person doesn't want Voice, switch it off:

```sh
unimatrix-bridge-server voice off
```

This stops the download and deletes the models, and Voice stays off after a restart. `voice on` switches it on again. A machine that ran an earlier version keeps Voice as it was.

## 11. Update, unpair, stop, remove

**Update** to a newer release:
1. Get and check the newest file as in step 2. If its `Version` is the one `unimatrix-bridge-server --version` prints, this machine is up to date.
2. Check that `status` shows `Agents running  0`, or ask the person first.
3. Install and restart:
   ```sh
   cd ~/unimatrix-install && sudo apt-get install -y ./unimatrix-bridge-server_<new version>-1_amd64.deb && systemctl --user restart unimatrix-bridge-server
   ```
   With the tarball, install it as in step 3 instead, then run `systemctl --user daemon-reload && systemctl --user restart unimatrix-bridge-server`.
4. Run `unimatrix-bridge-server status`. Projects and pairings stay.

**Unpair an App** when the person asks: `unimatrix-bridge-server app remove <device name or the start of its ID>`.

**Stop:** `systemctl --user stop unimatrix-bridge-server`. Running agents stop with it.

**Remove:**
```sh
systemctl --user disable --now unimatrix-bridge-server && sudo apt-get remove -y unimatrix-bridge-server
```
The data folder stays, so installing again brings back the same machine. Delete it only when the person asks.

**On a Mac:**
- **Update:** get and check the newest file as in M2. Check that `status` shows `Agents running  0`, or ask the person first. Install the new files as in M3, then restart the service so it runs them: `launchctl kickstart -k gui/$(id -u)/com.octagoninteractive.unimatrix.bridge-server`, or for a system service `sudo launchctl kickstart -k system/com.octagoninteractive.unimatrix.bridge-server`. Running `service install` again does the same and also takes this shell's settings.
- **Stop or remove:** `unimatrix-bridge-server service uninstall` stops it and keeps it from starting at login; a system service takes `sudo -H … service uninstall --system`. To remove the programs too: `sudo rm /usr/local/bin/unimatrix-bridge-server /usr/local/bin/unimatrix-speech /usr/local/bin/unimatrix-voice`.

On a Mac too, the data folder stays when the service is stopped or removed.

## Commands

| Command | Does |
|---|---|
| `status` | This machine, its Task Hub, the agents the service finds, projects, running agents, paired Apps |
| `projects` | The projects |
| `project add <folder> [--name <name>] [--agent claude\|codex\|agy] [--access edit_folder\|full_access]` | Adds a project |
| `project change <name> [--name …] [--agent …] [--access …]` | Changes one |
| `project remove <name>` | Takes one off. Its folder stays. |
| `pair` | Prints a pairing code for an App |
| `pair --wait` | Waits until that code is used or runs out |
| `apps` | The paired Apps |
| `app remove <app>` | Unpairs an App |
| `hub <address>` | Uses another Task Hub |
| `hub off`, `hub on` | Stops or starts using a Task Hub. Off, only Apps on the same network reach this machine. |
| `local-network on\|off` | Whether Apps on the same network may reach it directly |
| `voice on\|off` | Voice: hears voice messages and says agents' lines. On from the start; `off` deletes its models. |
| `agent claude\|codex\|agy on\|off` | Whether the Apps may switch this machine's projects to that agent. Every agent the service finds is on until switched off; one a project uses stays on. |
| `agents-at-once <number>\|any` | How many agents may work in one project's folder at once, a session opened in a terminal counted too. `any`, the default, sets no limit, as with agents in terminals side by side. A lower number holds back only what starts next. |
| `cards-at-once <1..20>\|default` | How many of the cards a Director hands out are worked on side by side, 4 by default. It counts nothing else, unlike `agents-at-once`. A higher number starts waiting cards right away, and a lower one holds back only what starts next. |
| `lookups-at-once <1..20>\|default` | How many agents a Director may have looking something up at once, 5 by default |
| `longest-brief <20000..200000>\|default` | How many characters a card's brief may have, 100000 by default. A longer one is refused. Briefs already on the board stay as they are. |
| `name <name>`, `name --reset` | What the Apps call this machine, or its computer's name again |
| `service install\|uninstall\|status [--system]` | On a Mac: runs it as a LaunchAgent at login, stops and removes that, or shows what launchd says. `--system` does the same for a LaunchDaemon run as root at boot. Linux uses systemd. |
| `--version`, `help` | |

Every command except `run`, `service`, `--version` and `help` needs the service running. `hub`, `local-network`, `voice`, `agent`, `agents-at-once`, `cards-at-once`, `lookups-at-once`, `longest-brief` and `name` print `status` afterwards; the others print one line or a table.

## Where things are

| What | Where |
|---|---|
| The programs | `/usr/bin/unimatrix-bridge-server`, `/usr/bin/unimatrix-speech`, `/usr/bin/unimatrix-voice` |
| The service | `/usr/lib/systemd/user/unimatrix-bridge-server.service` |
| Settings for the service: `PATH`, `UNIMATRIX_HUB`, a sign-in | `~/.config/unimatrix-bridge-server/env` |
| Data: projects, pairings, conversations, keys | `~/.local/share/com.octagoninteractive.unimatrix.bridge/`, readable by this user only |
| The control socket the commands use | `control.sock` in the data folder |
| Log | `journalctl --user -u unimatrix-bridge-server` |
| On a Mac: the programs | `/usr/local/bin/unimatrix-bridge-server`, `/usr/local/bin/unimatrix-speech`, `/usr/local/bin/unimatrix-voice`, or `~/bin` |
| On a Mac: the service | `~/Library/LaunchAgents/com.octagoninteractive.unimatrix.bridge-server.plist`, written by `service install`, or `/Library/LaunchDaemons/…` with `--system` |
| On a Mac: the data | `~/Library/Application Support/com.octagoninteractive.unimatrix.bridge/` |
| On a Mac: the log | `~/Library/Logs/UniMatrix/bridge-server.log`, or `/Library/Logs/UniMatrix/bridge-server.log` with `--system` |
| This guide | In the tarball, and in the package at `/usr/share/doc/unimatrix-bridge-server/install-bridge-server.md`. Minimal images often leave `/usr/share/doc` out. |

## Not on a server yet

- **Secrets** (API keys an agent asks for) are kept by a Bridge Service with a window. This server can't hold any yet.
- **Requests** are answered in the App, under **Decisions**, never on this machine: an agent here must not be able to allow its own request.
