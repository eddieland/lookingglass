#!/bin/sh
# Config loading, sourced by ./lookingglass and by the tests. Defaults match lookingglass.conf.example.

# lib/util.sh owns lg_die; this keeps the file usable when it is sourced alone.
command -v lg_die >/dev/null 2>&1 || lg_die() {
  printf 'lookingglass: %s\n' "$*" >&2
  exit 1
}

# _lg_conf_int KEY VALUE: die unless VALUE is a positive integer.
_lg_conf_int() {
  case $2 in
    '' | *[!0-9]* | 0*) lg_die "$1 must be a positive whole number in $LG_CONF (got '$2')" ;;
  esac
}

# _lg_conf_path KEY VALUE: die unless VALUE is an absolute path that is safe to print into the service files and
# the shell's own messages: no quote, backtick, brace, backslash or newline. (The rule began with the Caddyfile and
# stays, so a config that loaded before still loads, and one that did not still does not.)
_lg_conf_path() {
  _cp_nl='
'
  case $2 in
    *\"* | *\`* | *\{* | *\}* | *\\* | *"$_cp_nl"*)
      lg_die "$1 in $LG_CONF contains a quote, backtick, brace, backslash or newline"
      ;;
  esac
  case $2 in
    /*) ;;
    *) lg_die "$1 must be an absolute path in $LG_CONF (got '$2')" ;;
  esac
}

# Sets and exports every config key. Reads $LG_CONF, or lookingglass.conf in the repo root.
# A missing file or an empty ALLOWED_LOGINS is fatal: there is no safe default for who gets in.
# Each key is set to its default before the file is read, so a value in the caller's environment never stands in
# for the file. The features read their keys from the environment this leaves and never read the file; each
# applies its own rule to its keys (features/*/feature.toml), so they are exported here as the file gives them.
lg_load_config() {
  LG_CONF=${LG_CONF:-$LG_ROOT/lookingglass.conf}
  LG_STATE=${LG_STATE:-$LG_ROOT/.run}
  LG_CACHE=${LG_CACHE:-$LG_ROOT/.cache}
  LG_BIN=${LG_BIN:-$LG_ROOT/.bin}

  ALLOWED_LOGINS=
  VAULT_PATH=$HOME/vault
  EXCLUDE="digests/ .obsidian/ .trash/ templates/"
  LISTEN=auto
  AUTO_UPDATE=off
  SOCKET_PATH=$HOME/.local/state/lookingglass/caddy.sock
  PORT=8484
  TS_HTTPS_PORT=443
  NOTES_INTERVAL=900
  STATUS_INTERVAL=60
  SITE_TITLE=lookingglass
  DISK_WARN_PERCENT=15
  DISK_FAIL_PERCENT=5
  VAULT_SYNC_WARN_HOURS=24
  OPTIONAL_COLLECTORS=
  STATUS_FILE=
  SESSIONS_USERS=
  SESSIONS_NAMES=off
  SESSIONS_INTERVAL=15
  TOFU_DROP_DIR=
  TOFU_INTERVAL=60

  [ -f "$LG_CONF" ] ||
    lg_die "no config at $LG_CONF: cp lookingglass.conf.example lookingglass.conf and set ALLOWED_LOGINS"
  case $LG_CONF in
    /*) ;;
    *) LG_CONF=$PWD/$LG_CONF ;;
  esac
  # shellcheck source=/dev/null
  . "$LG_CONF"

  [ -n "$ALLOWED_LOGINS" ] ||
    lg_die "ALLOWED_LOGINS is not set in $LG_CONF (your Tailscale login, as the admin console shows it)"

  # Rebuild the allow list as "a,b": blanks around a login are dropped, and so is an empty entry.
  # set -f: a login of "*" must reach the check below, not become the file names in this directory.
  _lc_logins=
  _lc_ifs=$IFS
  IFS=,
  set -f
  for _lc_login in $ALLOWED_LOGINS; do
    IFS=$_lc_ifs
    _lc_login=$(printf '%s' "$_lc_login" | tr -d ' \t\r\n')
    [ -n "$_lc_login" ] || continue
    case $_lc_login in
      *[!A-Za-z0-9@._+-]*)
        set +f
        lg_die "ALLOWED_LOGINS in $LG_CONF: '$_lc_login' has a character outside A-Z a-z 0-9 @ . _ + -"
        ;;
    esac
    _lc_logins=${_lc_logins:+$_lc_logins,}$_lc_login
  done
  IFS=$_lc_ifs
  set +f
  [ -n "$_lc_logins" ] || lg_die "ALLOWED_LOGINS in $LG_CONF has no login in it"
  ALLOWED_LOGINS=$_lc_logins

  case $LISTEN in
    auto | unix | tcp) ;;
    *) lg_die "LISTEN must be auto, unix or tcp in $LG_CONF (got '$LISTEN')" ;;
  esac
  case $AUTO_UPDATE in
    off | notify | apply) ;;
    *) lg_die "AUTO_UPDATE must be off, notify or apply in $LG_CONF (got '$AUTO_UPDATE')" ;;
  esac
  _lg_conf_int PORT "$PORT"
  _lg_conf_int TS_HTTPS_PORT "$TS_HTTPS_PORT"
  [ "$PORT" -le 65535 ] || lg_die "PORT must be at most 65535 in $LG_CONF (got '$PORT')"
  [ "$TS_HTTPS_PORT" -le 65535 ] || lg_die "TS_HTTPS_PORT must be at most 65535 in $LG_CONF (got '$TS_HTTPS_PORT')"
  _lg_conf_int NOTES_INTERVAL "$NOTES_INTERVAL"
  _lg_conf_int STATUS_INTERVAL "$STATUS_INTERVAL"
  _lg_conf_int DISK_WARN_PERCENT "$DISK_WARN_PERCENT"
  _lg_conf_int DISK_FAIL_PERCENT "$DISK_FAIL_PERCENT"
  _lg_conf_int VAULT_SYNC_WARN_HOURS "$VAULT_SYNC_WARN_HOURS"

  _lg_conf_path VAULT_PATH "$VAULT_PATH"
  _lg_conf_path SOCKET_PATH "$SOCKET_PATH"
  [ -z "$STATUS_FILE" ] || _lg_conf_path STATUS_FILE "$STATUS_FILE"
  _lg_conf_path LG_STATE "$LG_STATE"
  case $SOCKET_PATH in
    *'|'*) lg_die "SOCKET_PATH in $LG_CONF must not contain '|'" ;;
  esac
  # sun_path holds 104 bytes on macOS and 108 on Linux, with the closing NUL.
  [ "$(printf '%s' "$SOCKET_PATH" | wc -c)" -le 103 ] ||
    lg_die "SOCKET_PATH in $LG_CONF is longer than 103 bytes, the limit for a unix socket"

  export LG_CONF LG_STATE LG_CACHE LG_BIN ALLOWED_LOGINS VAULT_PATH EXCLUDE LISTEN SOCKET_PATH PORT \
    AUTO_UPDATE TS_HTTPS_PORT \
    NOTES_INTERVAL STATUS_INTERVAL SITE_TITLE DISK_WARN_PERCENT DISK_FAIL_PERCENT VAULT_SYNC_WARN_HOURS \
    OPTIONAL_COLLECTORS STATUS_FILE SESSIONS_USERS SESSIONS_NAMES SESSIONS_INTERVAL TOFU_DROP_DIR TOFU_INTERVAL
}

# lg_listen_mode: print the transport the server listens on, "unix" or "tcp". LISTEN decides unless it is auto; then
# $LG_STATE/listen does, which the installer writes when tailscale serve cannot use the socket.
lg_listen_mode() {
  case ${LISTEN:-auto} in
    unix | tcp)
      printf '%s\n' "$LISTEN"
      return 0
      ;;
  esac
  _lm=
  if [ -f "${LG_STATE:-$LG_ROOT/.run}/listen" ]; then
    _lm=$(tr -d ' \t\r\n' <"${LG_STATE:-$LG_ROOT/.run}/listen") || _lm=
  fi
  case $_lm in
    tcp) echo tcp ;;
    *) echo unix ;;
  esac
}
