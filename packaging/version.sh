#!/bin/sh
# Prints the version of a build of this checkout, such as 0.2.14: the release
# from [workspace.package] in Cargo.toml, with its last part counting the
# commits since that line was last changed. So every commit builds as its own,
# higher number, and raising the release starts the count again. The public
# repository has one commit for each release and nothing to count, so a file
# named VERSION at its top says the version instead. The programs work it out
# the same way (crates/version/build.rs); the Release workflow and the Task
# Hub's Docker build hand it to them as UNIMATRIX_VERSION.
set -e
cd "$(dirname "$0")/.."
if [ -f VERSION ]; then
  # Without the carriage return that a checkout on Windows can put there.
  tr -d '\r' < VERSION
  exit
fi
release=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\([0-9]*\)\.\([0-9]*\)\..*"/\1.\2/p' Cargo.toml)
set_in=$(git log -1 --format=%H -G '^version = ' -- Cargo.toml)
echo "$release.$(git rev-list --count "$set_in..HEAD")"
