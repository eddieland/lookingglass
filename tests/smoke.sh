#!/bin/sh
# The smoke test CI runs. Today it covers the skeleton; the SPEC.md assertions that need a real build are
# listed as "todo" at the end so the gap stays visible until they are written.
set -eu

ROOT=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
fails=0

ok() { printf 'ok    %s\n' "$1"; }
fail() {
  printf 'FAIL  %s\n' "$1"
  fails=$((fails + 1))
}
check() {
  desc=$1
  shift
  if "$@" >/dev/null 2>&1; then ok "$desc"; else fail "$desc"; fi
}
check_fails() {
  desc=$1
  shift
  if "$@" >/dev/null 2>&1; then fail "$desc"; else ok "$desc"; fi
}

# CLI
check "help exits 0" "$ROOT/lookingglass" help
check_fails "unknown command is rejected" "$ROOT/lookingglass" no-such-command

# Config
printf 'ALLOWED_LOGINS=\n' >"$TMP/empty.conf"
printf 'ALLOWED_LOGINS=someone@example.com\nPORT=9999\n' >"$TMP/good.conf"
load() {
  LG_ROOT=$ROOT LG_CONF=$1 sh -c '
    . "$LG_ROOT/lib/config.sh"
    lg_load_config
    printf "%s %s %s\n" "$ALLOWED_LOGINS" "$PORT" "$NOTES_INTERVAL"
  '
}
check_fails "missing config is fatal" load "$TMP/absent.conf"
check_fails "empty ALLOWED_LOGINS is fatal" load "$TMP/empty.conf"
if [ "$(load "$TMP/good.conf" 2>/dev/null)" = "someone@example.com 9999 900" ]; then
  ok "config overrides and defaults load"
else
  fail "config overrides and defaults load"
fi
check_fails "the example config does not pass as a real one" load "$ROOT/lookingglass.conf.example"

# Features
for dir in "$ROOT"/features/*/; do
  name=$(basename "$dir")
  for key in NAME ROUTE BUILD INTERVAL; do
    check "features/$name manifest has $key" grep -q "^$key=" "$dir/manifest"
  done
  check "features/$name build.sh is executable" test -x "$dir/build.sh"
done

# Fixture vault
check "fixture vault has an excluded digests/ note" grep -rq FIXTURE-EXCLUDED-MARKER "$ROOT/tests/fixture-vault/digests"

for t in \
  "build against tests/fixture-vault: digests/ absent from the output" \
  "Caddy on a temp port: right Tailscale-User-Login gets 200" \
  "Caddy on a temp port: wrong or missing header gets 403" \
  "status.json is valid JSON"; do
  printf 'todo  %s\n' "$t"
done

if [ "$fails" -gt 0 ]; then
  printf '%s check(s) failed\n' "$fails"
  exit 1
fi
echo "smoke: skeleton checks passed (4 spec assertions still todo)"
