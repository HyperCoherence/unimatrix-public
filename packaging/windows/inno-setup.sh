#!/bin/sh
# Prints the path of the ISCC.exe that builds the Windows installer, here and in the Release workflow.
#
# The first time it downloads Inno Setup's own setup, compares it with the SHA-256 below, and puts Inno
# Setup into target/ in its portable mode, which leaves one that is installed alone. To build with
# another one, set ISCC to its ISCC.exe. unimatrix.iss takes 6.7.4 and newer 6.x only.
#
# For a newer 6.x, change both lines. The file is on https://github.com/jrsoftware/issrc/releases,
# and its Authenticode signature has to be valid (Pyrsys B.V. signs it) before its SHA-256 goes here.
set -e
VERSION=6.7.4
SHA256=a549929319f9120716677c685535ca4671e4b937b5fdc87e2585f32d8eb30e8c

if [ -n "${ISCC:-}" ]; then
  [ -f "$ISCC" ] || { echo "ISCC is set to $ISCC, which is not there" >&2; exit 1; }
  echo "$ISCC"
  exit
fi

cd "$(dirname "$0")/../.."
dir=target/inno-setup-$VERSION
# Written last, so one that was interrupted is made again.
ready=$dir/ready
if [ ! -f "$ready" ]; then
  rm -rf "$dir"
  mkdir -p target
  setup=target/innosetup-$VERSION.exe
  trap 'rm -f "$setup"' EXIT
  echo "Downloading Inno Setup $VERSION" >&2
  curl -fsSL --retry 3 -o "$setup" "https://github.com/jrsoftware/issrc/releases/download/is-$(echo "$VERSION" | tr . _)/innosetup-$VERSION.exe"
  if ! echo "$SHA256 *$setup" | sha256sum -c --status -; then
    echo "The Inno Setup $VERSION that arrived has another SHA-256 than the one in packaging/windows/inno-setup.sh, so it was not run" >&2
    exit 1
  fi
  # Git Bash would turn its /options into paths.
  if ! MSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL="*" "$setup" /PORTABLE=1 /CURRENTUSER /VERYSILENT /SUPPRESSMSGBOXES /NORESTART "/DIR=$(cygpath -aw "$dir")" >&2; then
    echo "Inno Setup $VERSION could not be put into $dir. If an Inno Setup is open, close it and build again" >&2
    exit 1
  fi
  touch "$ready"
fi
cygpath -am "$dir/ISCC.exe"
