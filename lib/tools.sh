#!/bin/sh
# The pinned tools: Caddy into $LG_BIN, Node into $LG_CACHE/node. No sudo, no package manager.
# Each tarball is checked twice before anything is unpacked: against the value in lib/versions.sh and against the
# checksum file the project publishes. A download lands in a temp dir next to its target and is moved into place,
# so an interrupted run never leaves a half-installed tool.

# _lg_tools_fetch URL OUTFILE
# A transfer under 1 KiB/s for 60 s is given up, so a stalled download fails instead of blocking `serve` for good.
_lg_tools_fetch() {
  curl -q -fsSL --proto '=https' --tlsv1.2 --retry 2 --connect-timeout 20 --speed-limit 1024 --speed-time 60 \
    -o "$2" "$1"
}

# _lg_tools_verify FILE BITS PINNED SUMSFILE NAME
# True only when FILE's SHA-BITS digest equals PINNED and equals the line for NAME in SUMSFILE
# ("<hex>  <name>", as sha256sum writes it; a "*" before the name marks binary mode).
_lg_tools_verify() {
  _tv_got=$(_lg_sha "$2" "$1") || return 1
  _tv_pub=$(awk -v f="$5" '$2 == f || $2 == "*" f { print $1; exit }' "$4") || return 1
  if [ -z "$3" ]; then
    lg_log "no pinned checksum for $5 in lib/versions.sh"
    return 1
  fi
  if [ -z "$_tv_pub" ]; then
    lg_log "$5 is not listed in the published checksum file"
    return 1
  fi
  if [ "$_tv_got" != "$3" ]; then
    lg_log "checksum mismatch for $5 against the pinned value in lib/versions.sh"
    return 1
  fi
  if [ "$_tv_got" != "$_tv_pub" ]; then
    lg_log "checksum mismatch for $5 against the published checksum file"
    return 1
  fi
  return 0
}

# _lg_tools_platform: set _LG_OS (darwin, linux) and _LG_ARCH (arm64, x64), or return 1.
_lg_tools_platform() {
  case $(uname -s) in
    Darwin) _LG_OS=darwin ;;
    Linux) _LG_OS=linux ;;
    *)
      lg_log "unsupported OS $(uname -s): lookingglass runs on macOS and Linux"
      return 1
      ;;
  esac
  case $(uname -m) in
    arm64 | aarch64) _LG_ARCH=arm64 ;;
    x86_64 | amd64) _LG_ARCH=x64 ;;
    *)
      lg_log "unsupported CPU $(uname -m): there is a pinned Caddy and Node for arm64 and x86_64 only"
      return 1
      ;;
  esac
}

# _lg_tools_offline WHAT: refuse a download when LG_OFFLINE=1.
_lg_tools_offline() {
  [ "${LG_OFFLINE:-}" = 1 ] || return 0
  lg_log "$1 is not installed and LG_OFFLINE=1 forbids the download"
  return 1
}

# _lg_tools_sweep DIR PATTERN: drop download dirs an interrupted run left behind an hour or more ago.
_lg_tools_sweep() {
  find "$1" -maxdepth 1 -name "$2" -mmin +60 -exec rm -rf {} + 2>/dev/null || :
}

# _lg_caddy_ensure: make $LG_BIN/caddy the pinned version. Sets LG_CADDY.
_lg_caddy_ensure() {
  LG_CADDY=$LG_BIN/caddy
  if [ -x "$LG_CADDY" ] && "$LG_CADDY" version 2>/dev/null | grep -q "^v$LG_CADDY_VERSION "; then
    return 0
  fi
  _lg_tools_offline "Caddy $LG_CADDY_VERSION ($LG_CADDY)" || return 1

  # Caddy names its tarballs mac/linux and arm64/amd64.
  case $_LG_OS in
    darwin) _ce_os=mac ;;
    *) _ce_os=$_LG_OS ;;
  esac
  case $_LG_ARCH in
    x64) _ce_arch=amd64 ;;
    *) _ce_arch=$_LG_ARCH ;;
  esac
  _ce_tar=caddy_${LG_CADDY_VERSION}_${_ce_os}_${_ce_arch}.tar.gz
  _ce_base=https://github.com/caddyserver/caddy/releases/download/v$LG_CADDY_VERSION
  eval "_ce_want=\${LG_CADDY_SHA512_${_ce_os}_${_ce_arch}:-}"

  mkdir -p "$LG_BIN" || return 1
  _lg_tools_sweep "$LG_BIN" '.caddy-dl.*'
  _ce_tmp=$(mktemp -d "$LG_BIN/.caddy-dl.XXXXXX") || return 1
  lg_log "fetching Caddy $LG_CADDY_VERSION ($_ce_tar)"
  # shellcheck disable=SC2154  # _ce_want is set by the eval above
  if _lg_tools_fetch "$_ce_base/$_ce_tar" "$_ce_tmp/$_ce_tar" &&
    _lg_tools_fetch "$_ce_base/caddy_${LG_CADDY_VERSION}_checksums.txt" "$_ce_tmp/checksums.txt" &&
    _lg_tools_verify "$_ce_tmp/$_ce_tar" 512 "$_ce_want" "$_ce_tmp/checksums.txt" "$_ce_tar" &&
    # The tarball holds caddy, LICENSE and README.md: take the binary only.
    tar -xzf "$_ce_tmp/$_ce_tar" -C "$_ce_tmp" caddy &&
    chmod 755 "$_ce_tmp/caddy" &&
    "$_ce_tmp/caddy" version 2>/dev/null | grep -q "^v$LG_CADDY_VERSION " &&
    mv -f "$_ce_tmp/caddy" "$LG_CADDY"; then
    rm -rf "$_ce_tmp"
    lg_log "installed Caddy $LG_CADDY_VERSION into $LG_BIN"
    return 0
  fi
  rm -rf "$_ce_tmp"
  lg_log "could not install Caddy $LG_CADDY_VERSION from $_ce_base/$_ce_tar"
  return 1
}

# _lg_node_ensure: make $LG_CACHE/node/node-v<version>-<os>-<arch>/ the pinned Node. Sets LG_NODE.
_lg_node_ensure() {
  _ne_name=node-v$LG_NODE_VERSION-$_LG_OS-$_LG_ARCH
  _ne_dir=$LG_CACHE/node
  LG_NODE=$_ne_dir/$_ne_name/bin/node
  if [ -x "$LG_NODE" ] && [ "$("$LG_NODE" -v 2>/dev/null)" = "v$LG_NODE_VERSION" ]; then
    return 0
  fi
  _lg_tools_offline "Node $LG_NODE_VERSION ($LG_NODE)" || return 1

  # .tar.gz everywhere, so xz is not a prerequisite.
  _ne_tar=$_ne_name.tar.gz
  _ne_base=https://nodejs.org/dist/v$LG_NODE_VERSION
  eval "_ne_want=\${LG_NODE_SHA256_${_LG_OS}_${_LG_ARCH}:-}"

  mkdir -p "$_ne_dir" || return 1
  _lg_tools_sweep "$_ne_dir" '.node-dl.*'
  _ne_tmp=$(mktemp -d "$_ne_dir/.node-dl.XXXXXX") || return 1
  lg_log "fetching Node $LG_NODE_VERSION ($_ne_tar)"
  # shellcheck disable=SC2154  # _ne_want is set by the eval above
  if _lg_tools_fetch "$_ne_base/$_ne_tar" "$_ne_tmp/$_ne_tar" &&
    _lg_tools_fetch "$_ne_base/SHASUMS256.txt" "$_ne_tmp/SHASUMS256.txt" &&
    _lg_tools_verify "$_ne_tmp/$_ne_tar" 256 "$_ne_want" "$_ne_tmp/SHASUMS256.txt" "$_ne_tar" &&
    tar -xzf "$_ne_tmp/$_ne_tar" -C "$_ne_tmp" &&
    [ "$("$_ne_tmp/$_ne_name/bin/node" -v 2>/dev/null)" = "v$LG_NODE_VERSION" ] &&
    rm -rf "${_ne_dir:?}/$_ne_name" &&
    mv "$_ne_tmp/$_ne_name" "$_ne_dir/$_ne_name"; then
    rm -rf "$_ne_tmp"
    lg_log "installed Node $LG_NODE_VERSION into $_ne_dir"
    return 0
  fi
  rm -rf "$_ne_tmp"
  lg_log "could not install Node $LG_NODE_VERSION from $_ne_base/$_ne_tar"
  return 1
}

# lg_tools_ensure: check the prerequisites, download and verify Caddy and Node if they are missing, then set and
# export LG_CADDY and LG_NODE and put Node's bin dir first on PATH. Idempotent; dies with the reason on failure.
# LG_OFFLINE=1 forbids downloads: a missing tool is then an error.
lg_tools_ensure() {
  for _te in curl tar git; do
    command -v "$_te" >/dev/null 2>&1 || lg_die "$_te is required and was not found on PATH"
  done
  command -v sha256sum >/dev/null 2>&1 || command -v shasum >/dev/null 2>&1 ||
    command -v openssl >/dev/null 2>&1 ||
    lg_die "a checksum tool is required: sha256sum and sha512sum, shasum, or openssl"
  LG_BIN=${LG_BIN:-$LG_ROOT/.bin}
  LG_CACHE=${LG_CACHE:-$LG_ROOT/.cache}

  _lg_tools_platform || exit 1
  _lg_caddy_ensure || exit 1
  _lg_node_ensure || exit 1

  case :$PATH: in
    *":${LG_NODE%/*}:"*) ;;
    *) PATH=${LG_NODE%/*}:$PATH ;;
  esac
  export LG_BIN LG_CACHE LG_CADDY LG_NODE PATH
}
