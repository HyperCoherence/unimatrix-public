#!/bin/sh
# Builds an internal release on this computer, without GitHub Actions:
#   windows        the Windows installer (App, Bridge Service, Task Hub, speech), with Inno Setup 6
#   linux          the Bridge Service for a server and the Task Hub, as .deb and .tar.gz, in Docker
#   linux-desktop  the App and the Bridge Service with their windows, as .deb and .rpm, in Docker
#   android        the App's signed bundle for Google Play (packaging/android/build-aab.sh)
#
#   sh packaging/build-local.sh windows linux linux-desktop android
#
# Without parts it builds windows and linux. The files go in installers/<version>-<commit>/ with
# SHA256SUMS.txt and BUILD.txt, which says for each part the commit it was built from and whether the
# checkout was clean (packaging/record-build.sh). Releases on GitHub are built by the Release workflow instead
# (started by a push to prod, or by hand), which also makes the Android App and the Mac files.
set -e
cd "$(git rev-parse --show-toplevel)"
VERSION=$(sh packaging/version.sh)
COMMIT=$(git rev-parse --short HEAD)
OUT="installers/$VERSION-$COMMIT"
mkdir -p "$OUT"
export UNIMATRIX_VERSION="$VERSION"
[ $# -gt 0 ] || set -- windows linux
echo "Building $VERSION ($COMMIT) into $OUT: $*"

windows() {
  iscc=$(sh packaging/windows/inno-setup.sh)
  clang_cl=$(sh packaging/windows/llvm.sh)
  # The speech engine's CMake build nests its folders deeply, which a short target folder allows.
  target="${WINDOWS_TARGET:-C:/t}"
  CLANG_CL="$clang_cl" CARGO_TARGET_DIR="$target" CMAKE_GENERATOR="${CMAKE_GENERATOR:-Visual Studio 17 2022}" \
    cargo build --release --locked -p unimatrix-app -p unimatrix-bridge -p unimatrix-hub -p unimatrix-speech -p unimatrix-voice
  # Where the installer looks for the programs.
  mkdir -p target/release
  for name in unimatrix-app unimatrix-bridge unimatrix-hub unimatrix-speech unimatrix-voice; do cp "$target/release/$name.exe" target/release/; done
  webview=packaging/windows/MicrosoftEdgeWebview2Setup.exe
  [ -s "$webview" ] || curl -fsSL -o "$webview" "https://go.microsoft.com/fwlink/p/?LinkId=2124703"
  # The installer runs it with administrator rights, so a file that was there already is checked too.
  # Without PSModulePath, because the one PowerShell 7 hands down keeps Windows PowerShell from loading the command.
  if ! WEBVIEW="$webview" env -u PSModulePath powershell.exe -NoProfile -NonInteractive -Command '
    $signature = Get-AuthenticodeSignature $env:WEBVIEW
    $signer = if ($signature.SignerCertificate) { $signature.SignerCertificate.GetNameInfo("SimpleName", $false) }
    if ($signature.Status -ne "Valid" -or $signer -ne "Microsoft Corporation") { exit 1 }
  '; then
    echo "$webview is not signed by Microsoft Corporation: delete it, then build again to download it anew" >&2
    exit 1
  fi
  # Git Bash would turn its /options into paths.
  MSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL="*" "$iscc" /Qp "/DVersion=$VERSION" packaging/windows/unimatrix.iss
  cp "target/installer/UniMatrix-Setup-$VERSION-x64.exe" "$OUT/"
}

linux() {
  image=unimatrix-server-build
  docker image inspect "$image" >/dev/null 2>&1 || docker build -t "$image" packaging/linux
  here=$(pwd -W 2>/dev/null || pwd)
  # The checkout is read only; the build and its crates are kept in volumes between builds.
  MSYS_NO_PATHCONV=1 docker run --rm \
    -v "$here:/src:ro" -v "$here/$OUT:/out" \
    -v unimatrix-server-target:/target -v unimatrix-server-registry:/root/.cargo/registry \
    -e CARGO_TARGET_DIR=/target -e UNIMATRIX_VERSION="$VERSION" -e VERSION="$VERSION" -w /src "$image" bash -ec '
      cargo build --release --locked -p unimatrix-speech -p unimatrix-voice -p unimatrix-bridge-server -p unimatrix-hub
      rm -rf /target/debian
      cargo deb --locked --no-build -p unimatrix-bridge-server --deb-version "$VERSION-1"
      cargo deb --locked --no-build -p unimatrix-hub --deb-version "$VERSION-1"
      cp /target/debian/*.deb /out/
      pack=$(mktemp -d)
      dir=unimatrix-bridge-server-$VERSION-linux-x86_64
      mkdir -p "$pack/$dir"
      cp /target/release/unimatrix-bridge-server /target/release/unimatrix-speech /target/release/unimatrix-voice bridge/server/packaging/unimatrix-bridge-server.service docs/install-bridge-server.md LICENSE.md THIRD-PARTY-NOTICES.txt "$pack/$dir/"
      tar -C "$pack" -czf "/out/$dir.tar.gz" "$dir"
      dir=unimatrix-hub-$VERSION-linux-x86_64
      mkdir -p "$pack/$dir"
      cp /target/release/unimatrix-hub hub/packaging/hub.env hub/packaging/debian/unimatrix-hub.service LICENSE.md THIRD-PARTY-NOTICES.txt "$pack/$dir/"
      tar -C "$pack" -czf "/out/$dir.tar.gz" "$dir"
      for deb in /out/*.deb; do dpkg-deb -f "$deb" Package Version Depends; echo; done
    '
}

linux_desktop() {
  image=unimatrix-desktop-build
  docker image inspect "$image" >/dev/null 2>&1 || docker build -t "$image" -f packaging/linux/Dockerfile.desktop packaging/linux
  here=$(pwd -W 2>/dev/null || pwd)
  # The App's build writes the shared interface files into its own folder, so it builds in a copy of
  # the checkout, without the build outputs. The target folder and the crates are kept in volumes.
  # The Bridge Service's packages carry unimatrix-speech from target/release (tauri.linux.conf.json).
  # No AppImage: in this container linuxdeploy stops at "Could not find suitable icon".
  MSYS_NO_PATHCONV=1 docker run --rm \
    -v "$here:/src:ro" -v "$here/$OUT:/out" \
    -v unimatrix-desktop-target:/work/target -v unimatrix-desktop-registry:/root/.cargo/registry \
    -e UNIMATRIX_VERSION="$VERSION" -e UNIMATRIX_COMMIT="$COMMIT" -e VERSION="$VERSION" \
    "$image" bash -ec '
      cd /src
      tar --exclude=./target --exclude=./installers --exclude=./temp --exclude=./.git --exclude=./.secrets \
        --exclude=./app/src-tauri/gen/android --exclude=./bridge/desktop/gen/android --exclude="*/node_modules" -cf - . | tar -C /work -xf -
      cd /work
      cargo build --release --locked -p unimatrix-speech -p unimatrix-voice
      for dir in app bridge/desktop; do
        rm -rf target/release/bundle
        (cd "$dir" && cargo tauri build --bundles deb,rpm --config "{\"version\":\"$VERSION\"}")
        cp target/release/bundle/deb/*.deb target/release/bundle/rpm/*.rpm /out/
      done
      for deb in /out/unimatrix_*.deb /out/unimatrix-bridge_*.deb; do dpkg-deb -f "$deb" Package Version Depends; echo; done
    '
}

android() {
  sh packaging/android/build-aab.sh "$OUT"
}

for part in "$@"; do
  before=$(sh packaging/record-build.sh state)
  case "$part" in
    windows) windows ;;
    linux) linux ;;
    linux-desktop) linux_desktop ;;
    android) android ;;
    *) echo "unknown part: $part (windows, linux, linux-desktop, android)" >&2; exit 1 ;;
  esac
  sh packaging/record-build.sh write "$OUT" "$part" "$VERSION" "$before"
done

(cd "$OUT" && rm -f SHA256SUMS SHA256SUMS.txt && sha256sum -- * > SHA256SUMS.txt && cat SHA256SUMS.txt)
