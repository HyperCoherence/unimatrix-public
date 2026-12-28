#!/bin/sh
# The signed Android App Bundle for Google Play, built on Windows in Git Bash from the last commit:
#
#   sh packaging/android/build-aab.sh <out folder>
#
# `sh packaging/build-local.sh android` runs it for installers/<version>-<commit>/. It leaves
# UniMatrix-<version>.aab in the folder, checked by check_aab.py, and prints whom it is signed by.
#
# It installs nothing. It needs Android Studio's Java, the Android SDK with NDK 28, Rust's three Android targets,
# the Tauri CLI and Python 3. The release key (.secrets/android) and google-services.json are git-ignored, and are
# taken from this checkout or, in a worktree, from the main one. ANDROID_TARGET names another folder for the
# compiled crates, which are otherwise kept in the main checkout's target/.
set -e
fail() { echo "$1" >&2; exit 1; }
[ $# -eq 1 ] || { echo "usage: sh $0 <out folder>" >&2; exit 2; }
command -v cygpath >/dev/null 2>&1 || fail "This runs in Git Bash on Windows."
mkdir -p "$1"
OUT=$(cd "$1" && pwd)
cd "$(git rev-parse --show-toplevel)"
here=$(pwd)
main=$(cd "$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")" && pwd)
VERSION=$(sh packaging/version.sh)
gradle_app=app/src-tauri/gen/android/app
library=libunimatrix_app_lib.so
# Each kind of phone, as Android and as Rust name it.
phones="arm64-v8a:aarch64-linux-android armeabi-v7a:armv7-linux-androideabi x86_64:x86_64-linux-android"

# ---- the tools ------------------------------------------------------------------------------------

# JAVA_HOME can point at a folder Android Studio left empty, so it counts only with a Java in it that is new enough.
java_version() { "$1/bin/java" -version 2>&1 | sed -n 's/.* version "\([0-9]*\).*/\1/p' | head -n 1; }
jdk=""
for candidate in "${JAVA_HOME:-}" "/c/Program Files/Android/Android Studio/jbr" "${LOCALAPPDATA:-}/Programs/Android Studio/jbr"; do
  [ -n "$candidate" ] || continue
  candidate=$(cygpath -u "$candidate")
  [ -f "$candidate/bin/java" ] || [ -f "$candidate/bin/java.exe" ] || continue
  java=$(java_version "$candidate")
  if [ "${java:-0}" -ge 17 ]; then jdk=$candidate; break; fi
done
[ -n "$jdk" ] || fail "Java 17 or newer is missing: install Android Studio, or set JAVA_HOME to a JDK."
echo "Java $java: $jdk"

# Gradle would fetch a platform that is missing by itself, so the one the App is built against is looked for first.
api=$(sed -n 's/^ *compileSdk = \([0-9]*\).*/\1/p' "$gradle_app/build.gradle.kts")
sdk=""
for candidate in "${ANDROID_HOME:-}" "${ANDROID_SDK_ROOT:-}" "${LOCALAPPDATA:-}/Android/Sdk"; do
  [ -n "$candidate" ] || continue
  candidate=$(cygpath -u "$candidate")
  if [ -d "$candidate/platforms" ]; then sdk=$candidate; break; fi
done
[ -n "$sdk" ] || fail "The Android SDK is missing: install it with Android Studio, or set ANDROID_HOME."
platform=""
for candidate in "$sdk/platforms/android-$api" "$sdk/platforms/android-$api".*; do
  if [ -d "$candidate" ]; then platform=$(basename "$candidate"); fi
done
[ -n "$platform" ] || fail "The Android SDK has no platform $api: add it in Android Studio's SDK Manager."
echo "Android SDK, $platform: $sdk"

# NDK 28 is the first that links the 64-bit libraries for phones with 16 KB memory pages. The Release workflow pins the same.
ndk=$(cygpath -u "${NDK_HOME:-$sdk/ndk/28.2.13676358}")
[ -f "$ndk/source.properties" ] || fail "There is no Android NDK in $ndk: add 28.2.13676358 in Android Studio's SDK Manager, or set NDK_HOME."
ndk_version=$(tr -d '\r' < "$ndk/source.properties" | sed -n 's/^Pkg\.Revision *= *\([0-9.]*\).*/\1/p')
ndk_major=${ndk_version%%.*}
[ "${ndk_major:-0}" -ge 28 ] || fail "The Android NDK in $ndk is ${ndk_version:-unknown}, and 28 or newer is needed: set NDK_HOME to one, or unset it."
echo "Android NDK $ndk_version: $ndk"

# The toolchain's own programs, rather than the links beside them in ~/.cargo/bin, which a sandbox refuses.
command -v rustup >/dev/null 2>&1 || fail "Rust is missing: install it from https://rustup.rs."
cargo=$(rustup which cargo | tr -d '\r')
[ -n "$cargo" ] || fail "rustup knows no cargo: run rustup default stable."
rust=$(dirname "$(cygpath -u "$cargo")")
echo "$("$rust/cargo" --version): $rust"
missing=""
for phone in $phones; do
  [ -d "$rust/../lib/rustlib/${phone#*:}" ] || missing="$missing ${phone#*:}"
done
[ -z "$missing" ] || fail "Rust has no code for some phones: rustup target add$missing"

tauri=$(command -v cargo-tauri || true)
[ -n "$tauri" ] || tauri="${CARGO_HOME:-$HOME/.cargo}/bin/cargo-tauri"
tauri=$(cygpath -u "$tauri")
[ ! -f "$tauri.exe" ] || tauri="$tauri.exe"
[ -f "$tauri" ] || fail "The Tauri CLI is missing: cargo install tauri-cli --version \"^2\" --locked"
echo "$("$tauri" --version): $tauri"

# Windows' own python3 may be only a link to the Store, so each is tried.
python=""
for candidate in "py -3" python3 python; do
  if $candidate -c "import sys; sys.exit(sys.version_info < (3, 8))" >/dev/null 2>&1; then python=$candidate; break; fi
done
[ -n "$python" ] || fail "Python 3 is missing: install it from https://www.python.org."
echo "$($python --version): $python"

# ---- what git does not keep -------------------------------------------------------------------------

# The folder it is in: this checkout, or the main one this is a worktree of.
kept() { for root in "$here" "$main"; do if [ -f "$root/$1" ]; then echo "$root"; return; fi; done; }
keys=$(kept .secrets/android/keystore.properties)
[ -n "$keys" ] || fail "The release key is missing: .secrets/android with keystore.properties, in this checkout or the main one."
google=$(kept "$gradle_app/google-services.json")
[ -n "$google" ] || fail "google-services.json is missing from $gradle_app, in this checkout or the main one: without it no alert wakes the App."
echo "The release key and google-services.json are there."

# ---- a clean worktree -----------------------------------------------------------------------------

work="$here/temp/android-aab"
android="$work/app/src-tauri/gen/android"
tools=""
gradle=""
stop_gradle() {
  [ -n "$gradle" ] || return 0
  gradle=""
  (cd "$android" && ./gradlew.bat --stop) || true
}
# However the build ends, the key's copy goes: at once, or once Gradle has let go of it.
cleanup() {
  rm -rf "$work/.secrets" 2>/dev/null || true
  stop_gradle
  rm -rf "$work/.secrets" || echo "The copy of the release key could not be removed. Delete $work/.secrets." >&2
  [ -z "$tools" ] || rm -rf "$tools" || true
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# What git can't delete, since a process still holds it, is tried once more. It is false while something is left.
remove_worktree() {
  git worktree remove --force "$work" >/dev/null 2>&1 || true
  rm -rf "$work" 2>/dev/null || true
  [ ! -e "$work" ]
}
remove_worktree || fail "temp/android-aab from an earlier build can't be deleted: something still holds it, such as that build's Java."
[ -z "$(git status --porcelain)" ] || echo "There are uncommitted changes here. They are left out."
echo "Building UniMatrix-$VERSION.aab from $(git rev-parse --short HEAD)"
git -c core.autocrlf=false worktree add --detach "$work" HEAD
mkdir -p "$work/.secrets"
cp -r "$keys/.secrets/android" "$work/.secrets/android"
cp "$google/$gradle_app/google-services.json" "$work/$gradle_app/"

tools=$(mktemp -d)
cp "$tauri" "$tools/"
export PATH="$tools:$rust:$PATH"
JAVA_HOME=$(cygpath -w "$jdk")
ANDROID_HOME=$(cygpath -w "$sdk")
NDK_HOME=$(cygpath -w "$ndk")
target=${ANDROID_TARGET:-$main/target}
mkdir -p "$target"
target=$(cygpath -m "$(cd "$target" && pwd)")
CARGO_TARGET_DIR=$target
UNIMATRIX_VERSION=$VERSION
export JAVA_HOME ANDROID_HOME NDK_HOME CARGO_TARGET_DIR UNIMATRIX_VERSION
# Gradle stops when the two names of the SDK's folder differ.
unset ANDROID_SDK_ROOT

# ---- the build ------------------------------------------------------------------------------------

# Without --config it would be built as the version in Cargo.toml, whose last part is 0.
build() {
  (cd "$work/app" && cargo-tauri android build --aab --target aarch64 --target armv7 --target x86_64 --config "{\"version\":\"$VERSION\"}")
}
# The Kotlin files the Rust build writes into the Gradle project: nine, and what keeps R8 from dropping them.
generated="$android/app/src/main/java/com/octagoninteractive/unimatrix/app/generated"
generated_whole() {
  [ -f "$generated/TauriActivity.kt" ] && [ -f "$generated/proguard-wry.pro" ] && [ "$(ls "$generated" | grep -c '\.kt$')" -ge 9 ]
}
gradle=started
if ! build; then
  if generated_whole; then fail "The build failed. $work is left to look at, without the key."; fi
  # The three Rust builds write them at once, and in a fresh worktree some have gone missing.
  echo "Some of the generated Kotlin files are missing. Building once more, with them written again."
  rm -rf "$target"/aarch64-linux-android/release/build/tauri-*
  build || fail "The second build failed too. $work is left to look at, without the key."
fi

# Tauri links the App's library into the Gradle project, and Gradle can leave a link out without a word, which makes a
# bundle of 4.5 MB that can't start. So copies take the links' place, and Gradle packs and signs it again.
for phone in $phones; do
  into="$android/app/src/main/jniLibs/${phone%%:*}"
  mkdir -p "$into"
  rm -f "$into/$library"
  cp "$target/${phone#*:}/release/$library" "$into/$library"
done
(cd "$android" && ./gradlew.bat bundleUniversalRelease -PtargetList=aarch64,armv7,x86_64 -ParchList=arm64,arm,x86_64 \
  -PabiList=arm64-v8a,armeabi-v7a,x86_64 -x rustBuildUniversalRelease -x rustBuildArm64Release \
  -x rustBuildArmRelease -x rustBuildX86_64Release)
stop_gradle

# ---- the check ------------------------------------------------------------------------------------

set -- "$android/app/build/outputs/bundle/universalRelease/"*.aab
[ $# -eq 1 ] && [ -f "$1" ] || fail "Gradle left no bundle in app/build/outputs/bundle/universalRelease."
bundle=$(cygpath -m "$1")
$python packaging/android/check_aab.py "$bundle" --version "$VERSION" --firebase "$(cygpath -m "$work/$gradle_app/google-services.json")" \
  || fail "The bundle is not right, so it was not copied. It is in $work."
# Who signed it, to compare with the release key's own fingerprint.
"$jdk/bin/keytool" -printcert -jarfile "$bundle" | grep -E 'Owner|SHA-?256:' || fail "keytool could not read who signed the bundle."
cp "$bundle" "$OUT/UniMatrix-$VERSION.aab"
echo "$OUT/UniMatrix-$VERSION.aab"

remove_worktree || echo "temp/android-aab could not be deleted whole: a leftover Java process still holds it. The next build removes it."
