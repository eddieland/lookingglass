#!/bin/sh
# Config loading, sourced by ./lookingglass and by the tests. Defaults match lookingglass.conf.example.

lg_die() {
  printf 'lookingglass: %s\n' "$*" >&2
  exit 1
}

# Sets and exports every config key. Reads $LG_CONF, or lookingglass.conf in the repo root.
# A missing file or an empty ALLOWED_LOGINS is fatal: there is no safe default for who gets in.
lg_load_config() {
  LG_CONF=${LG_CONF:-$LG_ROOT/lookingglass.conf}

  ALLOWED_LOGINS=
  VAULT_PATH=$HOME/vault
  EXCLUDE="digests/ .obsidian/ .trash/ templates/"
  SOCKET_PATH=$HOME/.local/state/lookingglass/caddy.sock
  PORT=8484
  NOTES_INTERVAL=900
  STATUS_INTERVAL=60
  SITE_TITLE=lookingglass
  OPTIONAL_COLLECTORS=
  STATUS_FILE=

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

  export LG_CONF ALLOWED_LOGINS VAULT_PATH EXCLUDE SOCKET_PATH PORT NOTES_INTERVAL STATUS_INTERVAL SITE_TITLE \
    OPTIONAL_COLLECTORS STATUS_FILE
}
