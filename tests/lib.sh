#!/bin/sh
# Shared by every tests/*.sh: source it, run checks, end with `t_summary`.
#
#   ok DESC / fail DESC          record one result
#   check DESC CMD…              ok when CMD succeeds
#   check_fails DESC CMD…        ok when CMD fails
#   t_skip DESC                  say that a check was not run, and why
#   t_tmpdir                     make a temp dir, removed on exit; sets T_TMP
#   t_conf [KEY=VALUE…]          write a test config into T_TMP; exports LG_ROOT, LG_CONF, LG_STATE
#   t_port                       print a free port on 127.0.0.1
#   t_kill_later PID             have the exit trap stop PID and its children
#   t_summary                    print the fail count; returns 1 if anything failed
#
# Tests never touch the real config, the real state directory or the service: everything goes through LG_CONF
# and LG_STATE in a temp dir. Downloads are the exception: LG_CACHE and LG_BIN keep their defaults, so the
# pinned tools are fetched once and reused.

T_ROOT=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
T_FAILS=0
T_TMP=
T_PIDS=

ok() { printf 'ok    %s\n' "$1"; }

fail() {
  printf 'FAIL  %s\n' "$1"
  T_FAILS=$((T_FAILS + 1))
}

t_skip() { printf 'skip  %s\n' "$1"; }

check() {
  _t_desc=$1
  shift
  if "$@" >/dev/null 2>&1; then ok "$_t_desc"; else fail "$_t_desc"; fi
}

check_fails() {
  _t_desc=$1
  shift
  if "$@" >/dev/null 2>&1; then fail "$_t_desc"; else ok "$_t_desc"; fi
}

# t_summary: the last line of a test file.
t_summary() {
  if [ "$T_FAILS" -gt 0 ]; then
    printf '%s check(s) failed\n' "$T_FAILS"
    return 1
  fi
  printf 'all checks passed\n'
}

# _t_tree PID: print PID and its descendants on one line.
_t_tree() {
  ps -A -o pid,ppid | awk -v root="$1" '
    $1 ~ /^[0-9]+$/ { pp[$1] = $2 }
    END {
      want[root] = 1; changed = 1
      while (changed) {
        changed = 0
        for (p in pp) if (!(p in want) && (pp[p] in want)) { want[p] = 1; changed = 1 }
      }
      for (p in want) printf "%s ", p
    }'
}

# _t_cleanup: the exit trap. Stops what the test started, then removes the temp dir.
_t_cleanup() {
  for _t_pid in $T_PIDS; do
    _t_all=$(_t_tree "$_t_pid")
    # shellcheck disable=SC2086  # a list of pids
    kill -s TERM $_t_all 2>/dev/null || :
  done
  if [ -n "$T_PIDS" ]; then
    sleep 1
    for _t_pid in $T_PIDS; do
      _t_all=$(_t_tree "$_t_pid")
      # shellcheck disable=SC2086
      kill -s KILL $_t_all 2>/dev/null || :
    done
  fi
  [ -z "$T_TMP" ] || rm -rf "$T_TMP"
}

# t_kill_later PID: stop PID and its children when the test exits, however it exits.
t_kill_later() {
  T_PIDS="$T_PIDS $1"
}

# t_tmpdir: sets T_TMP to a new directory that is removed on exit. The path is kept short, because a unix
# socket path is limited to about 100 bytes.
t_tmpdir() {
  T_TMP=$(mktemp -d "${TMPDIR:-/tmp}/lg.XXXXXX") || exit 1
  # Resolve symlinks (/tmp on macOS), so paths compare equal to what the tools print.
  T_TMP=$(CDPATH='' cd -- "$T_TMP" && pwd -P)
  trap _t_cleanup EXIT
  trap 'exit 130' INT TERM HUP
}

# t_port: print a port on 127.0.0.1 that nothing listens on right now.
t_port() {
  _t_port=$((20000 + ($$ * 13 + $(date +%s)) % 20000))
  _t_n=0
  while [ "$_t_n" -lt 50 ]; do
    _t_rc=0
    curl -q -s -o /dev/null --max-time 2 "http://127.0.0.1:$_t_port/" || _t_rc=$?
    # 7: connection refused, so the port is free.
    if [ "$_t_rc" -eq 7 ]; then
      printf '%s\n' "$_t_port"
      return 0
    fi
    _t_port=$((_t_port + 1))
    _t_n=$((_t_n + 1))
  done
  return 1
}

# t_conf [KEY=VALUE…]: write $T_TMP/lookingglass.conf and point the environment at it. The values are written
# single-quoted, so they may contain anything but a newline. Defaults: one allowed login, the fixture vault, a
# TCP listener on a free port and a socket path inside T_TMP.
# The HTTP server the suites run against: HTTP_BACKEND as the suite was started with, caddy by default. Read once
# here, because loading a config sets HTTP_BACKEND from the file. With rust, LG_HTTP_BIN is the binary to run.
T_HTTP_BACKEND=${HTTP_BACKEND:-caddy}
case $T_HTTP_BACKEND in
  caddy) ;;
  rust)
    [ -x "${LG_HTTP_BIN:-}" ] || {
      echo "HTTP_BACKEND=rust needs LG_HTTP_BIN, the lookingglass binary to serve with" >&2
      exit 2
    }
    export LG_HTTP_BIN
    ;;
  *)
    echo "HTTP_BACKEND must be caddy or rust (got '$T_HTTP_BACKEND')" >&2
    exit 2
    ;;
esac

t_conf() {
  [ -n "$T_TMP" ] || t_tmpdir
  LG_ROOT=$T_ROOT
  LG_CONF=$T_TMP/lookingglass.conf
  LG_STATE=$T_TMP/state
  export LG_ROOT LG_CONF LG_STATE
  {
    printf "ALLOWED_LOGINS='someone@example.com'\n"
    printf "VAULT_PATH='%s'\n" "$T_ROOT/tests/fixture-vault"
    printf "LISTEN='tcp'\n"
    printf "PORT='%s'\n" "$(t_port)"
    printf "SOCKET_PATH='%s'\n" "$T_TMP/caddy.sock"
    printf "HTTP_BACKEND='%s'\n" "$T_HTTP_BACKEND"
    for _t_kv in "$@"; do
      printf "%s='%s'\n" "${_t_kv%%=*}" "$(printf '%s' "${_t_kv#*=}" | sed "s/'/'\\\\''/g")"
    done
  } >"$LG_CONF"
}
