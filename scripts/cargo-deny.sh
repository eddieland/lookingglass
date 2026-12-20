#!/bin/sh
# Runs the pinned cargo-deny with the arguments given: `make rust-deny` and CI's rust-deny job both come here.
#
# The first run downloads the release tarball for this machine into .bin/ (or $LG_BIN) and checks it against the
# SHA-256 below AND against the checksum file the project publishes, as lib/tools.sh does for Node and the release. It is
# never built with `cargo install`. Bump the version together with its checksums.
set -eu

# https://github.com/EmbarkStudios/cargo-deny/releases. SHA-256 of each tarball, from its .tar.gz.sha256 file.
VERSION=0.22.3
SHA256_aarch64_apple_darwin=be9bf38764d7b87998a27cd1897e507161bd6ac18fca12609cb292b6853ba4c9
SHA256_x86_64_unknown_linux_musl=f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c
SHA256_aarch64_unknown_linux_musl=7058ed596d0c395c793f8b9da2a5f9c1701bcf80988bead0e3774b30fc15b68d

die() {
  printf 'cargo-deny.sh: %s\n' "$*" >&2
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

case "$(uname -s) $(uname -m)" in
  "Darwin arm64") target=aarch64-apple-darwin want=$SHA256_aarch64_apple_darwin ;;
  "Linux x86_64") target=x86_64-unknown-linux-musl want=$SHA256_x86_64_unknown_linux_musl ;;
  "Linux aarch64" | "Linux arm64") target=aarch64-unknown-linux-musl want=$SHA256_aarch64_unknown_linux_musl ;;
  *) die "no pinned cargo-deny for $(uname -s) $(uname -m)" ;;
esac

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
name=cargo-deny-$VERSION-$target
dir=${LG_BIN:-$root/.bin}/$name
bin=$dir/cargo-deny

if [ ! -x "$bin" ]; then
  url=https://github.com/EmbarkStudios/cargo-deny/releases/download/$VERSION/$name.tar.gz
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  fetch() {
    curl -q -fsSL --proto '=https' --tlsv1.2 --retry 2 --connect-timeout 20 --max-time 300 -o "$2" "$1" ||
      die "cannot download $1"
  }
  fetch "$url" "$tmp/$name.tar.gz"
  fetch "$url.sha256" "$tmp/published"
  got=$(sha256 "$tmp/$name.tar.gz")
  [ "$got" = "$want" ] || die "$name.tar.gz is $got, and the pin says $want"
  published=$(cut -d ' ' -f 1 "$tmp/published")
  [ "$got" = "$published" ] || die "$name.tar.gz is $got, and the project publishes $published"
  # Only the one file is taken out, and only after both checks.
  tar -xzf "$tmp/$name.tar.gz" -C "$tmp" "$name/cargo-deny"
  mkdir -p "$dir"
  mv "$tmp/$name/cargo-deny" "$bin"
  rm -rf "$tmp"
  trap - EXIT
fi

exec "$bin" "$@"
