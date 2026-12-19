#!/bin/sh
# Builds /tofu into <outdir>: collect.mjs reads the drop directory named by TOFU_DROP_DIR and writes tofu.json and
# one file per run; the two page shells, the stylesheet and the script are copied next to them.
# With TOFU_DROP_DIR empty the feature is off (the manifest says ENABLED=no) and the core never calls this. Asked
# for by name all the same (`lookingglass build tofu`), it builds one static notice, and tofu.json says so.
set -eu

[ $# -eq 1 ] || {
  echo "usage: build.sh <outdir>" >&2
  exit 2
}
out=$1

here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
LG_ROOT=${LG_ROOT:-$(CDPATH='' cd -- "$here/../.." && pwd)}
: "${LG_STATE:?tofu: LG_STATE is not set (run this through ./lookingglass build tofu)}"
export LG_ROOT LG_STATE

# shellcheck source=lib/util.sh
. "$LG_ROOT/lib/util.sh"
# shellcheck source=lib/features.sh
. "$LG_ROOT/lib/features.sh"
# shellcheck source=lib/site.sh
. "$LG_ROOT/lib/site.sh"

# conf_get KEY: print KEY as lookingglass.conf sets it, or nothing. The core exports a fixed list of keys, and this
# feature's two are not in it, so they are read from the file here. The file is sourced in a subshell: whatever
# else it sets stays there.
conf_get() {
  [ -n "${LG_CONF:-}" ] && [ -f "$LG_CONF" ] || return 0
  (
    set +eu
    unset "$1"
    # shellcheck source=/dev/null
    . "$LG_CONF" >/dev/null 2>&1
    eval "printf '%s' \"\${$1:-}\""
  )
}

drop=$(conf_get TOFU_DROP_DIR)
interval=$(conf_get TOFU_INTERVAL)
# The manifest's rule, so that tofu.json and the scheduler agree.
case ${interval:-60} in
  *[!0-9]* | 0*) interval=60 ;;
  ?) interval=10 ;;
  *) interval=${interval:-60} ;;
esac

mkdir -p "$out" "$LG_STATE/tofu"
# The verdict reaches / and /status through the optional status check. tofu.json says whether that is on, so the
# page can say when it is not.
case " ${OPTIONAL_COLLECTORS:-} " in
  *" tofu "*) status_check=yes ;;
  *) status_check=no ;;
esac
# LG_TOFU_NOW is for the tests: the fixtures' runs have fixed times, and "stale" depends on the clock.
result=$("${LG_NODE:-node}" "$here/collect.mjs" --out "$out" --drop "$drop" --interval "$interval" \
  --check "$LG_STATE/tofu/check.json" --prev "$LG_STATE/www/${LG_FEATURE_NAME:-tofu}/current" \
  --status-check "$status_check" --now "${LG_TOFU_NOW:-}")
count=$(printf '%s\n' "$result" | sed -n 's/^count=\([0-9][0-9]*\)$/\1/p')

cp "$here/page/tofu.css" "$here/page/tofu.js" "$out/"
if [ -n "$drop" ]; then
  lg_site_render "$here/page/index.html" "$out/index.html" /tofu
  lg_site_render "$here/page/run.html" "$out/run.html" /tofu
  if [ -n "${LG_FEATURE_META:-}" ]; then
    printf 'count=%s\ncount_unit=runs\n' "${count:-0}" >"$LG_FEATURE_META"
  fi
else
  lg_site_render "$here/page/unconfigured.html" "$out/index.html" /tofu
  cp "$out/index.html" "$out/run.html"
fi
