#!/bin/sh
# The smoke test CI runs (`make test`). Three parts:
#
#   1. skeleton: the CLI, the config loader, the manifests and the fixture vault
#   2. the package tests: tests/core.sh, status.sh, sessions.sh, ui.sh, notes.sh, ops.sh and tofu.sh, each on its own
#   3. end to end: `lookingglass build` and `lookingglass serve` against the fixture vault, once on a 127.0.0.1
#      port and once on a unix socket, asking the running portal for what SPEC.md promises
#
# Everything runs in a temp dir through LG_CONF and LG_STATE; the real config, state, service and tailscale are
# never touched. The pinned tools and the Quartz checkout are reused from .bin/ and .cache/, so only a cold first
# run needs the network. LG_SMOKE_ONLY=skeleton|e2e runs less while working on one part.
set -u

# shellcheck source=tests/lib.sh
. "$(dirname -- "$0")/lib.sh"
ROOT=$T_ROOT
LG="$ROOT/lookingglass"
SH=${LG_TEST_SH:-sh}
ONLY=${LG_SMOKE_ONLY:-all}
MARKER=FIXTURE-EXCLUDED-MARKER
LOGIN='Tailscale-User-Login: someone@example.com'

t_tmpdir
# A unix socket path is limited to about 100 bytes and TMPDIR can be long, so the socket gets a short home.
SOCK_DIR=$(mktemp -d /tmp/lgs.XXXXXX) || exit 1
trap 'rm -rf "$SOCK_DIR"; _t_cleanup' EXIT

# is GOT WANT DESC
is() {
  if [ "$1" = "$2" ]; then ok "$3"; else fail "$3 (got '$1', want '$2')"; fi
}

# wait_for SECONDS CMD…: true as soon as CMD succeeds, false when it still fails after SECONDS.
wait_for() {
  _wf_end=$(($(date +%s) + $1))
  shift
  until "$@" >/dev/null 2>&1; do
    [ "$(date +%s)" -lt "$_wf_end" ] || return 1
    sleep 1
  done
}

# ---- 1. skeleton -----------------------------------------------------------------------------------------------

echo "# skeleton"
check "help exits 0" "$LG" help
check "help works with no config" env LG_CONF="$T_TMP/absent.conf" "$LG" help
"$LG" no-such-command >/dev/null 2>&1
is "$?" 64 "unknown command is rejected"

printf 'ALLOWED_LOGINS=\n' >"$T_TMP/empty.conf"
printf 'ALLOWED_LOGINS=someone@example.com\nPORT=9999\n' >"$T_TMP/good.conf"
load() {
  # shellcheck disable=SC2016  # the inner shell expands these
  LG_ROOT=$ROOT LG_CONF=$1 "$SH" -c '
    . "$LG_ROOT/lib/config.sh"
    lg_load_config
    printf "%s %s %s %s %s\n" "$ALLOWED_LOGINS" "$PORT" "$NOTES_INTERVAL" "$LISTEN" "$TS_HTTPS_PORT"
  '
}
check_fails "missing config is fatal" load "$T_TMP/absent.conf"
check_fails "empty ALLOWED_LOGINS is fatal" load "$T_TMP/empty.conf"
is "$(load "$T_TMP/good.conf" 2>/dev/null)" "someone@example.com 9999 900 auto 443" "config overrides and defaults load"
check_fails "the example config does not pass as a real one" load "$ROOT/lookingglass.conf.example"
check_fails "a command that needs the config refuses to run without one" \
  env LG_CONF="$T_TMP/absent.conf" LG_STATE="$T_TMP/none" "$LG" build

# install on a fresh clone: it creates the config, asks for ALLOWED_LOGINS and stops before it touches anything.
# The hooks point every service and tailscale call at nothing, in case it ever gets further than it should.
printf '#!/bin/sh\nexit 1\n' >"$T_TMP/refuse"
chmod +x "$T_TMP/refuse"
fresh_install() {
  env LG_CONF="$T_TMP/fresh.conf" LG_STATE="$T_TMP/fresh-state" LG_SERVICE_DIR="$T_TMP/fresh-units" \
    LG_LOG_DIR="$T_TMP/fresh-logs" LG_LAUNCHCTL="$T_TMP/refuse" LG_SYSTEMCTL="$T_TMP/refuse" \
    LG_LOGINCTL="$T_TMP/refuse" LG_TAILSCALE="$T_TMP/refuse" LG_OFFLINE=1 "$LG" install
}
check_fails "install with no config stops" fresh_install
check "install with no config created one from the example" cmp -s "$T_TMP/fresh.conf" "$ROOT/lookingglass.conf.example"
case $(ls -l "$T_TMP/fresh.conf" 2>/dev/null) in
  -rw-------*) ok "the new config is mode 0600" ;;
  *) fail "the new config is mode 0600" ;;
esac
check_fails "install with ALLOWED_LOGINS still unset stops" fresh_install
check_fails "install installed no service file" test -e "$T_TMP/fresh-units"

for dir in "$ROOT"/features/*/; do
  name=$(basename "$dir")
  for key in NAME ROUTE BUILD INTERVAL TITLE SUMMARY; do
    check "features/$name manifest has $key" grep -q "^$key=" "$dir/manifest"
  done
  check "features/$name build.sh is executable" test -x "$dir/build.sh"
done

check "fixture vault has an excluded digests/ note" grep -rq "$MARKER" "$ROOT/tests/fixture-vault/digests"
check_fails "no secret-looking file is tracked" git -C "$ROOT" ls-files --error-unmatch lookingglass.conf

if [ "$ONLY" = skeleton ]; then
  t_summary
  exit
fi

# ---- 2. package tests ------------------------------------------------------------------------------------------

if [ "$ONLY" = all ]; then
  echo "# package tests"
  for pkg in core status sessions ui notes ops tofu; do
    if "$SH" "$ROOT/tests/$pkg.sh" >"$T_TMP/$pkg.log" 2>&1; then
      ok "tests/$pkg.sh ($(grep -c '^ok ' "$T_TMP/$pkg.log") checks)"
    else
      fail "tests/$pkg.sh"
      # Everything but the passes: the failed checks and whatever the test printed around them.
      grep -v '^ok ' "$T_TMP/$pkg.log" | sed -e 's/^/    /' -e '200q'
    fi
  done
fi

# ---- 3. end to end ---------------------------------------------------------------------------------------------

LG_ROOT=$ROOT
export LG_ROOT
for lib in util config versions tools; do
  # shellcheck source=/dev/null
  . "$ROOT/lib/$lib.sh"
done
lg_tools_ensure
# The portal under test lists this account's real processes, and nothing more: no real session registry or
# transcript is read, because the sessions feature is pointed at a directory that does not exist.
LG_SESSIONS_CLAUDE_DIR=$T_TMP/no-claude
export LG_SESSIONS_CLAUDE_DIR

# req PATH [CURL_ARG…]: one request to the running backend. Prints the status; the body and the response headers
# land in $T_TMP/body and $T_TMP/head.
req() {
  _rq_path=$1
  shift
  : >"$T_TMP/body"
  : >"$T_TMP/head"
  lg_curl_backend "$_rq_path" -s -o "$T_TMP/body" -D "$T_TMP/head" -w '%{http_code}' "$@" 2>/dev/null
}
body_has() { grep -q -e "$1" "$T_TMP/body"; }
head_has() { tr -d '\r' <"$T_TMP/head" | grep -qi -e "$1"; }

# status_is EXPR: fetch /status.json and evaluate EXPR against it (d), with f(name) and c(id) to pick a feature
# or a check. False when the fetch fails or the body is not JSON.
status_is() {
  [ "$(req /status.json -H "$LOGIN")" = 200 ] || return 1
  "$LG_NODE" -e '
    const d = JSON.parse(require("fs").readFileSync(process.argv[1], "utf8"));
    const f = (name) => d.features.find((x) => x.name === name) || {};
    const c = (id) => d.checks.find((x) => x.id === id) || {};
    process.exit(eval(process.argv[2]) ? 0 : 1);
  ' "$T_TMP/body" "$1" 2>/dev/null
}

# answers: the backend is up. Without a login the right answer is a 403.
answers() { [ "$(req /)" = 403 ]; }

# gone PID…: true when none of the processes exists any more.
gone() {
  for _g in "$@"; do
    kill -s 0 "$_g" 2>/dev/null && return 1
  done
  return 0
}

# start_portal MODE: a config and a state dir of its own, a full build, then `serve` in the background.
# The vault is a copy of the fixture, so a later step can take it away without touching the repo.
start_portal() {
  mode=$1
  rm -rf "$T_TMP/vault"
  mkdir "$T_TMP/vault"
  cp -R "$ROOT/tests/fixture-vault/." "$T_TMP/vault/"
  t_conf "LISTEN=$mode" "VAULT_PATH=$T_TMP/vault" "SOCKET_PATH=$SOCK_DIR/caddy.sock" \
    NOTES_INTERVAL=2 STATUS_INTERVAL=2 "SITE_TITLE=Smoke <$mode> & co"
  LG_STATE=$T_TMP/state-$mode
  export LG_STATE
  lg_load_config
  WWW=$LG_STATE/www

  "$LG" build >"$T_TMP/build-$mode.log" 2>&1
  is "$?" 0 "$mode: lookingglass build exits 0"
  for want in site notes sessions status; do
    check "$mode: build reports ok for $want" grep -Eq "^ok +$want( |\$)" "$T_TMP/build-$mode.log"
  done

  "$LG" serve >"$T_TMP/serve-$mode.log" 2>&1 &
  SERVE_PID=$!
  t_kill_later "$SERVE_PID"
  if wait_for 90 answers; then
    ok "$mode: serve answers"
  else
    fail "$mode: serve answers within 90 s"
    sed -e 's/^/    /' -e '40q' "$T_TMP/serve-$mode.log"
  fi
}

# stop_portal: TERM, then nothing of the tree may be left.
stop_portal() {
  _sp_tree=$(lg_descendants "$SERVE_PID" | tr '\n' ' ')
  kill -s TERM "$SERVE_PID" 2>/dev/null
  wait "$SERVE_PID" 2>/dev/null
  is "$?" 0 "$mode: serve exits 0 on TERM"
  # shellcheck disable=SC2086  # a list of pids
  if wait_for 10 gone $_sp_tree; then
    ok "$mode: no process of the tree is left"
  else
    fail "$mode: no process of the tree is left"
  fi
  check_fails "$mode: serve.pid is removed" test -e "$LG_STATE/serve.pid"
  check_fails "$mode: no build lock or half-built directory is left" \
    sh -c 'ls -d "$1"/build/*.lock "$1"/www/*/tmp.* 2>/dev/null | grep -q .' sh "$LG_STATE"
}

# The checks both transports must pass.
common_checks() {
  # The build itself: the excluded folder never reaches the output.
  out=$WWW/notes/current
  check "$mode: notes are built" test -f "$out/index.html"
  check "$mode: the fixture's notes are in the build" test -f "$out/reading-list.html" -a -f "$out/projects/garden.html"
  check_fails "$mode: no digests folder in the built notes" test -e "$out/digests"
  check_fails "$mode: no file of the build is named after the excluded note" \
    sh -c 'find "$1/" | grep -q -e digests -e 2026-01-01' sh "$out"
  check_fails "$mode: $MARKER is nowhere in the built notes" grep -rq "$MARKER" "$out/"
  check_fails "$mode: $MARKER is nowhere in the state directory" grep -rq "$MARKER" "$LG_STATE"

  # Auth.
  is "$(req / -H "$LOGIN")" 200 "$mode: / with the right Tailscale-User-Login is 200"
  check "$mode: / is the landing page, with a card per feature" \
    grep -q 'data-feature="notes".*' "$T_TMP/body"
  check "$mode: SITE_TITLE is escaped on the page" body_has "Smoke &lt;$mode&gt; &amp; co"
  check "$mode: pages carry the portal Content-Security-Policy" head_has "^Content-Security-Policy: default-src 'self'"
  check "$mode: responses carry nosniff" head_has '^X-Content-Type-Options: nosniff'
  check "$mode: portal pages may not be framed" head_has '^X-Frame-Options: DENY'
  check_fails "$mode: responses carry no Server header" head_has '^Server:'
  is "$(req / -I -H "$LOGIN")" 200 "$mode: HEAD / is 200"
  is "$(req / -H 'Tailscale-User-Login: intruder@example.com')" 403 "$mode: / with a wrong login is 403"
  is "$(req /)" 403 "$mode: / with no login header is 403"
  is "$(req / -H "$LOGIN" -H "$LOGIN")" 403 "$mode: / with the header sent twice is 403"
  is "$(req / -H "$LOGIN" -H 'Tailscale-User-Login: intruder@example.com')" 403 \
    "$mode: / with the right and a wrong login is 403"
  is "$(req / -H 'Tailscale-User-Login: someone@example.com,someone@example.com')" 403 \
    "$mode: / with two logins in one header is 403"
  is "$(req / -H 'Tailscale-User-Login: Someone@example.com')" 403 "$mode: the login is compared case-sensitively"
  is "$(req /assets/lg.css)" 403 "$mode: the stylesheet is refused without a login too"
  is "$(req /status.json)" 403 "$mode: /status.json is refused without a login"
  is "$(req /notes/)" 403 "$mode: /notes/ is refused without a login"

  # The 403 page: the real page, complete in one response, with nothing of the request in it.
  is "$(req '/notes/probe-path-marker?q=probe-query-marker' -H 'Tailscale-User-Login: intruder@example.com' \
    -H 'User-Agent: probe-agent-marker')" 403 "$mode: a denied request for a deep path is 403"
  check "$mode: the 403 body is the 403 page" body_has 'You are not on the allow list'
  check "$mode: the 403 page carries its stylesheet inline" body_has '<style>'
  check_fails "$mode: the 403 page loads or links nothing" grep -Eqi '<(link|script|img|a)[ >]' "$T_TMP/body"
  check_fails "$mode: the 403 page has no request data" grep -Eqi 'intruder|probe-|example\.com' "$T_TMP/body"
  check "$mode: the 403 response has its own Content-Security-Policy" \
    head_has "^Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'"
  check "$mode: the 403 response is not cached" head_has '^Cache-Control: no-store'

  # Read-only.
  is "$(req / -X POST -H "$LOGIN")" 405 "$mode: POST / is 405"
  check "$mode: the 405 names the allowed methods" head_has '^Allow: GET, HEAD'
  is "$(req /status.json -X POST -H "$LOGIN" -d x=1)" 405 "$mode: POST /status.json is 405"
  is "$(req /notes/ -X DELETE -H "$LOGIN")" 405 "$mode: DELETE /notes/ is 405"
  is "$(req / -X POST)" 403 "$mode: POST without a login is 403, not 405"

  # Notes.
  is "$(req /notes/ -H "$LOGIN")" 200 "$mode: /notes/ is 200"
  check "$mode: /notes/ carries the notes Content-Security-Policy" \
    head_has "^Content-Security-Policy: default-src 'none'"
  check "$mode: X-Frame-Options agrees with the notes policy (same-origin frames only)" \
    head_has '^X-Frame-Options: SAMEORIGIN'
  is "$(req /notes -H "$LOGIN")" 308 "$mode: /notes redirects to /notes/"
  is "$(req /notes/reading-list -H "$LOGIN")" 200 "$mode: /notes/reading-list is 200"
  check "$mode: the note's callout is rendered as a callout" body_has 'class="callout'
  is "$(req /notes/projects/garden -H "$LOGIN")" 200 "$mode: a note in a folder is 200"
  check "$mode: a note carries the portal bar, with SITE_TITLE escaped" \
    body_has "<a class=\"lg-title\" href=\"/\" data-router-ignore=\"true\">Smoke &lt;$mode> &amp; co</a>"
  check "$mode:   and its link to the status page" body_has '<a href="/status" data-router-ignore="true">Status</a>'
  is "$(req /notes/digests/2026-01-01 -H "$LOGIN")" 404 "$mode: the excluded note is 404"
  check_fails "$mode: the 404 does not carry the marker" body_has "$MARKER"
  check "$mode: the notes 404 carries the portal bar" body_has '<div class="lg-bar">'
  is "$(req /notes/index.css -H "$LOGIN")" 200 "$mode: the notes stylesheet is served"
  is "$(req /no-such-page -H "$LOGIN")" 404 "$mode: an unknown route is 404"
  check "$mode: the 404 body is the portal's 404 page" body_has 'Nothing at this address'

  # Status.
  is "$(req /status -H "$LOGIN")" 200 "$mode: /status is 200"
  check "$mode: /status is the status page shell" body_has 'id="lg-groups"'
  is "$(req /status/ -H "$LOGIN")" 200 "$mode: /status/ is 200"
  is "$(req /assets/status.js -H "$LOGIN")" 200 "$mode: /assets/status.js is 200"
  is "$(req /assets/icon.png -H "$LOGIN")" 200 "$mode: /assets/icon.png is 200"
  is "$(req /status.json -H "$LOGIN")" 200 "$mode: /status.json is 200"
  check "$mode: /status.json is served as JSON" head_has '^Content-Type: application/json'
  check "$mode: /status.json is valid JSON with schema 1" status_is 'd.schema === 1'
  check "$mode: /status.json has the documented shape" status_is \
    'Number.isFinite(Date.parse(d.generated_at)) && d.interval === 2 && Array.isArray(d.checks) &&
    Array.isArray(d.features) && ["ok", "warn", "fail", "unknown"].includes(d.state) &&
    d.counts.ok + d.counts.warn + d.counts.fail + d.counts.unknown === d.checks.length + d.features.length'
  check "$mode: /status.json has the four always-on checks" status_is \
    '["uptime", "disk", "tailscale", "service"].every((id) => c(id).id === id)'
  check "$mode: /status.json has a features entry for notes with state ok" status_is \
    'f("notes").state === "ok" && f("notes").route === "/notes" && f("notes").count > 0 &&
    f("notes").count_unit === "pages" && Number.isFinite(Date.parse(f("notes").built_at))'
  check "$mode: the status feature does not list itself" status_is '!d.features.some((x) => x.name === "status")'
  # The build before `serve` saw no service; the scheduler's own status build must see it running.
  if wait_for 30 status_is 'c("service").state === "ok" && c("service").value === "running"'; then
    ok "$mode: the scheduler rebuilds status, which then shows the service running"
  else
    fail "$mode: the scheduler rebuilds status, which then shows the service running"
  fi
  req /status.json -H "$LOGIN" >/dev/null
  check_fails "$mode: /status.json carries no vault content" grep -Eq "$MARKER|reading-list|garden" "$T_TMP/body"

  # Sessions.
  is "$(req /sessions -H "$LOGIN")" 200 "$mode: /sessions is 200"
  check "$mode: /sessions is the list shell" body_has 'data-lgs-page="list"'
  check "$mode: /sessions carries the portal Content-Security-Policy" \
    head_has "^Content-Security-Policy: default-src 'self'"
  check_fails "$mode: /sessions has no inline script or style" \
    grep -Eqi '<script[^>]*>[^<]|<style|[[:space:]]style=|[[:space:]]on[a-z]+=' "$T_TMP/body"
  is "$(req /sessions/ -H "$LOGIN")" 200 "$mode: /sessions/ is 200"
  is "$(req '/sessions/session?id=0a1b2c3d' -H "$LOGIN")" 200 "$mode: /sessions/session?id=… is 200"
  check "$mode: it is the session shell, the same for every id" body_has 'data-lgs-page="session"'
  check_fails "$mode: the id is not echoed into the page" body_has 0a1b2c3d
  check "$mode: the session page carries the portal Content-Security-Policy" \
    head_has "^Content-Security-Policy: default-src 'self'"
  is "$(req /sessions/sessions.js -H "$LOGIN")" 200 "$mode: /sessions/sessions.js is 200"
  is "$(req /sessions/sessions.css -H "$LOGIN")" 200 "$mode: /sessions/sessions.css is 200"
  is "$(req /sessions/sessions.json -H "$LOGIN")" 200 "$mode: /sessions/sessions.json is 200"
  check "$mode: /sessions/sessions.json is served as JSON" head_has '^Content-Type: application/json'
  check "$mode: /sessions/sessions.json is valid JSON with the documented shape" "$LG_NODE" -e '
    const d = JSON.parse(require("fs").readFileSync(process.argv[1], "utf8"));
    const good = d.schema === 1 && Number.isFinite(Date.parse(d.generated_at)) && d.interval >= 10 &&
      d.sources.ps === "ok" && Array.isArray(d.groups) && d.groups.length === 1 && Array.isArray(d.ended) &&
      d.counts.sessions === d.groups[0].sessions.length;
    process.exit(good ? 0 : 1);' "$T_TMP/body"
  is "$(req /sessions.json -H "$LOGIN")" 404 "$mode: there is no copy of the sessions data at the root"
  is "$(req /sessions/sessions.json)" 403 "$mode: /sessions/sessions.json is refused without a login"
  is "$(req /sessions)" 403 "$mode: /sessions is refused without a login"
  is "$(req /sessions -X POST -H "$LOGIN")" 405 "$mode: POST /sessions is 405"
  is "$(req '/sessions/session?id=0a1b2c3d' -X POST -H "$LOGIN")" 405 "$mode: POST /sessions/session is 405"
  check "$mode: /status.json has a features entry for sessions, with its count" status_is \
    'f("sessions").state === "ok" && f("sessions").route === "/sessions" && f("sessions").count >= 0 &&
    f("sessions").count_unit === (f("sessions").count === 1 ? "session" : "sessions")'
}

if [ "$ONLY" = all ] || [ "$ONLY" = e2e ]; then
  # --- on 127.0.0.1 ---
  echo "# end to end: tcp"
  start_portal tcp
  common_checks
  # The Rust server's address type holds 127.0.0.1 only (src/web), and core.sh checks nothing listens on ::1.
  if [ "$T_HTTP_BACKEND" = caddy ]; then
    check "tcp: the Caddyfile binds 127.0.0.1 and nothing else" \
      sh -c '[ "$(grep -Ec "^[[:space:]]*bind " "$1")" = 1 ] && grep -Eq "^[[:space:]]*bind 127\.0\.0\.1$" "$1"' \
      sh "$LG_STATE/Caddyfile"
  fi
  check_fails "tcp: no socket is created" test -e "$SOCKET_PATH"

  # A failing build: the last good one keeps serving, and the status page says so.
  good=$(readlink "$WWW/notes/current")
  mv "$T_TMP/vault" "$T_TMP/vault.away"
  if wait_for 60 status_is 'f("notes").state === "fail"'; then
    ok "tcp: with the vault gone, status.json shows notes as fail"
  else
    fail "tcp: with the vault gone, status.json shows notes as fail"
  fi
  check "tcp: the failure has a reason and still names the last good build" status_is \
    'f("notes").reason === "exit" && Number.isFinite(Date.parse(f("notes").built_at)) && f("notes").count > 0 &&
    d.state === "fail"'
  is "$(readlink "$WWW/notes/current")" "$good" "tcp: the failed build left the last good one in place"
  is "$(req /notes/ -H "$LOGIN")" 200 "tcp: /notes/ still serves after the failed build"
  is "$(req /notes/reading-list -H "$LOGIN")" 200 "tcp: a note still serves after the failed build"
  check "tcp: it is the last good build that is served" body_has 'class="callout'
  is "$(req / -H "$LOGIN")" 200 "tcp: the portal still serves after the failed build"
  is "$(req /status -H "$LOGIN")" 200 "tcp: the status page still serves after the failed build"
  mv "$T_TMP/vault.away" "$T_TMP/vault"
  if wait_for 120 status_is 'f("notes").state === "ok"'; then
    ok "tcp: with the vault back, the next build succeeds and status.json shows ok"
  else
    fail "tcp: with the vault back, the next build succeeds and status.json shows ok"
  fi
  is "$(req /notes/reading-list -H "$LOGIN")" 200 "tcp: the note serves from the new build"

  stop_portal
  curl -q -s -o /dev/null --max-time 3 "http://127.0.0.1:$PORT/"
  is "$?" 7 "tcp: the port is closed after the stop"

  # --- on a unix socket ---
  echo "# end to end: unix"
  start_portal unix
  common_checks
  case $(ls -l "$SOCKET_PATH" 2>/dev/null) in
    srw-------*) ok "unix: the socket is mode 0600" ;;
    *) fail "unix: the socket is mode 0600 (got '$(ls -l "$SOCKET_PATH" 2>&1)')" ;;
  esac
  curl -q -s -o /dev/null --max-time 3 "http://127.0.0.1:$PORT/"
  is "$?" 7 "unix: nothing listens on the TCP port"
  check_fails "unix: the Caddyfile has no TCP listener" grep -Eq '^[[:space:]]*bind 127\.|^http://:[0-9]' \
    "$LG_STATE/Caddyfile"
  stop_portal
  check_fails "unix: the socket is removed after the stop" test -e "$SOCKET_PATH"
fi

t_summary
