#!/bin/sh
# Runs the pinned minisign with the arguments given. The release scripts sign and verify through it, in the release
# workflow and on a development machine.
#
# The first run downloads the release archive for this machine into .bin/ (or $LG_BIN) and checks it against the
# SHA-256 below. minisign publishes no checksum file: it publishes a signature of each archive, made with its
# author's key. So the unpacked minisign, which the pin has just vouched for, is then asked to verify that
# signature, which shows the pinned bytes are the ones the project released. Bump the version together with its
# checksums.
#
# 0.12 and not 2.x: this needs Ed25519 only, which 0.12 signs and every minisign verifies, and 2.x was ten days old
# when this was written. A key made with `minisign -G -E` on 2.x works here (design/release.md).
set -eu

# https://github.com/jedisct1/minisign/releases. SHA-256 of each archive, computed from the download.
VERSION=0.12
SHA256_linux=9a599b48ba6eb7b1e80f12f36b94ceca7c00b7a5173c95c3efc88d9822957e73
SHA256_macos=89000b19535765f9cffc65a65d64a820f433ef6db8020667f7570e06bf6aac63
# The public key in minisign's README, which every release archive is signed with.
AUTHOR_KEY=RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3

die() {
  printf 'minisign.sh: %s\n' "$*" >&2
  exit 1
}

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

# The macOS archive holds one arm64 binary; the Linux one holds a directory per architecture.
case "$(uname -s) $(uname -m)" in
  "Darwin arm64") archive=minisign-$VERSION-macos.zip member=minisign want=$SHA256_macos ;;
  "Linux x86_64") archive=minisign-$VERSION-linux.tar.gz member=minisign-linux/x86_64/minisign want=$SHA256_linux ;;
  "Linux aarch64" | "Linux arm64")
    archive=minisign-$VERSION-linux.tar.gz member=minisign-linux/aarch64/minisign want=$SHA256_linux
    ;;
  *) die "no pinned minisign for $(uname -s) $(uname -m)" ;;
esac

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
dir=${LG_BIN:-$root/.bin}/minisign-$VERSION
bin=$dir/minisign

if [ ! -x "$bin" ]; then
  url=https://github.com/jedisct1/minisign/releases/download/$VERSION/$archive
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  fetch() {
    curl -q -fsSL --proto '=https' --tlsv1.2 --retry 2 --connect-timeout 20 --max-time 300 -o "$2" "$1" ||
      die "cannot download $1"
  }
  fetch "$url" "$tmp/$archive"
  fetch "$url.minisig" "$tmp/$archive.minisig"
  got=$(sha256 "$tmp/$archive")
  [ "$got" = "$want" ] || die "$archive is $got, and the pin says $want"
  # Only the one file is taken out, and only after the pin has matched.
  case $archive in
    *.zip) unzip -q "$tmp/$archive" "$member" -d "$tmp" ;;
    *) tar -xzf "$tmp/$archive" -C "$tmp" "$member" ;;
  esac
  chmod 755 "$tmp/$member"
  "$tmp/$member" -V -q -P "$AUTHOR_KEY" -m "$tmp/$archive" -x "$tmp/$archive.minisig" ||
    die "$archive does not carry a signature from minisign's author"
  mkdir -p "$dir"
  mv "$tmp/$member" "$bin"
  rm -rf "$tmp"
  trap - EXIT
fi

exec "$bin" "$@"
