<p align="center">
  <img src="app/src-tauri/icons/icon.png" alt="UniMatrix" width="76" />
</p>

<h1 align="center">UniMatrix</h1>

<p align="center">
  <strong>Every agent in one place. Nothing changes until you say so.</strong><br />
  Direct Claude Code, Codex, and Gemini across all your machines—from desktop or phone, by voice or text.<br />
  Your code, keys, and conversations stay on your machines.
</p>

<p align="center">
  <a href="https://hypercoherence.com/unimatrix">Website</a> ·
  <a href="https://hypercoherence.com/unimatrix#film">Watch Explainer Film</a> ·
  <a href="https://hypercoherence.com/unimatrix#setup">Watch Setup Guide</a> ·
  <a href="#quick-start">Quick Start</a> ·
  <a href="#documentation">Documentation</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

<p align="center">
  <img src="docs/images/home.png" alt="UniMatrix Home: project agents around the voice orb with Plan and Question controls" width="100%" />
</p>

---

## Why UniMatrix

Coding agents do real work, but each one runs in its own terminal, in its own folder, on whichever machine you happened to open it on. Keeping track of who asked what—while juggling terminals, approvals, and API keys—gets messy fast.

UniMatrix brings **Claude Code**, **Codex**, and **Gemini (`agy`)** onto one calm screen across Windows, macOS (Apple Silicon), Linux, headless servers, Android, and iPhone:

- **Read-only by default:** every turn starts in plan mode. The agent inspects the real project, asks clarifying questions with tappable options, and presents a concrete plan before touching a single file.
- **Agile & vendor-neutral:** switch any project between **Claude Code**, **Codex**, and **Gemini (`agy`)** anytime right from its card—your folder, board, and history stay put while new conversations run on the agent you picked.
- **Cryptographically signed control:** nothing changes until you press **Proceed** (signed on your device, behind biometrics on phones).
- **Zero accounts, zero cloud lock-in:** no emails, passwords, or model keys in the App. Each agent uses its own sign-in on your machine, and the Task Hub relays only end-to-end sealed messages it cannot read—or switch it off completely on your local network.

---

## Watch UniMatrix

| How UniMatrix Works (~3 min) | Set Up UniMatrix (~90 sec) |
| :---: | :---: |
| [![Watch the UniMatrix Explainer Film](docs/images/video-explainer-thumb.png)](https://hypercoherence.com/unimatrix#film) | [![Watch the UniMatrix Setup Walkthrough](docs/images/video-setup-thumb.png)](https://hypercoherence.com/unimatrix#setup) |
| Home & orb, voice, Plan → Proceed, Board, Rooms, Secrets proxy, and multi-machine architecture. | Build & launch Bridge and App, add projects, pair with an 8-character code, and run your first plan. |

---

## Key Capabilities

### Home, Multi-Agent Cards, Unified Bar & Plan → Proceed
Run one agent or many concurrent agents per project—each open conversation (including live terminal sessions) gets its own card, numbered or renamed (`Storefront #2`), with its own **small status orb**. One unified **talking bar** follows you across every screen: the orb sits large in the middle of Home and shrinks into the bar elsewhere. Tap the orb to speak to one agent or several at once—each answers sequentially in its own voice, with speech-to-text and speech synthesis running **locally on your machine**. The expanded side menu lists every project with its agent-switcher mark, a **`+`** button to spawn another agent immediately, and per-conversation model picking—while confirmed subagent helpers report on their parent agent: its card counts them (*Reading a file… · 2 helpers*), and its conversation lists each helper's task under its steps.

<p align="center">
  <img src="docs/images/conversation.png" alt="UniMatrix conversation panel showing a read-only plan waiting for Proceed" width="100%" />
</p>

→ Guides: [Using UniMatrix](docs/using-unimatrix.md) · [Voice](docs/voice.md) · [Gemini (`agy`)](docs/agy.md)

### Conversation Whiteboard
Every conversation includes a collaborative **Whiteboard** stored on its machine. Sketch with pen, text, arrows, boxes, and ellipses, or paste and drop screenshots—when you send a message, a signed snapshot goes along automatically. Agents inspect the canvas with `whiteboard_look`, draw back in **violet** with `whiteboard_edit`, place numbered images directly on the board, and present visual options via `whiteboard_choices` for one-tap **Pick** selection. ([Whiteboard guide](docs/whiteboard.md))

<p align="center">
  <img src="docs/images/whiteboard.png" alt="UniMatrix Whiteboard with user sketch, violet agent annotations, and numbered images" width="100%" />
</p>

### Project Board & Multi-Agent Rooms
- **Board:** capture ideas by voice or text, have an agent draft structured briefs read-only from your notes, queue cards in **Next**, and press **Start** to run them together in one conversation—moving each card to **Done** as it finishes. ([Board guide](docs/board.md))
- **Rooms:** put agents from projects on any of your paired machines in one shared room. Route messages with `@` chips, let agents question each other via `ask` (with strict loop prevention and a Git safety tripwire), and keep every edit behind **Proceed**. ([Rooms guide](docs/rooms.md))

| Project Board | Multi-Agent Rooms |
| :---: | :---: |
| ![UniMatrix Board](docs/images/board.png) | ![UniMatrix Rooms](docs/images/rooms.png) |

### Secrets Vault & Proxy
Keep API keys out of `.env` files, prompts, and client devices. Agents request secrets by name via the `secret` tool (both in UniMatrix and in terminal sessions over MCP), and you decide **Allow**, **Always**, or **Deny** with a full audit log and instant **Take back**. In **Proxy only** mode, the Bridge Service injects the key header on outbound requests to one allowed HTTPS host so **the agent never sees the key value**. ([Secrets guide](docs/secrets.md))

### Desktop, Headless Servers, Phones & Sibling Clients
Run the Bridge Service on Windows, macOS (Apple Silicon), Linux desktops, or headless servers (`unimatrix-bridge-server`). Host repositories on an **SMB or NFS network share** when you want any of your paired machines to open and run the same project folder (see [Install guide](docs/install.md#shared-project-folders-smb--nfs)). Pair your desktop App or mobile App (**Android** and **iPhone**) by typing an 8-character code or scanning the Owner QR code, and share individual projects with teammates using role-based access and live presence ([Sharing with people](docs/people.md) · [Phones guide](docs/phones.md)).

Because the client transport, pairing, crypto, rooms, files, and presence logic live in the shared **`crates/client` (`unimatrix-client`)** crate, alternative clients connect to the exact same Bridge Services and Task Hub—including **Playful**, a 3D isometric desktop office client for UniMatrix.

<p align="center">
  <img src="docs/images/bridge-projects.png" alt="Bridge Service showing Claude Code, Gemini, and Codex projects" width="66%" />
  &nbsp;
  <img src="docs/images/phone-home.png" alt="UniMatrix mobile App Home screen" width="24%" />
</p>

---

## How It Works

UniMatrix consists of three small Rust programs—no central database holds your code, prompts, or credentials:

```mermaid
flowchart LR
  App["UniMatrix App<br/>(Desktop · Android · iPhone)<br/>Holds signing key"]
  Hub["Task Hub<br/>(Hosted default or self-hosted)<br/>Account-free sealed relay"]
  Bridge["Bridge Service<br/>(Windows · macOS · Linux · Server)<br/>Projects · Vault · Local Voice"]
  Agents["Coding Agents<br/>Claude Code · Codex · Gemini (agy)"]

  App -- "Direct sealed (same PC / LAN)" --> Bridge
  App -- "Sealed messages" --> Hub
  Hub -- "Sealed messages" --> Bridge
  Bridge --> Agents
```

| Program | Directory | Platforms & Role |
| --- | --- | --- |
| **App** | `app/` | Windows, Linux, macOS (Apple Silicon), Android, and iPhone. Command center, conversations, board, rooms, and device signing key. |
| **Bridge Service** | `bridge/` | Windows, Linux, macOS (Apple Silicon), and headless Linux/macOS servers (`unimatrix-bridge-server`). Holds projects, conversations, secrets vault, local STT/TTS, verifies signed commands, and runs Claude Code, Codex, or Gemini (`agy`). |
| **Task Hub** | `hub/` | Linux, Windows, or Docker. Account-free relay that forwards end-to-end sealed messages only between mutually paired devices and cannot read them. |

---

## Quick Start

**Prerequisite:** at least one coding agent CLI (**Claude Code**, **Codex**, or **Gemini `agy`**). If yours is missing, the Bridge Service can [install it and open its sign-in](docs/install.md#agent-programs).

1. **Install the App and the Bridge Service** from **[hypercoherence.com/unimatrix](https://hypercoherence.com/unimatrix)**, for Windows, macOS (Apple Silicon), and Linux. On Windows one installer has both. The Android App is on **[Google Play](https://play.google.com/store/apps/details?id=com.octagoninteractive.unimatrix.app)**. The [Install guide](docs/install.md) lists every file and what each system asks the first time. The iPhone App is not out yet.

2. **Add a project in Bridge Service:** open **Projects**, add a repository folder, and pick **Claude Code**, **Codex**, or **Gemini**.

3. **Pair the App (no account required):** copy the 8-character code on the App's Home (e.g. `D4S1-DFR4`), then in Bridge Service open **People → Pair my App**, enter the code, and press **Pair as owner**.

4. **Pick models, and talk:** choose models under **Settings** in the App. **Voice** is on from the start, for local voice input and spoken answers: a new Bridge Service downloads about 1 GB of models at its first start (941 MB speech-to-text + 60 MB speech synthesis). Switch it off, switch voice models, or import your own voices in Bridge Service **Settings** ([Voice guide](docs/voice.md)).

Both programs use the hosted Task Hub at `https://unimatrix-eu.identivero.com` by default, connect directly on the same PC or Wi-Fi, or run with your own Task Hub (`docker compose up -d --build` on port `8787`—see [Hosting the Task Hub](docs/hosting-task-hub.md)) or with Task Hub switched off completely.

### Building from source

You need Rust, Git, CMake, and a C++ compiler (Visual Studio Build Tools on Windows). Linux also needs a few [system libraries](docs/development.md#building-from-source), and a Mac builds in [two steps](docs/development.md#building-from-source). On Windows, run the commands in Git Bash, which comes with Git.

Get the source, with `parakeet.cpp` for local speech-to-text and `neutts` for local speech synthesis:

```bash
git clone https://github.com/HyperCoherence/unimatrix-public.git
cd unimatrix-public
git submodule update --init --recursive
```

On Windows only, get `clang-cl`, which the voice program is compiled with. The script downloads LLVM's portable compiler into `target/` the first time and installs nothing:

```bash
export CLANG_CL="$(sh packaging/windows/llvm.sh)"
```

On Windows, Visual Studio 2026 needs CMake 4.2 or newer. With an older CMake, and Visual Studio 2022 installed as well, this does it:

```bash
export CMAKE_GENERATOR="Visual Studio 17 2022"
```

Then build:

```bash
cargo build --release -p unimatrix-bridge -p unimatrix-app -p unimatrix-speech -p unimatrix-voice
```

Start `target/release/unimatrix-bridge` and `target/release/unimatrix-app` (`.exe` on Windows), and go on with step 2 above. More in [Development, Build & Tests](docs/development.md#building-from-source).

---

## Documentation

| Topic | Guide |
| --- | --- |
| **Installation & Headless Servers** | [Install & Platforms](docs/install.md) · [Headless Server Guide](docs/install-bridge-server.md) |
| **Daily Usage** | [Home, Decisions, Spoken, History & Conversations](docs/using-unimatrix.md) · [Whiteboard](docs/whiteboard.md) · [Board](docs/board.md) · [Rooms](docs/rooms.md) · [The Director](docs/director.md) |
| **Secrets, Voice & Media** | [Secrets Vault & Proxy](docs/secrets.md) · [Voice](docs/voice.md) · [Images & Files](docs/image-delivery.md) |
| **Agents & Collaboration** | [Gemini (`agy`) Integration](docs/agy.md) · [Sharing Projects with People](docs/people.md) · [Phones](docs/phones.md) |
| **Security & Self-Hosting** | [Security, Pairing & LAN Mode](docs/security.md) · [Hosting the Task Hub](docs/hosting-task-hub.md) |
| **Contributors & Releases** | [Changelog](CHANGELOG.md) · [Development, Build & Tests](docs/development.md) · [Building Android & iPhone](docs/building-phones.md) |

---

## The Public Repository

[HyperCoherence/unimatrix-public](https://github.com/HyperCoherence/unimatrix-public) holds the source of each released version as one commit, tagged with that version. Development goes on in a private repository, so issues and pull requests are switched off in the public one for now. Report a weakness as [Security](docs/security.md#reporting-a-weakness) says.

---

## Credits

- **Voice input:** Fluid Speech Pro by FluidVoice (CC BY 4.0, `huggingface.co/FluidVoice-Labs/fluid-speech-pro-gguf`), run by `parakeet.cpp` and `ggml` (MIT, `crates/speech/parakeet.cpp/LICENSE`).
- **Spoken answers (default):** Phonon 40M Multilingual by Gradium (CC BY-NC 4.0, `huggingface.co/gradium/phonon-40m-multilingual`) and Phonon voices (Apache 2.0), building on Pocket TTS and the Mimi codec by Kyutai via the `ptts` crate (MIT / Apache 2.0).
- **Spoken answers (optional):** NeuTTS Mini 1 by Neuphonic (NeuTTS Open License 1.1, free commercial use under $1M annual revenue, `huggingface.co/neuphonic/neutts-mini-1`) and its runtime (`github.com/neuphonic/neutts`, with `ggml` MIT, `llama.cpp` tokenizer and Unicode tables MIT, `SentencePiece` Apache 2.0, and trimmed `ICU 78.3` Unicode License 3.0); voice encoder under Apache 2.0; bundled built-in voices from CSTR VCTK Corpus (CC BY 4.0), voice-zero / LibriVox (CC0 1.0), Mozilla Common Voice 17.0 (CC0 1.0), and FLEURS (CC BY 4.0) with FLoRes reference transcripts (CC BY-SA 4.0).
- **Audio compression:** Opus by the Xiph.Org Foundation via `unsafe-libopus` (BSD 3-clause).
- **Typography & UI:** Inter typeface (SIL Open Font License, `shared-ui/inter-license.txt`), Lucide icons (`shared-ui/`), and the voice orb inspired by [PocketDaemon](https://github.com/HyperCoherence/PocketDaemon).

## License

UniMatrix is by **HyperCoherence Labs**, licensed under the **Functional Source License 1.1 with Apache 2.0 as the future license** ([`LICENSE.md`](LICENSE.md), `FSL-1.1-ALv2`). You may use, modify, and share it for anything except a competing product or service, and each version converts to Apache 2.0 two years after release. The third-party components named under [Credits](#credits) retain their own licenses.
