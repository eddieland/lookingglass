#!/bin/sh
# Writes and signs a release's checksum file. The release workflow's signing job runs it, and nothing else should.
#
#   release-sign.sh --check                              only check that there is a key to sign with
#   release-sign.sh <dir> <build> <commit> <target>...   write <dir>/SHA256SUMS and <dir>/SHA256SUMS.minisig
#
# <dir> must hold exactly one lookingglass-<build>-<target>.tar.gz per target and nothing else. The tarballs are
# hashed and never unpacked or run.
#
# The key comes from the environment, and so from the secrets of the `release` environment (design/release.md):
#
#   MINISIGN_SECRET_KEY   the contents of the secret key file, both lines
#   MINISIGN_PASSWORD     its passphrase
#
# The signature is then verified against the public keys committed in src/release-keys.pub, so a secret that is
# not the pair of a committed key signs nothing that is kept.
set -eu

here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
me=release-sign.sh
# shellcheck source=scripts/release-lib.sh
. "$here/release-lib.sh"

# The two things only the maintainer can provide. Each failure is one line that says what to do.
check_key() {
  if [ -z "${MINISIGN_SECRET_KEY:-}" ] || [ -z "${MINISIGN_PASSWORD:-}" ]; then
    die "no signing key, so nothing is published: the maintainer adds the secrets MINISIGN_SECRET_KEY and" \
      "MINISIGN_PASSWORD to the 'release' environment, as design/release.md sets out"
  fi
  keys=$(release_keys)
  if [ -z "$keys" ]; then
    die "no public key, so nothing is published: a pull request adds the key's line to src/release-keys.pub," \
      "as design/release.md sets out"
  fi
}

if [ "${1:-}" = --check ]; then
  [ $# -eq 1 ] || die "usage: release-sign.sh --check"
  check_key
  echo "release-sign.sh: a signing key and a committed public key are present"
  exit 0
fi

[ $# -ge 4 ] || die "usage: release-sign.sh <dir> <build> <commit> <target>..."
dir=$1 build=$2 commit=$3
shift 3
check_build "$build"
check_commit "$commit"
check_key

# Exactly the expected tarballs, as plain files, and nothing beside them.
sums=
for target in "$@"; do
  check_target "$target"
  file=lookingglass-$build-$target.tar.gz
  if [ ! -f "$dir/$file" ] || [ -L "$dir/$file" ]; then
    die "$dir/$file is missing: every target must have built"
  fi
  sums="$sums$(sha256 "$dir/$file")  $file
"
done
found=$(find "$dir" -mindepth 1 | wc -l | tr -d ' ')
[ "$found" -eq $# ] || die "$dir holds $found entries, and the release is $# tarballs"

printf '%s' "$sums" >"$dir/SHA256SUMS"

# Fetch minisign before the key is written anywhere.
"$here/minisign.sh" -v >/dev/null
umask 077
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# A key pasted into a web form may have gained carriage returns.
printf '%s\n' "$MINISIGN_SECRET_KEY" | tr -d '\r' >"$tmp/key"
# minisign reads the passphrase from standard input. `printf` is the shell's own, so it is on no command line.
if ! printf '%s\n' "$MINISIGN_PASSWORD" | "$here/minisign.sh" -S -s "$tmp/key" \
  -m "$dir/SHA256SUMS" -x "$dir/SHA256SUMS.minisig" \
  -c "lookingglass release signature" \
  -t "lookingglass build=$build commit=$commit" >/dev/null 2>&1; then
  rm -f "$dir/SHA256SUMS" "$dir/SHA256SUMS.minisig"
  die "minisign could not sign: MINISIGN_PASSWORD is wrong, or MINISIGN_SECRET_KEY is not a secret key file's" \
    "contents (design/release.md)"
fi
rm -rf "$tmp"
trap - EXIT

# A secret that is not the pair of a committed key must not produce a release.
if ! (verify_sums "$dir" "$build" "$commit") >/dev/null 2>&1; then
  rm -f "$dir/SHA256SUMS" "$dir/SHA256SUMS.minisig"
  die "the signature does not verify against src/release-keys.pub: the secret in the 'release' environment and" \
    "the committed public key are not a pair (design/release.md)"
fi
cat "$dir/SHA256SUMS"
echo "release-sign.sh: signed SHA256SUMS for build $build, and the signature verifies against a committed key"
