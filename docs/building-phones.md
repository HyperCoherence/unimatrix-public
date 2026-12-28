# Building for Android and iPhone

## Push alerts (Firebase Cloud Messaging for Android)

Android phones are woken via Firebase Cloud Messaging (free tier). To enable push alerts in your own builds and Task Hub:

1. Create a project at [console.firebase.google.com](https://console.firebase.google.com) (Analytics can remain off).
2. Add an Android app with package name `com.octagoninteractive.unimatrix.app` and download `google-services.json` into `app/src-tauri/gen/android/app/`. (This file is gitignored; without it, the App still builds and works normally except for background wake alerts.)
3. Under **Project settings → Service accounts**, click **Generate new private key**. Keep that JSON file secret on your Task Hub host and set `HUB_FCM_CREDENTIALS` to its path (the Task Hub logs `phones are woken through Firebase`). In Docker, mount it read-only via `docker-compose.override.yml` readable by container uid `10001`.

## Android, built on Windows

Install Android Studio with its SDK, platform 37 and NDK 28.2.13676358, then the Tauri CLI and Rust's Android targets:

```bash
cargo install tauri-cli --version "^2" --locked
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
```

### The bundle for Google Play

```bash
sh packaging/build-local.sh android
```

In Git Bash, this builds the last commit in a clean worktree and leaves the signed `UniMatrix-<version>.aab` in `installers/<version>-<commit>/`. It finds the tools by itself, prints each with its version, and stops with the reason when one is missing. It installs nothing. Besides the tools above it needs Python 3 and two git-ignored files, from this checkout or, in a worktree, from the main one:

- `.secrets/android/` with your release key and its `keystore.properties`, which has `storeFile`, the key's file in that folder, `storePassword`, `keyAlias` and `keyPassword` as `name=value` lines. Java's `keytool -genkeypair` makes a key. Back it up: phones take an update only when it is signed with the same key. The copy in the worktree is removed when the build ends, however it ends.
- `app/src-tauri/gen/android/app/google-services.json` (see above).

`packaging/android/check_aab.py` then checks the bundle, and one that fails is not copied: the App's library for exactly the three kinds of phone, 16 KB pages in every 64-bit library, the version name and code, the Firebase project, and a signature. Last, the script prints whom the bundle is signed by and the certificate's SHA-256, to compare with the release key's.

`JAVA_HOME`, `ANDROID_HOME` and `NDK_HOME` name other tools, and `ANDROID_TARGET` another folder for the compiled crates, which are otherwise kept in the main checkout's `target/`.

### An APK to try things

Set `JAVA_HOME` to Android Studio's `jbr` folder and `NDK_HOME` to an NDK inside the SDK, then inside `app/`:

```bash
cargo tauri android build --apk                          # release APK for phones
cargo tauri android build --debug --target x86_64 --apk  # debug APK for emulator
adb install -r src-tauri/gen/android/app/build/outputs/apk/universal/debug/app-universal-debug.apk
```

Release builds are signed automatically when `.secrets/android` holds the release key (see above), producing `app-universal-release.apk`; without it, the APK is unsigned. Debug builds can be inspected in Chrome at `chrome://inspect`.

## iPhone, built on a Mac

Requires a Mac with Xcode, the Tauri CLI, XcodeGen (`brew install xcodegen`), and the Rust targets `aarch64-apple-ios` and `aarch64-apple-ios-sim`. Inside `app/`:

```bash
mkdir -p src-tauri/gen/apple/assets   # Xcode bundles this folder, and git can't keep it while it is empty
cargo tauri ios dev                   # run it in the simulator or on a connected iPhone
cargo tauri ios build --export-method debugging   # a signed .ipa for your own iPhones
```

- **Your own team:** an iPhone runs only what an Apple developer team has signed, and the bundle ID in the project belongs to the published App. For a real iPhone, name your team and a bundle ID of your own with either command: `--config '{"identifier":"com.example.unimatrix","bundle":{"iOS":{"developmentTeam":"<team ID>"}}}'`. The simulator needs neither.
- The team and the minimum iOS live in `src-tauri/tauri.ios.conf.json`, and the camera, microphone and Face ID prompts in `src-tauri/Info.ios.plist`, which also declares exempt encryption (`ITSAppUsesNonExemptEncryption`).
- The simulator lacks a camera, so pair with the 8-character code. Its debug WebViews can be inspected with `ios_webkit_debug_proxy`.

### iPhone push alerts (roadmap)

Push alerts on iPhone are not built yet; the iPhone App runs without them. Implementing them requires the Push Notifications capability and an APNs key in Apple Developer, a small Swift plugin (analogous to `PushPlugin.kt`) returning the device token, and a Notification Service Extension that unseals alerts using the Keychain-shared sealing key. The Task Hub already supports `apns` tokens (`hub/src/push.rs`).

### Regenerating phone icons

Source artwork lives in `src-tauri/icons/phone/`:

```bash
cargo tauri icon src-tauri/icons/phone/icon.json -o <empty folder>
```

Copy its `android` output into `src-tauri/gen/android/app/src/main/res` and its `ios` output over `src-tauri/icons/ios` and `src-tauri/gen/apple/Assets.xcassets/AppIcon.appiconset` (without an alpha channel, which the App Store rejects). Always pass `-o` so Windows icons are not overwritten.

## Trying a phone without touching your real setup

Spin up an isolated throwaway Task Hub and mock machine in a temporary folder:

```bash
HUB_ADDR=127.0.0.1:8791 HUB_DB=<folder>/hub.db cargo run -p unimatrix-hub
cargo run -p unimatrix-bridge-core --example machine -- <folder>/machine http://127.0.0.1:8791 <project folder>
adb reverse tcp:8791 tcp:8791
```

In the emulator, set Task Hub to `http://localhost:8791` under **Settings** (`localhost` is the only plain `http://` address the App accepts), then type the App's pairing code into the mock machine's terminal. Omit Claude Code and Codex from `PATH` to test Submit without launching live agents.

To test sealed alerts without Firebase, run the Task Hub as `cargo run -p unimatrix-hub --example alerts_to_files -- <folder>/hub.db 127.0.0.1:8791 <folder>/alerts`, register a test token via `PUT /v1/push` (`{"kind": "fcm", "token"}`), background the App, and deliver the sealed file with:

```bash
adb shell am broadcast -n com.octagoninteractive.unimatrix.app/.DebugAlertReceiver --es sealed64 <contents of the alert file>
```
