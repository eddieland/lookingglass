#!/bin/sh
# Checks one release tarball the way the box will:
# `release-verify.sh [--fetch] [--no-run] [--commit <id>] <build> <target> <dir>`.
#
# <dir> holds lookingglass-<build>-<target>.tar.gz, SHA256SUMS and SHA256SUMS.minisig. With --fetch they are first
# downloaded there with curl from the published release, over HTTPS only, with no token.
#
# In order, and stopping at the first failure:
#
#   1. SHA256SUMS.minisig is a signature of SHA256SUMS by a key committed in src/release-keys.pub, and its trusted
#      comment names this build. With --commit it must name that full commit id too: the release workflow
#      passes the commit it built.
#   2. SHA256SUMS lists the tarball once, and the tarball has that SHA-256.
#   3. Every entry in the tarball is a plain file or directory under lookingglass-<build>-<target>/.
#   4. Unpacked into a temporary directory, the binary runs and `version` reports this build, from unmodified
#      sources, as share/VERSION does. --no-run leaves this step out; without it, a target this machine cannot
#      run is a failure.
#
# Nothing is unpacked before steps 1 to 3 pass.
set -eu

here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
me=release-verify.sh
# shellcheck source=scripts/release-lib.sh
. "$here/release-lib.sh"

# Where releases are published: the URL the updater will have compiled in.
RELEASES=https://github.com/eddieland/lookingglass/releases/download

fetch=false
run=true
commit=
usage="usage: release-verify.sh [--fetch] [--no-run] [--commit <id>] <build> <target> <dir>"
while :; do
  case ${1:-} in
    --fetch) fetch=true ;;
    --no-run) run=false ;;
    --commit)
      [ $# -ge 2 ] || die "$usage"
      commit=$2
      check_commit "$commit"
      shift
      ;;
    *) break ;;
  esac
  shift
done
[ $# -eq 3 ] || die "$usage"
build=$1 target=$2 dir=$3
check_build "$build"
check_target "$target"
name=lookingglass-$build-$target

if [ "$fetch" = true ]; then
  mkdir -p "$dir"
  for file in "$name.tar.gz" SHA256SUMS SHA256SUMS.minisig; do
    url=$RELEASES/build-$build/$file
    # 100 MB and five minutes at most for a file. The assets of a release made seconds ago may not be served yet,
    # hence the retries.
    curl -q -fsSL --proto '=https' --proto-redir '=https' --tlsv1.2 --retry 5 --retry-all-errors \
      --connect-timeout 20 --max-time 300 --max-filesize 104857600 -o "$dir/$file" "$url" ||
      die "cannot download $url"
  done
fi

[ -f "$dir/$name.tar.gz" ] || die "$dir/$name.tar.gz is missing"

# 1. The signature.
comment=$(verify_sums "$dir" "$build" "$commit")
echo "ok    signature: SHA256SUMS is signed by a committed key ($comment)"

# 2. The checksum.
want=$(awk -v file="$name.tar.gz" '$2 == file { print $1 }' "$dir/SHA256SUMS")
case $want in
  '') die "SHA256SUMS does not list $name.tar.gz" ;;
  *[!0-9a-f]*) die "SHA256SUMS lists $name.tar.gz more than once, or not with a SHA-256" ;;
esac
got=$(sha256 "$dir/$name.tar.gz")
[ "$got" = "$want" ] || die "$name.tar.gz is $got, and SHA256SUMS says $want"
echo "ok    checksum: $name.tar.gz is $got"

# 3. The entries: names first, then kinds (the first character of each `tar -tv` line).
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
tar -tzf "$dir/$name.tar.gz" >"$tmp/names" || die "$name.tar.gz is not a readable tarball"
while IFS= read -r entry; do
  case $entry in
    "$name" | "$name/" | "$name/"*) ;;
    *) die "$name.tar.gz holds '$entry', which is outside $name/" ;;
  esac
  case /$entry/ in
    */../*) die "$name.tar.gz holds '$entry', which climbs out of $name/" ;;
  esac
done <"$tmp/names"
grep -Fxq "$name/lookingglass" "$tmp/names" || die "$name.tar.gz holds no $name/lookingglass"
tar -tvzf "$dir/$name.tar.gz" >"$tmp/kinds"
if grep -Evq '^[d-]' "$tmp/kinds"; then
  die "$name.tar.gz holds a link or a special file"
fi
echo "ok    contents: $(wc -l <"$tmp/names" | tr -d ' ') entries, all files or directories under $name/"

# 4. Unpack and run.
if [ "$run" = false ]; then
  echo "ok    not run: --no-run"
  exit 0
fi
if [ "$(host_target)" != "$target" ]; then
  die "this machine cannot run a $target binary: pass --no-run to stop after the contents check"
fi
tar -xzf "$dir/$name.tar.gz" -C "$tmp"
line=$("$tmp/$name/lookingglass" version) || die "the unpacked binary did not run"
case $line in
  *-dirty*) die "the binary was built from modified sources: '$line'" ;;
  "lookingglass "*" build $build ("*) ;;
  *) die "the binary says '$line', and the release is build $build" ;;
esac
[ "$(cat "$tmp/$name/share/VERSION" 2>/dev/null)" = "$line" ] || die "share/ is not from the binary's build"
echo "ok    version: $line"
