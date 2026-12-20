#!/bin/sh
# ops tests: the service files, the tailscale serve decision table, doctor, install and uninstall.
#
# Nothing here touches the real machine. launchctl, systemctl, loginctl, journalctl and tailscale are fakes written
# into the temp dir: they play back canned state and record what they were asked to do. The backend is a fake curl
# that answers like Caddy would. Unit files are rendered into the temp dir and never loaded.
#
# LG_OPS_BIN names a lookingglass binary to run `doctor` with in place of the shell (`make rust-ops`).
set -u

ROOT=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
# shellcheck source=tests/lib.sh
. "$ROOT/tests/lib.sh"

t_tmpdir
FAKE_DIR=$T_TMP/fake
OUT=$T_TMP/out
SOCK=$T_TMP/c.sock
SH=${LG_TEST_SH:-sh}
mkdir -p "$FAKE_DIR" "$T_TMP/units" "$T_TMP/logs" "$T_TMP/linger"

# Every hook is set before anything runs, so no code path can reach the real tools.
export FAKE_DIR
export LG_TAILSCALE="$FAKE_DIR/tailscale"
export LG_LAUNCHCTL="$FAKE_DIR/launchctl"
export LG_SYSTEMCTL="$FAKE_DIR/systemctl"
export LG_LOGINCTL="$FAKE_DIR/loginctl"
export LG_JOURNALCTL="$FAKE_DIR/journalctl"
export LG_TS_PROBE="$FAKE_DIR/probe"
export LG_SERVICE_KIND=launchd
export LG_SERVICE_DIR="$T_TMP/units"
export LG_LOG_DIR="$T_TMP/logs"
export LG_LINGER_DIR="$T_TMP/linger"
export LG_INSTALL_WAIT=1
export LG_TS_TIMEOUT=10
export FAKE_BACKEND=up
export FAKE_TOOLS=0
export FAKE_BUILD_RC=0
export LG_OPS_SHELL_OUT="$T_TMP/doctor-shell.out"

# What the real service directories hold for us, to prove at the end that no test went near them.
real_units() {
  ls -l "$HOME/Library/LaunchAgents/dev.eddie.lookingglass.plist" \
    "${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/lookingglass.service" 2>&1
}
REAL_UNITS=$(real_units)

HOST=box.example.ts.net
ME=$(id -un)
PLIST=$T_TMP/units/dev.eddie.lookingglass.plist
UNIT=$T_TMP/units/lookingglass.service

# ---- the fakes ---------------------------------------------------------------------------------------------------

cat >"$FAKE_DIR/tailscale" <<'FAKE'
#!/bin/sh
# Fake tailscale. Reads: ts-status.json, serve.json, accept (one accepted thing per line: unix, tcp, off,
# unix-silent), serve.fail. Writes: calls.log (every call that is not a read), serve.json.
d=$FAKE_DIR
case "$*" in
  'status --json')
    cat "$d/ts-status.json"
    exit 0
    ;;
  'serve status --json')
    [ -f "$d/serve.fail" ] && exit 1
    cat "$d/serve.json"
    exit 0
    ;;
esac
printf '%s\n' "$*" >>"$d/calls.log"
[ "$1" = serve ] || exit 64
shift
port='' target='' off=no
for a in "$@"; do
  case $a in
    --https=*) port=${a#--https=} ;;
    --bg | --set-path=/) ;;
    off) off=yes ;;
    *) target=$a ;;
  esac
done
denied() {
  printf 'Access denied: serve config denied\n\n' >&2
  case $1 in
    unix) echo 'Serving a path or Unix socket requires root. Run this command with sudo.' >&2 ;;
    *) echo "Use 'sudo tailscale serve'." >&2 ;;
  esac
  exit 1
}
if [ "$off" = yes ]; then
  grep -qx off "$d/accept" 2>/dev/null || denied tcp
  echo '{}' >"$d/serve.json"
  exit 0
fi
case $target in
  unix:*) kind=unix ;;
  *) kind=tcp ;;
esac
if grep -qx "$kind-silent" "$d/accept" 2>/dev/null; then
  echo "Serve is not enabled on your tailnet. To enable, visit:"
  echo "         https://login.tailscale.com/f/serve?node=SECRETNODEID"
  exit 0
fi
grep -qx "$kind" "$d/accept" 2>/dev/null || denied "$kind"
printf '{"TCP":{"%s":{"HTTPS":true}},"Web":{"box.example.ts.net:%s":{"Handlers":{"/":{"Proxy":"%s"}}}}}\n' \
  "$port" "$port" "$target" >"$d/serve.json"
echo "Available within your tailnet: https://box.example.ts.net/"
exit 0
FAKE

cat >"$FAKE_DIR/launchctl" <<'FAKE'
#!/bin/sh
# Fake launchctl with the exit codes the real one gave. State: the files "loaded", "nogui", "job-state".
d=$FAKE_DIR
case $1 in
  print)
    case $2 in
      system/*)
        [ -f "$d/daemon" ] || exit 113
        printf '%s = {\n\tstate = running\n\tpid = 77\n}\n' "$2"
        ;;
      */*/*)
        [ -f "$d/loaded" ] || {
          echo "Could not find service" >&2
          exit 113
        }
        printf '%s = {\n\tstate = %s\n\tpid = 4242\n}\n' "$2" "$(cat "$d/job-state" 2>/dev/null || echo running)"
        ;;
      *)
        [ -f "$d/nogui" ] && exit 125
        echo "$2 = {}"
        ;;
    esac
    exit 0
    ;;
esac
printf '%s\n' "$*" >>"$d/launchctl.log"
case $1 in
  enable) ;;
  bootstrap)
    if [ -f "$d/loaded" ] || [ ! -f "$3" ]; then
      echo "Bootstrap failed: 5: Input/output error" >&2
      exit 5
    fi
    : >"$d/loaded"
    ;;
  bootout)
    [ -f "$d/loaded" ] || exit 3
    rm -f "$d/loaded"
    ;;
  kickstart) [ -f "$d/loaded" ] || exit 113 ;;
  *) exit 64 ;;
esac
FAKE

cat >"$FAKE_DIR/systemctl" <<'FAKE'
#!/bin/sh
# Fake `systemctl --user`. State: the files "active" and "nobus".
d=$FAKE_DIR
[ "$1" = --user ] || exit 64
shift
[ -f "$d/nobus" ] && {
  echo "Failed to connect to bus: No medium found" >&2
  exit 1
}
case $1 in
  show-environment) exit 0 ;;
  is-active)
    if [ -f "$d/active" ]; then echo active; else echo inactive && exit 3; fi
    exit 0
    ;;
  show)
    echo MainPID=4343
    exit 0
    ;;
esac
printf '%s\n' "$*" >>"$d/systemctl.log"
case $1 in
  daemon-reload | enable) ;;
  start | restart) : >"$d/active" ;;
  stop | disable) rm -f "$d/active" ;;
  *) exit 64 ;;
esac
FAKE

cat >"$FAKE_DIR/loginctl" <<'FAKE'
#!/bin/sh
# Fake loginctl. "linger" = lingering is on; "linger-allowed" = enable-linger works without root.
d=$FAKE_DIR
case $1 in
  show-user)
    if [ -f "$d/linger" ]; then echo Linger=yes; else echo Linger=no; fi
    ;;
  enable-linger)
    printf '%s\n' "$*" >>"$d/loginctl.log"
    [ -f "$d/linger-allowed" ] || exit 1
    : >"$d/linger"
    ;;
  *) exit 64 ;;
esac
FAKE

cat >"$FAKE_DIR/journalctl" <<'FAKE'
#!/bin/sh
printf '%s\n' "$*" >"$FAKE_DIR/journalctl.log"
echo "journal line"
FAKE

cat >"$FAKE_DIR/probe" <<'FAKE'
#!/bin/sh
# What the tailnet URL answers with; the URL asked for is recorded.
printf '%s\n' "$1" >>"$FAKE_DIR/probe.log"
cat "$FAKE_DIR/probe.code" 2>/dev/null || echo 403
FAKE

# The backend: a curl that answers like Caddy would for the backend's own address and runs the real curl for
# anything else. FAKE_BACKEND: up, down, open (lets everyone in), nonotes (/notes/ is 503), writable (POST is not
# refused). It is first on PATH for the driver, and so for the binary too.
mkdir -p "$FAKE_DIR/bin"
REAL_CURL=$(command -v curl)
export REAL_CURL
cat >"$FAKE_DIR/bin/curl" <<'FAKE'
#!/bin/sh
for _fk_last in "$@"; do :; done
case $_fk_last in
  http://lookingglass/* | http://127.0.0.1:*/*) ;;
  *) exec "$REAL_CURL" "$@" ;;
esac
_fk_path=/${_fk_last#http://*/}
_fk_login='' _fk_method=GET _fk_code=no
while [ $# -gt 0 ]; do
  case $1 in
    -H)
      case $2 in 'Tailscale-User-Login: '*) _fk_login=${2#Tailscale-User-Login: } ;; esac
      shift
      ;;
    -X)
      _fk_method=$2
      shift
      ;;
    -w)
      _fk_code=yes
      shift
      ;;
    -o | --max-time | --unix-socket) shift ;;
  esac
  shift
done
if [ "$FAKE_BACKEND" = down ]; then
  [ "$_fk_code" = no ] || printf 000
  exit 7
fi
_fk_status=403
if [ "$_fk_login" = someone@example.com ] || [ "$FAKE_BACKEND" = open ]; then
  _fk_status=200
  [ "$_fk_method" = GET ] || [ "$FAKE_BACKEND" = writable ] || _fk_status=405
  [ "$_fk_path" = /notes/ ] && [ "$FAKE_BACKEND" = nonotes ] && _fk_status=503
fi
if [ "$_fk_code" = yes ]; then
  printf '%s' "$_fk_status"
elif [ "$_fk_status" = 200 ] && [ "$_fk_path" = /status.json ]; then
  cat "$FAKE_DIR/status.json"
fi
exit 0
FAKE

cat >"$FAKE_DIR/caddy-old" <<'FAKE'
#!/bin/sh
echo "v2.0.0 h1:fake"
FAKE
chmod +x "$FAKE_DIR/bin/curl" "$FAKE_DIR/tailscale" "$FAKE_DIR/launchctl" "$FAKE_DIR/systemctl" "$FAKE_DIR/loginctl" \
  "$FAKE_DIR/journalctl" "$FAKE_DIR/probe" "$FAKE_DIR/caddy-old"

# The stand-in for ./lookingglass: the real libraries under `set -eu`, as the dispatcher runs them, with the fake
# backend's curl first on PATH.
cat >"$T_TMP/lg" <<'DRIVER'
#!/bin/sh
set -eu
PATH=$FAKE_DIR/bin:$PATH
for _lib in util config versions tools features service tailscale doctor install; do
  # shellcheck source=/dev/null
  . "$LG_ROOT/lib/$_lib.sh"
done
# The binary, when LG_OPS_BIN names it, runs `doctor` in place of the shell: the same checks read either. The
# shell's doctor runs first, into LG_OPS_SHELL_OUT, so run() can compare the two outputs whole.
if [ "$1" = lg_cmd_doctor ] && [ -n "${LG_OPS_BIN:-}" ]; then
  shift
  LG_OPS_BIN='' "${LG_TEST_SH:-sh}" "$0" lg_cmd_doctor "$@" >"$LG_OPS_SHELL_OUT" 2>&1 || :
  exec "$LG_OPS_BIN" doctor "$@"
fi
if [ "$FAKE_TOOLS" = 1 ]; then
  lg_tools_ensure() { echo "fake tools"; }
  lg_cmd_build() {
    echo "fake build"
    return "$FAKE_BUILD_RC"
  }
fi
_cmd=$1
shift
[ "$_cmd" = lg_cmd_install ] || lg_load_config
"$_cmd" "$@"
DRIVER

# run CMD ARGS…: runs one library function through the driver; output in $OUT, status in $RC.
run() { run_in "$ROOT" "$@"; }
# run_in CHECKOUT CMD ARGS…: the same, as if the checkout lived somewhere else.
run_in() {
  RC=0
  LG_ROOT=$1
  shift
  "$SH" "$T_TMP/lg" "$@" >"$OUT" 2>&1 || RC=$?
  LG_ROOT=$ROOT
  if [ "$1" = lg_cmd_doctor ] && [ -n "${LG_OPS_BIN:-}" ]; then
    # The age of /status.json may cross a second between the two runs.
    _ri_mask='s/generated -\{0,1\}[0-9]* s ago/generated N s ago/'
    sed "$_ri_mask" "$OUT" >"$T_TMP/doctor-rust.masked"
    sed "$_ri_mask" "$LG_OPS_SHELL_OUT" >"$T_TMP/doctor-shell.masked"
    if cmp -s "$T_TMP/doctor-shell.masked" "$T_TMP/doctor-rust.masked"; then
      ok "the binary's doctor printed what the shell's printed"
    else
      fail "the binary's doctor printed what the shell's printed"
      diff "$T_TMP/doctor-shell.masked" "$T_TMP/doctor-rust.masked" | sed 's/^/      | /'
    fi
  fi
}
rc_is() {
  if [ "$RC" -eq "$2" ]; then ok "$1 (exit $RC)"; else
    fail "$1: exit $RC, want $2"
    sed 's/^/      | /' "$OUT"
  fi
}
has() {
  if grep -q -e "$2" "$OUT"; then ok "$1"; else
    fail "$1: no '$2' in the output"
    sed 's/^/      | /' "$OUT"
  fi
}
lacks() {
  if grep -q -e "$2" "$OUT"; then
    fail "$1: '$2' is in the output"
    sed 's/^/      | /' "$OUT"
  else ok "$1"; fi
}
# calls_are DESC [LINE…]: the mutating tailscale calls so far in this case, exactly.
calls_are() {
  _ca_desc=$1
  shift
  : >"$T_TMP/want"
  for _ca_line in "$@"; do printf '%s\n' "$_ca_line" >>"$T_TMP/want"; done
  [ -f "$FAKE_DIR/calls.log" ] || : >"$FAKE_DIR/calls.log"
  if cmp -s "$T_TMP/want" "$FAKE_DIR/calls.log"; then ok "$_ca_desc"; else
    fail "$_ca_desc: tailscale was asked:"
    sed 's/^/      | /' "$FAKE_DIR/calls.log"
  fi
}
listen_is() {
  _li=$(cat "$LG_STATE/listen" 2>/dev/null || echo none)
  if [ "$_li" = "$2" ]; then ok "$1"; else fail "$1: state/listen is '$_li', want '$2'"; fi
}

# _web PORT PROXY: the serve config for one "/" mount on PORT.
_web() {
  printf '{"TCP":{"%s":{"HTTPS":true}},"Web":{"%s:%s":{"Handlers":{"/":{"Proxy":"%s"}}}}%s}\n' \
    "$1" "$HOST" "$1" "$2" "${3:-}"
}
serve_json() {
  case $1 in
    empty) echo '{}' ;;
    unix) _web "$2" "unix:$SOCK" ;;
    tcp) _web "$2" "http://127.0.0.1:18484" ;;
    foreign) _web "$2" "http://127.0.0.1:9120" ;;
    funnel) _web "$2" "http://127.0.0.1:18484" ",\"AllowFunnel\":{\"$HOST:$2\":true}" ;;
  esac
}
# _status VERSION STATE AUTHURL DNSNAME ONLINE CAPMAP CERTDOMAINS
_status() {
  printf '{"Version":"%s","BackendState":"%s","AuthURL":"%s","Self":{"DNSName":"%s","Online":%s,"CapMap":%s},' \
    "$1" "$2" "$3" "$4" "$5" "$6"
  printf '"CertDomains":%s}\n' "$7"
}
ts_status() {
  case $1 in
    running) _status "${2:-1.106.4}-t495fc46e0" Running '' "$HOST." true '{"https":null}' "[\"$HOST\"]" ;;
    loggedout) _status 1.106.4 NeedsLogin https://login.tailscale.com/a/SECRETLOGINTOKEN '' false '{}' null ;;
    nohttps) _status 1.106.4 Running '' "$HOST." true '{}' null ;;
  esac
}
# scene STATUS SERVE [ACCEPTED…]: reset the fakes to one situation, with the service loaded and running.
scene() {
  rm -f "$FAKE_DIR"/calls.log "$FAKE_DIR"/*.fail "$FAKE_DIR"/launchctl.log "$FAKE_DIR"/systemctl.log \
    "$FAKE_DIR"/loginctl.log "$FAKE_DIR"/probe.log "$FAKE_DIR"/probe.code "$FAKE_DIR"/nogui "$FAKE_DIR"/nobus \
    "$FAKE_DIR"/job-state "$FAKE_DIR"/daemon "$FAKE_DIR"/linger "$FAKE_DIR"/linger-allowed "$LG_STATE/listen"
  ts_status "$1" >"$FAKE_DIR/ts-status.json"
  serve_json "$2" "${TS_PORT:-443}" >"$FAKE_DIR/serve.json"
  shift 2
  : >"$FAKE_DIR/accept"
  for _sc in "$@"; do echo "$_sc" >>"$FAKE_DIR/accept"; done
  : >"$FAKE_DIR/loaded"
  : >"$FAKE_DIR/active"
  now=$(date -u +%Y-%m-%dT%H:%M:%SZ)
  printf '{"schema":1,"generated_at":"%s","interval":60,"state":"ok","checks":[],"features":[]}\n' "$now" \
    >"$FAKE_DIR/status.json"
}
conf() {
  t_conf LISTEN=auto PORT=18484 "SOCKET_PATH=$SOCK" "$@"
  mkdir -p "$LG_STATE"
  printf 'http://:18484 {\n\tbind 127.0.0.1\n}\n' >"$LG_STATE/Caddyfile"
}

conf
# The pinned tools, fetched once (or reused); doctor checks their versions and tailscale.sh parses JSON with Node.
# shellcheck disable=SC2016  # expanded by the inner shell
TOOLS=$(LG_ROOT=$ROOT "$SH" -c '
  for l in util config versions tools; do . "$LG_ROOT/lib/$l.sh"; done
  lg_load_config
  lg_tools_ensure >&2
  printf "%s\n%s\n" "$LG_NODE" "$LG_CADDY"')
LG_NODE=$(printf '%s\n' "$TOOLS" | sed -n 1p)
LG_CADDY=$(printf '%s\n' "$TOOLS" | sed -n 2p)
export LG_NODE LG_CADDY
if [ -x "$LG_NODE" ] && [ -x "$LG_CADDY" ]; then ok "pinned node and caddy are available"; else
  fail "pinned node and caddy are available"
  t_summary
  exit 1
fi

# ---- service files -----------------------------------------------------------------------------------------------

echo "# service files"
run lg_service_render "$T_TMP/r.plist" launchd
rc_is "the LaunchAgent renders" 0
check "the LaunchAgent runs this checkout's serve" grep -q "<string>$ROOT/lookingglass</string>" "$T_TMP/r.plist"
check "the LaunchAgent logs into LG_LOG_DIR" grep -q "<string>$T_TMP/logs/lookingglass.log</string>" "$T_TMP/r.plist"
check "the LaunchAgent restarts the job (KeepAlive)" grep -q '<key>KeepAlive</key>' "$T_TMP/r.plist"
check_fails "no template token is left in the LaunchAgent" grep -q '@[A-Z]*@' "$T_TMP/r.plist"
run lg_service_render "$T_TMP/d.plist" daemon
check "the LaunchDaemon variant names the user" grep -A1 '<key>UserName</key>' "$T_TMP/d.plist"
if command -v plutil >/dev/null 2>&1; then
  check "plutil accepts the LaunchAgent" plutil -lint "$T_TMP/r.plist"
  check "plutil accepts the LaunchDaemon variant" plutil -lint "$T_TMP/d.plist"
else
  t_skip "plutil -lint (not macOS)"
fi

# A checkout path with the characters XML and sed care about.
ODD="$T_TMP/a b&c<d>e|f"
mkdir -p "$ODD"
ln -s "$ROOT/lib" "$ODD/lib"
ln -s "$ROOT/service" "$ODD/service"
run_in "$ODD" lg_service_render "$T_TMP/odd.plist" launchd
rc_is "a checkout path with space & < > | renders" 0
check "that path is XML-escaped" grep -q 'a b&amp;c&lt;d&gt;e|f/lookingglass</string>' "$T_TMP/odd.plist"
if command -v plutil >/dev/null 2>&1; then
  check "plutil accepts it" plutil -lint "$T_TMP/odd.plist"
  if [ "$(plutil -extract WorkingDirectory raw "$T_TMP/odd.plist" 2>/dev/null)" = "$ODD" ]; then
    ok "launchd would read the path back unchanged"
  else
    fail "launchd would read the path back unchanged"
  fi
fi

run lg_service_render "$T_TMP/r.service" systemd
rc_is "the systemd unit renders" 0
check "the unit starts this checkout's serve" grep -qx "ExecStart=\"$ROOT/lookingglass\" serve" "$T_TMP/r.service"
check "the unit always restarts" grep -qx 'Restart=always' "$T_TMP/r.service"
check "the unit is wanted by default.target" grep -qx 'WantedBy=default.target' "$T_TMP/r.service"
PCT="$T_TMP/p%q"
mkdir -p "$PCT"
ln -s "$ROOT/lib" "$PCT/lib"
ln -s "$ROOT/service" "$PCT/service"
run_in "$PCT" lg_service_render "$T_TMP/pct.service" systemd
check "a % in the path is doubled for systemd" grep -q 'p%%q/lookingglass" serve' "$T_TMP/pct.service"
QUO="$T_TMP/q\"r"
mkdir -p "$QUO"
ln -s "$ROOT/lib" "$QUO/lib"
ln -s "$ROOT/service" "$QUO/service"
run_in "$QUO" lg_service_render "$T_TMP/quo.service" systemd
rc_is "a \" in the path is refused for systemd" 1

# ---- launchd flow ------------------------------------------------------------------------------------------------

echo "# launchd"
scene running empty
rm -f "$FAKE_DIR/loaded" "$PLIST"
run lg_service_install
rc_is "install on a fresh box" 0
check "the plist is in LG_SERVICE_DIR" test -f "$PLIST"
check "launchctl: enable, then bootstrap" sh -c "printf 'enable gui/%s/dev.eddie.lookingglass\nbootstrap gui/%s %s\n' \
  $(id -u) $(id -u) '$PLIST' | cmp -s - '$FAKE_DIR/launchctl.log'"
check "the log directory exists before the job starts" test -d "$T_TMP/logs"

rm -f "$FAKE_DIR/launchctl.log"
run lg_service_install
rc_is "install again, nothing changed" 0
check "launchctl: one restart, no reload" sh -c "[ \"\$(cat '$FAKE_DIR/launchctl.log')\" = \
  'kickstart -k gui/$(id -u)/dev.eddie.lookingglass' ]"

rm -f "$FAKE_DIR/launchctl.log"
echo "<!-- stale -->" >>"$PLIST"
run lg_service_install
rc_is "install with a changed plist" 0
check "launchctl: bootout, enable, bootstrap" sh -c "cut -d' ' -f1 '$FAKE_DIR/launchctl.log' | tr '\n' ' ' |
  grep -qx 'bootout enable bootstrap '"
check_fails "the stale plist was replaced" grep -q stale "$PLIST"

run lg_service_state
has "state: running with the pid" '^running 4242$'
echo "spawn scheduled" >"$FAKE_DIR/job-state"
run lg_service_state
has "state: loaded but between restarts" '^not-running -$'
rm -f "$FAKE_DIR/job-state" "$FAKE_DIR/loaded"
run lg_service_state
has "state: installed, not loaded" '^not-loaded -$'

rm -f "$FAKE_DIR/launchctl.log"
run lg_cmd_start
rc_is "start" 0
has "start reports the pid" 'running (pid 4242)'
check "start bootstraps when not loaded" grep -q '^bootstrap ' "$FAKE_DIR/launchctl.log"
rm -f "$FAKE_DIR/launchctl.log"
run lg_cmd_restart
rc_is "restart" 0
check "restart is kickstart -k" grep -q '^kickstart -k ' "$FAKE_DIR/launchctl.log"
# serve refuses to start on an invalid manifest, so restart must not take a running portal down for one.
mkdir -p "$T_TMP/badfeat/draft"
printf 'NAME=draft\nROUTE=/draft\nBUILD=./build.sh\nINTERVAL=60\nTITLE=Draft\n' >"$T_TMP/badfeat/draft/manifest"
rm -f "$FAKE_DIR/launchctl.log"
LG_FEATURES_DIR=$T_TMP/badfeat
export LG_FEATURES_DIR
run lg_cmd_restart
unset LG_FEATURES_DIR
rc_is "restart with an invalid manifest is refused" 1
has "it says why" 'a feature manifest is invalid'
check_fails "and the service was not restarted" grep -q '^kickstart' "$FAKE_DIR/launchctl.log"
rm -f "$FAKE_DIR/launchctl.log"
run lg_cmd_stop
rc_is "stop" 0
check "stop unloads the job" grep -q '^bootout ' "$FAKE_DIR/launchctl.log"
check_fails "the job is no longer loaded" test -f "$FAKE_DIR/loaded"
check "stop keeps the plist" test -f "$PLIST"
run lg_cmd_stop
rc_is "stop when already stopped" 0

# The manual LaunchDaemon variant: seen, reported, never fought with.
: >"$FAKE_DIR/daemon"
rm -f "$FAKE_DIR/launchctl.log"
run lg_service_state
has "state: the LaunchDaemon variant counts as running" '^running 77$'
run lg_service_install
rc_is "install beside a loaded LaunchDaemon" 0
check_fails "no LaunchAgent is added next to it" test -f "$PLIST"
check_fails "launchctl was not asked to change anything" test -f "$FAKE_DIR/launchctl.log"
run lg_cmd_restart
rc_is "restart cannot drive root's daemon" 1
has "it says who can" 'only root controls'
run lg_service_remove
rc_is "uninstall cannot remove root's daemon" 1
has "it prints the manual steps" 'sudo launchctl bootout system/dev.eddie.lookingglass'
rm -f "$FAKE_DIR/daemon"
cp "$T_TMP/r.plist" "$PLIST"

mkdir -p "$LG_STATE/build"
printf 'state=ok\nattempted_at=%s\nbuilt_at=%s\ncount=7\ncount_unit=pages\nreason=\n' \
  2026-12-18T14:00:00Z 2026-12-18T14:00:00Z >"$LG_STATE/build/notes.state"
printf 'state=fail\nattempted_at=2026-12-18T14:05:00Z\nbuilt_at=\ncount=\ncount_unit=\nreason=timeout\n' \
  >"$LG_STATE/build/status.state"
run lg_cmd_status
rc_is "status when stopped is non-zero" 1
has "status: service line" '^service  *not-loaded'
has "status: transport line" "^transport  *unix socket $SOCK"
has "status: a good build" '^notes  *ok last good build 2026-12-18T14:00:00Z, 7 pages'
has "status: a failed build with its reason" '^status  *FAIL (timeout) at 2026-12-18T14:05:00Z, last good build never'
: >"$FAKE_DIR/loaded"
echo tcp >"$LG_STATE/listen"
run lg_cmd_status
rc_is "status when running" 0
has "status: pid" '^service  *running (pid 4242)'
has "status: tcp transport" '^transport  *tcp 127.0.0.1:18484'
rm -f "$LG_STATE/listen" "$LG_STATE/build/notes.state" "$LG_STATE/build/status.state"

printf 'line one\nline two\n' >"$T_TMP/logs/lookingglass.log"
run lg_cmd_logs
has "logs prints the launchd log file" '^line two$'
rm -f "$T_TMP/logs/lookingglass.log"
run lg_cmd_logs
rc_is "logs with no log file yet" 1

rm -f "$FAKE_DIR/loaded" "$PLIST"
: >"$FAKE_DIR/nogui"
run lg_service_install
rc_is "install over SSH with no GUI session" 1
has "it says what to do" 'service/README.md'
rm -f "$FAKE_DIR/nogui" "$PLIST"
run lg_cmd_start
rc_is "start before install" 1
has "it points at install" 'run ./lookingglass install'

# ---- systemd flow ------------------------------------------------------------------------------------------------

echo "# systemd"
export LG_SERVICE_KIND=systemd
scene running empty
rm -f "$FAKE_DIR/active" "$UNIT"
run lg_service_install
rc_is "install" 0
check "the unit is in LG_SERVICE_DIR" test -f "$UNIT"
check "systemctl: daemon-reload, enable, restart" sh -c "cut -d' ' -f1 '$FAKE_DIR/systemctl.log' | tr '\n' ' ' |
  grep -qx 'daemon-reload enable restart '"
check "it tried to enable lingering without root" grep -q "^enable-linger $ME\$" "$FAKE_DIR/loginctl.log"
has "it prints the manual linger step" "sudo loginctl enable-linger $ME"
: >"$FAKE_DIR/linger-allowed"
run lg_service_install
lacks "no manual step when lingering could be enabled" 'sudo loginctl'
run lg_service_state
has "state: running with the pid" '^running 4343$'
run lg_cmd_stop
run lg_service_state
has "state after stop" '^not-loaded -$'
run lg_cmd_logs -f
check "logs follows the user journal" grep -qx -e '--user -u lookingglass.service -n 100 --no-pager -f' \
  "$FAKE_DIR/journalctl.log"
: >"$FAKE_DIR/nobus"
run lg_service_install
rc_is "install with no session bus" 1
has "it explains the session bus" 'XDG_RUNTIME_DIR'
rm -f "$FAKE_DIR/nobus"
run lg_service_remove
check_fails "remove deletes the unit" test -f "$UNIT"
check "remove disables the unit" grep -q '^disable --now lookingglass.service$' "$FAKE_DIR/systemctl.log"

export LG_SERVICE_KIND=plan9
run lg_cmd_start
rc_is "an unsupported OS" 1
has "it says so" 'no service manager'
export LG_SERVICE_KIND=launchd

# ---- tailscale serve: the decision table -------------------------------------------------------------------------

echo "# tailscale serve"
U="serve --bg --https=443 unix:$SOCK"
T="serve --bg --https=443 http://127.0.0.1:18484"

scene running unix
run lg_ts_serve_setup
rc_is "already ours (unix): no change" 0
calls_are "nothing was asked of tailscale"
listen_is "state/listen untouched" none
has "it prints the URL" "https://$HOST/ already points at unix:$SOCK"

scene running tcp
run lg_ts_serve_setup
rc_is "already ours (tcp) while the backend is on the socket: follow it" 0
calls_are "nothing was asked of tailscale"
listen_is "state/listen says tcp" tcp
check "the running service was restarted onto tcp" grep -q '^kickstart -k ' "$FAKE_DIR/launchctl.log"

# Under the LaunchDaemon variant only root can restart the service: say so, never claim a restart.
scene running tcp
rm -f "$FAKE_DIR/loaded"
: >"$FAKE_DIR/daemon"
run lg_ts_serve_setup
rc_is "already ours (tcp) under the LaunchDaemon variant" 0
listen_is "state/listen says tcp" tcp
has "it prints the manual restart" 'sudo launchctl kickstart -k system/dev.eddie.lookingglass'
has "it says the old transport is still live" 'still listens on the old transport'
lacks "it does not claim a restart" 'restarted the service'
check_fails "launchctl was not asked to restart anything" grep -q '^kickstart' "$FAKE_DIR/launchctl.log"

scene running foreign unix tcp off
run lg_ts_serve_setup
rc_is "a foreign handler on the port: refuse" 4
calls_are "nothing was asked of tailscale"
has "it names the handler" '/ -> proxy http://127.0.0.1:9120'
has "it suggests another port" 'TS_HTTPS_PORT'
listen_is "state/listen untouched" none

scene running empty unix tcp
run lg_ts_serve_setup
rc_is "absent, unix accepted" 0
calls_are "one call: the unix target" "$U"
listen_is "state/listen untouched" none
check "the serve config now has our socket" grep -q "unix:$SOCK" "$FAKE_DIR/serve.json"
check "the tailnet URL was probed" grep -qx "https://$HOST/" "$FAKE_DIR/probe.log"

scene running empty tcp
run lg_ts_serve_setup
rc_is "unix denied, tcp accepted" 0
calls_are "two calls: unix, then tcp" "$U" "$T"
listen_is "state/listen says tcp" tcp
check "the service was restarted onto tcp" grep -q '^kickstart -k ' "$FAKE_DIR/launchctl.log"

scene running empty
run lg_ts_serve_setup
rc_is "both denied" 2
calls_are "two calls, both refused" "$U" "$T"
has "manual step: the unix target with sudo" "sudo $LG_TAILSCALE serve --bg --https=443 unix:$SOCK"
has "manual step: the operator alternative" "sudo $LG_TAILSCALE set --operator=$ME"
listen_is "state/listen untouched" none
check_fails "the service was not restarted" test -f "$FAKE_DIR/launchctl.log"

scene loggedout empty unix tcp
run lg_ts_serve_setup
rc_is "logged out" 1
calls_are "nothing was asked of tailscale"
has "it says to log in" 'not connected (state NeedsLogin)'
lacks "the login link is not printed" 'SECRETLOGINTOKEN'

scene nohttps empty unix tcp
run lg_ts_serve_setup
rc_is "no HTTPS capability" 1
calls_are "nothing was asked of tailscale"
has "it says where to enable HTTPS" 'enable HTTPS'

scene running empty unix tcp
: >"$FAKE_DIR/serve.fail"
run lg_ts_serve_setup
rc_is "serve status fails: do not guess" 1
calls_are "nothing was asked of tailscale"

scene running empty unix tcp off
echo 502 >"$FAKE_DIR/probe.code"
run lg_ts_serve_setup
rc_is "unix accepted but tailscaled cannot open the socket (502)" 0
calls_are "unix, remove it, tcp" "$U" "serve --https=443 --set-path=/ off" "$T"
listen_is "state/listen says tcp" tcp

scene running empty unix-silent tcp
run lg_ts_serve_setup
rc_is "unix not taken up (exit 0, config unchanged): fall back to tcp" 0
calls_are "unix, then tcp" "$U" "$T"
lacks "a link in tailscale's output is hidden" 'SECRETNODEID'
has "its words are still shown" 'tailscale: Serve is not enabled'

scene running empty tcp
ts_status running 1.92.5 >"$FAKE_DIR/ts-status.json"
run lg_ts_serve_setup
rc_is "Tailscale older than 1.94: no unix target" 0
calls_are "one call: tcp" "$T"

conf LISTEN=unix
scene running empty tcp
run lg_ts_serve_setup
rc_is "LISTEN=unix, denied" 2
calls_are "one call: unix only" "$U"
lacks "no TCP fallback is offered" 'set --operator'
scene running tcp unix
run lg_ts_serve_setup
rc_is "LISTEN=unix over our own tcp handler: replace it" 0
calls_are "one call: unix" "$U"

conf LISTEN=tcp
scene running empty unix tcp
run lg_ts_serve_setup
rc_is "LISTEN=tcp" 0
calls_are "one call: tcp" "$T"
listen_is "a forced LISTEN writes no state/listen" none

conf TS_HTTPS_PORT=8443
scene running foreign unix tcp
run lg_ts_serve_setup
rc_is "TS_HTTPS_PORT=8443 beside a foreign handler on 443" 0
calls_are "one call, on 8443" "serve --bg --https=8443 unix:$SOCK"
has "the URL carries the port" "https://$HOST:8443/"
check "the foreign handler's port was not asked for" sh -c "! grep -q -e '--https=443' '$FAKE_DIR/calls.log'"
conf

# ---- uninstall ---------------------------------------------------------------------------------------------------

echo "# uninstall"
scene running unix off
cp "$T_TMP/r.plist" "$PLIST"
run lg_cmd_uninstall
rc_is "uninstall" 0
calls_are "only our mount is removed" "serve --https=443 --set-path=/ off"
check_fails "the plist is gone" test -f "$PLIST"
check_fails "the job is unloaded" test -f "$FAKE_DIR/loaded"
check "the config is kept" test -f "$LG_CONF"
check "the state is kept" test -d "$LG_STATE"

scene running foreign off
run lg_cmd_uninstall
rc_is "uninstall beside a foreign handler" 0
calls_are "the foreign handler is not touched"
check "it is still there" grep -q 9120 "$FAKE_DIR/serve.json"

scene running unix
run lg_cmd_uninstall
rc_is "uninstall when tailscale refuses" 1
has "manual step" "sudo $LG_TAILSCALE serve --https=443 --set-path=/ off"

# uninstall sets no LG_NODE, and the box may have no system Node: the pinned one in the cache parses the JSON.
BARE_PATH=/usr/bin:/bin:/usr/sbin:/sbin
# run_bare CACHE CMD…: the driver without LG_NODE, with a PATH that has no Node, and with CACHE as LG_CACHE.
run_bare() {
  RC=0
  (
    unset LG_NODE
    LG_CACHE=$1
    PATH=$BARE_PATH
    export LG_CACHE PATH
    shift
    "$SH" "$T_TMP/lg" "$@"
  ) >"$OUT" 2>&1 || RC=$?
}
if (PATH=$BARE_PATH command -v node) >/dev/null 2>&1; then
  t_skip "uninstall without a Node on PATH (this box has one in $BARE_PATH)"
else
  scene running unix off
  cp "$T_TMP/r.plist" "$PLIST"
  run_bare "${LG_NODE%/node/*}" lg_cmd_uninstall
  rc_is "uninstall with no LG_NODE and no node on PATH" 0
  calls_are "our mount is removed with the pinned Node from the cache" "serve --https=443 --set-path=/ off"
  has "it says so" 'removed the handler'

  scene running unix off
  cp "$T_TMP/r.plist" "$PLIST"
  mkdir -p "$T_TMP/empty-cache"
  run_bare "$T_TMP/empty-cache" lg_cmd_uninstall
  rc_is "uninstall with no Node at all cannot tell" 1
  has "it says it cannot parse the serve config" "cannot parse 'tailscale serve status --json'"
  lacks "it does not claim there is no handler" 'no lookingglass handler'
  calls_are "nothing was asked of tailscale"
  check_fails "the service is removed all the same" test -f "$PLIST"
fi

# A config that does not load makes serve crash-loop. stop, logs and uninstall must still work, through the real
# dispatcher; status may refuse.
echo "# a broken config"
GOOD_CONF=$LG_CONF
cp "$GOOD_CONF" "$T_TMP/bad.conf"
echo "PORT='abc'" >>"$T_TMP/bad.conf"
# lg CMD…: the real ./lookingglass with the broken config.
lg() {
  RC=0
  LG_CONF=$T_TMP/bad.conf "$ROOT/lookingglass" "$@" >"$OUT" 2>&1 || RC=$?
}
scene running unix off
cp "$T_TMP/r.plist" "$PLIST"
lg status
rc_is "status with a broken config fails" 1
has "it names the bad key" 'PORT must be a positive whole number'
lg stop
rc_is "stop with a broken config" 0
check "stop reached launchctl" grep -q '^bootout ' "$FAKE_DIR/launchctl.log"
echo "a line in the service log" >"$T_TMP/logs/lookingglass.log"
lg logs
rc_is "logs with a broken config" 0
has "logs prints the log" 'a line in the service log'
: >"$FAKE_DIR/loaded"
lg uninstall
rc_is "uninstall with a broken config removes the service but cannot check tailscale" 1
has "it says the handler was not checked" 'tailscale serve handler was not checked'
calls_are "nothing was asked of tailscale"
check_fails "the plist is gone" test -f "$PLIST"
check "the handler it could not identify is still there" grep -q "unix:$SOCK" "$FAKE_DIR/serve.json"
LG_CONF=$GOOD_CONF
export LG_CONF

# ---- doctor ------------------------------------------------------------------------------------------------------

echo "# doctor"
echo tcp >"$T_TMP/listen.tcp"
doctor_tcp() {
  cp "$T_TMP/listen.tcp" "$LG_STATE/listen"
  run lg_cmd_doctor
}

scene running tcp
doctor_tcp
rc_is "all good on tcp" 0
has "node at the pin" '^ok    node v[0-9.]* (pinned)$'
if [ "$T_HTTP_BACKEND" = caddy ]; then
  has "caddy at the pin" '^ok    caddy v[0-9.]* (pinned)$'
else
  lacks "caddy is not checked when it does not serve" '^[a-zA-Z]* *caddy '
fi
has "lookingglass at the pin" '^ok    lookingglass build [0-9]* (pinned)$'
has "tailscale login state" '^ok    tailscale is logged in and connected$'
has "vault" '^ok    vault path .* is readable$'
has "tcp is flagged as the weaker transport" '^warn  transport tcp 127.0.0.1:18484: weaker'
has "service" '^ok    service dev.eddie.lookingglass is running (pid 4242)$'
has "200 with the first allowed login" '^ok    / answers someone@example.com (200)$'
has "403 without a header" '^ok    / refuses a request with no identity header (403)$'
has "403 with a wrong login" '^ok    / refuses a login that is not in ALLOWED_LOGINS (403)$'
has "POST is refused" '^ok    / refuses POST: every route is read-only (405)$'
has "/notes/" '^ok    /notes/ responds (200)$'
has "/status.json" '^ok    /status.json is valid JSON, generated [0-9-]* s ago (overall state: ok)$'
has "Funnel" '^ok    Funnel is off$'
has "serve points at the backend" '^ok    tailscale serve: port 443 proxies / to http://127.0.0.1:18484$'
has "the tailnet URL" "^url   https://$HOST/\$"
has "summary" '^doctor: [0-9]* ok, 1 warn, 0 FAIL$'
check_fails "every line is ok, FAIL, warn, url or the summary" \
  grep -v -E '^(ok    |FAIL  |warn  |url   |doctor: )' "$OUT"
calls_are "doctor changes nothing in tailscale"
check_fails "doctor changes nothing in launchd" test -f "$FAKE_DIR/launchctl.log"

scene running funnel
doctor_tcp
rc_is "Funnel on" 1
has "it FAILs loudly" '^FAIL  FUNNEL IS ON for box.example.ts.net:443'
has "it keeps going to the summary" '^doctor: [0-9]* ok, 1 warn, [1-9][0-9]* FAIL$'

scene running tcp
_web 443 "http://127.0.0.1:18484" ",\"AllowFunnel\":{\"$HOST:8443\":true}" >"$FAKE_DIR/serve.json"
doctor_tcp
rc_is "Funnel on another port only" 0
has "it is a warning, not ours" '^warn  Funnel is on for box.example.ts.net:8443'

scene loggedout tcp
doctor_tcp
rc_is "logged out" 1
has "it FAILs" '^FAIL  tailscale is logged out (state NeedsLogin'
lacks "the login link is never printed" 'SECRETLOGINTOKEN'
lacks "no login URL at all" 'login.tailscale.com'
has "the later checks still ran" '^ok    / answers someone@example.com (200)$'
has "no URL to print" '^url   unknown'

scene nohttps tcp
doctor_tcp
rc_is "HTTPS capability missing" 1
has "it FAILs" '^FAIL  HTTPS is not enabled for this tailnet'

scene running tcp
FAKE_BACKEND=down
doctor_tcp
rc_is "backend down" 1
has "200 check FAILs" '^FAIL  / answers someone@example.com: the backend did not answer$'
has "status.json FAILs" '^FAIL  /status.json: the backend gave no body$'
has "summary still printed" '^doctor: '

FAKE_BACKEND=open
doctor_tcp
rc_is "a backend that lets everyone in" 1
has "missing header FAILs" '^FAIL  / refuses a request with no identity header: got 200, want 403$'
has "wrong login FAILs" '^FAIL  / refuses a login that is not in ALLOWED_LOGINS: got 200, want 403$'

FAKE_BACKEND=writable
doctor_tcp
rc_is "a backend that accepts POST" 1
has "it FAILs" '^FAIL  / refuses POST: every route is read-only: got 200, want 405$'

FAKE_BACKEND=nonotes
doctor_tcp
rc_is "/notes/ has no build" 1
has "it FAILs" '^FAIL  /notes/ responds: got 503, want 200$'

FAKE_BACKEND=up
echo '{"schema":1,"generated_at":"2020-01-01T00:00:00Z","interval":60,"state":"ok","checks":[]}' \
  >"$FAKE_DIR/status.json"
doctor_tcp
rc_is "stale status.json" 1
has "it FAILs" '^FAIL  /status.json is stale'
echo 'not json <b>' >"$FAKE_DIR/status.json"
doctor_tcp
rc_is "status.json is not JSON" 1
has "it FAILs" '^FAIL  /status.json is not valid JSON$'
lacks "the body is not echoed" '<b>'

scene running empty
doctor_tcp
rc_is "serve not configured" 1
has "it FAILs" '^FAIL  tailscale serve has nothing on port 443'
scene running foreign
doctor_tcp
rc_is "serve points elsewhere" 1
has "it FAILs and names the handler" \
  '^FAIL  tailscale serve port 443 does not point at lookingglass: / -> proxy http://127.0.0.1:9120'
scene running unix
doctor_tcp
rc_is "serve and backend disagree on the transport" 1
has "it FAILs" "^FAIL  tailscale serve points at unix:$SOCK but the backend listens on tcp"

scene running tcp
echo 502 >"$FAKE_DIR/probe.code"
doctor_tcp
rc_is "the tailnet URL answers 502" 1
has "it FAILs" '^FAIL  the tailnet URL answers 502'
echo 000 >"$FAKE_DIR/probe.code"
doctor_tcp
rc_is "the tailnet URL cannot be reached from the box" 0
has "that is a warning" '^warn  could not check the tailnet URL'

scene running tcp
rm -f "$FAKE_DIR/loaded"
doctor_tcp
rc_is "service not installed" 1
has "it FAILs" '^FAIL  service is not installed'

# Caddy's own checks, run only while it is the server.
conf HTTP_BACKEND=caddy
scene running tcp
REAL_CADDY=$LG_CADDY
LG_CADDY="$FAKE_DIR/caddy-old"
doctor_tcp
LG_CADDY=$REAL_CADDY
conf
rc_is "caddy at the wrong version" 1
has "it FAILs" "^FAIL  caddy at .* says 'v2.0.0', the pin is v"

scene running tcp
LG_TAILSCALE="$T_TMP/no-such-cli"
doctor_tcp
LG_TAILSCALE="$FAKE_DIR/tailscale"
rc_is "no tailscale CLI" 1
has "CLI FAILs" '^FAIL  tailscale CLI not found$'
has "Funnel cannot be vouched for" '^FAIL  Funnel state unknown'

conf HTTP_BACKEND=caddy
scene running tcp
sed 's/bind 127.0.0.1/bind 0.0.0.0/' "$LG_STATE/Caddyfile" >"$T_TMP/cf" && cp "$T_TMP/cf" "$LG_STATE/Caddyfile"
doctor_tcp
rc_is "a Caddyfile that does not bind loopback" 1
has "it FAILs" "^FAIL  transport tcp: .* has no 'bind 127.0.0.1' line"
conf

# HTTP_BACKEND=rust: Caddy is not the server, so neither its install nor its Caddyfile is checked.
conf HTTP_BACKEND=rust
rm -f "$LG_STATE/Caddyfile"
scene running tcp
REAL_CADDY=$LG_CADDY
LG_CADDY="$T_TMP/no-such-caddy"
doctor_tcp
LG_CADDY=$REAL_CADDY
rc_is "rust with no caddy and no Caddyfile" 0
lacks "caddy is not checked" '^[a-zA-Z]* *caddy '
lacks "nor the Caddyfile" 'Caddyfile\|Caddy binds'
has "the tcp transport warning stays" '^warn  transport tcp 127.0.0.1:'
conf

mkdir -p "$LG_STATE/build"
printf 'state=fail\nattempted_at=2026-12-18T14:05:00Z\nbuilt_at=2026-12-18T13:00:00Z\nreason=exit\n' \
  >"$LG_STATE/build/notes.state"
scene running tcp
doctor_tcp
rc_is "a failed build with a good one still online" 0
has "it warns" '^warn  the last notes build failed (exit) at 2026-12-18T14:05:00Z'
rm -f "$LG_STATE/build/notes.state"

# The unix transport needs a real socket; Node holds one open for these checks.
"$LG_NODE" -e 'require("net").createServer().listen(process.argv[1]); setTimeout(() => process.exit(0), 60000);' \
  "$SOCK" &
SOCK_PID=$!
t_kill_later "$SOCK_PID"
n=0
while [ ! -S "$SOCK" ] && [ "$n" -lt 10 ]; do
  sleep 1
  n=$((n + 1))
done
chmod 600 "$SOCK"
scene running unix
run lg_cmd_doctor
rc_is "all good on the unix socket" 0
has "socket mode" "^ok    transport unix: socket $SOCK has mode 0600\$"
has "no warnings at all" '^doctor: [0-9]* ok, 0 warn, 0 FAIL$'
chmod 644 "$SOCK"
run lg_cmd_doctor
rc_is "a socket other users can open" 1
has "it FAILs" '^FAIL  transport unix: socket .* has mode 644, not 0600'
chmod 600 "$SOCK"

export LG_SERVICE_KIND=systemd
scene running tcp
cp "$T_TMP/r.service" "$UNIT"
doctor_tcp
rc_is "systemd, lingering off: a warning only" 0
has "it warns with the manual step" "^warn  lingering is off: .*sudo loginctl enable-linger $ME"
check_fails "doctor does not try to enable lingering" test -f "$FAKE_DIR/loginctl.log"
rm -f "$UNIT"
export LG_SERVICE_KIND=launchd

# ---- install -----------------------------------------------------------------------------------------------------

echo "# install"
export FAKE_TOOLS=1
SAVED_CONF=$LG_CONF
scene running empty unix tcp
rm -f "$FAKE_DIR/loaded" "$PLIST"
LG_CONF=$T_TMP/fresh.conf
run lg_cmd_install
rc_is "no config yet: stop" 1
check "the config was created from the example" cmp -s "$ROOT/lookingglass.conf.example" "$T_TMP/fresh.conf"
check "it is private (0600)" sh -c "ls -l '$T_TMP/fresh.conf' | grep -q '^-rw-------'"
has "it asks for ALLOWED_LOGINS" 'Set ALLOWED_LOGINS'
lacks "nothing was built" 'fake build'
check_fails "no service was installed" test -f "$PLIST"
calls_are "tailscale was not touched"
run lg_cmd_install
rc_is "config present but ALLOWED_LOGINS still empty: stop" 1
has "it says which key" 'ALLOWED_LOGINS'
check_fails "no service was installed" test -f "$PLIST"
LG_CONF=$SAVED_CONF

run lg_cmd_install
rc_is "a full install" 0
check "steps in order: tools, build, service, tailscale serve, doctor" sh -c "grep -E '^(== |fake |doctor: )' '$OUT' |
  tr '\n' '|' | grep -q 'fake tools|== first build|fake build|== service|== tailscale serve|== doctor|doctor: '"
check "the service was bootstrapped" grep -q '^bootstrap ' "$FAKE_DIR/launchctl.log"
calls_are "serve was set on the socket" "$U"
has "doctor ran and passed" '^doctor: [0-9]* ok, [0-9]* warn, 0 FAIL$'
has "it says so" '^lookingglass is installed.$'

rm -f "$FAKE_DIR/launchctl.log" "$FAKE_DIR/calls.log"
run lg_cmd_install
rc_is "install again: idempotent" 0
check_fails "no second bootstrap" grep -q '^bootstrap ' "$FAKE_DIR/launchctl.log"
calls_are "no second serve call"

scene running empty tcp
rm -f "$FAKE_DIR/loaded" "$PLIST"
run lg_cmd_install
rc_is "install where the socket target needs root: tcp fallback" 0
listen_is "state/listen says tcp" tcp
has "doctor states the weaker transport" '^warn  transport tcp'

scene running empty
rm -f "$FAKE_DIR/loaded" "$PLIST"
run lg_cmd_install
rc_is "install where tailscale refuses everything" 1
has "the manual steps are printed" "sudo $LG_TAILSCALE serve --bg --https=443 unix:$SOCK"
check "the service is installed all the same" test -f "$PLIST"
has "doctor still ran" '^FAIL  tailscale serve has nothing on port 443'
has "it does not claim success" 'NOT fully installed'

scene running empty unix tcp
rm -f "$FAKE_DIR/loaded" "$PLIST"
FAKE_BUILD_RC=1
run lg_cmd_install
FAKE_BUILD_RC=0
rc_is "a failing feature build does not abort the install" 1
has "it warns" 'a build failed; carrying on'
check "the service is installed all the same" test -f "$PLIST"
has "doctor still ran" '^doctor: '

scene running empty unix tcp
rm -f "$FAKE_DIR/loaded" "$PLIST"
FAKE_BACKEND=down
run lg_cmd_install
FAKE_BACKEND=up
rc_is "a backend that never answers" 1
has "it warns and points at the logs" 'the backend did not answer within 1 s'
export FAKE_TOOLS=0

kill "$SOCK_PID" 2>/dev/null
wait "$SOCK_PID" 2>/dev/null
rm -f "$SOCK" "$LG_STATE/listen"
scene running unix
run lg_cmd_doctor
rc_is "doctor with no socket" 1
has "it FAILs" '^FAIL  transport unix: no socket at'

# ---- the rules, over everything above ----------------------------------------------------------------------------

echo "# rules"
check_fails "no code path runs tailscale funnel or serve reset" grep -rn -E 'lg_ts +(funnel|serve +reset)' "$ROOT/lib"
check_fails "no sudo is ever executed (it only appears in printed steps)" grep -n -E '^[[:space:]]*sudo ' \
  "$ROOT/lib/service.sh" "$ROOT/lib/tailscale.sh" "$ROOT/lib/doctor.sh" "$ROOT/lib/install.sh"
if [ "$(real_units)" = "$REAL_UNITS" ]; then
  ok "the real LaunchAgents and systemd user directories are as they were"
else
  fail "the real LaunchAgents and systemd user directories are as they were"
fi

t_summary
