#!/bin/sh
# Packs one release tarball: `release-package.sh <target> <binary> <outdir> <build>`.
#
# Writes <outdir>/lookingglass-<build>-<target>.tar.gz and prints its path. Inside is one directory of the same
# name holding the binary and `share/`: what `releases/<build>/` holds on the box (design/rust.md, "The release
# layout"). `share/` is SHARE_PATHS as committed at HEAD, whatever the working tree holds, with the binary's version
# line in share/VERSION: a release whose two halves disagree is refused.
#
# The binary is run, so this is for the machine the target runs on. It must say it is exactly <build>, from
# unmodified sources: a build that could not count its commits, or was built from changed files, says build 0.
set -eu

here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
me=release-package.sh
# shellcheck source=scripts/release-lib.sh
. "$here/release-lib.sh"

[ $# -eq 4 ] || die "usage: release-package.sh <target> <binary> <outdir> <build>"
target=$1 binary=$2 outdir=$3 build=$4
check_target "$target"
check_build "$build"
[ -x "$binary" ] || die "$binary is not an executable file"

line=$("$binary" version) || die "$binary version failed"
case $line in
  *-dirty*) die "$binary was built from modified sources: '$line'" ;;
  "lookingglass "*" build $build ("*) ;;
  *) die "$binary says '$line', and the release is build $build" ;;
esac

name=lookingglass-$build-$target
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/$name"
cp "$binary" "$stage/$name/lookingglass"
chmod 755 "$stage/$name/lookingglass"
mkdir "$stage/$name/share"
# shellcheck disable=SC2086  # a list of paths with no spaces
git -C "$here/.." archive --format=tar -o "$stage/share.tar" HEAD $SHARE_PATHS || die "git archive failed"
tar -xf "$stage/share.tar" -C "$stage/$name/share"
printf '%s\n' "$line" >"$stage/$name/share/VERSION"

mkdir -p "$outdir"
# COPYFILE_DISABLE: macOS tar would otherwise add a `._` file beside each file that has extended attributes.
COPYFILE_DISABLE=1 tar -czf "$outdir/$name.tar.gz" -C "$stage" "$name"
printf '%s\n' "$outdir/$name.tar.gz"
