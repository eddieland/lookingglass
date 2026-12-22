#!/bin/sh
# Portable helpers, sourced by ./lookingglass, the feature builds, the collectors and the tests.
# Functions only: sourcing this file does nothing. Every function is safe under `set -eu`.
# Runs under dash and under macOS /bin/sh (bash 3.2 in POSIX mode); the GNU branches are untested on a Mac.

# ---- messages --------------------------------------------------------------------------------------------------

# lg_log MESSAGE…: one line on stderr. With LG_LOG_TS=1 (set by `serve`) the line carries a UTC time and the pid,
# because the service log has no other clock.
lg_log() {
  if [ -n "${LG_LOG_TS:-}" ]; then
    printf '%s lookingglass[%s]: %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$$" "$*" >&2
  else
    printf 'lookingglass: %s\n' "$*" >&2
  fi
}

# lg_die MESSAGE…: print the message and exit 1.
lg_die() {
  printf 'lookingglass: %s\n' "$*" >&2
  exit 1
}

# ---- process trees ---------------------------------------------------------------------------------------------

# lg_descendants PID: print PID and every descendant of it, one per line.
# A ps walk, not a process group: dash refuses `set -m` without a tty.
lg_descendants() {
  { ps -A -o pid,ppid 2>/dev/null || ps -o pid,ppid; } | awk -v root="$1" '
    $1 ~ /^[0-9]+$/ { pp[$1] = $2 }
    END {
      want[root] = 1; changed = 1
      while (changed) {
        changed = 0
        for (p in pp) if (!(p in want) && (pp[p] in want)) { want[p] = 1; changed = 1 }
      }
      for (p in want) print p
    }'
}

# lg_kill_tree SIGNAL PID: send SIGNAL to PID and all its descendants.
lg_kill_tree() {
  _kt=$(lg_descendants "$2" | tr '\n' ' ')
  # shellcheck disable=SC2086  # word splitting wanted
  [ -n "$_kt" ] && kill -s "$1" $_kt 2>/dev/null
  return 0
}

# lg_timeout SECONDS CMD [ARG…]
# Runs CMD with stdin from /dev/null. Returns CMD's status, or 124 if it was still running after SECONDS (its whole
# process tree gets TERM, then KILL 2 s later). Leaves no stray sleep. Does not need timeout(1).
lg_timeout() {
  _to_secs=$1
  shift
  "$@" </dev/null &
  _to_cmd=$!
  (
    # dash turns errexit back on in a background subshell, even when the caller ran us in a `||` list. A kill of
    # an already dead process would then end the watchdog before the KILL step and before `exit 124`.
    set +e
    trap 'exit 0' TERM
    sleep "$_to_secs"
    trap '' TERM # fired: from here on finish the kill even if told to stop
    _to_all=$(lg_descendants "$_to_cmd" | tr '\n' ' ')
    # shellcheck disable=SC2086
    kill -s TERM $_to_all 2>/dev/null
    _to_n=0
    while [ "$_to_n" -lt 2 ]; do
      # shellcheck disable=SC2086
      kill -s 0 $_to_all 2>/dev/null || break
      sleep 1
      _to_n=$((_to_n + 1))
    done
    # shellcheck disable=SC2086
    kill -s KILL $_to_all 2>/dev/null
    exit 124
    # The watchdog must not hold the caller's stdout, or `$(lg_timeout …)` would wait for its sleep.
  ) >/dev/null 2>&1 &
  _to_dog=$!
  _to_rc=0
  wait "$_to_cmd" 2>/dev/null || _to_rc=$?
  lg_kill_tree TERM "$_to_dog"
  _to_dog_rc=0
  wait "$_to_dog" 2>/dev/null || _to_dog_rc=$?
  [ "$_to_dog_rc" -eq 124 ] && _to_rc=124
  return "$_to_rc"
}

# ---- fingerprint and file times --------------------------------------------------------------------------------

# Which stat this is: GNU coreutils and busybox take -c, macOS and the BSDs take -f.
_lg_stat_kind() {
  [ -n "${_LG_STAT:-}" ] && return 0
  if stat -c '%Y' / >/dev/null 2>&1; then _LG_STAT=gnu; else _LG_STAT=bsd; fi
}

# lg_fingerprint DIR [EXCLUDED_SUBDIR…]
# Prints one token that changes when any file under DIR is added, removed, renamed, resized or gets a new mtime.
# Excluded subdirs are globs relative to DIR ("digests/", ".obsidian"), matched ignoring case; .git is always left
# out. Content is never read.
# A missing DIR is an error.
lg_fingerprint() {
  _fp_dir=$1
  shift
  [ -d "$_fp_dir" ] || return 1
  _lg_stat_kind
  _fp_n=$#
  for _fp_x in "$@"; do
    _fp_x=${_fp_x%/}
    _fp_x=${_fp_x#./}
    set -- "$@" -ipath "./$_fp_x" -o
  done
  shift "$_fp_n"
  # Now "$@" is: -ipath ./a -o -ipath ./b -o   (or empty). Case is ignored, as in features/notes/stage.sh.
  (
    cd "$_fp_dir" || exit 1
    if [ "$_LG_STAT" = gnu ]; then
      find . \( "$@" -name .git \) -prune -o -type f -exec stat -c '%Y %s %n' {} +
    else
      find . \( "$@" -name .git \) -prune -o -type f -exec stat -f '%m %z %N' {} +
    fi
  ) | LC_ALL=C sort | cksum | awk '{ print $1 "-" $2 }'
}

# lg_now: current epoch seconds.
lg_now() { date +%s; }

# lg_mtime FILE: modification time of FILE in epoch seconds.
lg_mtime() {
  _lg_stat_kind
  if [ "$_LG_STAT" = gnu ]; then stat -c '%Y' "$1"; else stat -f '%m' "$1"; fi
}

# lg_iso EPOCH: EPOCH as ISO-8601 UTC, e.g. 2026-12-18T14:00:00Z.
# The GNU form goes first: on GNU, `date -r 0` would read a file named 0.
lg_iso() {
  date -u -d "@$1" +%Y-%m-%dT%H:%M:%SZ 2>/dev/null ||
    date -u -r "$1" +%Y-%m-%dT%H:%M:%SZ
}

# lg_now_iso: now as ISO-8601 UTC.
lg_now_iso() { date -u +%Y-%m-%dT%H:%M:%SZ; }

# ---- host facts ------------------------------------------------------------------------------------------------

# lg_uptime: seconds since boot.
lg_uptime() {
  if [ -r /proc/uptime ]; then
    _up=$(cut -d ' ' -f 1 /proc/uptime)
    printf '%s\n' "${_up%%.*}"
  else
    # macOS and BSD: "{ sec = 1766012345, usec = 123456 } Thu Dec 17 ..."
    _up=$(sysctl -n kern.boottime 2>/dev/null | sed -n 's/^{ *sec = \([0-9][0-9]*\),.*/\1/p')
    [ -n "$_up" ] || return 1
    echo $(($(date +%s) - _up))
  fi
}

# lg_disk PATH: print "free_percent free_kb total_kb" for the filesystem holding PATH.
# free_percent is what an unprivileged user can still use: avail / (used + avail).
lg_disk() {
  LC_ALL=C df -Pk "$1" 2>/dev/null | awk '
    NR > 1 {
      # The filesystem and the mount point may contain spaces: anchor on the "NN%" column.
      for (i = 4; i <= NF; i++) if ($i ~ /^[0-9]+%$/) {
        used = $(i - 2); avail = $(i - 1)
        if (used + avail <= 0) exit 1
        printf "%d %d %d\n", avail * 100 / (used + avail), avail, used + avail
        found = 1
        exit 0
      }
    }
    END { if (!found) exit 1 }'
}

# ---- checksums -------------------------------------------------------------------------------------------------

# _lg_sha BITS FILE: print the hex digest with whichever tool this box has.
_lg_sha() {
  if command -v "sha${1}sum" >/dev/null 2>&1; then
    "sha${1}sum" "$2" | cut -d ' ' -f 1
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a "$1" "$2" | cut -d ' ' -f 1
  elif command -v openssl >/dev/null 2>&1; then
    openssl dgst "-sha$1" -r "$2" | cut -d ' ' -f 1
  else
    lg_log "need sha${1}sum, shasum or openssl"
    return 1
  fi
}

# lg_sha256 FILE, lg_sha512 FILE: print the hex digest of FILE.
lg_sha256() { _lg_sha 256 "$1"; }
lg_sha512() { _lg_sha 512 "$1"; }

# ---- tailscale and the backend ---------------------------------------------------------------------------------

# lg_ts_cli: print the path of the tailscale CLI, or return 1. A launchd job's PATH has no Homebrew in it, hence
# the fixed places after PATH. LG_TAILSCALE names the CLI outright (the tests use it to stand one in).
lg_ts_cli() {
  if [ -n "${LG_TAILSCALE:-}" ]; then
    [ -x "$LG_TAILSCALE" ] || return 1
    printf '%s\n' "$LG_TAILSCALE"
    return 0
  fi
  if command -v tailscale >/dev/null 2>&1; then
    command -v tailscale
    return 0
  fi
  for _ts in /opt/homebrew/bin/tailscale /usr/local/bin/tailscale \
    /Applications/Tailscale.app/Contents/MacOS/Tailscale; do
    if [ -x "$_ts" ]; then
      printf '%s\n' "$_ts"
      return 0
    fi
  done
  return 1
}
