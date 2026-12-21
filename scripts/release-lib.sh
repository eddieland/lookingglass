#!/bin/sh
# Shared by scripts/release-*.sh: sourced, never run. The caller sets `here` (this directory) and `me` (its own
# name, for messages). design/release.md describes the release these scripts make and check.
#
# A release is `lookingglass-<build>-<target>.tar.gz` for each target, a SHA256SUMS that lists them, and
# SHA256SUMS.minisig: a minisign signature of SHA256SUMS whose trusted comment names the build and the commit.

me=${me:-release}

# The public keys a release may be signed with: the file the binary will compile in. LG_RELEASE_KEYS points the
# tests at their own throwaway keys; nothing else sets it.
RELEASE_KEYS=${LG_RELEASE_KEYS:-$here/../src/release-keys.pub}

# die MESSAGE: one line on standard error, which a workflow run also shows as an annotation, and exit 1.
die() {
  if [ "${GITHUB_ACTIONS:-}" = true ]; then
    printf '::error::%s: %s\n' "$me" "$*" >&2
  else
    printf '%s: %s\n' "$me" "$*" >&2
  fi
  exit 1
}

# What a release's share/ holds, from the repository's root: the features, the portal's pages and the libraries the
# feature scripts source. release.yml starts on each of these too; release-test.sh compares the two.
# shellcheck disable=SC2034  # release-package.sh and release-test.sh read it
SHARE_PATHS='features site lib/util.sh lib/features.sh lib/site.sh lib/versions.sh lib/tools.sh'

# sha256 FILE: print the hex digest of FILE.
sha256() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d ' ' -f 1
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | cut -d ' ' -f 1
  else
    die "need sha256sum or shasum"
  fi
}

# check_build BUILD: a release's build number is a whole number above 0, written without a leading zero.
check_build() {
  case $1 in
    '' | 0* | *[!0-9]*) die "'$1' is not a release build number (a whole number above 0)" ;;
  esac
}

# check_target TARGET: a target triple, which becomes part of a file name.
check_target() {
  case $1 in
    '' | *[!a-z0-9_-]*) die "'$1' is not a target triple" ;;
  esac
}

# check_commit COMMIT: a full commit id.
check_commit() {
  case $1 in
    *[!0-9a-f]*) die "'$1' is not a full commit id" ;;
  esac
  [ ${#1} -eq 40 ] || die "'$1' is not a full commit id"
}

# host_target: print the release target this machine runs, or nothing.
host_target() {
  case "$(uname -s) $(uname -m)" in
    "Darwin arm64") echo aarch64-apple-darwin ;;
    "Linux x86_64") echo x86_64-unknown-linux-musl ;;
  esac
}

# release_keys: print the committed public keys, one per line. A line that is blank, starts with `#` or is
# minisign's `untrusted comment:` line is skipped. Anything else must be an Ed25519 minisign public key, and there
# are two at most (design/release.md, "Rotation"). No key at all prints nothing: the caller decides what that means.
release_keys() {
  [ -f "$RELEASE_KEYS" ] || die "$RELEASE_KEYS is missing"
  count=0
  while IFS= read -r line || [ -n "$line" ]; do
    case $line in
      '' | '#'* | 'untrusted comment:'*) continue ;;
    esac
    if [ ${#line} -ne 56 ] || ! printf '%s\n' "$line" | grep -Eq '^RW[A-Za-z0-9+/]{54}$'; then
      die "$RELEASE_KEYS holds a line that is not an Ed25519 minisign public key"
    fi
    count=$((count + 1))
    printf '%s\n' "$line"
  done <"$RELEASE_KEYS"
  [ "$count" -le 2 ] || die "$RELEASE_KEYS holds $count keys, and two is the most"
}

# verify_sums DIR BUILD [COMMIT]: check that DIR/SHA256SUMS.minisig is a signature of DIR/SHA256SUMS by one of the
# committed keys, and that its trusted comment names BUILD and, when COMMIT is given, that commit. The box knows
# only the build it asked for; the release workflow knows the commit too. Prints the trusted comment.
verify_sums() {
  [ -f "$1/SHA256SUMS" ] || die "$1/SHA256SUMS is missing"
  [ -f "$1/SHA256SUMS.minisig" ] || die "$1/SHA256SUMS.minisig is missing"
  keys=$(release_keys)
  [ -n "$keys" ] || die "no release public key is committed in src/release-keys.pub (design/release.md)"
  "$here/minisign.sh" -v >/dev/null
  comment=
  for key in $keys; do
    if comment=$("$here/minisign.sh" -V -Q -P "$key" -m "$1/SHA256SUMS" -x "$1/SHA256SUMS.minisig" 2>/dev/null); then
      break
    fi
    comment=
  done
  [ -n "$comment" ] || die "SHA256SUMS.minisig is not a signature of SHA256SUMS by a key in src/release-keys.pub"
  case $comment in
    "lookingglass build=$2 commit="*) ;;
    *) die "the signature is for '$comment', and this is build $2" ;;
  esac
  if [ -n "${3:-}" ] && [ "$comment" != "lookingglass build=$2 commit=$3" ]; then
    die "the signature is for '$comment', and this is commit $3"
  fi
  printf '%s\n' "$comment"
}
