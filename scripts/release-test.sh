#!/bin/sh
# Checks the release scripts against each other: package, sign and verify, and every refusal that guards a release.
# `make test-release` runs it, here and in CI on both release platforms.
#
# The keys are throwaway pairs made in a temporary directory, and LG_RELEASE_KEYS points the scripts at them: the
# committed src/release-keys.pub is never read, and no real key is involved. The binary is a stand-in that only
# answers `version`. LG_RELEASE_TEST_BIN=<path> packs a real binary instead, built for this machine from a clean,
# full checkout.
set -eu

here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 130' INT TERM
unset MINISIGN_SECRET_KEY MINISIGN_PASSWORD GITHUB_ACTIONS
failed=0
commit=0123456789abcdef0123456789abcdef01234567

case "$(uname -s) $(uname -m)" in
  "Darwin arm64") host=aarch64-apple-darwin other=x86_64-unknown-linux-musl ;;
  "Linux x86_64") host=x86_64-unknown-linux-musl other=aarch64-apple-darwin ;;
  *)
    echo "release-test.sh: no release target runs on $(uname -s) $(uname -m)" >&2
    exit 1
    ;;
esac

ok() {
  echo "ok    $1"
}

fail() {
  echo "FAIL  $1" >&2
  failed=1
}

# passes <what> <command>...: the command succeeds.
passes() {
  what=$1
  shift
  if "$@" >"$work/out" 2>&1; then
    ok "$what"
  else
    fail "$what: failed"
    sed 's/^/      /' "$work/out" >&2
  fi
}

# refuses <what> <words> <command>...: the command fails, and says <words>, in one line on standard error.
refuses() {
  what=$1 words=$2
  shift 2
  if "$@" >"$work/out" 2>"$work/err"; then
    fail "$what: succeeded"
  elif ! grep -Fq -- "$words" "$work/err"; then
    fail "$what: failed without saying '$words'"
    sed 's/^/      /' "$work/err" >&2
  elif [ "$(wc -l <"$work/err" | tr -d ' ')" -ne 1 ]; then
    fail "$what: said more than one line"
    sed 's/^/      /' "$work/err" >&2
  else
    ok "$what"
  fi
}

# The binary: a real one if given, or a stand-in that says it is build 7.
if [ -n "${LG_RELEASE_TEST_BIN:-}" ]; then
  bin=$LG_RELEASE_TEST_BIN
  build=$("$bin" version | sed -n 's/^lookingglass [^ ]* build \([0-9][0-9]*\) (.*/\1/p')
else
  bin=$work/lookingglass
  build=7
  printf '%s\n' '#!/bin/sh' 'echo "lookingglass 0.1.0 build 7 (0123456 2026-12-18)"' >"$bin"
  chmod 755 "$bin"
fi
dirty=$work/dirty
printf '%s\n' '#!/bin/sh' 'echo "lookingglass 0.1.0 build 0 (0123456-dirty 2026-12-18)"' >"$dirty"
chmod 755 "$dirty"

# Two throwaway key pairs with passphrases, as `minisign -G` makes them. KEY_A and KEY_B are the public lines.
"$here/minisign.sh" -v >/dev/null
for pair in a b; do
  printf 'passphrase %s\npassphrase %s\n' "$pair" "$pair" |
    "$here/minisign.sh" -G -p "$work/$pair.pub" -s "$work/$pair.key" >/dev/null 2>&1
done
KEY_A=$(sed -n 2p "$work/a.pub")
KEY_B=$(sed -n 2p "$work/b.pub")
export LG_RELEASE_KEYS="$work/keys"
cp "$work/a.pub" "$LG_RELEASE_KEYS"

# sign_as <pair> <passphrase> <arguments of release-sign.sh>...
sign_as() {
  pair=$1 passphrase=$2
  shift 2
  MINISIGN_SECRET_KEY=$(cat "$work/$pair.key") MINISIGN_PASSWORD=$passphrase "$here/release-sign.sh" "$@"
}

# fresh <dir>: a directory holding the two packed tarballs and nothing else.
fresh() {
  mkdir "$1"
  cp "$work/packed/"*.tar.gz "$1/"
}

# ---- package ----

refuses "package: a binary from modified sources" "modified sources" \
  "$here/release-package.sh" "$host" "$dirty" "$work/none" "$build"
refuses "package: a binary of another build" "the release is build $((build + 1))" \
  "$here/release-package.sh" "$host" "$bin" "$work/none" "$((build + 1))"
refuses "package: build 0" "not a release build number" \
  "$here/release-package.sh" "$host" "$dirty" "$work/none" 0
passes "package: $host" "$here/release-package.sh" "$host" "$bin" "$work/packed" "$build"
passes "package: $other" "$here/release-package.sh" "$other" "$bin" "$work/packed" "$build"
if tar -tzf "$work/packed/lookingglass-$build-$host.tar.gz" | grep -Fxq "lookingglass-$build-$host/lookingglass"; then
  ok "package: the binary is at lookingglass-$build-$host/lookingglass"
else
  fail "package: the binary is not where the release layout has it"
fi

mkdir "$work/look"
tar -xzf "$work/packed/lookingglass-$build-$host.tar.gz" -C "$work/look"
share=$work/look/lookingglass-$build-$host/share
if [ "$(cat "$share/VERSION")" = "$("$bin" version)" ]; then
  ok "package: share/VERSION is the binary's version line"
else
  fail "package: share/VERSION is not the binary's version line"
fi
# shellcheck source=scripts/release-lib.sh
for path in $(me=release-test.sh && . "$here/release-lib.sh" && echo "$SHARE_PATHS"); do
  if [ -e "$share/$path" ]; then ok "package: share/ holds $path"; else fail "package: share/ lacks $path"; fi
  # A change to it must publish a release. The exception is the file a pin changes: it would publish forever.
  [ "$path" != lib/versions.sh ] || continue
  if grep -Eq "^      - $path(/\*\*)?\$" "$here/../.github/workflows/release.yml"; then
    ok "release.yml starts on $path"
  else
    fail "release.yml does not start on $path"
  fi
done

# ---- sign: what stops a release ----

fresh "$work/d1"
refuses "sign --check: no secrets" "the maintainer adds the secrets MINISIGN_SECRET_KEY and MINISIGN_PASSWORD" \
  "$here/release-sign.sh" --check
refuses "sign: no secrets" "nothing is published" \
  "$here/release-sign.sh" "$work/d1" "$build" "$commit" "$host" "$other"
refuses "sign: a key and no passphrase" "nothing is published" \
  env MINISIGN_SECRET_KEY=x "$here/release-sign.sh" "$work/d1" "$build" "$commit" "$host" "$other"
printf '# no key yet\n' >"$LG_RELEASE_KEYS"
refuses "sign --check: no committed public key" "a pull request adds the key's line to src/release-keys.pub" \
  sign_as a "passphrase a" --check
printf '%s\n' "$KEY_A" "$KEY_B" "$KEY_A" >"$LG_RELEASE_KEYS"
refuses "sign --check: three committed keys" "two is the most" sign_as a "passphrase a" --check
printf 'RWnot-a-key\n' >"$LG_RELEASE_KEYS"
refuses "sign --check: a line that is not a key" "not an Ed25519 minisign public key" sign_as a "passphrase a" --check
cp "$work/a.pub" "$LG_RELEASE_KEYS"
passes "sign --check: secrets and a committed key" sign_as a "passphrase a" --check

refuses "sign: a wrong passphrase" "MINISIGN_PASSWORD is wrong" \
  sign_as a "not the passphrase" "$work/d1" "$build" "$commit" "$host" "$other"
refuses "sign: a secret that is not the committed key's pair" "are not a pair" \
  sign_as b "passphrase b" "$work/d1" "$build" "$commit" "$host" "$other"
if [ -e "$work/d1/SHA256SUMS" ] || [ -e "$work/d1/SHA256SUMS.minisig" ]; then
  fail "sign: a refusal left a checksum file or a signature behind"
else
  ok "sign: a refusal leaves no checksum file and no signature"
fi
mkdir "$work/d2"
cp "$work/packed/lookingglass-$build-$host.tar.gz" "$work/d2/"
refuses "sign: a target that did not build" "every target must have built" \
  sign_as a "passphrase a" "$work/d2" "$build" "$commit" "$host" "$other"
fresh "$work/d3"
echo stray >"$work/d3/stray"
refuses "sign: a file that is not part of the release" "the release is 2 tarballs" \
  sign_as a "passphrase a" "$work/d3" "$build" "$commit" "$host" "$other"
fresh "$work/d4"
refuses "sign: a commit that is not a full id" "not a full commit id" \
  sign_as a "passphrase a" "$work/d4" "$build" abc1234 "$host" "$other"

# ---- sign and verify: a good release ----

fresh "$work/good"
passes "sign: a good release" sign_as a "passphrase a" "$work/good" "$build" "$commit" "$host" "$other"
if [ "$(wc -l <"$work/good/SHA256SUMS" | tr -d ' ')" -eq 2 ] &&
  grep -Fxq "trusted comment: lookingglass build=$build commit=$commit" "$work/good/SHA256SUMS.minisig"; then
  ok "sign: SHA256SUMS lists both tarballs, and the trusted comment names the build and the commit"
else
  fail "sign: SHA256SUMS or the trusted comment is not as expected"
fi
passes "verify: $host, unpacked and run" "$here/release-verify.sh" "$build" "$host" "$work/good"
passes "verify: $other with --no-run" "$here/release-verify.sh" --no-run "$build" "$other" "$work/good"
passes "verify: the commit the signature names" \
  "$here/release-verify.sh" --no-run --commit "$commit" "$build" "$host" "$work/good"
refuses "verify: signed for another commit" "and this is commit ffffffffffffffffffffffffffffffffffffffff" \
  "$here/release-verify.sh" --no-run --commit ffffffffffffffffffffffffffffffffffffffff "$build" "$host" "$work/good"
refuses "verify: --commit with a short id" "not a full commit id" \
  "$here/release-verify.sh" --no-run --commit 0123456 "$build" "$host" "$work/good"
refuses "verify: $other cannot run here" "cannot run" "$here/release-verify.sh" "$build" "$other" "$work/good"

# Rotation: with two keys committed, a release signed by either verifies.
printf '%s\n' "untrusted comment: the old key" "$KEY_B" "# the new key" "$KEY_A" >"$LG_RELEASE_KEYS"
passes "verify: two committed keys, signed by the second" "$here/release-verify.sh" "$build" "$host" "$work/good"
printf '%s\n' "$KEY_B" >"$LG_RELEASE_KEYS"
refuses "verify: signed by a key that is no longer committed" "not a signature of SHA256SUMS by a key" \
  "$here/release-verify.sh" "$build" "$host" "$work/good"
printf '# no key yet\n' >"$LG_RELEASE_KEYS"
refuses "verify: no committed key" "no release public key is committed" \
  "$here/release-verify.sh" "$build" "$host" "$work/good"
cp "$work/a.pub" "$LG_RELEASE_KEYS"

# ---- verify: what a tampered release looks like ----

# copy_of_good <dir>: the good release again, to spoil.
copy_of_good() {
  mkdir "$1"
  cp "$work/good/"* "$1/"
}
tarball=lookingglass-$build-$host.tar.gz

copy_of_good "$work/t1"
echo x >>"$work/t1/$tarball"
refuses "verify: a changed tarball" "and SHA256SUMS says" "$here/release-verify.sh" "$build" "$host" "$work/t1"

copy_of_good "$work/t2"
echo >>"$work/t2/SHA256SUMS"
refuses "verify: a changed SHA256SUMS" "not a signature of SHA256SUMS by a key" \
  "$here/release-verify.sh" "$build" "$host" "$work/t2"

copy_of_good "$work/t3"
rm "$work/t3/SHA256SUMS.minisig"
refuses "verify: no signature" "SHA256SUMS.minisig is missing" "$here/release-verify.sh" "$build" "$host" "$work/t3"

# An older release's files offered as a newer build: the names say so, and so does the signed comment.
next=$((build + 1))
mkdir "$work/t4"
cp "$work/good/SHA256SUMS" "$work/good/SHA256SUMS.minisig" "$work/t4/"
cp "$work/good/$tarball" "$work/t4/lookingglass-$next-$host.tar.gz"
refuses "verify: build $build offered as build $next" "and this is build $next" \
  "$here/release-verify.sh" "$next" "$host" "$work/t4"

# signed_with <dir> <file>: a properly signed release in <dir> whose host tarball is <file>. What follows is what
# the tarball checks are for: a release that carries a good signature and should still not be unpacked or trusted.
signed_with() {
  mkdir "$1"
  cp "$2" "$1/$tarball"
  cp "$work/packed/lookingglass-$build-$other.tar.gz" "$1/"
  sign_as a "passphrase a" "$1" "$build" "$commit" "$host" "$other" >/dev/null
}
name=lookingglass-$build-$host

mkdir -p "$work/s5/$name"
cp "$bin" "$work/s5/$name/lookingglass"
ln -s /etc/passwd "$work/s5/$name/link"
COPYFILE_DISABLE=1 tar -czf "$work/s5.tar.gz" -C "$work/s5" "$name"
signed_with "$work/t5" "$work/s5.tar.gz"
refuses "verify: a signed tarball with a symbolic link" "a link or a special file" \
  "$here/release-verify.sh" "$build" "$host" "$work/t5"

mkdir -p "$work/s6/$name" "$work/s6/elsewhere"
cp "$bin" "$work/s6/$name/lookingglass"
echo x >"$work/s6/elsewhere/file"
COPYFILE_DISABLE=1 tar -czf "$work/s6.tar.gz" -C "$work/s6" "$name" elsewhere
signed_with "$work/t6" "$work/s6.tar.gz"
refuses "verify: a signed tarball with an entry outside its directory" "which is outside $name/" \
  "$here/release-verify.sh" "$build" "$host" "$work/t6"

mkdir -p "$work/s7/$name"
cp "$dirty" "$work/s7/$name/lookingglass"
COPYFILE_DISABLE=1 tar -czf "$work/s7.tar.gz" -C "$work/s7" "$name"
signed_with "$work/t7" "$work/s7.tar.gz"
refuses "verify: a signed tarball whose binary was built from modified sources" "built from modified sources" \
  "$here/release-verify.sh" "$build" "$host" "$work/t7"

# release-pin.sh, on a copy of lib/versions.sh: the pin moves forward to a build SHA256SUMS lists, and only that.
pinned=$(sed -n 's/^LG_RELEASE_BUILD=//p' "$here/../lib/versions.sh")
next=$((pinned + 1))
cp "$here/../lib/versions.sh" "$work/versions.sh"
hex_a=$(printf '%064d' 0 | tr 0 a)
hex_b=$(printf '%064d' 0 | tr 0 b)
printf '%s  lookingglass-%s-%s.tar.gz\n' "$hex_a" "$next" "$host" "$hex_b" "$next" "$other" >"$work/pin-sums"
passes "pin: build $next" "$here/release-pin.sh" "$work/versions.sh" "$next" "$commit" "$work/pin-sums" \
  "$host" "$other"
host_var=LG_RELEASE_SHA256_$(printf '%s' "$host" | tr - _)
if grep -qx "LG_RELEASE_BUILD=$next" "$work/versions.sh" &&
  grep -qx "LG_RELEASE_COMMIT=$commit" "$work/versions.sh" &&
  grep -qx "$host_var=$hex_a" "$work/versions.sh" &&
  [ "$(grep -cv '^LG_RELEASE_' "$work/versions.sh")" -eq "$(grep -cv '^LG_RELEASE_' "$here/../lib/versions.sh")" ]; then
  ok "pin: the four lines name the new build, and nothing else changed"
else
  fail "pin: the four lines name the new build, and nothing else changed"
fi
refuses "pin: the same build again" "a pin only goes forward" \
  "$here/release-pin.sh" "$work/versions.sh" "$next" "$commit" "$work/pin-sums" "$host" "$other"
cp "$here/../lib/versions.sh" "$work/versions.sh"
refuses "pin: a build older than the pin" "a pin only goes forward" \
  "$here/release-pin.sh" "$work/versions.sh" "$((pinned - 1))" "$commit" "$work/pin-sums" "$host" "$other"
head -n 1 "$work/pin-sums" >"$work/pin-sums-host"
refuses "pin: a target SHA256SUMS does not list" "has no SHA-256 for lookingglass-$next-$other.tar.gz" \
  "$here/release-pin.sh" "$work/versions.sh" "$next" "$commit" "$work/pin-sums-host" "$host" "$other"
refuses "pin: fewer targets than the file pins" "pins 2 targets, and 1 were given" \
  "$here/release-pin.sh" "$work/versions.sh" "$next" "$commit" "$work/pin-sums" "$host"
refuses "pin: a short commit id" "is not a full commit id" \
  "$here/release-pin.sh" "$work/versions.sh" "$next" 0123456 "$work/pin-sums" "$host" "$other"
echo "LG_RELEASE_BUILD=1" >>"$work/versions.sh"
refuses "pin: a file that sets the build twice" "lines that set LG_RELEASE_BUILD, not one" \
  "$here/release-pin.sh" "$work/versions.sh" "$next" "$commit" "$work/pin-sums" "$host" "$other"

if [ "$failed" -ne 0 ]; then
  exit 1
fi
echo "release: every check as expected"
