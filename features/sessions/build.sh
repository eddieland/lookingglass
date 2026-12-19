#!/bin/sh
# Builds /sessions into <outdir>: one `ps` call (collect-ps.sh), then sanitize.mjs, which joins it to this
# account's session registry and writes sessions.json, then the two page shells and their script and stylesheet.
# Read-only, and nothing here runs as another account. design/visibility.md is the design; AGENTS.md has the rule:
# fixed words, times, counts and checked names, never a command line, a prompt, a path or transcript text.
#
# A `ps` that fails or hangs still gives valid JSON (source "failed") and exit 0: a sessions fault must not turn
# the box red. Only a crash in the sanitiser fails the build, and then the last good page stays and goes stale.
#
# Test hooks: LG_SESSIONS_PS (a command in place of ps), LG_SESSIONS_ID (in place of id), LG_SESSIONS_CLAUDE_DIR
# (in place of ~/.claude), LG_SESSIONS_NOW (an ISO time), LG_SESSIONS_PS_TIMEOUT (seconds).
set -eu

[ $# -eq 1 ] || {
  echo "usage: build.sh <outdir>" >&2
  exit 2
}
out=$1

here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
LG_ROOT=${LG_ROOT:-$(CDPATH='' cd -- "$here/../.." && pwd)}
: "${LG_STATE:?sessions: LG_STATE is not set (run this through ./lookingglass build sessions)}"
LC_ALL=C
export LG_ROOT LG_STATE LC_ALL

# shellcheck source=lib/util.sh
. "$LG_ROOT/lib/util.sh"
# shellcheck source=lib/features.sh
. "$LG_ROOT/lib/features.sh"
# shellcheck source=lib/site.sh
. "$LG_ROOT/lib/site.sh"

# conf KEY: the value of one key of lookingglass.conf, on one line. The core exports a fixed list of keys, and
# this feature's are not on it, so they are read here. The environment is the fallback, which the tests use.
conf() {
  (
    set +eu
    if [ -n "${LG_CONF:-}" ] && [ -f "$LG_CONF" ]; then
      # shellcheck source=/dev/null
      . "$LG_CONF" >/dev/null 2>&1 || :
    fi
    eval "printf '%s' \"\${$1:-}\"" | tr '\n\t' '  '
  )
}

id_cmd=${LG_SESSIONS_ID:-id}

# The accounts whose sessions are listed, in the order the config gives them; this account alone when unset.
# Each becomes NAME:UID. A name that is not an account on this box is left out and named in the build log.
users=$(conf SESSIONS_USERS | tr ',' ' ')
[ -n "$users" ] || users=$("$id_cmd" -un)
accounts=
set -f
for name in $users; do
  case $name in
    [!A-Za-z_]* | *[!A-Za-z0-9._-]*)
      echo "sessions: ignoring a SESSIONS_USERS entry that is not an account name" >&2
      continue
      ;;
  esac
  if uid=$("$id_cmd" -u "$name" 2>/dev/null) && [ -n "$uid" ]; then
    accounts=${accounts:+$accounts,}$name:$uid
  else
    echo "sessions: SESSIONS_USERS names '$name', which is not an account on this box" >&2
  fi
done
set +f

# Names are shown only when the config says so in so many words. Unset, unreadable or misspelt is off.
case $(conf SESSIONS_NAMES | tr '[:upper:]' '[:lower:]') in
  on | yes | 1 | true) names=on ;;
  *) names=off ;;
esac
interval=$(conf SESSIONS_INTERVAL)
case $interval in
  '' | *[!0-9]* | 0*) interval=15 ;;
  ?) interval=10 ;;
esac

state=$LG_STATE/sessions
mkdir -p "$out" "$state"
chmod 700 "$state"
# A killed build cannot clean up after itself.
find "$state" -name 'run.*' -prune -mtime +1 -exec rm -rf {} + 2>/dev/null || :
raw=$(mktemp -d "$state/run.XXXXXX")
trap 'rm -rf "$raw"' EXIT
trap 'exit 143' TERM INT HUP

# `ulimit -f` (512-byte blocks) stops a listing that never ends. What ps printed about a failure is not copied
# anywhere, the build log included: error text can carry a path or a name. Its status and its size are enough.
rc=0
lg_timeout "${LG_SESSIONS_PS_TIMEOUT:-5}" sh -c 'ulimit -f 8192 2>/dev/null; exec "$1" "$2"' sh \
  "$here/collect-ps.sh" "$raw/ps" 2>"$raw/ps.err" || rc=$?
if [ "$rc" -ne 0 ]; then
  echo "sessions: the process table could not be read (status $rc, $(wc -c <"$raw/ps.err" | tr -d ' ') bytes" \
    "of error text not shown)" >&2
fi

"${LG_NODE:-node}" "$here/sanitize.mjs" \
  --ps "$raw/ps" \
  --ps-rc "$rc" \
  --accounts "$accounts" \
  --self-uid "$("$id_cmd" -u)" \
  --claude-dir "${LG_SESSIONS_CLAUDE_DIR:-$HOME/.claude}" \
  --state "$state" \
  --interval "$interval" \
  --names "$names" \
  --now "${LG_SESSIONS_NOW:-}" \
  --out "$out/sessions.json" >"$raw/result"
count=$(sed -n 's/^count=\([0-9][0-9]*\)$/\1/p' "$raw/result")

lg_site_render "$here/page/index.html" "$out/index.html" /sessions
lg_site_render "$here/page/session.html" "$out/session.html" /sessions
cp "$here/page/sessions.css" "$here/page/sessions.js" "$out/"

if [ -n "${LG_FEATURE_META:-}" ]; then
  # The core prints the count and the unit as they are, so the unit agrees with the count here.
  unit=sessions
  [ "${count:-0}" != 1 ] || unit=session
  printf 'count=%s\ncount_unit=%s\n' "${count:-0}" "$unit" >"$LG_FEATURE_META"
fi
