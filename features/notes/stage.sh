#!/bin/sh
# usage: stage.sh <vault> <stagedir> [exclude ...]
# Copies the regular files of <vault> into a fresh <stagedir>, keeping mtimes, and leaves out every .git, every excluded
# path (relative to the vault, trailing slash optional) and every symlink. Quartz builds the copy, never the vault:
# it follows symlinks, so its own ignorePatterns cannot keep an excluded folder out when a link points into it.
set -eu

die() {
  printf 'notes: %s\n' "$*" >&2
  exit 1
}

[ $# -ge 2 ] || die "usage: stage.sh <vault> <stagedir> [exclude ...]"
vault=$1
stage=$2
shift 2

[ -d "$vault" ] || die "no vault at $vault (VAULT_PATH)"
case $stage in
  /*) ;;
  *) die "the stage dir must be an absolute path: $stage" ;;
esac

# A stage inside the vault would be copied into itself, and a vault inside the stage would be deleted below.
vault_real=$(CDPATH='' cd -- "$vault" && pwd -P)
mkdir -p "$stage"
stage_real=$(CDPATH='' cd -- "$stage" && pwd -P)
case $stage_real/ in
  "$vault_real"/*) die "the stage dir $stage is inside the vault $vault" ;;
esac
case $vault_real/ in
  "$stage_real"/*) die "the vault $vault is inside the stage dir $stage" ;;
esac
# cp -p copies the macOS Locked flag (uchg) of a vault file, and rm cannot remove a locked file.
if command -v chflags >/dev/null 2>&1; then
  chflags -R nouchg "$stage" 2>/dev/null || :
fi
rm -rf "$stage"
mkdir -p "$stage"

# Turn the excludes into find arguments: -name .git -o -ipath ./a -o -ipath ./b ...
# -ipath takes a glob, so an exclude containing * ? or [ works as a pattern ("Daily?Notes" for a name with a
# space). It ignores case on every filesystem: on a case-insensitive one "digests/" and "Digests/" are the same
# folder, and elsewhere leaving out a same-named sibling is the safe side. lg_fingerprint builds the same test, so
# the fingerprint covers exactly the files staged here.
n=$#
set -- "$@" -name .git
while [ "$n" -gt 0 ]; do
  p=$1
  shift
  n=$((n - 1))
  p=${p#./}
  p=${p%/}
  case $p in
    "" | . | .. | ../* | */.. | */../* | /*) die "bad EXCLUDE entry (want a path inside the vault): $p" ;;
  esac
  set -- "$@" -o -ipath "./$p"
done

# find does not follow symlinks, so "-type f" drops them, and "-exec ... {} +" passes names safely whatever
# characters they hold. find lists a directory's files together, so the inner loop copies each run of files
# from one directory with a single cp. (`for f do` walks the arguments as they were when the loop began, which
# leaves "$@" free to collect the run.)
export stage
(
  cd "$vault"
  find . \( "$@" \) -prune -o -type f -exec sh -c '
    flush() {
      [ $# -gt 0 ] || return 0
      cp -p "$@" "$stage/$dir/" && return 0
      # A note deleted since find listed it (a sync in progress) is not an error. Anything else is.
      for g do
        [ ! -e "$g" ] || [ -f "$stage/$g" ] || exit 1
      done
    }
    dir=
    for f do
      d=${f%/*}
      if [ "$d" != "$dir" ]; then
        # Before the first run "$@" still holds every argument, not a run to copy.
        [ -z "$dir" ] || flush "$@"
        set --
        dir=$d
        mkdir -p "$stage/$dir" || exit 1
      fi
      set -- "$@" "$f"
    done
    flush "$@"
  ' sh {} +
)

# Belt and braces: the stage must hold nothing but directories and regular files.
odd=$(find "$stage" ! -type f ! -type d | head -n 1)
[ -z "$odd" ] || die "the stage holds something that is not a regular file: $odd"
