#!/bin/sh
# Tests for the core package: helpers, config, pinned tools, the feature builder, the HTTP server and the
# supervisor. It brings its own stub features (LG_FEATURES_DIR) and its own stub portal site, so it does not
# depend on the real features building. Runs the server (the pinned release's, or LG_HTTP_BIN) on a free
# 127.0.0.1 port and on a socket in a temp dir.
# LG_BUILD_BIN names a lookingglass binary to build with in place of the shell (`make rust-build`): the same
# checks read either. LG_SERVE_BIN names one to run `serve` with (`make rust-serve`): the scheduler and the server
# are then one process, so the checks of a separate server process become checks of the builds it leaves, and HUP
# is its handover (LG_HANDOVER_DRAIN shortens the wait for running builds).
# shellcheck disable=SC2030,SC2031  # some checks override LG_STATE or LG_FEATURES_DIR in a subshell on purpose
set -u

# shellcheck source=tests/lib.sh
. "$(dirname -- "$0")/lib.sh"
t_tmpdir
LG_ROOT=$T_ROOT
export LG_ROOT
for lib in util config versions tools features serve; do
  # shellcheck source=/dev/null
  . "$T_ROOT/lib/$lib.sh"
done

LG="$T_ROOT/lookingglass"
# The two policies the server sends (src/web): portal pages and features without their own, and the 403 page, whose
# styles are inline because a denied visitor gets 403 for the stylesheet too.
LG_PORTAL_CSP="default-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
LG_DENIED_CSP="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'; \
frame-ancestors 'none'"
# build_cli ARGS…: `lookingglass build`, by the shell or by LG_BUILD_BIN under the shim's umask. It execs, so a
# signal to its pid reaches the builder itself.
build_cli() {
  if [ -n "${LG_BUILD_BIN:-}" ]; then
    beta_timeout_toml
    umask 077
    exec "$LG_BUILD_BIN" build "$@"
  fi
  exec "$LG" build "$@"
}
# Beta's timeout is a switch the shell's manifest reads from a file; the binary reads feature.toml, so it is
# written there as well.
beta_timeout_toml() {
  _bt=$LG_FEATURES_DIR/beta/feature.toml
  [ -f "$_bt" ] || return 0
  sed '/^timeout = /d' "$_bt" >"$_bt.new"
  printf 'timeout = %s\n' "$(cat "$LG_T/beta.timeout" 2>/dev/null || echo 900)" >>"$_bt.new"
  mv -f "$_bt.new" "$_bt"
}
if [ -n "${LG_BUILD_BIN:-}" ]; then
  lg_feature_build() {
    beta_timeout_toml
    LG_BUILD_RESULT=$("$LG_BUILD_BIN" debug build-feature "$@")
  }
  # Only ever called with no feature: the whole build.
  lg_cmd_build() {
    beta_timeout_toml
    "$LG_BUILD_BIN" build
  }
fi
LOGIN='Tailscale-User-Login: someone@example.com'
# The stub builds find their switches here.
LG_T=$T_TMP
export LG_T

# ---- fixtures --------------------------------------------------------------------------------------------------

# Three stub features: alpha (multi-page, fingerprinted), beta (single page, root file, own CSP, switchable
# failure modes) and gamma (never builds).
make_features() {
  mkdir -p "$1/alpha" "$1/beta" "$1/gamma" "$1/not-a-feature"
  cat >"$1/alpha/manifest" <<'EOF'
NAME=alpha
ROUTE=/alpha
BUILD=./build.sh
INTERVAL=2
TITLE=Alpha
SUMMARY="First stub"
FINGERPRINT="./fp.sh token"
EOF
  cat >"$1/alpha/fp.sh" <<'EOF'
#!/bin/sh
cat "$LG_T/alpha.$1"
EOF
  cat >"$1/alpha/build.sh" <<'EOF'
#!/bin/sh
set -eu
out=$1
n=$(($(cat "$LG_T/alpha.n" 2>/dev/null || echo 0) + 1))
echo "$n" >"$LG_T/alpha.n"
mkdir -p "$out/sub"
printf '<!doctype html><title>alpha</title><p>alpha build %s</p>\n' "$n" >"$out/index.html"
printf '<!doctype html><p>alpha page</p>\n' >"$out/page.html"
printf '<!doctype html><p>alpha sub</p>\n' >"$out/sub/index.html"
printf '<!doctype html><p>alpha own 404</p>\n' >"$out/404.html"
printf 'name=%s\nmeta=%s\ncwd=%s\n' "$LG_FEATURE_NAME" "$LG_FEATURE_META" "$PWD" >"$out/env.txt"
printf 'count=3\ncount_unit=pages\n' >"$LG_FEATURE_META"
echo "alpha build $n done"
EOF
  cat >"$1/beta/manifest" <<'EOF'
NAME=beta
ROUTE=/beta
BUILD=./build.sh
INTERVAL=2
TITLE=Beta
SUMMARY="Second stub"
SLASH=both
ROOT_FILES=beta.json
CSP="default-src 'self'; img-src 'self' data:"
TIMEOUT=$(cat "$LG_T/beta.timeout" 2>/dev/null || echo 900)
EOF
  cat >"$1/beta/build.sh" <<'EOF'
#!/bin/sh
set -eu
case $(cat "$LG_T/beta.mode" 2>/dev/null || echo ok) in
  fail)
    echo "beta is failing on purpose" >&2
    exit 3
    ;;
  empty) exit 0 ;;
  slow)
    mkdir "$1"
    echo partial >"$1/partial.html"
    sleep 3117
    ;;
esac
mkdir -p "$1"
printf '<!doctype html><p>beta page</p>\n' >"$1/index.html"
printf '{"schema":1}\n' >"$1/beta.json"
EOF
  cat >"$1/gamma/manifest" <<'EOF'
NAME=gamma
ROUTE=/gamma
BUILD=./build.sh
INTERVAL=3600
TITLE=Gamma
SUMMARY="Never builds"
EOF
  printf '#!/bin/sh\nexit 1\n' >"$1/gamma/build.sh"
  chmod +x "$1"/*/build.sh "$1/alpha/fp.sh"
  # The same three for the Rust core, which serves them with HTTP_BACKEND=rust. Beta's timeout is the shell's
  # switch, which only the builder reads.
  cat >"$1/alpha/feature.toml" <<'EOF'
name = "alpha"
route = "/alpha"
build = "./build.sh"
interval = 2
title = "Alpha"
summary = "First stub"
fingerprint = "./fp.sh token"
EOF
  cat >"$1/beta/feature.toml" <<'EOF'
name = "beta"
route = "/beta"
build = "./build.sh"
interval = 2
title = "Beta"
summary = "Second stub"
slash = "both"
root_files = ["beta.json"]
csp = ["default-src 'self'", "img-src 'self' data:"]
EOF
  cat >"$1/gamma/feature.toml" <<'EOF'
name = "gamma"
route = "/gamma"
build = "./build.sh"
interval = 3600
title = "Gamma"
summary = "Never builds"
EOF
  echo t1 >"$LG_T/alpha.token"
}

# A portal site as lib/site.sh would generate it, reduced to what the routes need.
make_site() {
  mkdir -p "$LG_STATE/site/assets" "$LG_STATE/site/errors"
  printf '<!doctype html><title>stub portal</title>\n' >"$LG_STATE/site/index.html"
  printf 'body{margin:0}\n' >"$LG_STATE/site/assets/lg.css"
  for code in 403 404 503; do
    printf '<!doctype html><title>stub %s</title>\n' "$code" >"$LG_STATE/site/errors/$code.html"
  done
}

# http PATH [CURL_ARG…]: print the status code; the body and the headers land in $T_TMP.
http() {
  _h_path=$1
  shift
  lg_curl_backend "$_h_path" -sS -o "$T_TMP/body" -D "$T_TMP/headers" -w '%{http_code}' "$@" 2>/dev/null
}

# expect DESC CODE PATH [CURL_ARG…]
expect() {
  _e_desc=$1 _e_want=$2
  shift 2
  _e_got=$(http "$@") || _e_got="curl-failed($?)"
  if [ "$_e_got" = "$_e_want" ]; then ok "$_e_desc"; else fail "$_e_desc (wanted $_e_want, got $_e_got)"; fi
}

# header NAME: print that header's value from the last response.
header() {
  tr -d '\r' <"$T_TMP/headers" | awk -v h="$1" 'BEGIN { h = tolower(h) ":" }
    tolower($1) == h { sub(/^[^:]*: */, ""); print; exit }'
}

# is VALUE WANT DESC
is() {
  if [ "$1" = "$2" ]; then ok "$3"; else fail "$3 (wanted '$2', got '$1')"; fi
}

# wait_until SECONDS CMD…: poll until CMD succeeds.
wait_until() {
  _w_end=$(($(date +%s) + $1))
  shift
  while ! "$@" >/dev/null 2>&1; do
    [ "$(date +%s)" -lt "$_w_end" ] || return 1
    sleep 0.2 2>/dev/null || sleep 1
  done
}

answers() { lg_curl_backend / -s -o /dev/null; }
gone() { ! kill -s 0 "$1" 2>/dev/null; }
# slow_fp SECONDS / plain_fp: swap alpha's fingerprint command for one that says it started and then sleeps, and
# back.
slow_fp() {
  rm -f "$LG_T/fp.started"
  # shellcheck disable=SC2016  # expanded by the script that is written
  printf '#!/bin/sh\n: >"$LG_T/fp.started"\nsleep %s\necho late\n' "$1" >"$LG_FEATURES_DIR/alpha/fp.new"
  chmod +x "$LG_FEATURES_DIR/alpha/fp.new"
  mv -f "$LG_FEATURES_DIR/alpha/fp.new" "$LG_FEATURES_DIR/alpha/fp.sh"
}
plain_fp() {
  # shellcheck disable=SC2016
  printf '#!/bin/sh\ncat "$LG_T/alpha.$1"\n' >"$LG_FEATURES_DIR/alpha/fp.new"
  chmod +x "$LG_FEATURES_DIR/alpha/fp.new"
  mv -f "$LG_FEATURES_DIR/alpha/fp.new" "$LG_FEATURES_DIR/alpha/fp.sh"
}
# no_build_litter: no build lock, meta file or half-built directory under LG_STATE.
no_build_litter() {
  for _nl in "$LG_STATE"/build/*.lock "$LG_STATE"/build/*.meta "$LG_STATE"/www/*/tmp.*; do
    [ ! -e "$_nl" ] || return 1
  done
}
# beta_building: beta's slow build has started writing its output.
beta_building() { ls "$LG_STATE"/www/beta/tmp.*/partial.html; }
state_is() { [ "$(lg_feature_state "$1" state)" = "$2" ]; }
# One read of the file: serve removes it just before it stops the old server, and an empty read is not a new pid.
new_server() {
  _nc=$(cat "$LG_STATE/http.pid" 2>/dev/null) || return 1
  [ -n "$_nc" ] && [ "$_nc" != "$1" ] && answers
}
current_changed() { [ "$(readlink "$LG_STATE/www/$1/current")" != "$2" ]; }

# ---- CLI -------------------------------------------------------------------------------------------------------

check "help needs no config" env LG_CONF="$T_TMP/absent.conf" "$LG" help
"$LG" no-such-command >/dev/null 2>&1
is "$?" 64 "an unknown command exits 64"
check_fails "a command without a config is fatal" env LG_CONF="$T_TMP/absent.conf" "$LG" build

# ---- util ------------------------------------------------------------------------------------------------------

lg_timeout 5 sh -c 'exit 7'
is "$?" 7 "lg_timeout passes the command's status through"
t0=$(lg_now)
lg_timeout 1 sh -c 'sleep 3118 & sleep 3118'
rc=$?
is "$rc" 124 "lg_timeout returns 124 for a command that runs too long"
check "lg_timeout gave up in time" test "$(($(lg_now) - t0))" -le 5
check_fails "lg_timeout killed the command's whole tree" pgrep -f 'sleep 3118'
out=$(lg_timeout 5 echo captured)
is "$out" captured "lg_timeout inside \$( ) returns the output"
# Under `set -e`, in a child shell so errexit is really on. dash turns it back on inside the watchdog subshell,
# which used to end the watchdog at its first failing kill: 143 instead of 124, and no KILL for a deaf command.
for shell in sh dash; do
  if ! command -v "$shell" >/dev/null 2>&1; then
    t_skip "lg_timeout under set -e with $shell: no $shell here"
    continue
  fi
  # shellcheck disable=SC2016  # expanded by the child shell
  "$shell" -c 'set -eu; . "$1/lib/util.sh"; rc=0; lg_timeout 1 sleep 3115 || rc=$?; exit $rc' sh "$T_ROOT"
  is "$?" 124 "lg_timeout under set -e returns 124 ($shell)"
  t0=$(lg_now)
  # shellcheck disable=SC2016
  "$shell" -c 'set -eu; . "$1/lib/util.sh"; rc=0
    lg_timeout 1 sh -c "trap \"\" TERM; while :; do sleep 3116; done" || rc=$?; exit $rc' sh "$T_ROOT"
  is "$?" 124 "lg_timeout under set -e returns 124 for a command that ignores TERM ($shell)"
  check "lg_timeout under set -e escalated to KILL in time ($shell)" test "$(($(lg_now) - t0))" -le 8
  check_fails "lg_timeout under set -e left nothing running ($shell)" pgrep -f 'sleep 311[56]'
done
mkdir -p "$T_TMP/fpv/Digests" "$T_TMP/fpv/keep"
echo a >"$T_TMP/fpv/keep/a.md"
echo b >"$T_TMP/fpv/Digests/b.md"
fp1=$(lg_fingerprint "$T_TMP/fpv" digests/)
echo more >"$T_TMP/fpv/Digests/c.md"
is "$(lg_fingerprint "$T_TMP/fpv" digests/)" "$fp1" "lg_fingerprint: an exclude ignores case (Digests/ for digests/)"
echo more >"$T_TMP/fpv/keep/c.md"
check_fails "lg_fingerprint: a change outside the excludes still shows" \
  test "$(lg_fingerprint "$T_TMP/fpv" digests/)" = "$fp1"

mkdir -p "$T_TMP/pub"
for v in 1 2 3 4; do
  mkdir "$T_TMP/pub/new" && echo "v$v" >"$T_TMP/pub/new/index.html"
  lg_publish "$T_TMP/pub" "$T_TMP/pub/new" 2 || fail "lg_publish $v"
done
is "$(cat "$T_TMP/pub/current/index.html")" v4 "lg_publish: current is the newest build"
check "lg_publish: current is a relative symlink" test -L "$T_TMP/pub/current"
is "$(find "$T_TMP/pub/versions" -mindepth 1 -maxdepth 1 | wc -l | tr -d ' ')" 2 "lg_publish keeps two versions"
is "$(find "$T_TMP/pub/versions" -mindepth 2 -maxdepth 2 -type d | wc -l | tr -d ' ')" 0 \
  "lg_publish never moves a build inside the old one"

mkdir -p "$T_TMP/fp/notes" "$T_TMP/fp/digests" "$T_TMP/fp/.git"
echo a >"$T_TMP/fp/notes/a.md"
fp1=$(lg_fingerprint "$T_TMP/fp" digests/)
echo x >"$T_TMP/fp/digests/x.md"
echo x >"$T_TMP/fp/.git/x"
is "$(lg_fingerprint "$T_TMP/fp" digests/)" "$fp1" "lg_fingerprint ignores excluded dirs and .git"
echo bb >"$T_TMP/fp/notes/b.md"
check "lg_fingerprint sees a new file" test "$(lg_fingerprint "$T_TMP/fp" digests/)" != "$fp1"
check_fails "lg_fingerprint fails for a missing dir" lg_fingerprint "$T_TMP/absent"

is "$(lg_iso 0)" 1970-01-01T00:00:00Z "lg_iso prints ISO-8601 UTC"
printf 'abc\n' >"$T_TMP/abc"
is "$(lg_sha256 "$T_TMP/abc")" edeaaff3f1774ad2888673770c6d64097e391bc362d7d6fb34982ddf0efd18cb "lg_sha256"
is "$(lg_sha512 "$T_TMP/abc" | cut -c 1-32)" 4f285d0c0cc77286d8731798b7aae263 "lg_sha512"
case $(lg_uptime) in
  '' | *[!0-9]*) fail "lg_uptime prints seconds" ;;
  *) ok "lg_uptime prints seconds" ;;
esac
case $(lg_disk "$HOME") in
  [0-9]*' '[0-9]*' '[0-9]*) ok "lg_disk prints percent, free and total" ;;
  *) fail "lg_disk prints percent, free and total" ;;
esac
(lg_self_pid >"$T_TMP/selfpid") &
bg=$!
wait "$bg"
is "$(cat "$T_TMP/selfpid")" "$bg" "lg_self_pid is the pid of the calling subshell, not \$\$"

# ---- config ----------------------------------------------------------------------------------------------------

# conf_loads KEY=VALUE…: true when a config with these lines loads.
conf_loads() (
  t_conf "$@"
  lg_load_config
)
check "a minimal config loads" conf_loads
check_fails "a login with a brace is refused" conf_loads 'ALLOWED_LOGINS=a{b}@example.com'
check_fails "a login of * is refused" conf_loads 'ALLOWED_LOGINS=*'
check_fails "an allow list of only commas is refused" conf_loads 'ALLOWED_LOGINS=, ,'
check_fails "PORT must be a number" conf_loads PORT=http
check_fails "PORT must fit in 16 bits" conf_loads PORT=70000
check_fails "an interval of 0 is refused" conf_loads NOTES_INTERVAL=0
check_fails "LISTEN must be auto, unix or tcp" conf_loads LISTEN=udp
check_fails "SOCKET_PATH must be absolute" conf_loads SOCKET_PATH=run/caddy.sock
check_fails "a SOCKET_PATH over 103 bytes is refused" conf_loads \
  "SOCKET_PATH=/tmp/$(printf '%0100d' 0).sock"
check_fails "a brace in VAULT_PATH is refused" conf_loads 'VAULT_PATH=/tmp/{vault}'
check_fails "a quote in SOCKET_PATH is refused" conf_loads 'SOCKET_PATH=/tmp/a"b.sock'
is "$(
  t_conf 'ALLOWED_LOGINS= a@example.com , b.c+d@sub-domain.example.org,' >/dev/null
  lg_load_config
  printf '%s|%s|%s' "$ALLOWED_LOGINS" "$TS_HTTPS_PORT" "$DISK_WARN_PERCENT"
)" 'a@example.com,b.c+d@sub-domain.example.org|443|15' "logins are trimmed, new keys have defaults"
is "$(
  t_conf 'SITE_TITLE=Eddie'\''s "box" <1>' >/dev/null
  lg_load_config 2>&1
  printf '%s' "$SITE_TITLE"
)" 'Eddie'\''s "box" <1>' "SITE_TITLE may be any text"
# The features read their keys from the environment the core leaves, so the file must decide them: a value the
# caller's environment already had never stands in for one the file leaves out.
is "$(
  t_conf TOFU_INTERVAL=30 'SESSIONS_USERS=a b' >/dev/null
  TOFU_DROP_DIR=/stray SESSIONS_NAMES=on SESSIONS_INTERVAL=5 TOFU_INTERVAL=5
  export TOFU_DROP_DIR SESSIONS_NAMES SESSIONS_INTERVAL TOFU_INTERVAL
  lg_load_config
  # shellcheck disable=SC2016  # expanded by the inner shell
  sh -c 'printf "%s|%s|%s|%s|%s" "$TOFU_DROP_DIR" "$TOFU_INTERVAL" "$SESSIONS_USERS" "$SESSIONS_NAMES" \
    "$SESSIONS_INTERVAL"'
)" '|30|a b|off|15' "the feature keys are exported as the file sets them, with defaults, whatever the environment had"

t_conf LISTEN=auto
lg_load_config
is "$(lg_listen_mode)" unix "LISTEN=auto means unix by default"
mkdir -p "$LG_STATE" && echo tcp >"$LG_STATE/listen"
is "$(lg_listen_mode)" tcp "LISTEN=auto follows \$LG_STATE/listen"
is "$(LISTEN=unix lg_listen_mode)" unix "an explicit LISTEN wins over \$LG_STATE/listen"
rm -rf "$LG_STATE"

# ---- pinned tools ----------------------------------------------------------------------------------------------

sum=$(lg_sha256 "$T_TMP/abc")
printf '%s  abc\n%s  other\n' "$sum" 0000 >"$T_TMP/sums"
check "verify: pinned and published both match" _lg_tools_verify "$T_TMP/abc" 256 "$sum" "$T_TMP/sums" abc
check_fails "verify: a wrong pinned checksum is refused" \
  _lg_tools_verify "$T_TMP/abc" 256 "${sum%?}0" "$T_TMP/sums" abc
check_fails "verify: an empty pinned checksum is refused" _lg_tools_verify "$T_TMP/abc" 256 '' "$T_TMP/sums" abc
printf '%s  abc\n' "${sum%?}0" >"$T_TMP/sums.bad"
check_fails "verify: a wrong published checksum is refused" \
  _lg_tools_verify "$T_TMP/abc" 256 "$sum" "$T_TMP/sums.bad" abc
check_fails "verify: a file missing from the published list is refused" \
  _lg_tools_verify "$T_TMP/abc" 256 "$sum" "$T_TMP/sums" abc.tar.gz
check_fails "LG_OFFLINE=1 forbids the download of a missing tool" \
  env LG_OFFLINE=1 LG_BIN="$T_TMP/nobin" LG_CACHE="$T_TMP/nocache" LG_FEATURES_DIR="$T_TMP/none" "$LG" build
check_fails "LG_OFFLINE=1 downloaded nothing" test -e "$T_TMP/nocache/release"

t_conf
lg_load_config
lg_tools_ensure
check "lg_tools_ensure: the release is the pinned build" _lg_release_is_pinned "$LG_RELEASE_BIN"
is "$(node -v 2>/dev/null)" "v$LG_NODE_VERSION" "lg_tools_ensure: the pinned Node is first on PATH"
is "$(cat "$T_ROOT/.nvmrc")" "$LG_NODE_VERSION" ".nvmrc carries the pinned Node version"

# The pinned release of lookingglass itself, on the two platforms a release is built for.
rel_target=$(lg_release_target)
if [ -z "$rel_target" ]; then
  t_skip "the pinned release: none is built for $(uname -s) $(uname -m)"
  is "$LG_RELEASE_BIN" "" "lg_tools_ensure: no release binary where none is built"
else
  is "$LG_RELEASE_BIN" "$(lg_release_bin)" "lg_tools_ensure: LG_RELEASE_BIN is where lg_release_bin says"
  check "lg_tools_ensure: the release binary is the pinned build and commit" _lg_release_is_pinned "$LG_RELEASE_BIN"
  rel_name=lookingglass-$LG_RELEASE_BUILD-$rel_target
  case $LG_RELEASE_BIN in
    */release/$rel_name/lookingglass) ok "the release sits in a directory named after its build and target" ;;
    *) fail "the release sits in a directory named after its build and target" ;;
  esac

  # A tarball that is not the pinned one is refused, even with a checksum file that agrees with it, and nothing
  # of it is unpacked. The tampering is one added file: repacking the directory as it is can give the very bytes
  # of the release (GNU tar keeps the mtimes, and gzip writes no time when it reads a pipe).
  mkdir -p "$T_TMP/rel-bad" "$T_TMP/rel-out" "$T_TMP/rel-src"
  cp -R "${LG_RELEASE_BIN%/*}" "$T_TMP/rel-src/$rel_name"
  echo extra >"$T_TMP/rel-src/$rel_name/extra"
  COPYFILE_DISABLE=1 tar -czf "$T_TMP/rel-bad/$rel_name.tar.gz" -C "$T_TMP/rel-src" "$rel_name"
  printf '%s  %s.tar.gz\n' "$(lg_sha256 "$T_TMP/rel-bad/$rel_name.tar.gz")" "$rel_name" >"$T_TMP/rel-bad/SHA256SUMS"
  check_fails "a tampered release tarball is refused, though SHA256SUMS agrees with it" \
    _lg_release_unpack "$T_TMP/rel-bad/$rel_name.tar.gz" "$T_TMP/rel-bad/SHA256SUMS" "$T_TMP/rel-out"
  check_fails "  and nothing of it was unpacked" test -e "$T_TMP/rel-out/$rel_name"
  _lg_release_unpack "$T_TMP/rel-bad/$rel_name.tar.gz" "$T_TMP/rel-bad/SHA256SUMS" "$T_TMP/rel-out" \
    2>"$T_TMP/rel-bad/log" || :
  check "  and the reason is the pin" grep -q "against the pinned value in lib/versions.sh" "$T_TMP/rel-bad/log"
  check_fails "a tarball named for another build is refused" \
    _lg_release_unpack "$T_TMP/rel-bad/lookingglass-1-$rel_target.tar.gz" "$T_TMP/rel-bad/SHA256SUMS" \
    "$T_TMP/rel-out"

  # A binary in the right place that is not the pinned build is not trusted, and LG_OFFLINE=1 cannot replace it.
  mkdir -p "$T_TMP/relcache/release/$rel_name"
  printf '#!/bin/sh\necho "lookingglass 0.1.0 build 1 (0000000 2026-01-01)"\n' \
    >"$T_TMP/relcache/release/$rel_name/lookingglass"
  chmod 755 "$T_TMP/relcache/release/$rel_name/lookingglass"
  check_fails "a binary of another build is not the pin" _lg_release_is_pinned \
    "$T_TMP/relcache/release/$rel_name/lookingglass"
  check_fails "LG_OFFLINE=1 refuses to fetch the release" \
    env LG_OFFLINE=1 LG_CACHE="$T_TMP/relcache" sh -c '. "$1/lib/util.sh"; . "$1/lib/versions.sh"
      . "$1/lib/tools.sh"; _lg_release_ensure' sh "$T_ROOT"

  # The shim: LG_IMPL=rust sends a command to the pinned binary, LG_IMPL=sh and the empty ported list to shell.
  case $(LG_IMPL=rust "$LG" version 2>&1) in
    "lookingglass "*" build $LG_RELEASE_BUILD ("*) ok "LG_IMPL=rust runs the pinned binary" ;;
    *) fail "LG_IMPL=rust runs the pinned binary" ;;
  esac
  check_fails "LG_IMPL=rust and a missing binary stop" env LG_IMPL=rust LG_CACHE="$T_TMP/nocache" "$LG" version

  # A ported command runs the binary: only it refuses `logs --json` in these words, before reading any config.
  "$LG" logs --json >"$T_TMP/ported.out" 2>&1
  is "$?" 64 "a ported command (logs) runs the binary, which refuses --json as a usage error"
  check "  in its own words" grep -q 'logs has no --json' "$T_TMP/ported.out"
  env LG_IMPL=sh "$LG" logs --json >"$T_TMP/ported.out" 2>&1
  check_fails "LG_IMPL=sh sends a ported command to the shell" grep -q 'logs has no --json' "$T_TMP/ported.out"
  env LG_CACHE="$T_TMP/nocache" "$LG" logs --json >"$T_TMP/ported.out" 2>&1
  check_fails "a ported command falls back to the shell when the binary is missing" \
    grep -q 'logs has no --json' "$T_TMP/ported.out"
  check "  and says so" grep -q "is not installed, so 'logs' runs as shell" "$T_TMP/ported.out"

  # After a pull has moved the pin the binary is not there yet. serve, reload and update fetch it; offline they
  # stop with the reason, and never run as shell.
  t_conf "VAULT_PATH=$T_TMP"
  for _cmd in serve reload install "update check"; do
    # shellcheck disable=SC2086  # "update check" is two words
    env LG_OFFLINE=1 LG_CACHE="$T_TMP/nocache" "$LG" $_cmd >"$T_TMP/ported.out" 2>&1
    is "$?" 1 "$_cmd with a moved pin fetches the release, or stops"
    check "  with the reason" grep -q 'LG_OFFLINE=1 forbids the download' "$T_TMP/ported.out"
    check_fails "  and does not run as shell" grep -q 'runs as shell' "$T_TMP/ported.out"
  done

  # The fetch drops earlier builds, but not the one the service runs. The download is the cached release, packed.
  fetched=$T_TMP/fetched
  mkdir -p "$fetched/cache/release/lookingglass-1-$(lg_release_target)" \
    "$fetched/cache/release/lookingglass-2-$(lg_release_target)" "$fetched/state"
  echo 4242 >"$fetched/state/serve.pid"
  # shellcheck disable=SC2329  # _lg_release_ensure calls the stubs
  (
    LG_CACHE=$fetched/cache LG_STATE=$fetched/state
    ps() { echo "$LG_CACHE/release/lookingglass-2-$(lg_release_target)/lookingglass serve"; }
    _lg_tools_fetch() { : >"$2"; }
    _lg_release_unpack() { mkdir "$3/$(basename "$1" .tar.gz)"; }
    _lg_release_ensure
  ) >/dev/null 2>&1
  check_fails "fetching a release drops an earlier one" \
    test -d "$fetched/cache/release/lookingglass-1-$(lg_release_target)"
  check "  but not the one the service runs" test -d "$fetched/cache/release/lookingglass-2-$(lg_release_target)"
  check "  and installs the pinned one" \
    test -d "$fetched/cache/release/lookingglass-$LG_RELEASE_BUILD-$(lg_release_target)"
fi
check_fails "LG_IMPL takes sh, rust or nothing" env LG_IMPL=python "$LG" help
check "LG_IMPL=sh runs the shell" env LG_IMPL=sh "$LG" help
check_fails "version is not ported: it is not a shell command" "$LG" version

# ---- applied releases: the shim's choice and its crash guard (lib/release.sh) ------------------------------------

rels=$T_TMP/releases
# applied_stub BUILD: a release that prints its build and its arguments.
applied_stub() {
  mkdir -p "$rels/$1/share/lib"
  cp "$T_ROOT/lib/versions.sh" "$rels/$1/share/lib/"
  printf '#!/bin/sh\necho "applied %s: $*"\n' "$1" >"$rels/$1/lookingglass"
  chmod 755 "$rels/$1/lookingglass"
}
# shim ARGS…: the shim with those releases, and the answer of whichever binary it runs.
shim() {
  LG_RELEASES=$rels "$LG" "$@" 2>"$T_TMP/shim.err"
}
# Far above any pin.
applied_stub 900001
applied_stub 900002
ln -s 900002 "$rels/current"
is "$(shim logs)" "applied 900002: logs" "an applied release newer than the pin runs the ported commands"
is "$(shim build alpha)" "applied 900002: build alpha" "  and build, whose features are its own"
is "$(shim update check)" "applied 900002: update check" "  and update"
check "  but LG_IMPL=sh still runs the shell" env LG_RELEASES="$rels" LG_IMPL=sh "$LG" help

is "$(
  shim serve
  shim serve
  shim serve
  shim serve
)" "$(for _n in 1 2 3 4; do echo "applied 900002: serve"; done)" \
  "with no flip on record, starts are not counted"
echo "900002 $(($(date +%s) - 601))" >"$rels/flipped"
is "$(
  shim serve
  shim serve
  shim serve
)" "$(for _n in 1 2 3; do echo "applied 900002: serve"; done)" \
  "nor are starts more than 10 minutes after it"
echo "900002 $(date +%s)" >"$rels/flipped"
is "$(
  shim serve
  shim logs
  shim serve
)" "$(printf 'applied 900002: %s\n' serve logs serve)" \
  "two starts soon after a flip are allowed, and other commands are no starts"
is "$(shim serve)" "applied 900001: serve" "the third goes back to the release before"
check "  says so" grep -q "going back to build 900001" "$T_TMP/shim.err"
check "  marks the release" test -e "$rels/900002.rejected"
is "$(readlink "$rels/current")" 900001 "  and moves current"
is "$(
  shim serve
  shim serve
  shim serve
)" "$(for _n in 1 2 3; do echo "applied 900001: serve"; done)" \
  "the release gone back to is not counted out in turn"

ln -sfn 900002 "$rels/current"
rm -f "$rels/900002.rejected"
: >"$rels/900001.tried"
echo "900002 $(date +%s)" >"$rels/flipped"
printf 'start\nstart\n' >"$rels/starts"
(LG_ROOT=$T_ROOT LG_RELEASES=$rels && . "$T_ROOT/lib/release.sh" && lg_release_guard) 2>/dev/null
check_fails "with only a marked release before it, going back is to the pin" test -L "$rels/current"

ln -sfn 1 "$rels/current"
applied_stub 1
check_fails "an applied release older than the pin is left alone" grep -q applied <<LOGS
$(shim help)$(LG_RELEASES=$rels sh -c '. "$1/lib/util.sh"; . "$1/lib/versions.sh"; . "$1/lib/release.sh"
  lg_release_current | sed "s/^/applied /"' sh "$T_ROOT")
LOGS
ln -sfn ../../etc "$rels/current"
is "$(LG_RELEASES=$rels sh -c '. "$1/lib/versions.sh"; . "$1/lib/release.sh"; lg_release_current' sh "$T_ROOT")" "" \
  "a current that is not a build number is ignored"

# ---- feature.toml beside each manifest -------------------------------------------------------------------------

# manifest_view MANIFEST VAR=VALUE…: the manifest's keys as the core reads them, with only those variables set.
manifest_view() {
  _mv=$1
  shift
  # shellcheck disable=SC2016  # expanded by the inner shell
  env -i PATH="$PATH" "$@" sh -c '
    NAME="" ROUTE="" BUILD="" INTERVAL="" TITLE="" SUMMARY="" CSP="" SLASH=redirect ROOT_FILES="" FINGERPRINT=""
    TIMEOUT=900 ENABLED=""
    . "$1" >/dev/null 2>&1
    ENABLED=${ENABLED:-yes}
    for k in NAME ROUTE BUILD INTERVAL TITLE SUMMARY CSP SLASH ROOT_FILES FINGERPRINT TIMEOUT ENABLED; do
      eval "printf \"%s=%s\n\" \"\$k\" \"\$$k\""
    done' sh "$_mv"
}
toml_view() {
  _tv=$1
  shift
  env -i PATH="$PATH" "$@" "$LG_NODE" "$T_ROOT/tests/manifest-parity.mjs" "$_tv"
}
# The values lg_load_config exports, then the edges of each interval rule: empty, not a number, a leading zero,
# under the minimum, and a key that turns a feature on.
for scene in \
  "NOTES_INTERVAL=900 STATUS_INTERVAL=60 SESSIONS_INTERVAL=15 TOFU_INTERVAL=60 TOFU_DROP_DIR=" \
  "NOTES_INTERVAL=1200 STATUS_INTERVAL=30 SESSIONS_INTERVAL=5 TOFU_INTERVAL=abc TOFU_DROP_DIR=/x" \
  "NOTES_INTERVAL=7 STATUS_INTERVAL=9 SESSIONS_INTERVAL= TOFU_INTERVAL=05 TOFU_DROP_DIR=/x" \
  "NOTES_INTERVAL=900 STATUS_INTERVAL=60 SESSIONS_INTERVAL=40 TOFU_INTERVAL=300 TOFU_DROP_DIR=/drop"; do
  for dir in "$T_ROOT"/features/*/; do
    dir=${dir%/}
    [ -f "$dir/manifest" ] || continue
    if [ ! -f "$dir/feature.toml" ]; then
      fail "${dir##*/}: a feature.toml beside the manifest"
      continue
    fi
    # shellcheck disable=SC2086  # scene is a list of words
    want=$(manifest_view "$dir/manifest" $scene)
    # shellcheck disable=SC2086
    got=$(toml_view "$dir/feature.toml" $scene 2>&1)
    if [ "$got" = "$want" ]; then
      ok "${dir##*/}: feature.toml and the manifest agree ($scene)"
    else
      fail "${dir##*/}: feature.toml and the manifest agree ($scene)"
      printf '%s\n' "$want" >"$T_TMP/parity.want"
      printf '%s\n' "$got" | diff "$T_TMP/parity.want" - | sed 's/^/      /'
    fi
  done
done
printf 'name = "x"\nsurprise = "y"\n' >"$T_TMP/bad.toml"
check_fails "the parity reader refuses a key it does not know" toml_view "$T_TMP/bad.toml"
printf 'name = "x"\nname = "y"\n' >"$T_TMP/bad.toml"
check_fails "the parity reader refuses a key set twice" toml_view "$T_TMP/bad.toml"
printf "name = 'x'\n" >"$T_TMP/bad.toml"
check_fails "the parity reader refuses what its subset does not hold" toml_view "$T_TMP/bad.toml"

# ---- manifests -------------------------------------------------------------------------------------------------

LG_FEATURES_DIR=$T_TMP/features
export LG_FEATURES_DIR
make_features "$LG_FEATURES_DIR"

is "$(lg_features | tr '\n' ' ')" "alpha beta gamma " "lg_features lists the directories that have a manifest"
is "$(lg_feature_get alpha ROUTE)" /alpha "lg_feature_get prints a value"
is "$(lg_feature_get alpha SLASH)/$(lg_feature_get alpha TIMEOUT)/$(lg_feature_get alpha CSP)" redirect/900/ \
  "lg_feature_get: defaults for SLASH and TIMEOUT, empty for an unset key"
is "$(lg_feature_get beta SUMMARY)" "Second stub" "lg_feature_get keeps blanks in a value"
check_fails "lg_feature_get refuses an unknown key" lg_feature_get alpha PATH
check_fails "lg_feature_get fails for a missing feature" lg_feature_get nope ROUTE
check "the stub manifests are valid" lg_features_check

# bad_manifest LINE…: true when a manifest that is valid except for these lines is refused.
bad_manifest() (
  LG_FEATURES_DIR=$T_TMP/bad
  rm -rf "$LG_FEATURES_DIR"
  mkdir -p "$LG_FEATURES_DIR/demo"
  {
    printf 'NAME=demo\nROUTE=/demo\nBUILD=./build.sh\nINTERVAL=60\nTITLE=Demo\nSUMMARY=Demo\n'
    printf '%s\n' "$@"
  } >"$LG_FEATURES_DIR/demo/manifest"
  ! lg_feature_check demo
)
check_fails "a plain manifest passes the check" bad_manifest
check "manifest: NAME must equal the directory" bad_manifest NAME=other
check "manifest: ROUTE /assets is refused" bad_manifest ROUTE=/assets
check "manifest: ROUTE with two segments is refused" bad_manifest ROUTE=/a/b
check "manifest: ROUTE without a slash is refused" bad_manifest ROUTE=demo
check "manifest: INTERVAL must be a number" bad_manifest INTERVAL=soon
check "manifest: TITLE is required" bad_manifest TITLE=
check "manifest: BUILD is required" bad_manifest BUILD=
check "manifest: SLASH must be redirect or both" bad_manifest SLASH=never
check "manifest: a brace in CSP is refused" bad_manifest 'CSP="default-src {x}"'
check "manifest: a path in ROOT_FILES is refused" bad_manifest 'ROOT_FILES=../x.json'
check "manifest: a glob in ROOT_FILES is refused" bad_manifest 'ROOT_FILES="*"'
check "manifest: TIMEOUT must be a number" bad_manifest TIMEOUT=never
dup_route() (
  LG_FEATURES_DIR=$T_TMP/dup
  make_features "$LG_FEATURES_DIR"
  sed 's|^ROUTE=.*|ROUTE=/alpha|' "$LG_FEATURES_DIR/gamma/manifest" >"$LG_FEATURES_DIR/gamma/m" &&
    mv "$LG_FEATURES_DIR/gamma/m" "$LG_FEATURES_DIR/gamma/manifest"
  ! lg_features_check
)
check "two features on one route are refused" dup_route

# ---- feature builds --------------------------------------------------------------------------------------------

lg_feature_build alpha 2>"$T_TMP/err"
is "$?/$LG_BUILD_RESULT" 0/built "a first build succeeds"
is "$(cat "$LG_STATE/www/alpha/current/index.html")" \
  '<!doctype html><title>alpha</title><p>alpha build 1</p>' "the build is published under current"
is "$(readlink "$LG_STATE/www/alpha/current" | cut -d / -f 1)" versions "current is a relative symlink"
is "$(sed -n 1p "$LG_STATE/www/alpha/current/env.txt")" name=alpha "BUILD sees LG_FEATURE_NAME"
is "$(sed -n 3p "$LG_STATE/www/alpha/current/env.txt")" "cwd=$LG_FEATURES_DIR/alpha" "BUILD runs from its directory"
is "$(lg_feature_state alpha state)|$(lg_feature_state alpha count)|$(lg_feature_state alpha count_unit)" \
  'ok|3|pages' "the state file records ok and the count"
is "$(grep -c '^[a-z_]*=' "$LG_STATE/build/alpha.state")" 6 "the state file has its six keys"
case $(lg_feature_state alpha built_at) in
  20[0-9][0-9]-[01][0-9]-[0-3][0-9]T[0-2][0-9]:[0-5][0-9]:[0-6][0-9]Z) ok "built_at is an ISO-8601 UTC time" ;;
  *) fail "built_at is an ISO-8601 UTC time" ;;
esac
is "$(cat "$LG_STATE/build/alpha.fingerprint")" t1 "the fingerprint of the good build is recorded"
is "$(cat "$LG_STATE/build/alpha.log")" "alpha build 1 done" "the build log holds the build's output"
is "$(find "$LG_STATE/www/alpha" -maxdepth 1 -name 'tmp.*' | wc -l | tr -d ' ')" 0 "no tmp dir is left"
check_fails "the lock and the meta file are gone" ls "$LG_STATE/build/alpha.lock" "$LG_STATE/build/alpha.meta"

cp -p "$LG_STATE/build/alpha.state" "$T_TMP/state.before"
cur=$(readlink "$LG_STATE/www/alpha/current")
lg_feature_build alpha 2>>"$T_TMP/err"
is "$?/$LG_BUILD_RESULT" 0/skipped "an unchanged fingerprint skips the build"
is "$(readlink "$LG_STATE/www/alpha/current")" "$cur" "a skipped build publishes nothing"
check "a skipped build rewrites nothing" test ! "$LG_STATE/build/alpha.state" -nt "$T_TMP/state.before"
is "$(cat "$LG_T/alpha.n")" 1 "a skipped build does not run BUILD"
echo t2 >"$LG_T/alpha.token"
lg_feature_build alpha 2>>"$T_TMP/err"
is "$LG_BUILD_RESULT/$(cat "$LG_T/alpha.n")/$(cat "$LG_STATE/build/alpha.fingerprint")" built/2/t2 \
  "a new fingerprint rebuilds"
lg_feature_build alpha --force 2>>"$T_TMP/err"
is "$LG_BUILD_RESULT/$(cat "$LG_T/alpha.n")" built/3 "--force rebuilds whatever the fingerprint says"
lg_feature_build alpha --force 2>>"$T_TMP/err"
is "$(find "$LG_STATE/www/alpha/versions" -mindepth 1 -maxdepth 1 | wc -l | tr -d ' ')" 2 "two versions are kept"

lg_feature_build beta 2>>"$T_TMP/err"
is "$?/$LG_BUILD_RESULT/$(lg_feature_state beta count)" 0/built/ "a build without a count is fine"
good=$(lg_feature_state beta built_at)
cur=$(readlink "$LG_STATE/www/beta/current")
echo fail >"$LG_T/beta.mode"
lg_feature_build beta 2>>"$T_TMP/err"
is "$?/$LG_BUILD_RESULT" 1/failed "a failing BUILD is reported"
is "$(lg_feature_state beta state)/$(lg_feature_state beta reason)" fail/exit "state=fail, reason=exit"
is "$(lg_feature_state beta built_at)" "$good" "built_at still names the last good build"
is "$(readlink "$LG_STATE/www/beta/current")" "$cur" "the last good build stays live"
check "the failure is in the build log" grep -q 'failing on purpose' "$LG_STATE/build/beta.log"
echo empty >"$LG_T/beta.mode"
lg_feature_build beta 2>>"$T_TMP/err"
is "$?/$(lg_feature_state beta reason)" 1/no_output "exit 0 without an index.html is reason=no_output"
echo slow >"$LG_T/beta.mode"
echo 1 >"$LG_T/beta.timeout"
t0=$(lg_now)
lg_feature_build beta 2>>"$T_TMP/err"
is "$?/$(lg_feature_state beta reason)" 1/timeout "a build over its TIMEOUT is reason=timeout"
check "the timeout is enforced" test "$(($(lg_now) - t0))" -le 6
check_fails "the timed-out build's processes are gone" pgrep -f 'sleep 3117'
is "$(find "$LG_STATE/www/beta" -maxdepth 1 -name 'tmp.*' | wc -l | tr -d ' ')" 0 "a failed build leaves no tmp dir"

# Two builds of one feature must not overlap.
echo 900 >"$LG_T/beta.timeout"
(lg_feature_build beta 2>/dev/null) &
slow=$!
t_kill_later "$slow"
if wait_until 5 test -f "$LG_STATE/build/beta.lock/pid"; then
  lg_feature_build beta 2>>"$T_TMP/err"
  is "$?/$LG_BUILD_RESULT" 2/busy "a second build of the same feature is refused while one runs"
  # The builder is the subshell itself, or (LG_BUILD_BIN) a process under it.
  case " $(lg_descendants "$slow" | tr '\n' ' ')" in
    *" $(cat "$LG_STATE/build/beta.lock/pid") "*) ok "the lock names the builder's own pid" ;;
    *) fail "the lock names the builder's own pid" ;;
  esac
else
  fail "the slow build took the lock"
fi
lg_kill_tree KILL "$slow"
wait "$slow" 2>/dev/null
check "a killed build leaves its lock behind" test -d "$LG_STATE/build/beta.lock"
echo ok >"$LG_T/beta.mode"
lg_feature_build beta 2>"$T_TMP/err.lock"
is "$?/$LG_BUILD_RESULT/$(lg_feature_state beta state)" 0/built/ok "a stale lock is detected and the build runs"
check "the stale lock is mentioned" grep -q 'stale build lock' "$T_TMP/err.lock"

# A FINGERPRINT command that fails gives no token, whatever it printed: the build runs every time.
printf '#!/bin/sh\necho "find: /vault/x: Permission denied"\nexit 1\n' >"$LG_FEATURES_DIR/alpha/fp.sh"
lg_feature_build alpha 2>>"$T_TMP/err"
first=$LG_BUILD_RESULT
lg_feature_build alpha 2>>"$T_TMP/err"
is "$first/$LG_BUILD_RESULT" built/built "a failing FINGERPRINT command never skips the build"
check_fails "its output is not recorded as a token" test -e "$LG_STATE/build/alpha.fingerprint"

# An interrupted `build` cleans up after itself, and only after itself.
echo slow >"$LG_T/beta.mode"
build_cli beta >/dev/null 2>&1 &
cli=$!
t_kill_later "$cli"
if wait_until 10 beta_building; then
  kill -s TERM "$cli"
  wait "$cli" 2>/dev/null
  is "$?" 130 "an interrupted build exits 130"
  check "an interrupted build leaves no lock, meta file or tmp dir" no_build_litter
  check_fails "an interrupted build leaves no process" pgrep -f 'sleep 3117'
else
  fail "the build to interrupt started"
fi
echo ok >"$LG_T/beta.mode"
# The signal lands before the lock attempt (the fingerprint is still running), and the lock is another build's.
# The shell acts on it once the fingerprint's command substitution returns, hence a short sleep.
slow_fp 3
mkdir -p "$LG_STATE/build/alpha.lock" "$LG_STATE/www/alpha/tmp.held"
echo "$$" >"$LG_STATE/build/alpha.lock/pid"
build_cli alpha >/dev/null 2>&1 &
cli=$!
t_kill_later "$cli"
if wait_until 10 test -e "$LG_T/fp.started"; then
  kill -s TERM "$cli"
  wait "$cli" 2>/dev/null
  is "$?" 130 "a build interrupted before it took the lock exits 130"
  is "$(cat "$LG_STATE/build/alpha.lock/pid" 2>/dev/null)" "$$" "it leaves another build's lock alone"
  check "it leaves another build's tmp dir alone" test -d "$LG_STATE/www/alpha/tmp.held"
else
  fail "the fingerprint command to interrupt started"
fi
rm -rf "$LG_STATE/build/alpha.lock" "$LG_STATE/www/alpha/tmp.held"
plain_fp

# State is private to the user, whatever umask the caller has. Symlinks are left out: Linux gives every one mode 0777.
(
  umask 022
  LG_STATE=$T_TMP/private
  export LG_STATE
  build_cli alpha >/dev/null 2>&1
)
is "$(find "$T_TMP/private" ! -type l \( -perm -040 -o -perm -004 \) | wc -l | tr -d ' ')" 0 \
  "nothing under LG_STATE is readable by group or others"
is "$(find "$LG_STATE" -maxdepth 0 \( -perm -040 -o -perm -004 \))" "" "an existing LG_STATE is tightened to 0700"

out=$(lg_cmd_build 2>/dev/null)
is "$?" 1 "build returns 1 when a feature fails"
# The shim sources lib/site.sh, so `lookingglass build` renders the portal first; the binary always does.
lines=$(printf '%s\n' "$out" | awk '{ print $1 "-" $2 }' | tr '\n' ' ')
is "$lines" "${LG_BUILD_BIN:+ok-site }ok-alpha ok-beta FAIL-gamma " "build prints one line per feature"
out=$(build_cli alpha 2>/dev/null)
is "$?/$out" "0/ok    alpha  3 pages" "lookingglass build <feature> builds one feature"
check_fails "lookingglass build of an unknown feature fails" "${LG_BUILD_BIN:-$LG}" build nope

# ---- the HTTP server and its routes ------------------------------------------------------------------------------

make_site
# start_server: the server under test, LG_HTTP_BIN's or the pinned release's (it reads the config itself).
start_server() {
  "${LG_HTTP_BIN:-$LG_RELEASE_BIN}" http >"$T_TMP/server.log" 2>&1 &
  server=$!
  t_kill_later "$server"
  wait_until 15 answers
}
stop_server() {
  kill "$server" 2>/dev/null
  wait "$server" 2>/dev/null
}

t_conf 'ALLOWED_LOGINS=someone@example.com,other.one+tag@sub-domain.example.org'
lg_load_config
if start_server; then
  # Auth: exact match of one header value, nothing else.
  expect "auth: an allowed login gets 200" 200 / -H "$LOGIN"
  is "$(cat "$T_TMP/body")" '<!doctype html><title>stub portal</title>' "/ is the landing page"
  expect "auth: the second allowed login gets 200" 200 / -H 'Tailscale-User-Login: other.one+tag@sub-domain.example.org'
  expect "auth: an unlisted login gets 403" 403 / -H 'Tailscale-User-Login: mallory@example.com'
  expect "auth: no header gets 403" 403 /
  is "$(cat "$T_TMP/body")" '<!doctype html><title>stub 403</title>' "403 answers with the 403 page"
  is "$(header Content-Security-Policy)" "$LG_DENIED_CSP" "the 403 page has its own policy"
  is "$(header Cache-Control)" no-store "errors are not stored"
  expect "auth: an empty header gets 403" 403 / -H 'Tailscale-User-Login;'
  expect "auth: a prefix of a login gets 403" 403 / -H 'Tailscale-User-Login: someone@example.co'
  expect "auth: a superset of a login gets 403" 403 / -H 'Tailscale-User-Login: someone@example.com.evil.org'
  expect "auth: a regex-style match gets 403" 403 / -H 'Tailscale-User-Login: someone@exampleXcom'
  expect "auth: another case gets 403" 403 / -H 'Tailscale-User-Login: Someone@Example.com'
  expect "auth: two headers, right then wrong, get 403" 403 / -H "$LOGIN" -H 'Tailscale-User-Login: mallory@example.com'
  expect "auth: two headers, wrong then right, get 403" 403 / -H 'Tailscale-User-Login: mallory@example.com' -H "$LOGIN"
  expect "auth: the right header twice gets 403" 403 / -H "$LOGIN" -H "$LOGIN"
  expect "auth: two allowed logins in two headers get 403" 403 / \
    -H "$LOGIN" -H 'Tailscale-User-Login: other.one+tag@sub-domain.example.org'
  expect "auth: two allowed logins in one header get 403" 403 / \
    -H 'Tailscale-User-Login: someone@example.com,other.one+tag@sub-domain.example.org'
  expect "auth: a value of * gets 403" 403 / -H 'Tailscale-User-Login: *'
  expect "auth: a placeholder as the value gets 403" 403 / -H 'Tailscale-User-Login: {args[:]}'
  expect "auth: the header name is case-insensitive" 200 / -H 'tailscale-user-login: someone@example.com'
  expect "auth: the stylesheet is 403 without a login" 403 /assets/lg.css
  expect "auth: a feature is 403 without a login" 403 /alpha/page
  expect "auth: a root file is 403 without a login" 403 /beta.json
  expect "auth: a redirect is 403 without a login" 403 /alpha
  expect "auth: POST without a login is 403, not 405" 403 / -X POST
  expect "auth: a Range header does not cut the 403 page" 403 / -H 'Range: bytes=0-3'
  is "$(cat "$T_TMP/body")" '<!doctype html><title>stub 403</title>' "the 403 page is whole"
  rm "$LG_STATE/site/errors/403.html"
  expect "auth: 403 even when the 403 page is missing" 403 /
  make_site

  # Read-only.
  for method in POST PUT DELETE PATCH OPTIONS; do
    expect "read-only: $method is 405" 405 /beta.json -H "$LOGIN" -X "$method"
  done
  is "$(header Allow)" "GET, HEAD" "405 names the allowed methods"
  expect "read-only: HEAD is allowed" 200 / -H "$LOGIN" --head

  # Portal routes.
  expect "portal: /assets/lg.css" 200 /assets/lg.css -H "$LOGIN"
  is "$(header Content-Type)" "text/css; charset=utf-8" "the stylesheet is text/css"
  expect "portal: /index.html is not a route" 404 /index.html -H "$LOGIN"
  expect "portal: the error pages are not routes" 404 /errors/403.html -H "$LOGIN"
  expect "portal: an unknown path is 404" 404 /nope -H "$LOGIN"
  is "$(cat "$T_TMP/body")" '<!doctype html><title>stub 404</title>' "404 answers with the 404 page"
  expect "portal: a near-miss of a route is 404" 404 /alphax -H "$LOGIN"
  expect "portal: path traversal is 404" 404 /alpha/../../etc/passwd -H "$LOGIN" --path-as-is

  # Feature routes: pretty URLs, both SLASH modes, root files.
  expect "feature: /alpha redirects to /alpha/" 308 /alpha -H "$LOGIN"
  is "$(header Location)" /alpha/ "the redirect keeps the route prefix"
  expect "feature: /alpha/ is the index" 200 /alpha/ -H "$LOGIN"
  expect "feature: /alpha/page is page.html" 200 /alpha/page -H "$LOGIN"
  is "$(cat "$T_TMP/body")" '<!doctype html><p>alpha page</p>' "the extensionless URL serves the page"
  expect "feature: /alpha/page.html also works" 200 /alpha/page.html -H "$LOGIN"
  expect "feature: a directory without its slash redirects" 308 /alpha/sub -H "$LOGIN"
  is "$(header Location)" /alpha/sub/ "the directory redirect keeps the route prefix"
  expect "feature: /alpha/sub/ is that directory's index" 200 /alpha/sub/ -H "$LOGIN"
  expect "feature: a miss inside a feature is 404" 404 /alpha/missing -H "$LOGIN"
  is "$(cat "$T_TMP/body")" '<!doctype html><p>alpha own 404</p>' "a feature's own 404.html is used"
  expect "feature: SLASH=both serves /beta" 200 /beta -H "$LOGIN"
  is "$(header Content-Security-Policy)" "default-src 'self'; img-src 'self' data:" "a feature's CSP is sent"
  expect "feature: SLASH=both serves /beta/" 200 /beta/ -H "$LOGIN"
  expect "feature: a root file is served at the root" 200 /beta.json -H "$LOGIN"
  is "$(header Content-Type)" application/json "the root file has its type"
  is "$(header Content-Security-Policy)" "$LG_PORTAL_CSP" "a root file has the portal policy"
  expect "feature: a miss without an own 404.html gets the portal's" 404 /beta/missing -H "$LOGIN"
  is "$(cat "$T_TMP/body")" '<!doctype html><title>stub 404</title>' "the portal 404 page is used"

  # Not built yet.
  expect "unbuilt: /gamma/ is 503" 503 /gamma/ -H "$LOGIN"
  is "$(cat "$T_TMP/body")" '<!doctype html><title>stub 503</title>' "503 answers with the 503 page"
  expect "unbuilt: the portal still answers" 200 / -H "$LOGIN"
  mv "$LG_STATE/www/beta/current" "$LG_STATE/www/beta/current.away"
  expect "unbuilt: no current symlink is 503" 503 /beta -H "$LOGIN"
  expect "unbuilt: a root file is 503 too" 503 /beta.json -H "$LOGIN"
  ln -s versions/absent "$LG_STATE/www/beta/current"
  expect "unbuilt: a dangling current symlink is 503" 503 /beta/ -H "$LOGIN"
  rm "$LG_STATE/www/beta/current"
  mv "$LG_STATE/www/beta/current.away" "$LG_STATE/www/beta/current"
  expect "unbuilt: back to 200 once current is there" 200 /beta -H "$LOGIN"

  # Headers.
  # /api/v1 is the Rust server's alone.
  expect "api: portal.json" 200 /api/v1/portal.json -H "$LOGIN"
  expect "api: a feature's own JSON" 200 /api/v1/beta.json -H "$LOGIN"
  expect "api: behind auth" 403 /api/v1/portal.json
  expect "api: the event stream, its headers" 200 /api/v1/events -I -H "$LOGIN"
  expect "api: the event stream is behind auth" 403 /api/v1/events
  lg_curl_backend /api/v1/events -sN -H "$LOGIN" >"$T_TMP/events" 2>/dev/null &
  events=$!
  t_kill_later "$events"
  if wait_until 5 grep -q '^event: hello' "$T_TMP/events"; then
    ok "events: a stream starts with a hello"
    check "events: the hello has every feature" grep -q '"feature":"gamma"' "$T_TMP/events"
    lg_feature_build alpha --force 2>/dev/null
    if wait_until 5 grep -q '^data: {"feature":"alpha","state":"ok"' "$T_TMP/events"; then
      ok "events: a published build is an event"
    else
      fail "events: a published build is an event"
    fi
    check_fails "events: no count and no reason" grep -q 'count\|reason' "$T_TMP/events"
  else
    fail "events: a stream starts with a hello"
  fi
  kill "$events" 2>/dev/null
  wait "$events" 2>/dev/null
  expect "headers: GET /" 200 / -H "$LOGIN"
  is "$(header Content-Security-Policy)" "$LG_PORTAL_CSP" "portal pages have the strict policy"
  is "$(header X-Content-Type-Options)/$(header X-Frame-Options)/$(header Referrer-Policy)" \
    nosniff/DENY/no-referrer "nosniff, no framing, no referrer"
  is "$(header Cross-Origin-Resource-Policy)/$(header Cache-Control)" same-origin/no-cache \
    "same-origin resources, revalidated"
  is "$(header Server)" "" "no Server header"
  etag=$(header Etag)
  expect "headers: a matching ETag is 304" 304 / -H "$LOGIN" -H "If-None-Match: $etag"
  expect "headers: an error" 404 /nope -H "$LOGIN"
  is "$(header Server)/$(header Cache-Control)" /no-store "errors have no Server header and are not stored"

  # The listener.
  expect "tcp: any Host is served" 200 / -H "$LOGIN" -H 'Host: box.example.ts.net'
  expect "tcp: any Host still needs a login" 403 / -H 'Host: box.example.ts.net'
  curl -q -s -o /dev/null --max-time 3 "http://[::1]:$PORT/"
  is "$?" 7 "tcp: nothing listens on ::1"
  check "the access log has the login and the status" \
    grep -q '"status":403,"login":"mallory@example.com"' "$T_TMP/server.log"
  check_fails "the access log has no request headers" grep -q '"headers"' "$T_TMP/server.log"

  # ---- the negative tests of design/http.md ----------------------------------------------------------------------
  # Written before the Rust server, against Caddy; where design/http.md changed Caddy's answer on purpose, the Rust
  # server's is the one checked, and the comment says what Caddy did.
  build=$(cd -P "$LG_STATE/www/alpha/current" && pwd)
  printf 'hidden\n' >"$build/.secret"
  printf 'outside the build\n' >"$T_TMP/outside.txt"
  ln -s "$T_TMP/outside.txt" "$build/escape.txt"
  printf 'plain words in a file with no known extension\n' >"$build/blob.lgunknown"
  awk 'BEGIN { for (i = 0; i < 200; i++) print "<p>a line of text to make the page worth compressing</p>" }' \
    >"$build/big.html"

  # Paths.
  expect "paths: encoded traversal is 404" 404 /alpha/%2e%2e/%2e%2e/etc/passwd -H "$LOGIN" --path-as-is
  expect "paths: a . segment" 404 /alpha/./page -H "$LOGIN" --path-as-is
  expect "paths: a .. segment inside the route" 404 /alpha/sub/../page -H "$LOGIN" --path-as-is
  expect "paths: an empty segment" 404 /alpha//page -H "$LOGIN" --path-as-is
  expect "paths: an encoded slash" 404 /alpha/sub%2Findex.html -H "$LOGIN" --path-as-is
  expect "paths: a dotfile in a build" 404 /alpha/.secret -H "$LOGIN"
  expect "paths: a symlink that leads out of a build" 404 /alpha/escape.txt -H "$LOGIN"

  # Types: for an extension it cannot name, Caddy sends no type at all; the Rust server says octet-stream.
  expect "types: an unknown extension" 200 /alpha/blob.lgunknown -H "$LOGIN"
  is "$(header Content-Type)" "application/octet-stream" \
    "types: an unknown extension's type"

  # Ranges and validators.
  expect "range: one range" 206 /alpha/page.html -H "$LOGIN" -H 'Range: bytes=0-3'
  is "$(cat "$T_TMP/body")" '<!do' "range: the bytes asked for"
  expect "range: several ranges" 200 /alpha/page.html -H "$LOGIN" -H 'Range: bytes=0-1,3-4'
  expect "range: an unsatisfiable range" 416 /alpha/page.html -H "$LOGIN" -H 'Range: bytes=9999-'
  expect "validators: the 403 page" 403 /
  denied_etag=$(header Etag)
  expect "validators: a 403 page's ETag never makes a 304" 403 / -H "If-None-Match: ${denied_etag:-\"x\"}"

  # Compression.
  expect "gzip: a large text page" 200 /alpha/big.html -H "$LOGIN" -H 'Accept-Encoding: gzip'
  is "$(header Content-Encoding)" gzip "gzip: it is compressed"
  expect "zstd: asked for alone" 200 /alpha/big.html -H "$LOGIN" -H 'Accept-Encoding: zstd'
  is "$(header Content-Encoding)" '' "zstd: not offered (Caddy compressed it)"
  expect "gzip: never with a range" 206 /alpha/big.html -H "$LOGIN" -H 'Accept-Encoding: gzip' -H 'Range: bytes=0-9'
  is "$(header Content-Encoding)" "" "gzip: a range is sent as it is"

  # Headers.
  expect "headers: spaces around the login are the parser's" 200 / -H 'Tailscale-User-Login:   someone@example.com  '
  big=$(awk 'BEGIN { for (i = 0; i < 20000; i++) printf "a" }')
  expect "headers: over 16 KB" 431 / -H "$LOGIN" -H "X-Big: $big"
  many=''
  i=0
  while [ "$i" -lt 150 ]; do
    many="$many -H X-Many-$i:x"
    i=$((i + 1))
  done
  # shellcheck disable=SC2086  # one argument per header
  expect "headers: 150 small fields" 431 / -H "$LOGIN" $many

  # Raw requests, which curl will not send.
  # raw FORMAT [HOLD]: the request is a printf format, so its escapes (\r\n, \000) become the bytes sent.
  # shellcheck disable=SC2059
  raw() { printf "$1" | "$LG_NODE" "$T_ROOT/tests/http-raw.mjs" "$PORT" ${2:+"$2"}; }
  ok_login='Tailscale-User-Login: someone@example.com\r\n'
  is "$(raw "GET / HTTP/1.1\r\nHost: x\r\n${ok_login}\r\n")" 200 "raw: a plain request"
  # Go joins a folded header and lets the login through; hyper refuses the fold.
  is "$(raw "GET / HTTP/1.1\r\nHost: x\r\nTailscale-User-Login:\r\n someone@example.com\r\n\r\n")" \
    400 "raw: a folded login header"
  is "$(raw "GET / HTTP/1.1\r\nHost: x\r\nTailscale-User-Login: someone@example.com\000\r\n\r\n")" 400 \
    "raw: a NUL in the login"
  is "$(raw "GET / HTTP/1.1\r\nHost: x\r\nTailscale-User-Login: someone@example.com\351\r\n\r\n")" 403 \
    "raw: a byte outside ASCII in the login"
  # Both drop the length and read the chunks, as RFC 9112 section 6.1 has it; hyper then closes the connection, so
  # nothing can be smuggled in behind the request.
  both='Content-Length: 4\r\nTransfer-Encoding: chunked\r\n'
  is "$(raw "GET / HTTP/1.1\r\nHost: x\r\n${ok_login}${both}\r\n0\r\n\r\n")" \
    200 "raw: Content-Length with Transfer-Encoding"
  is "$(raw "GET http://evil.example/ HTTP/1.1\r\nHost: x\r\n${ok_login}\r\n")" 400 \
    "raw: an absolute-form target"
  # Go's server answers OPTIONS * itself, before any handler: Caddy's auth never sees it. An empty 200 that serves
  # nothing; the Rust server refuses the target.
  is "$(raw "OPTIONS * HTTP/1.1\r\nHost: x\r\n${ok_login}\r\n")" 400 "raw: OPTIONS *"
  is "$(raw "OPTIONS * HTTP/1.1\r\nHost: x\r\n\r\n")" 400 "raw: OPTIONS * without a login"
  is "$(raw "GET / HTTP/1.1\r\nHost: x\r\n" 12)" closed "raw: a header block not finished in 10 s is dropped"

  rm -f "$build/.secret" "$build/escape.txt" "$build/blob.lgunknown" "$build/big.html"
  stop_server
else
  fail "the server starts (tcp); see $T_TMP/server.log"
  cat "$T_TMP/server.log"
fi

t_conf LISTEN=unix
lg_load_config
if start_server; then
  case $(ls -l "$SOCKET_PATH") in
    srw-------*) ok "unix: the socket is mode 0600" ;;
    *) fail "unix: the socket is mode 0600" ;;
  esac
  expect "unix: an allowed login gets 200" 200 / -H "$LOGIN"
  expect "unix: no header gets 403" 403 /
  expect "unix: a feature is served" 200 /alpha/page -H "$LOGIN"
  curl -q -s -o /dev/null --max-time 3 "http://127.0.0.1:$PORT/"
  is "$?" 7 "unix: no TCP listener"
  stop_server
  check_fails "unix: the socket is removed on stop" test -e "$SOCKET_PATH"
else
  fail "the server starts (unix); see $T_TMP/server.log"
  cat "$T_TMP/server.log"
fi

# ---- serve -----------------------------------------------------------------------------------------------------

# Everything `serve` starts mentions the temp dir or one of these on its command line.
leftovers() {
  # shellcheck disable=SC2009  # pgrep cannot print the full command line portably
  ps -A -o pid,args | grep -e "$T_TMP" -e 'sleep 3117' | grep -v -e grep -e "tests/core.sh" || :
}
# serve_cli: `lookingglass serve`, by LG_SERVE_BIN under the shim's umask, or else by the shell: the shim routes
# serve to the pinned binary, which smoke.sh runs end to end, so LG_IMPL=sh keeps the fallback tested. It execs, so
# the pid is the supervisor's.
serve_cli() {
  if [ -n "${LG_SERVE_BIN:-}" ]; then
    beta_timeout_toml
    umask 077
    exec env LG_HANDOVER_DRAIN=2 "$LG_SERVE_BIN" serve
  fi
  exec env LG_IMPL=sh "$LG" serve
}
# server_pid: the process that answers HTTP: the shell supervisor's child, or the Rust serve itself.
server_pid() {
  if [ -n "${LG_SERVE_BIN:-}" ]; then echo "$serve"; else cat "$LG_STATE/http.pid"; fi
}
start_serve() {
  (serve_cli) >>"$T_TMP/serve.log" 2>&1 &
  serve=$!
  t_kill_later "$serve"
  wait_until 30 answers
}

t_conf
lg_load_config
rm -rf "$LG_STATE/www" "$LG_STATE/build"
make_site
echo ok >"$LG_T/beta.mode"
if start_serve; then
  ok "serve: the server answers"
  is "$(cat "$LG_STATE/serve.pid")" "$serve" "serve: serve.pid holds the supervisor's pid"
  case $(cat "$LG_STATE/serve.started") in
    '' | *[!0-9]*) fail "serve: serve.started holds epoch seconds" ;;
    *) ok "serve: serve.started holds epoch seconds" ;;
  esac
  expect "serve: no login is 403" 403 /
  wait_until 15 state_is alpha ok && wait_until 15 state_is beta ok && wait_until 15 state_is gamma fail
  is "$(lg_feature_state alpha state)/$(lg_feature_state beta state)/$(lg_feature_state gamma state)" \
    ok/ok/fail "serve: every feature is built at start, a failing one included"
  expect "serve: a built feature is served" 200 /alpha/page -H "$LOGIN"
  expect "serve: the failed feature is 503, the portal is up" 503 /gamma/ -H "$LOGIN"

  # beta has no fingerprint: it is rebuilt every INTERVAL (2 s). alpha's token is unchanged: it is not.
  alpha_n=$(cat "$LG_T/alpha.n")
  cur=$(readlink "$LG_STATE/www/beta/current")
  check "serve: a feature is rebuilt on its interval" wait_until 10 current_changed beta "$cur"
  cur=$(readlink "$LG_STATE/www/beta/current")
  check "serve: and again on the next one" wait_until 10 current_changed beta "$cur"
  is "$(cat "$LG_T/alpha.n")" "$alpha_n" "serve: an unchanged fingerprint is not rebuilt"
  cur=$(readlink "$LG_STATE/www/alpha/current")
  echo t3 >"$LG_T/alpha.token"
  check "serve: a changed fingerprint is rebuilt within the interval" wait_until 10 current_changed alpha "$cur"

  echo fail >"$LG_T/beta.mode"
  check "serve: a build that starts failing is recorded" wait_until 10 state_is beta fail
  expect "serve: its last good build is still served" 200 /beta -H "$LOGIN"
  check "serve: the supervisor survives failing builds" kill -s 0 "$serve"

  (serve_cli) >"$T_TMP/serve2.log" 2>&1
  is "$?" 1 "serve: a second serve refuses to start"
  check "serve: and says who holds the lock" grep -q "already running (pid $serve" "$T_TMP/serve2.log"
  expect "serve: the first one is untouched" 200 /alpha/ -H "$LOGIN"
  is "$(cat "$LG_STATE/serve.pid")" "$serve" "serve: the lock still names the first one"

  # A long build of one feature does not hold up the others: each has its own slot.
  echo slow >"$LG_T/beta.mode"
  wait_until 10 beta_building || fail "serve: the slow build started"
  cur=$(readlink "$LG_STATE/www/alpha/current")
  echo t4 >"$LG_T/alpha.token"
  check "serve: another feature is rebuilt while a slow build runs" wait_until 10 current_changed alpha "$cur"
  cur=$(readlink "$LG_STATE/www/alpha/current")
  echo t5 >"$LG_T/alpha.token"
  check "serve: and rebuilt again" wait_until 10 current_changed alpha "$cur"
  check "serve: the slow build is still running" pgrep -f 'sleep 3117'
  check "serve: the slow build still holds its lock" test -d "$LG_STATE/build/beta.lock"

  # TERM in the middle of a long build: everything stops, nothing is left.
  server=$(server_pid)
  kill -s TERM "$serve"
  wait_until 20 gone "$serve"
  wait "$serve" 2>/dev/null
  is "$?" 0 "serve: TERM is a clean stop (exit 0)"
  check "serve: the server is gone after TERM" gone "$server"
  is "$(leftovers)" "" "serve: no process is left after TERM"
  check_fails "serve: serve.pid is removed" test -e "$LG_STATE/serve.pid"
  check_fails "serve: nothing answers any more" answers
  check "serve: the stopped build's lock, meta file and tmp dir are removed" no_build_litter
else
  fail "serve: the server answers; see the log below"
  cat "$T_TMP/serve.log"
fi

# A stale pid file (a pid that is not a running serve) must not block the next start.
echo ok >"$LG_T/beta.mode"
echo "$$" >"$LG_STATE/serve.pid"
if start_serve; then
  ok "serve: a stale serve.pid is replaced"
  is "$(cat "$LG_STATE/serve.pid")" "$serve" "serve: the lock names the new supervisor"
  check "serve: the feature whose build was stopped builds again" wait_until 10 state_is beta ok
  if [ -n "${LG_SERVE_BIN:-}" ]; then
    # No server of its own to die: a plain stop, and the next case starts afresh.
    kill -s TERM "$serve"
    wait_until 20 gone "$serve"
    wait "$serve" 2>/dev/null
    is "$?" 0 "serve: TERM again is a clean stop"
  else
    server=$(server_pid)
    kill -s KILL "$server"
    wait_until 10 gone "$serve"
    wait "$serve" 2>/dev/null
    is "$?" 1 "serve: exits 1 when the server dies"
  fi
  is "$(leftovers)" "" "serve: no process is left after the server died"
  check_fails "serve: serve.pid is removed after the server died" test -e "$LG_STATE/serve.pid"
else
  fail "serve: a stale serve.pid is replaced; see the log below"
  cat "$T_TMP/serve.log"
fi

# SIGKILL of the supervisor orphans its server (the shell's) or a running build (the Rust serve's); the next start
# must stop it.
if start_serve; then
  if [ -n "${LG_SERVE_BIN:-}" ]; then
    echo slow >"$LG_T/beta.mode"
    wait_until 15 beta_building || fail "serve: the slow build started before the SIGKILL"
    orphan=$(pgrep -f 'sleep 3117' | head -n 1)
  else
    orphan=$(cat "$LG_STATE/http.pid")
  fi
  kill -s KILL "$serve"
  wait "$serve" 2>/dev/null
  t_kill_later "$orphan"
  check "serve: SIGKILL leaves it running" kill -s 0 "$orphan"
  echo ok >"$LG_T/beta.mode"
  [ -n "${LG_SERVE_BIN:-}" ] || sleep 3 # let a build that was running finish
  if start_serve && { [ -n "${LG_SERVE_BIN:-}" ] || wait_until 15 new_server "$orphan"; }; then
    check "serve: what SIGKILL orphaned is stopped by the next start" wait_until 15 gone "$orphan"
    # A scheduled job that is still in its fingerprint command holds no lock. A lock on its feature then belongs
    # to another build (a hand-run one), and the stop must leave it and its tmp dir alone.
    slow_fp 3117
    if wait_until 15 test -e "$LG_T/fp.started"; then
      mkdir -p "$LG_STATE/build/alpha.lock" "$LG_STATE/www/alpha/tmp.held"
      echo "$$" >"$LG_STATE/build/alpha.lock/pid"
    else
      fail "serve: the scheduled fingerprint command started"
    fi
    if [ -n "${LG_SERVE_BIN:-}" ]; then
      # The binary's HUP is the handover (src/serve.rs): the job still in its fingerprint command outlasts the
      # drain, is cancelled, and the process carries on as the same pid.
      rm -f "$LG_STATE/reload.result"
      fp_sleep=$(pgrep -f 'sleep 3117' | head -n 1)
      kill -s HUP "$serve"
      check "serve: HUP hands over" wait_until 30 grep -q '^ok ' "$LG_STATE/reload.result"
      check "serve: to the same pid" kill -s 0 "$serve"
      is "$(cat "$LG_STATE/serve.pid")" "$serve" "serve: which still holds the lock"
      check "serve: the cancelled job's fingerprint command is stopped" wait_until 10 gone "$fp_sleep"
      expect "serve: and serves" 200 /alpha/ -H "$LOGIN"
      kill -s TERM "$serve"
    else
      kill -s HUP "$serve"
    fi
    wait_until 20 gone "$serve"
    wait "$serve" 2>/dev/null
    is "$?" 0 "serve: HUP is a clean stop too"
    is "$(leftovers)" "" "serve: no process is left at the end"
    is "$(cat "$LG_STATE/build/alpha.lock/pid" 2>/dev/null)" "$$" "serve: a stop leaves another build's lock alone"
    check "serve: and its tmp dir" test -d "$LG_STATE/www/alpha/tmp.held"
  else
    fail "serve: starts again after SIGKILL; see the log below"
    cat "$T_TMP/serve.log"
  fi
else
  fail "serve: starts a third time; see the log below"
  cat "$T_TMP/serve.log"
fi
rm -rf "$LG_STATE/build/alpha.lock" "$LG_STATE/www/alpha/tmp.held"
plain_fp

# A box without the release, offline so that nothing can be fetched in its place: serve says so and exits 1.
mkdir -p "$T_TMP/cache-nobin"
ln -s "${LG_CACHE:-$T_ROOT/.cache}/node" "$T_TMP/cache-nobin/node"
t_conf
lg_load_config
: >"$T_TMP/serve.log"
(
  unset LG_HTTP_BIN LG_RELEASE_BIN LG_SITE_BIN
  LG_OFFLINE=1 LG_CACHE=$T_TMP/cache-nobin exec "$LG" serve
) >>"$T_TMP/serve.log" 2>&1
is "$?" 1 "serve: without the release, exits 1"
check "serve: and says which build it needs" grep -q "lookingglass build $LG_RELEASE_BUILD .* is not installed" \
  "$T_TMP/serve.log"
check_fails "serve: nothing answers" answers
check_fails "serve: and serve.pid is gone" test -e "$LG_STATE/serve.pid"

t_summary
