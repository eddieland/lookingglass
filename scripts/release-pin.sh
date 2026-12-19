#!/bin/sh
# Pins a release: `release-pin.sh <versions.sh> <build> <commit> <SHA256SUMS> <target>...`.
#
# Rewrites the LG_RELEASE_* lines of <versions.sh> (lib/versions.sh) in place to name <build>, <commit> and, for
# each target, the SHA-256 of lookingglass-<build>-<target>.tar.gz that <SHA256SUMS> lists. Nothing else in the file
# changes. It refuses a build that is not greater than the one pinned, since a pin only goes forward, and a file
# that does not hold each LG_RELEASE_* line exactly once.
#
# It checks no signature: the release workflow's `pin` job runs it on the SHA256SUMS the job before it verified.
set -eu

here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
me=release-pin.sh
# shellcheck source=scripts/release-lib.sh
. "$here/release-lib.sh"

[ $# -ge 5 ] || die "usage: release-pin.sh <versions.sh> <build> <commit> <SHA256SUMS> <target>..."
file=$1 build=$2 commit=$3 sums=$4
shift 4
check_build "$build"
check_commit "$commit"
[ -f "$file" ] || die "$file is missing"
[ -f "$sums" ] || die "$sums is missing"

# once NAME: the value of the one line `NAME=value` in the file. Dies unless there is exactly one.
once() {
  n=$(grep -c "^$1=" "$file") || n=0
  [ "$n" -eq 1 ] || die "$file has $n lines that set $1, not one"
  sed -n "s/^$1=//p" "$file"
}

pinned=$(once LG_RELEASE_BUILD)
once LG_RELEASE_COMMIT >/dev/null
case $pinned in
  '' | *[!0-9]*) die "$file pins build '$pinned', which is not a build number" ;;
esac
[ "$build" -gt "$pinned" ] || die "$file already pins build $pinned, and a pin only goes forward (not to $build)"

# The new lines, in the order the targets were given. Every LG_RELEASE_SHA256_* line in the file must be one of
# them, so that a target dropped from a release cannot keep an old checksum.
new=$(mktemp)
trap 'rm -f "$new" "$new.out"' EXIT
printf 'LG_RELEASE_BUILD=%s\nLG_RELEASE_COMMIT=%s\n' "$build" "$commit" >"$new"
for target in "$@"; do
  check_target "$target"
  var=LG_RELEASE_SHA256_$(printf '%s' "$target" | tr - _)
  once "$var" >/dev/null
  tarball=lookingglass-$build-$target.tar.gz
  sum=$(awk -v f="$tarball" '$2 == f || $2 == "*" f { print $1; exit }' "$sums")
  printf '%s\n' "$sum" | grep -Eq '^[0-9a-f]{64}$' || die "$sums has no SHA-256 for $tarball"
  printf '%s=%s\n' "$var" "$sum" >>"$new"
done
have=$(grep -c '^LG_RELEASE_SHA256_' "$file") || have=0
[ "$have" -eq $# ] || die "$file pins $have targets, and $# were given"

# Each LG_RELEASE_* line is replaced by the new line for the same name.
awk -v newfile="$new" '
  BEGIN { while ((getline line < newfile) > 0) { split(line, kv, "="); value[kv[1]] = line } }
  /^LG_RELEASE_[A-Za-z0-9_]*=/ { split($0, kv, "="); if (kv[1] in value) { print value[kv[1]]; next } }
  { print }
' "$file" >"$new.out"
cat "$new.out" >"$file"
printf 'pinned build %s (%s) in %s\n' "$build" "$commit" "$file"
