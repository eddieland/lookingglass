#!/bin/sh
# Builds /status into <outdir>: runs the collectors, each under a timeout, hands what they printed to aggregate.mjs
# (which writes status.json) and renders the page shell next to it.
# States, timestamps and counts only: never content from messages, notes or other files. aggregate.mjs enforces that.
set -eu

[ $# -eq 1 ] || {
  echo "usage: build.sh <outdir>" >&2
  exit 2
}
out=$1

here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
LG_ROOT=${LG_ROOT:-$(CDPATH='' cd -- "$here/../.." && pwd)}
: "${LG_STATE:?status: LG_STATE is not set (run this through ./lookingglass build status)}"
# The glob below is the collector order, so it must not depend on the locale.
LC_ALL=C
export LG_ROOT LG_STATE LC_ALL

# shellcheck source=lib/util.sh
. "$LG_ROOT/lib/util.sh"
# shellcheck source=lib/features.sh
. "$LG_ROOT/lib/features.sh"
# shellcheck source=lib/site.sh
. "$LG_ROOT/lib/site.sh"

timeout=${LG_COLLECTOR_TIMEOUT:-10}
cdir=${LG_COLLECTORS_DIR:-$here/collectors}
odir=${LG_COLLECTORS_OPTIONAL_DIR:-$here/collectors-optional}
self=${LG_FEATURE_NAME:-status}

mkdir -p "$out" "$LG_STATE/status"
# A killed build cannot clean up after itself.
find "$LG_STATE/status" -name 'run.*' -prune -mtime +1 -exec rm -rf {} + 2>/dev/null || :
raw=$(mktemp -d "$LG_STATE/status/run.XXXXXX")
trap 'rm -rf "$raw"' EXIT
trap 'exit 143' TERM INT HUP

seq=0
# run_collector KIND FILE: start one collector in the background. They run side by side, so a slow one costs the
# build one timeout, not one each. `ulimit -f` (512-byte blocks) stops one that prints without end.
run_collector() {
  seq=$((seq + 1))
  printf '%s\t%s\t%s\n' "$seq" "$1" "${2##*/}" >>"$raw/index"
  if [ ! -f "$2" ] || [ ! -x "$2" ]; then
    echo missing >"$raw/$seq.rc"
    return 0
  fi
  (
    rc=0
    lg_timeout "$timeout" sh -c 'ulimit -f 256 2>/dev/null; exec "$1"' sh "$2" \
      >"$raw/$seq.out" 2>"$raw/$seq.err" || rc=$?
    echo "$rc" >"$raw/$seq.rc"
  ) &
}

: >"$raw/index"
for f in "$cdir"/*; do
  # Executable regular files only, and never the README.
  [ -f "$f" ] && [ -x "$f" ] || continue
  case ${f##*/} in
    *.md | *[!A-Za-z0-9._-]*) continue ;;
  esac
  run_collector c "$f"
done

seen=
for name in ${OPTIONAL_COLLECTORS:-}; do
  case $name in
    *[!a-z0-9-]* | -*)
      echo "status: ignoring OPTIONAL_COLLECTORS entry with an unexpected name" >&2
      continue
      ;;
  esac
  case " $seen " in
    *" $name "*) continue ;;
  esac
  seen="$seen $name"
  run_collector o "$odir/$name"
done
wait

# What went wrong goes to the build log, never to the page.
while IFS='	' read -r n _ name; do
  rc=$(cat "$raw/$n.rc" 2>/dev/null || echo lost)
  [ "$rc" = 0 ] && continue
  echo "status: collector $name: $rc" >&2
  if [ -s "$raw/$n.err" ]; then head -c 2000 "$raw/$n.err" >&2; fi
done <"$raw/index"

lg_features_load
names=$(lg_features)
for name in $names; do
  [ "$name" = "$self" ] && continue
  printf '%s\t%s\t%s\n' "$name" "$(lg_feature_get "$name" ROUTE)" "$(lg_feature_get "$name" TITLE | tr '\t\n' '  ')"
done >"$raw/features"

"${LG_NODE:-node}" "$here/aggregate.mjs" \
  --raw "$raw" \
  --features "$raw/features" \
  --build-dir "$LG_STATE/build" \
  --memory "$LG_STATE/status/last_ok.json" \
  --agents "$LG_STATE/sessions/summary.json" \
  --agents-interval "${SESSIONS_INTERVAL:-15}" \
  --interval "${STATUS_INTERVAL:-60}" \
  --host "$(uname -n)" \
  --out "$out/status.json" >"$raw/result"
count=$(sed -n 's/^count=\([0-9][0-9]*\)$/\1/p' "$raw/result")

lg_site_render "$here/page/index.html" "$out/index.html" /status

if [ -n "${LG_FEATURE_META:-}" ]; then
  printf 'count=%s\ncount_unit=checks\n' "${count:-0}" >"$LG_FEATURE_META"
fi
