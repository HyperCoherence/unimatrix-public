# Development, Building from Source, and Testing

## Shared crates

| Shared crate | Path | Purpose |
| --- | --- | --- |
| Protocol | `crates/protocol` | Cryptographic signing, end-to-end sealing, SPAKE2 pairing, and shared message schemas. |
| Card store | `crates/cards` | Conversations, project boards, and state transitions as executed by the Bridge Service. |
| Client | `crates/client` | `unimatrix-client`, the UI-agnostic client core (machine links, pairing, rooms, files, alerts, secrets, presence, mDNS, and Task Hub registration) shared by the classic UniMatrix App and sibling clients such as Playful. |
| Speech | `crates/speech` | `unimatrix-speech`, local speech-to-text using Fluid Speech Pro powered by `parakeet.cpp` (submodule in `crates/speech/parakeet.cpp`). |
| Speech codec | `crates/speech-codec` | Shared Opus audio encoding/decoding helpers for voice transport. |
| Version | `crates/version` | Build version and commit metadata shared across all UniMatrix binaries. |
| Updates | `crates/updates` | `unimatrix-updates`, the look for a newer version in the App and the Bridge Service on Windows: the signed manifest, the four-hour check, and the checked download. `release-key.pub` holds the public key. While it is empty, and in a debug build, nothing is checked. |

> [!NOTE]
> `theme.css`, `dom.js`, and font files inside `app/ui/` and `bridge/desktop/ui/` are copied from `shared-ui/` at build time. Always edit the originals in `shared-ui/`.

## Building from source

**Prerequisites:** Rust toolchain, Git, CMake, and a C++ compiler (on Windows, Visual Studio Build Tools). On Windows, run the commands in Git Bash, which comes with Git. Linux also needs the libraries the windows are made with, on Ubuntu or Debian:

```bash
sudo apt install build-essential cmake pkg-config libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev libssl-dev
```

1. Clone the repository and fetch its submodules, `parakeet.cpp` and `neutts`:
   ```bash
   git clone https://github.com/HyperCoherence/unimatrix-public.git
   cd unimatrix-public
   git submodule update --init --recursive
   ```
2. On Windows only, get `clang-cl`, which `unimatrix-voice` is compiled with. The script downloads LLVM's portable compiler into `target/` the first time, installs nothing, and prints its path:
   ```bash
   export CLANG_CL="$(sh packaging/windows/llvm.sh)"
   ```
   To use another one, set `CLANG_CL` to its `clang-cl.exe`. Without `CLANG_CL`, the build takes the one in `target/`, then the one Visual Studio can install.

   On Windows, Visual Studio 2026 needs CMake 4.2 or newer. With an older CMake, and Visual Studio 2022 installed as well, this does it:
   ```bash
   export CMAKE_GENERATOR="Visual Studio 17 2022"
   ```
3. Build the Bridge Service, the desktop App, and the speech and voice programs:
   ```bash
   cargo build --release -p unimatrix-bridge -p unimatrix-app -p unimatrix-speech -p unimatrix-voice
   ```
   - On a Mac, the Bridge Service's build looks for the other two in `bridge/desktop/binaries/`, so build and copy them first:
     ```bash
     cargo build --release -p unimatrix-speech -p unimatrix-voice
     mkdir -p bridge/desktop/binaries
     cp target/release/unimatrix-speech bridge/desktop/binaries/unimatrix-speech-aarch64-apple-darwin
     cp target/release/unimatrix-voice bridge/desktop/binaries/unimatrix-voice-aarch64-apple-darwin
     cargo build --release -p unimatrix-bridge -p unimatrix-app
     ```
   - `unimatrix-speech` hears what you say. It builds `parakeet.cpp` via CMake for CPU execution (fast enough for releases). Pass `--features unimatrix-speech/gpu` to enable Vulkan GPU acceleration (requires the [Vulkan SDK](https://vulkan.lunarg.com/sdk/home)).
   - `unimatrix-voice` speaks with NeuTTS Mini 1. Phonon, the voice model a new Bridge Service starts with, runs in the Bridge Service itself.
   - On Windows, paths in the build get long. When it fails on one, set `CARGO_TARGET_DIR` to a short folder, such as `C:/t`, and look for the programs there.
4. Launch the binaries:
   - Start `target/release/unimatrix-bridge` (or `.exe` on Windows), open **Projects**, add a project folder, and select Claude Code, Codex, or Gemini. If the CLI is missing or not signed in, **Install** and **Sign in** are listed there before the first project, and in **Settings**.
   - Start `target/release/unimatrix-app` (or `.exe`), read the 8-character code on Home (e.g., `D4S1-DFR4`), and pair it in the Bridge Service under **People → Pair my App → Pair as owner**.
   - Pick models under **Settings** in the App. **Voice** is on from the start when `unimatrix-speech` is beside the Bridge Service: a new one downloads about 1 GB of local speech models at its first start. Switch it off in Bridge Service **Settings**. A copy with a data folder of its own (`UNIMATRIX_BRIDGE_DATA`) starts with it off, except `unimatrix-bridge-server`.

## Versions

Every UniMatrix program displays its version and source commit, such as `0.7.2 (6776c8a)`:

- The major/minor release (e.g., `0.5`) is set in `[workspace.package]` in `Cargo.toml`; the patch segment counts commits since that release was bumped, giving every build a monotonically increasing version. Run `sh packaging/version.sh` to print the version for the current checkout.
- The public repository has one commit for each release, so there is nothing to count. A file named `VERSION` at its top says the version there, and every build takes it from that file.
- **Where versions appear:**
  - **App → Settings:** shows App version, Task Hub version, and each paired Bridge Service's version (mismatched minor releases highlight in amber since components should update together).
  - **Bridge Service:** **Settings** shows Bridge and Task Hub versions; **People** shows each paired App's last reported version; tray tooltip shows Bridge version and reachability.
  - **Task Hub:** `GET /v1/version` (unauthenticated), `unimatrix-hub --version`, and the first startup log line.
- Machines report their version and OS on Task Hub check-in; Apps send their version inside sealed requests; direct-paired machines report both via `GET /v1/about`. Older builds report **Unknown**.
- For Docker builds without `.git`, pass version metadata explicitly:
  ```bash
  UNIMATRIX_VERSION=$(sh packaging/version.sh) UNIMATRIX_COMMIT=$(git rev-parse --short HEAD) docker compose up -d --build
  ```

## Building the packages

```bash
sh packaging/build-local.sh windows linux linux-desktop
```

- **Windows:** builds the installer with the Inno Setup version that `packaging/windows/inno-setup.sh` names, as for every release. The script downloads it the first time and keeps it in `target/`, apart from an installed one, so there is nothing to install. To use another one, set `ISCC` to its `ISCC.exe`. One older than 6.7.4 is refused, because agents started after an install or update could then not follow links in a project, and so is version 7, which has not been tried. The build also stops when the WebView2 setup that goes into the installer is not signed by Microsoft.
- **Linux:** `linux` builds `unimatrix-bridge-server` and `unimatrix-hub` in Docker using `packaging/linux/Dockerfile`, and `linux-desktop` builds the App and the Bridge Service with their windows using `packaging/linux/Dockerfile.desktop`.
- **Phones:** see [Building for Android and iPhone](building-phones.md).
- **Output:** artifacts and checksums land in `installers/<version>-<commit>/`. `BUILD.txt` there names the commit each part was built from, and says `unclean` when changes that were in no commit may have been built in.

### Mac disk images

On a Mac with Apple Silicon and the Tauri CLI (`cargo install tauri-cli@2.12.4 --locked`), build the speech and voice programs first, because the Bridge Service's disk image carries them:

```bash
cargo build --release --locked -p unimatrix-speech -p unimatrix-voice
mkdir -p bridge/desktop/binaries dist
cp target/release/unimatrix-speech bridge/desktop/binaries/unimatrix-speech-aarch64-apple-darwin
cp target/release/unimatrix-voice bridge/desktop/binaries/unimatrix-voice-aarch64-apple-darwin
export UNIMATRIX_VERSION=$(sh packaging/version.sh)
(cd app && cargo tauri build --bundles dmg --config "{\"version\":\"$UNIMATRIX_VERSION\"}")
cp target/release/bundle/dmg/*.dmg "dist/UniMatrix_${UNIMATRIX_VERSION}_aarch64.dmg"
(cd bridge/desktop && cargo tauri build --bundles dmg --config "{\"version\":\"$UNIMATRIX_VERSION\"}")
cp target/release/bundle/dmg/*.dmg "dist/UniMatrix-Bridge-Service_${UNIMATRIX_VERSION}_aarch64.dmg"
```

Each build empties the folder its disk image comes in, so the first is copied out before the second. The Apps are sealed without a certificate, so macOS stops one that was downloaded until it is allowed in **System Settings → Privacy & Security**.

### Third-party notices

`THIRD-PARTY-NOTICES.txt` holds the licenses of everything UniMatrix is built from, and goes into the packages. Make it again when dependencies changed, and commit it before the build:

```bash
py -3 packaging/notices.py
```

## Tests

### Automated workspace & UI tests

```bash
cargo test --workspace
```

- `bridge/server` tests headless server commands against a real engine, Task Hub pairing, and Linux control socket.
- `bridge/core/tests/end_to_end.rs` runs an in-process Task Hub and Bridge engine, exercising the full App signing and sealing path (`crates/client/src/link.rs` tests the client side).
- Headless UI verification (Node + Chrome, uses built-in demo and in-memory Bridge stand-in):
  ```bash
  node app/tests/ui-check.mjs
  ```

### Packaging tests

Python scripts in `packaging/` have their tests beside them, which reach no network. This runs all the tests in this source, from the repository's folder in a shell such as Git Bash (`python3` in place of `py -3` elsewhere than on Windows). A test that needs more than Python names it when it is missing.

```bash
for tests in packaging/*/test_*.py; do py -3 "$tests" || echo "FAILED: $tests"; done
```

### Live agent integration tests (opt-in)

These tests launch real Claude Code, Codex, or Gemini sessions and consume your usage allowance, so they are `#[ignore]` by default:

```bash
cargo test -p unimatrix-bridge-core -- --ignored live_claude
cargo test -p unimatrix-bridge-core -- --ignored live_gemini
cargo test -p unimatrix-bridge-core --test end_to_end -- --ignored
```

- The Director test `live_a_director_is_told_again_after_its_session_is_shortened` runs Claude Code in a throwaway folder and passes only on what the Bridge Service recorded: `cargo test -p unimatrix-bridge-core --lib -- --ignored live_a_director`. See [The Director](director.md#live-tests) for the others.
- Three tests move a Director to a real agent program and pass when it writes down, in its first turn there, what was agreed in the conversation, hands nothing out and changes no file. Five minutes each at most: `cargo test -p unimatrix-bridge-core --lib -- --ignored director_takes_over --test-threads=1`.
- Secret tests (`live_claude_secret`, `live_codex_secret`, `live_terminal_claude_secret`, `live_gemini_secret`, `live_terminal_gemini_secret`) use mock keys and a localhost mock API. Optional env vars: `UNIMATRIX_HOLD_SECS` (delay approval) and `UNIMATRIX_ANSWER=here` (approve from Bridge instead of App).
- Three tests ask a real agent what another agent program did the day before, and pass when it finds that in a made-up session without asking or changing anything: `cargo test -p unimatrix-bridge-core --lib -- --ignored --test-threads=1 live_claude_reads_what_codex_did live_codex_reads_what_claude_did live_gemini_reads_what_claude_did`.
- The usage test reads what is left of the plan of each agent program on this machine, through its own sign-in. It starts no turn and uses nothing of the plans, and prints percentages and reset times only: `cargo test -p unimatrix-bridge-core -- --ignored live_usage --nocapture`.

### Speech, Rooms, and mDNS tests

- **Speech transcription:** supply `UNIMATRIX_SPEECH_HELPER`, `UNIMATRIX_SPEECH_MODEL`, and a raw 16 kHz mono 16-bit PCM sample (`UNIMATRIX_SPEECH_SAMPLE`):
  ```bash
  cargo test -p unimatrix-bridge-core -- --ignored the_running_program_hears a_recording_packed_with_opus
  ```
  `UNIMATRIX_SPEECH_WORDS` is a word or phrase the sample has to come back with, "UniMatrix" unless you set it.
  Benchmark models or builds on WAV files with `crates/speech/examples/bench.rs`.
- **Recordings heard in pieces:** switched off (`IN_PIECES` in `crates/client/src/recording.rs`), and these four tests there decide before anyone switches it on: `real_pieces_read_as_the_whole_recording` has to pass first. They compare the pieces of a recording with one hearing of the whole, run the speech program themselves and need `UNIMATRIX_SPEECH_HELPER` (the `unimatrix-speech` of the same build, as an older one gives no times), `UNIMATRIX_SPEECH_MODEL`, and `UNIMATRIX_SPEECH_SAMPLES`, a folder of 16 kHz mono 16-bit WAV files, of which up to two minutes each are used. Run them one at a time, and only while nobody talks to an agent on the same computer:
  ```bash
  cargo test -p unimatrix-client -- --ignored --nocapture real_words_with_times_read_as_the_plain_text
  cargo test -p unimatrix-client -- --ignored --nocapture real_pieces_read_as_the_whole_recording
  cargo test -p unimatrix-client -- --ignored --nocapture real_best_cuts
  cargo test -p unimatrix-client -- --ignored --nocapture real_wait_after_the_stop
  ```
  The first says whether asking for times changes the text. The second fails on any word doubled or missing where pieces meet, and prints every other difference. The third compares other lengths, overlaps and pauses in at most ten minutes, and the last prints the wait after the stop, for the whole recording and with pieces.
- **Live multi-machine Rooms:** spawns an in-test Task Hub and three Bridge instances (`bridge/core/examples/room_machine.rs`) exercising direct LAN, Task Hub bridging, loop prevention, and offline recovery under `%TEMP%`:
  ```bash
  cargo build -p unimatrix-bridge-core --example room_machine
  UNIMATRIX_LIVE_MACHINE=<repo>/target/debug/examples/room_machine.exe cargo test -p unimatrix-client -- --ignored live_rooms --nocapture
  ```
- **Local network mDNS discovery:**
  ```bash
  cargo test -p unimatrix-client -- --ignored on_the_network
  cargo test -p unimatrix-bridge-core -- --ignored rooms_on_the_network
  ```
