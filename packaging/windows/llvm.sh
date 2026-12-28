#!/bin/sh
# Prints the path of the clang-cl.exe that builds NeuTTS on Windows, here and in the Release workflow.
#
# The first time it downloads LLVM's portable Windows archive, compares it with the SHA-256 below,
# and unpacks the compiler into target/, leaving the system untouched. To build with another one,
# set CLANG_CL to its clang-cl.exe.
#
# For a newer release, change both lines. The file is on https://github.com/llvm/llvm-project/releases.
set -e
VERSION=22.1.3
SHA256=f2d7d200f72c83880aa2c1c00f6b6a67d0ea607ea663dafbd0cb2db6e2819ed0

if [ -n "${CLANG_CL:-}" ]; then
  [ -f "$CLANG_CL" ] || { echo "CLANG_CL is set to $CLANG_CL, which is not there" >&2; exit 1; }
  echo "$CLANG_CL"
  exit
fi

cd "$(dirname "$0")/../.."
dir=target/llvm-$VERSION
# Written last, so one that was interrupted is unpacked again.
ready=$dir/ready
if [ ! -f "$ready" ]; then
  rm -rf "$dir"
  mkdir -p target
  prefix=clang+llvm-$VERSION-x86_64-pc-windows-msvc
  archive=target/$prefix.tar.xz
  trap 'rm -f "$archive"' EXIT
  echo "Downloading LLVM $VERSION" >&2
  curl -fsSL --retry 3 -o "$archive" "https://github.com/llvm/llvm-project/releases/download/llvmorg-$VERSION/$prefix.tar.xz"
  if ! echo "$SHA256 *$archive" | sha256sum -c --status -; then
    echo "The LLVM $VERSION that arrived has another SHA-256 than the one in packaging/windows/llvm.sh, so it was not unpacked" >&2
    exit 1
  fi
  echo "Unpacking LLVM $VERSION into $dir" >&2
  mkdir -p "$dir"
  # Unpack only the compiler binaries and resource headers (skips several GB of LLVM static libraries).
  tar -xJf "$archive" -C "$dir" --strip-components=1 "$prefix/bin/clang-cl.exe" "$prefix/lib/clang" >&2
  [ -f "$dir/bin/clang-cl.exe" ] || { echo "LLVM $VERSION unpacked without bin/clang-cl.exe" >&2; exit 1; }
  touch "$ready"
fi
if command -v cygpath >/dev/null 2>&1; then
  cygpath -am "$dir/bin/clang-cl.exe"
else
  echo "$(pwd -W 2>/dev/null || pwd)/$dir/bin/clang-cl.exe"
fi
