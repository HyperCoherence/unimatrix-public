#!/bin/sh
# Keeps in BUILD.txt what each part of a build folder was built from, so that a release can tell
# whether changes that nobody committed were built in:
#
#   sh packaging/record-build.sh state
#   sh packaging/record-build.sh write <out> <part> <version> <state before>
#
# state prints "<full commit> clean" or "<full commit> unclean" for the checkout it runs in. It is
# unclean when git status names anything, a file git does not know included. write takes the state
# again after the part was built, and puts "<part> <version> <full commit> clean" or the same with
# "unclean" in <out>/BUILD.txt, in place of that part's earlier line. It is clean only when nothing
# was changed before or after, and both times on the same commit.
set -eu

usage() { echo "usage: sh $0 state | write <out> <part> <version> <state before>" >&2; exit 2; }

state() {
  commit=$(git rev-parse HEAD) || exit 1
  changes=$(git status --porcelain --untracked-files=normal) || exit 1
  if [ -z "$changes" ]; then echo "$commit clean"; else echo "$commit unclean"; fi
}

case "${1:-}" in
  state) state ;;
  write)
    [ $# -ge 5 ] || usage
    out=$2
    part=$3
    version=$4
    shift 4
    before="$*"
    now=$(state)
    commit=${now% *}
    if [ "$now" = "$commit clean" ] && [ "$before" = "$now" ]; then how=clean; else how=unclean; fi
    record="$out/BUILD.txt"
    {
      [ ! -f "$record" ] || sed "/^$part /d" "$record"
      echo "$part $version $commit $how"
    } > "$record.new"
    mv "$record.new" "$record"
    ;;
  *) usage ;;
esac
