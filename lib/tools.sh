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

# ---- lookingglass's own release (design/rust.md, "Distribution and trust") ------------------------------------

# lg_release_target: print the release target this machine runs, or nothing: a release is built for macOS on
# Apple silicon and for Linux on x86_64 only.
lg_release_target() {
  case "$(uname -s) $(uname -m)" in
    "Darwin arm64") echo aarch64-apple-darwin ;;
    "Linux x86_64" | "Linux amd64") echo x86_64-unknown-linux-musl ;;
  esac
}

# lg_release_bin: print where the pinned binary for this machine goes, or nothing where no release is built.
# The directory is named after the build, so a binary found there is the pinned build unless someone replaced it.
lg_release_bin() {
  _rb_target=$(lg_release_target)
  [ -n "$_rb_target" ] || return 0
  printf '%s\n' "${LG_CACHE:-$LG_ROOT/.cache}/release/lookingglass-$LG_RELEASE_BUILD-$_rb_target/lookingglass"
}

# _lg_release_is_pinned BIN: true when BIN says it is the pinned build, from the pinned commit.
_lg_release_is_pinned() {
  _rp_line=$("$1" version 2>/dev/null) || return 1
  _rp_commit=$(printf '%s' "$LG_RELEASE_COMMIT" | cut -c 1-7)
  case $_rp_line in
    "lookingglass "*" build $LG_RELEASE_BUILD ($_rp_commit "*) return 0 ;;
  esac
  return 1
}

# _lg_release_unpack TARBALL SUMSFILE DIR: check TARBALL against the pin and against the release's SHA256SUMS,
# unpack it into DIR and check that the binary inside is the pinned build. TARBALL is
# lookingglass-<build>-<target>.tar.gz, and holds one directory of the same name.
_lg_release_unpack() {
  _ru_name=$(basename "$1" .tar.gz)
  _ru_target=${_ru_name#lookingglass-"$LG_RELEASE_BUILD"-}
  case $_ru_target in
    "$_ru_name" | '' | *[!a-z0-9_-]*)
      lg_log "$_ru_name.tar.gz is not a tarball of build $LG_RELEASE_BUILD"
      return 1
      ;;
  esac
  eval "_ru_want=\${LG_RELEASE_SHA256_$(printf '%s' "$_ru_target" | tr - _):-}"
  # shellcheck disable=SC2154  # _ru_want is set by the eval above
  _lg_tools_verify "$1" 256 "$_ru_want" "$2" "$_ru_name.tar.gz" || return 1
  # The bytes are the pinned ones, so this only keeps a mistake in packing from spilling out of DIR.
  if tar -tzf "$1" | grep -Ev "^$_ru_name(/|\$)" | grep -q . || tar -tzf "$1" | grep -q '\.\.'; then
    lg_log "$_ru_name.tar.gz holds an entry outside $_ru_name/"
    return 1
  fi
  tar -xzf "$1" -C "$3" || return 1
  if ! _lg_release_is_pinned "$3/$_ru_name/lookingglass"; then
    lg_log "the binary in $_ru_name.tar.gz is not build $LG_RELEASE_BUILD from commit $LG_RELEASE_COMMIT"
    return 1
  fi
}

# _lg_release_ensure: make lg_release_bin the pinned build. Sets LG_RELEASE_BIN, empty where no release is built.
_lg_release_ensure() {
  LG_RELEASE_BIN=$(lg_release_bin)
  [ -n "$LG_RELEASE_BIN" ] || return 0
  if [ -x "$LG_RELEASE_BIN" ] && _lg_release_is_pinned "$LG_RELEASE_BIN"; then
    return 0
  fi
  _lg_tools_offline "lookingglass build $LG_RELEASE_BUILD ($LG_RELEASE_BIN)" || return 1

  _re_name=lookingglass-$LG_RELEASE_BUILD-$(lg_release_target)
  _re_dir=${LG_RELEASE_BIN%/*/*}
  _re_base=https://github.com/eddieland/lookingglass/releases/download/build-$LG_RELEASE_BUILD

  mkdir -p "$_re_dir" || return 1
  _lg_tools_sweep "$_re_dir" '.release-dl.*'
  _re_tmp=$(mktemp -d "$_re_dir/.release-dl.XXXXXX") || return 1
  lg_log "fetching lookingglass build $LG_RELEASE_BUILD ($_re_name.tar.gz)"
  if _lg_tools_fetch "$_re_base/$_re_name.tar.gz" "$_re_tmp/$_re_name.tar.gz" &&
    _lg_tools_fetch "$_re_base/SHA256SUMS" "$_re_tmp/SHA256SUMS" &&
    _lg_release_unpack "$_re_tmp/$_re_name.tar.gz" "$_re_tmp/SHA256SUMS" "$_re_tmp" &&
    rm -rf "${_re_dir:?}/$_re_name" &&
    mv "$_re_tmp/$_re_name" "$_re_dir/$_re_name"; then
    rm -rf "$_re_tmp"
    # Earlier builds: nothing runs from this directory yet, so nothing can still be using one.
    find "$_re_dir" -mindepth 1 -maxdepth 1 -name 'lookingglass-*' ! -name "$_re_name" -exec rm -rf {} + \
      2>/dev/null || :
    lg_log "installed lookingglass build $LG_RELEASE_BUILD into $_re_dir"
    return 0
  fi
  rm -rf "$_re_tmp"
  lg_log "could not install lookingglass build $LG_RELEASE_BUILD from $_re_base/$_re_name.tar.gz"
  return 1
}

# lg_tools_ensure: check the prerequisites, download and verify Caddy, Node and the pinned lookingglass release if
# they are missing, then set and export LG_CADDY, LG_NODE and LG_RELEASE_BIN and put Node's bin dir first on PATH.
# Idempotent; dies with the reason when Caddy or Node cannot be had. The release is not needed by any command yet,
# so failing to get it is logged, LG_RELEASE_BIN is left empty and doctor reports it.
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
  if ! _lg_release_ensure; then
    lg_log "carrying on without lookingglass build $LG_RELEASE_BUILD: every command still runs as shell"
    LG_RELEASE_BIN=''
  fi

  case :$PATH: in
    *":${LG_NODE%/*}:"*) ;;
    *) PATH=${LG_NODE%/*}:$PATH ;;
  esac
  export LG_BIN LG_CACHE LG_CADDY LG_NODE LG_RELEASE_BIN PATH
}
