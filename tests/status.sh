#!/bin/sh
# Tests for the status feature's data side: the collectors, build.sh and aggregate.mjs.
# The promise under test: whatever a collector does, status.json stays valid, shows one row for it, and carries
# states, timestamps and counts only.
set -u

ROOT=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
# shellcheck source=tests/lib.sh
. "$ROOT/tests/lib.sh"

LG_ROOT=$ROOT
export LG_ROOT
# shellcheck source=lib/util.sh
. "$ROOT/lib/util.sh"

t_tmpdir
t_conf STATUS_INTERVAL=45
t_load_config

# The aggregator needs the pinned Node.
t_tools

FIX=$ROOT/tests/fixtures/collectors
MARK=FIXTURE-SECRET-MARKER
AGG=$ROOT/features/status/aggregate.mjs

# q FILE EXPR: evaluate EXPR against the parsed FILE (d), with c(id) and f(name) to pick a check or a feature.
q() {
  "$LG_NODE" -e '
    const d = JSON.parse(require("fs").readFileSync(process.argv[1], "utf8"));
    const c = (id) => d.checks.find((x) => x.id === id) || {};
    const f = (name) => d.features.find((x) => x.name === name) || {};
    const r = eval(process.argv[2]);
    process.stdout.write(typeof r === "string" ? r : JSON.stringify(r === undefined ? "undefined" : r));
  ' "$1" "$2" 2>/dev/null
}
# eq DESC FILE EXPR WANT
eq() {
  _got=$(q "$2" "$3")
  if [ "$_got" = "$4" ]; then ok "$1"; else fail "$1 (wanted $4, got $_got)"; fi
}
# is DESC GOT WANT
is() {
  if [ "$2" = "$3" ]; then ok "$1"; else fail "$1 (wanted $3, got $2)"; fi
}
# like DESC GOT PATTERN: PATTERN is a shell pattern.
like() {
  # shellcheck disable=SC2254  # a pattern is the point
  case $2 in
    $3) ok "$1" ;;
    *) fail "$1 (got $2)" ;;
  esac
}
valid_json() { "$LG_NODE" -e 'JSON.parse(require("fs").readFileSync(process.argv[1], "utf8"))' "$1"; }
no_marker() { ! grep -q "$MARK" "$1"; }

# A root with fixture features, so features[] can be tested without building notes: everything is the real repo,
# except features/, which holds the real status feature and three fakes.
FAKE=$T_TMP/root
mkdir -p "$FAKE/features"
for e in "$ROOT"/*; do
  [ "${e##*/}" = features ] || ln -s "$e" "$FAKE/${e##*/}"
done
ln -s "$ROOT/features/status" "$FAKE/features/status"
for n in aaa bbb ccc; do
  mkdir -p "$FAKE/features/$n"
  printf '#!/bin/sh\nexit 0\n' >"$FAKE/features/$n/build.sh"
  chmod +x "$FAKE/features/$n/build.sh"
  printf 'NAME=%s\nROUTE=/%s\nBUILD=./build.sh\nINTERVAL=60\nTITLE="Feature %s"\nSUMMARY="A fixture"\n' \
    "$n" "$n" "$n" >"$FAKE/features/$n/manifest"
  # The same for the binary, which renders the page (lib/site.sh) and reads feature.toml.
  printf 'name = "%s"\nroute = "/%s"\nbuild = "./build.sh"\ninterval = 60\n' "$n" "$n" >"$FAKE/features/$n/feature.toml"
  printf 'title = "Feature %s"\nsummary = "A fixture"\n' "$n" >>"$FAKE/features/$n/feature.toml"
done
mkdir -p "$LG_STATE/build"
# The core's build/<name>.state: state, attempted_at, built_at, count, count_unit, reason.
printf '%s\n' state=ok attempted_at=2026-12-18T13:45:00Z built_at=2026-12-18T13:45:00Z count=212 count_unit=pages \
  reason= >"$LG_STATE/build/aaa.state"
printf '%s\n' state=fail attempted_at=2026-12-18T14:00:00Z built_at=2026-12-18T13:30:00Z count=7 count_unit=pages \
  reason=timeout >"$LG_STATE/build/bbb.state"

# The injected collectors, plus two files build.sh must not run.
INJ=$T_TMP/injected
cp -R "$FIX/injected" "$INJ"
printf '#!/bin/sh\nprintf %s\n' "'{\"id\":\"readme\",\"group\":\"box\",\"label\":\"Readme\",\"state\":\"ok\"}'" \
  >"$INJ/README.md"
chmod +x "$INJ/README.md"
printf '#!/bin/sh\nprintf %s\n' "'{\"id\":\"notexec\",\"group\":\"box\",\"label\":\"Notexec\",\"state\":\"ok\"}'" \
  >"$INJ/99-not-executable"
TOGGLE=$T_TMP/toggle
: >"$TOGGLE"

# build OUTDIR [VAR=VALUE…]: run build.sh the way the core does.
build() {
  _out=$1
  shift
  rm -rf "$_out"
  : >"$T_TMP/meta"
  env LG_ROOT="$FAKE" LG_FEATURES_DIR="$FAKE/features" LG_FEATURE_NAME=status LG_FEATURE_META="$T_TMP/meta" \
    LG_TEST_TOGGLE="$TOGGLE" "$@" \
    "$FAKE/features/status/build.sh" "$_out" >"$T_TMP/build.log" 2>&1
}

# ---- feature.toml ----
resolved() { t_resolved status "$@"; }
is "feature.toml: NAME" "$(resolved NAME)" \
  status
is "feature.toml: ROUTE" "$(resolved ROUTE)" \
  /status
is "feature.toml: INTERVAL follows STATUS_INTERVAL" "$(resolved INTERVAL)" \
  45
is "feature.toml: TITLE" "$(resolved TITLE)" \
  Status
is "feature.toml: SUMMARY" "$(resolved SUMMARY)" \
  "Checks on this box"
is "feature.toml: SLASH=both" "$(resolved SLASH)" \
  both
is "feature.toml: ROOT_FILES" "$(resolved ROOT_FILES)" \
  status.json
is "feature.toml: no FINGERPRINT" "$(resolved FINGERPRINT)" ""

# ---- injected collectors through build.sh ----
J=$T_TMP/out1/status.json
start=$(lg_now)
check "build with broken, slow and hostile collectors exits 0" \
  build "$T_TMP/out1" LG_COLLECTORS_DIR="$INJ" LG_COLLECTOR_TIMEOUT=1 OPTIONAL_COLLECTORS=
took=$(($(lg_now) - start))
if [ "$took" -lt 15 ]; then ok "the slow collector cost one timeout (${took}s)"; else fail "build took ${took}s"; fi
check "status.json is valid JSON" valid_json "$J"
check "index.html is rendered next to it" test -s "$T_TMP/out1/index.html"
check "no leftover run directory" sh -c "! ls -d '$LG_STATE'/status/run.* 2>/dev/null | grep -q ."
check_fails "no stray sleep from the slow collector" sh -c "ps -A -o command | grep -q '^sleep 3117\$'"

eq "schema is 1" "$J" 'd.schema' 1
eq "top-level keys in order" "$J" 'Object.keys(d).join()' \
  "schema,generated_at,interval,host,state,counts,checks,features,agents"
eq "no sessions build has left its counts: agents is null" "$J" 'd.agents' null
eq "check keys in order" "$J" 'Object.keys(d.checks[0]).join()' "id,group,label,state,value,unit,at,last_ok_at,reason"
eq "interval comes from STATUS_INTERVAL" "$J" 'd.interval' 45
eq "generated_at is an ISO UTC time" "$J" '/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$/.test(d.generated_at)' true
eq "host is a short sanitised name" "$J" '/^[A-Za-z0-9-]{1,63}$/.test(d.host)' true
eq "two-space JSON with a final newline" "$J" \
  'require("fs").readFileSync(process.argv[1], "utf8") === JSON.stringify(d, null, 2) + "\n"' true

eq "checks keep collector order; README.md, the non-executable and the duplicate are left out" "$J" \
  'd.checks.map((x) => x.id).join()' \
  "good,toggle,broken,slow,badjson,freetext,badlabel,extra,binary,array,huge,failing"
eq "good collector: ok with its value" "$J" \
  'Object.values(c("good")).map((v) => (v === d.generated_at ? "NOW" : v)).join()' "good,box,Good,ok,7,things,,NOW,"
eq "exit 1: one unknown check, reason exit" "$J" '[c("broken").state, c("broken").reason, c("broken").label].join()' \
  "unknown,exit,Broken"
eq "timeout: one unknown check, reason timeout" "$J" '[c("slow").state, c("slow").reason].join()' "unknown,timeout"
eq "bad JSON: one unknown check, reason bad_json" "$J" '[c("badjson").state, c("badjson").reason].join()' \
  "unknown,bad_json"
eq "binary output: unknown, bad_json" "$J" '[c("binary").state, c("binary").reason].join()' "unknown,bad_json"
eq "an array is not a check: unknown, bad_json" "$J" '[c("array").state, c("array").reason].join()' "unknown,bad_json"
eq "output over 64 KB: unknown, bad_json" "$J" '[c("huge").state, c("huge").reason].join()' "unknown,bad_json"
eq "unknown checks carry no value, unit or time" "$J" \
  'd.checks.filter((x) => x.state === "unknown").every((x) => x.value === null && x.unit === null && x.at === null)' \
  true
eq "free text in value, unit, at and reason is dropped, the check stays" "$J" \
  '[c("freetext").state, c("freetext").value, c("freetext").unit, c("freetext").at, c("freetext").reason].join()' \
  "ok,,,,"
eq "free text in label: unknown, bad_json, under its own id and group" "$J" \
  '[c("badlabel").state, c("badlabel").reason, c("badlabel").label, c("badlabel").group].join()' \
  "unknown,bad_json,Badlabel,portal"
eq "extra keys are dropped" "$J" 'Object.keys(c("extra")).join()' "id,group,label,state,value,unit,at,last_ok_at,reason"
eq "a hostile __proto__ key changes nothing" "$J" '[c("extra").state, c("extra").value, ({}).polluted].join()' \
  "warn,,"
eq "a collector cannot set last_ok_at" "$J" 'c("extra").last_ok_at' null
eq "duplicate id: the first collector keeps it" "$J" \
  '[d.checks.filter((x) => x.id === "good").length, c("good").label].join()' "1,Good"
eq "a failing check keeps its value and time" "$J" '[c("failing").state, c("failing").value, c("failing").at].join()' \
  "fail,stopped,2026-12-18T14:00:00Z"
check "nothing a collector printed as text reaches status.json" no_marker "$J"
check "nor the page" no_marker "$T_TMP/out1/index.html"

eq "features: every feature but status, in directory order" "$J" 'd.features.map((x) => x.name).join()' "aaa,bbb,ccc"
eq "feature keys in order" "$J" 'Object.keys(f("aaa")).join()' \
  "name,route,title,state,built_at,attempted_at,count,count_unit,reason"
eq "feature with a good build" "$J" 'Object.values(f("aaa")).join()' \
  "aaa,/aaa,Feature aaa,ok,2026-12-18T13:45:00Z,2026-12-18T13:45:00Z,212,pages,"
eq "feature with a failed build keeps its last good build's facts" "$J" 'Object.values(f("bbb")).join()' \
  "bbb,/bbb,Feature bbb,fail,2026-12-18T13:30:00Z,2026-12-18T14:00:00Z,7,pages,timeout"
eq "feature never built: unknown, not_built" "$J" 'JSON.stringify(Object.values(f("ccc")))' \
  '["ccc","/ccc","Feature ccc","unknown",null,null,null,null,"not_built"]'

eq "counts cover checks and features" "$J" 'd.counts' '{"ok":4,"warn":1,"fail":2,"unknown":8}'
eq "roll-up: fail beats unknown, warn and ok" "$J" 'd.state' fail
check "meta: count is checks plus features" grep -qx 'count=15' "$T_TMP/meta"
check "meta: count_unit" grep -qx 'count_unit=checks' "$T_TMP/meta"

# ---- last_ok_at across runs ----
gen1=$(q "$J" 'd.generated_at')
eq "run 1: an ok check's last_ok_at is this run" "$J" 'c("toggle").last_ok_at === d.generated_at' true
eq "run 1: a check that never was ok has none" "$J" 'c("broken").last_ok_at' null
check "last_ok.json is valid JSON" valid_json "$LG_STATE/status/last_ok.json"
sleep 1
rm -f "$TOGGLE"
J=$T_TMP/out2/status.json
check "run 2 (the toggle collector now fails) exits 0" \
  build "$T_TMP/out2" LG_COLLECTORS_DIR="$INJ" LG_COLLECTOR_TIMEOUT=1 OPTIONAL_COLLECTORS=
eq "run 2: the broken collector keeps its id, group and label" "$J" \
  '[c("toggle").state, c("toggle").reason, c("toggle").group, c("toggle").label].join()' \
  "unknown,exit,portal,Toggle check"
eq "run 2: last_ok_at is carried from run 1" "$J" 'c("toggle").last_ok_at' "$gen1"
eq "run 2: generated_at moved on" "$J" "d.generated_at > '$gen1'" true
eq "run 2: counts" "$J" 'd.counts' '{"ok":3,"warn":1,"fail":2,"unknown":9}'
: >"$TOGGLE"
J=$T_TMP/out3/status.json
check "run 3 (recovered) exits 0" \
  build "$T_TMP/out3" LG_COLLECTORS_DIR="$INJ" LG_COLLECTOR_TIMEOUT=1 OPTIONAL_COLLECTORS=
eq "run 3: last_ok_at is this run again" "$J" 'c("toggle").state + (c("toggle").last_ok_at === d.generated_at)' oktrue
check "the build log names the failed collectors, not the page" grep -q 'collector 20-broken: 1' "$T_TMP/build.log"

# ---- a collector with several rows ----
mkdir "$T_TMP/rows"
cat >"$T_TMP/rows/10-rows" <<EOF
#!/bin/sh
printf '%s' '{"rows":[{"id":"one","group":"services","label":"One","state":"ok","value":"running","x":"$MARK"},
  {"id":"two","group":"services","label":"Two","state":"fail","value":"failed","reason":"exit"},
  {"id":"one","group":"box","label":"Again","state":"ok"},
  {"id":"three","group":"box","label":"$MARK: no","state":"ok"}, "$MARK", null]}'
EOF
printf '#!/bin/sh\necho "{\\"rows\\":[]}"\n' >"$T_TMP/rows/20-none"
printf '#!/bin/sh\necho "{\\"rows\\":7}"\n' >"$T_TMP/rows/30-odd"
chmod 755 "$T_TMP/rows"/*
J=$T_TMP/out-rows/status.json
check "a collector with rows builds" build "$T_TMP/out-rows" LG_COLLECTORS_DIR="$T_TMP/rows" OPTIONAL_COLLECTORS=
eq "each good row is a check; a bad or repeated one is left out; none is fine; odd rows are unknown" "$J" \
  'd.checks.map((x) => [x.id, x.group, x.state, x.value].join(":")).join()' \
  "one:services:ok:running,two:services:fail:failed,odd:box:unknown:"
eq "a row remembers when it was last ok" "$J" 'c("one").last_ok_at === d.generated_at' true
check "nothing else of the rows reaches status.json" no_marker "$J"

# ---- optional collectors that are listed but absent, and odd names ----
J=$T_TMP/out4/status.json
check "a listed optional collector with no file still builds" \
  build "$T_TMP/out4" LG_COLLECTORS_DIR="$T_TMP/none" LG_COLLECTORS_OPTIONAL_DIR="$T_TMP/none" \
  OPTIONAL_COLLECTORS="no-such-thing ../../etc/passwd no-such-thing"
eq "it shows once, unknown and missing; the path-like name is ignored" "$J" \
  'd.checks.map((x) => [x.id, x.group, x.state, x.reason].join(":")).join()' "no_such_thing:optional:unknown:missing"

# ---- roll-up, straight through the aggregator ----
# agg DIR [ARG…]: run the aggregator on a hand-made raw directory DIR; the result is DIR/status.json.
agg() {
  _dir=$1
  shift
  "$LG_NODE" "$AGG" --raw "$_dir" --out "$_dir/status.json" --now 2026-12-18T14:03:00Z --host box.example.ts.net \
    --interval 60 "$@" >"$_dir/stdout" 2>"$_dir/stderr"
}
# raw DIR STATE…: a raw directory with one healthy-looking collector per STATE.
raw() {
  _dir=$1
  shift
  rm -rf "$_dir"
  mkdir -p "$_dir"
  _n=0
  for _s in "$@"; do
    _n=$((_n + 1))
    printf '%s\tc\t%s0-c%s\n' "$_n" "$_n" "$_n" >>"$_dir/index"
    echo 0 >"$_dir/$_n.rc"
    printf '{"id":"c%s","group":"box","label":"C %s","state":"%s"}\n' "$_n" "$_n" "$_s" >"$_dir/$_n.out"
  done
}
R=$T_TMP/raw
raw "$R" ok ok
agg "$R"
eq "roll-up: all ok" "$R/status.json" 'd.state + JSON.stringify(d.counts)' 'ok{"ok":2,"warn":0,"fail":0,"unknown":0}'
raw "$R" ok warn ok
agg "$R"
eq "roll-up: warn beats ok" "$R/status.json" 'd.state' warn
raw "$R" warn ok
echo 124 >"$R/2.rc"
agg "$R"
eq "roll-up: unknown beats warn" "$R/status.json" 'd.state' unknown
raw "$R" warn fail ok
echo 1 >"$R/3.rc"
agg "$R"
eq "roll-up: fail beats unknown" "$R/status.json" 'd.state + JSON.stringify(d.counts)' \
  'fail{"ok":0,"warn":1,"fail":1,"unknown":1}'
raw "$R"
: >"$R/index"
agg "$R"
eq "zero checks and zero features: unknown" "$R/status.json" 'd.state + JSON.stringify(d.counts) + d.checks.length' \
  'unknown{"ok":0,"warn":0,"fail":0,"unknown":0}0'
check "the aggregator reports the count" grep -qx 'count=0' "$R/stdout"
eq "host: short name only" "$R/status.json" 'd.host' box
raw "$R" ok
printf 'Not A Name\tstate\nfeat\t/feat\tA feature\n' >"$R/features"
mkdir -p "$R/build"
printf 'state=<b>%s</b>\nreason=%s\n' "$MARK" "$MARK" >"$R/build/feat.state"
agg "$R" --features "$R/features" --build-dir "$R/build"
eq "a state file that makes no sense: unknown, bad_state" "$R/status.json" \
  '[d.features.length, f("feat").state, f("feat").reason, d.state].join()' "1,unknown,bad_state,unknown"
printf 'state=fail\nreason=Free text %s\ncount=-3\ncount_unit=%s\nbuilt_at=soon\n' "$MARK" "$MARK" \
  >"$R/build/feat.state"
agg "$R" --features "$R/features" --build-dir "$R/build"
eq "free text in a state file is dropped" "$R/status.json" \
  '[f("feat").state, f("feat").reason, f("feat").count, f("feat").count_unit, f("feat").built_at].join()' "fail,,,,"
check "and never reaches status.json" no_marker "$R/status.json"

# ---- the counts the sessions build leaves ----
raw "$R" ok
SUM=$R/summary.json
# agents DESC SUMMARY WANT [ARG…]: the agents key when the summary file holds SUMMARY.
agents() {
  _desc=$1 _want=$3
  printf '%s' "$2" >"$SUM"
  shift 3
  agg "$R" --agents "$SUM" "$@"
  eq "agents: $_desc" "$R/status.json" 'd.agents' "$_want"
}
# sum AT [MORE]: a good summary written at AT; MORE is put after its own fields, so it wins over them.
sum() {
  printf '{"schema":1,"at":"%s","sessions":4,"working":1,"waiting":2,"idle":1,"unknown":0,"ended_24h":7,%s%s}' "$1" \
    '"last_activity":"2026-12-18T14:01:00Z"' "${2:-}"
}
AT=2026-12-18T14:02:50Z
COUNTS='"sessions":4,"working":1,"waiting":2,"idle":1,"unknown":0,"ended_24h":7'
GOOD_AGENTS="{$COUNTS,\"last_activity\":\"2026-12-18T14:01:00Z\",\"at\":\"$AT\"}"
# quiet AT: what the key holds when no activity was recorded.
quiet() { printf '{%s,"last_activity":null,"at":"%s"}' "$COUNTS" "$1"; }
agents "a good summary is taken" "$(sum $AT)" "$GOOD_AGENTS"
eq "agents: sessions that wait change neither the verdict nor the counts" "$R/status.json" \
  'd.state + JSON.stringify(d.counts)' 'ok{"ok":1,"warn":0,"fail":0,"unknown":0}'
check "agents: nor the count for the core" grep -qx 'count=1' "$R/stdout"
agents "keys of any other name are dropped" "$(sum $AT ",\"account\":\"$MARK\",\"project\":\"$MARK\"")" "$GOOD_AGENTS"
check "  and never reach status.json" no_marker "$R/status.json"
agents "no last activity is null, and the rest stays" "$(sum $AT ',"last_activity":null')" \
  "$(quiet 2026-12-18T14:02:50Z)"
agents "five minutes old is still taken" "$(sum 2026-12-18T13:58:00Z ',"last_activity":null')" \
  "$(quiet 2026-12-18T13:58:00Z)"
agents "older is not" "$(sum 2026-12-18T13:57:59Z ',"last_activity":null')" null
agents "  unless the sessions build runs less often than that" "$(sum 2026-12-18T13:50:00Z ',"last_activity":null')" \
  "$(quiet 2026-12-18T13:50:00Z)" \
  --agents-interval 600
agents "one from the future is not" "$(sum 2026-12-18T14:05:00Z)" null
agents "nor one with no time" "$(sum "$MARK")" null
for more in '"working":"1"' '"idle":-1' '"waiting":1.5' '"sessions":5' '"ended_24h":null' '"unknown":1e9' \
  "\"last_activity\":\"$MARK\"" '"last_activity":"2026-12-18T14:02:59Z"'; do
  agents "a bad field gives null: $more" "$(sum $AT ",$more")" null
done
for text in '' null '[1]' '{}' "not json $MARK" '{"__proto__":{"sessions":1}}'; do
  agents "not a summary gives null: '$text'" "$text" null
done
agents "over 4 KB gives null" "$(sum $AT)$(printf '%5000s' '')" null
sum $AT >"$R/elsewhere.json"
rm -f "$SUM"
agg "$R" --agents "$SUM"
eq "agents: a missing file gives null" "$R/status.json" 'd.agents' null
ln -s "$R/elsewhere.json" "$SUM"
agg "$R" --agents "$SUM"
eq "agents: a link gives null" "$R/status.json" 'd.agents' null
rm -f "$SUM"
mkfifo "$SUM"
agg "$R" --agents "$SUM"
eq "agents: a FIFO gives null and does not hang the build" "$R/status.json" 'd.agents' null
rm -f "$SUM"

# ---- hostile input, straight through the aggregator ----
raw "$R" ok ok ok ok ok ok
printf '{"id":"constructor","group":"box","label":"Ctor","state":"warn"}' >"$R/1.out"
printf '{"id":"c2","group":"box","label":"C 2","state":"ok","value":1e999,"at":"2026-02-30T00:00:00Z"}' >"$R/2.out"
awk 'BEGIN { for (i = 0; i < 30000; i++) printf "["; printf "\n" }' >"$R/3.out"
printf 'null' >"$R/4.out"
printf '{"id":"__proto__","group":"box","label":"P","state":"ok"}' >"$R/5.out"
echo "not a number" >"$R/6.rc"
printf 'junk line\n9\tc\t../../escape\n\000\001\n' >>"$R/index"
printf '{"schema":1,"checks":{"__proto__":"x","constructor":"2026-12-01T00:00:00Z","c3":["%s"]},"collectors":[]}' \
  "$MARK" >"$R/last_ok.json"
check "hostile output and a hostile memory file: exits 0" agg "$R" --memory "$R/last_ok.json"
check "and still writes valid JSON" valid_json "$R/status.json"
eq "an id like constructor is just an id, with its remembered last_ok_at" "$R/status.json" \
  '[c("constructor").state, c("constructor").last_ok_at].join()' "warn,2026-12-01T00:00:00Z"
eq "a number that is not finite and a date that does not exist are dropped" "$R/status.json" \
  '[c("c2").state, c("c2").value, c("c2").at].join()' "ok,,"
eq "deep nesting, null, a bad id and a bad exit status: one unknown each" "$R/status.json" \
  'd.checks.slice(2).map((x) => x.id + ":" + x.state + ":" + x.reason).join()' \
  "c3:unknown:bad_json,c4:unknown:bad_json,c5:unknown:bad_json,c6:unknown:exit"
eq "junk index lines add no checks" "$R/status.json" 'd.checks.length' 6
check "the memory file is rewritten clean" no_marker "$R/last_ok.json"
cp "$R/status.json" "$R/keep.json"
agg "$R" --memory "$R/last_ok.json"
check "same input, same bytes" cmp -s "$R/status.json" "$R/keep.json"
check "a missing raw directory still yields valid JSON" agg "$T_TMP/out4" --raw "$T_TMP/absent"
eq "and it says unknown" "$T_TMP/out4/status.json" 'd.state + d.checks.length' unknown0
check_fails "an unwritable output path is an error" "$LG_NODE" "$AGG" --raw "$R" --out "$T_TMP/absent/dir/status.json"

# ---- the real collectors ----
C=$ROOT/features/status/collectors
O=$ROOT/features/status/collectors-optional
# A stand-in tailscale CLI, first in PATH, so the collector is tested without asking the real daemon anything.
mkdir -p "$T_TMP/bin"
cat >"$T_TMP/bin/tailscale" <<'EOF'
#!/bin/sh
[ "$1 $2" = "status --json" ] || exit 64
[ "${FAKE_TS:-}" = down ] && exit 1
printf '{\n  "Version": "1.0.0",\n  "BackendState": "%s",\n  "Self": {"HostName": "FIXTURE-SECRET-MARKER"}\n}\n' \
  "${FAKE_TS:-Running}"
EOF
chmod +x "$T_TMP/bin/tailscale"
PATH=$T_TMP/bin:$PATH
export PATH

like "uptime collector" "$("$C/10-uptime")" \
  '{"id":"uptime","group":"box","label":"Uptime","state":"ok","value":[0-9]*,"unit":"seconds"}'
like "disk collector" "$("$C/20-disk")" \
  '{"id":"disk","group":"box","label":"Disk","state":"*","value":[0-9]*,"unit":"% free"*}'
like "disk: above both thresholds is ok" "$(DISK_WARN_PERCENT=0 DISK_FAIL_PERCENT=0 "$C/20-disk")" \
  '*"state":"ok","value":[0-9]*,"unit":"% free"}'
like "disk: below DISK_WARN_PERCENT warns" "$(DISK_WARN_PERCENT=101 DISK_FAIL_PERCENT=0 "$C/20-disk")" \
  '*"state":"warn","value":[0-9]*,"unit":"% free","reason":"low_space"}'
like "disk: below DISK_FAIL_PERCENT fails" "$(DISK_WARN_PERCENT=101 DISK_FAIL_PERCENT=101 "$C/20-disk")" \
  '*"state":"fail","value":[0-9]*,"unit":"% free","reason":"low_space"}'

ts() { FAKE_TS=$1 "$C/30-tailscale"; }
is "tailscale: Running is connected" "$(ts Running)" \
  '{"id":"tailscale","group":"box","label":"Tailscale","state":"ok","value":"connected"}'
is "tailscale: NeedsLogin is logged_out" "$(ts NeedsLogin)" \
  '{"id":"tailscale","group":"box","label":"Tailscale","state":"fail","value":"logged_out"}'
is "tailscale: Stopped is stopped" "$(ts Stopped)" \
  '{"id":"tailscale","group":"box","label":"Tailscale","state":"fail","value":"stopped"}'
is "tailscale: a CLI that fails is stopped" "$(ts down)" \
  '{"id":"tailscale","group":"box","label":"Tailscale","state":"fail","value":"stopped"}'
# LG_TAILSCALE names the CLI outright, so a path with nothing at it is "no CLI" on any machine.
is "tailscale: no CLI is missing" "$(LG_TAILSCALE=$T_TMP/no-such-tailscale "$C/30-tailscale")" \
  '{"id":"tailscale","group":"box","label":"Tailscale","state":"fail","value":"missing"}'

rm -f "$LG_STATE/serve.pid" "$LG_STATE/serve.started"
is "service: no pid file is stopped" "$("$C/40-service")" \
  '{"id":"service","group":"portal","label":"Service","state":"fail","value":"stopped"}'
echo $$ >"$LG_STATE/serve.pid"
echo 1797602400 >"$LG_STATE/serve.started"
is "service: a live pid is running, since serve.started" "$("$C/40-service")" \
  '{"id":"service","group":"portal","label":"Service","state":"ok","value":"running","at":"2026-12-18T14:00:00Z"}'
sh -c 'echo $$' >"$LG_STATE/serve.pid"
is "service: a dead pid is stopped" "$("$C/40-service")" \
  '{"id":"service","group":"portal","label":"Service","state":"fail","value":"stopped"}'
echo "12; rm -rf $MARK" >"$LG_STATE/serve.pid"
is "service: a pid file that is not a number is stopped" "$("$C/40-service")" \
  '{"id":"service","group":"portal","label":"Service","state":"fail","value":"stopped"}'

# A launchctl that knows five services, with the fields the real one prints.
cat >"$T_TMP/launchctl" <<'FAKE'
#!/bin/sh
# job STATE EXIT PROPERTIES [SIGNAL]
job() {
  printf 'system/x = {\n\tstate = %s\n\tprogram = /SECRET/path\n\tlast exit code = %s\n' "$1" "$2"
  [ -z "${4:-}" ] || printf '\tlast terminating signal = %s\n' "$4"
  printf '\tproperties = %s\n\n\tcoalition = {\n\t\tstate = active\n\t}\n}\n' "$3"
}
case $2 in
  system/x.up) job running '(never exited)' 'keepalive | runatload' ;;
  system/x.down) job 'spawn scheduled' '78: EX_CONFIG' 'keepalive | runatload' ;;
  system/x.photo-sync) job 'not running' 0 'inferred program' ;;
  system/x.bad_run) job 'not running' 1 runatload ;;
  system/x.killed) job 'not running' 0 runatload 'Killed: 9' ;;
  gui/*/x.mine) job 'not running' '(never exited)' runatload ;;
  *) exit 113 ;;
esac
FAKE
chmod 755 "$T_TMP/launchctl"
services() { SERVICES=$1 LG_LAUNCHCTL=$T_TMP/launchctl "$C/45-services" 2>"$T_TMP/services.err"; }
svc() { printf '{"rows":[{"id":"svc_%s","group":"services","label":"%s","state":"%s","value":"%s"}]}' "$@"; }
is "services: none named, no rows" "$(services '')" '{"rows":[]}'
is "services: an initialism is written as one" "$(services x.ci-cache)" "$(svc ci_cache 'CI cache' fail missing)"
is "services: always-on and up" "$(services x.up)" "$(svc up Up ok running)"
is "services: always-on and down fails" "$(services x.down)" "$(svc down Down fail stopped)"
is "services: a scheduled one whose last run was good is idle" "$(services x.photo-sync)" \
  "$(svc photo_sync 'Photo sync' ok idle)"
is "services: one whose last run failed" "$(services x.bad_run)" \
  "$(svc bad_run 'Bad run' fail failed)"
is "services: one that was killed" "$(services x.killed)" "$(svc killed Killed fail killed)"
is "services: one of the account's own that has not run yet" "$(services x.mine)" "$(svc mine Mine ok waiting)"
is "services: one launchd does not have" "$(services x.gone)" "$(svc gone Gone fail missing)"
is "services: a name that is not a label is left out" "$(services "x.up\";$MARK")" '{"rows":[]}'
check "  and is not echoed" sh -c '! grep -q "$1" "$2"' sh "$MARK" "$T_TMP/services.err"
is "services: without launchd there are no rows" \
  "$(SERVICES=x.up LG_LAUNCHCTL=$T_TMP/no-such "$C/45-services")" '{"rows":[]}'

W=$T_TMP/watch.json
watch() {
  printf '%s\n' "$1" >"$W"
  WATCH_FILE=$W LG_WATCH_NOW=1797602550 "$C/46-watch"
}
hw() { printf '{"id":"health_watch","group":"services","label":"Health watch","state":"%s",%s}' "$@"; }
fine='"example":{"ok":true,"detail":""}'
bad="\"x\":{\"ok\":false,\"detail\":\"$MARK\"}"
at='"at":"2026-12-18T14:00:00Z"'
is "watch: no file named, no row" "$(WATCH_FILE='' "$C/46-watch")" '{"rows":[]}'
is "watch: running, nothing wrong" "$(watch "{\"last_run\":1797602400,\"post_error\":\"\",\"checks\":{$fine}}")" \
  "$(hw ok "\"value\":0,\"unit\":\"problems\",$at")"
is "watch: a problem is counted, never named" \
  "$(watch "{\"last_run\":1797602400,\"post_error\":\"\",\"checks\":{$fine,$bad}}")" \
  "$(hw warn "\"value\":1,\"unit\":\"problem\",$at")"
is "watch: one that cannot send alerts warns, whatever it sees" \
  "$(watch "{\"last_run\":1797602400,\"post_error\":\"$MARK\",\"checks\":{$fine}}")" \
  "$(hw warn "\"value\":0,\"unit\":\"problems\",$at,\"reason\":\"cannot_send_alerts\"")"
is "watch: no run for over half an hour is stopped" "$(watch '{"last_run":1797600000,"checks":{}}')" \
  "$(hw fail '"value":"stopped","at":"2026-12-18T13:20:00Z"')"
for _bad in 'not json' '[]' 'null' '{"last_run":"now"}' '{"last_run":-1}'; do
  is "watch: $_bad is no report" "$(watch "$_bad")" "$(hw fail '"value":"no_report"')"
done
is "watch: nor is a missing file" "$(WATCH_FILE=$T_TMP/none "$C/46-watch")" "$(hw fail '"value":"no_report"')"

row_version='{"id":"version","group":"portal","label":"Version","state":"ok","value":'
rm -f "$LG_STATE/serve.build"
is "version: unknown before serve has said" "$("$C/50-version")" "$row_version\"unknown\"}"
echo 62 >"$LG_STATE/serve.build"
is "version: the build that serves" "$("$C/50-version")" "$row_version"'62,"unit":"build"}'
echo '62","x":"' >"$LG_STATE/serve.build"
is "version: anything but a number is unknown" "$("$C/50-version")" "$row_version\"unknown\"}"

row_update='{"id":"update","group":"portal","label":"Updates","state":'
is "update: off by default" "$("$C/60-update")" "$row_update"'"ok","value":"off"}'
is "update: waiting before the first look" "$(AUTO_UPDATE=notify "$C/60-update")" "$row_update"'"ok","value":"waiting"}'
for _pair in current:ok:current available:ok:available applying:ok:applying held:warn:held failed:warn:check_failed; do
  IFS=: read -r _word _state _value <<PAIR
$_pair
PAIR
  printf 'state=%s\nchecked_at=2026-12-18T14:00:00Z\nlatest=20\napplied_at=\n' "$_word" >"$LG_STATE/update.state"
  is "update: $_word" "$(AUTO_UPDATE=apply "$C/60-update")" \
    "$row_update\"$_state\",\"value\":\"$_value\",\"at\":\"2026-12-18T14:00:00Z\"}"
done
printf 'state=/home/x"\nchecked_at=","y":"\n' >"$LG_STATE/update.state"
is "update: nothing from the file but its words and a time" "$(AUTO_UPDATE=apply "$C/60-update")" \
  "$row_update"'"ok","value":"waiting"}'
rm -f "$LG_STATE/update.state" "$LG_STATE/serve.build"

SF=$FIX/status-file/STATUS.md
like "status-file: counts the open items" "$(STATUS_FILE=$SF "$O/status-file")" \
  '{"id":"status_file","group":"optional","label":"Status file","state":"ok","value":3,"unit":"open","at":"*Z"}'
is "status-file: no file is fail, missing" "$(STATUS_FILE=$T_TMP/absent.md "$O/status-file")" \
  '{"id":"status_file","group":"optional","label":"Status file","state":"fail","reason":"missing"}'
is "status-file: unset STATUS_FILE is fail, missing" "$(STATUS_FILE='' "$O/status-file")" \
  '{"id":"status_file","group":"optional","label":"Status file","state":"fail","reason":"missing"}'

VG='{"id":"vault_git","group":"optional","label":"Vault sync","state":'
is "vault-git: no directory is fail, missing" "$(VAULT_PATH=$T_TMP/absent "$O/vault-git")" \
  "$VG"'"fail","reason":"missing"}'
is "vault-git: a directory inside some other repo is not its own repo" \
  "$(VAULT_PATH=$ROOT/tests/fixture-vault "$O/vault-git")" \
  "$VG"'"fail","reason":"missing"}'
if command -v git >/dev/null 2>&1; then
  V=$T_TMP/vault
  mkdir -p "$V"
  g() { git -C "$V" -c user.name=t -c user.email=someone@example.com -c commit.gpgsign=false "$@" >/dev/null 2>&1; }
  g init
  is "vault-git: a repo with no commit and no fetch warns, never_synced" "$(VAULT_PATH=$V "$O/vault-git")" \
    "$VG"'"warn","reason":"never_synced"}'
  echo "$MARK" >"$V/$MARK.md"
  g add .
  GIT_AUTHOR_DATE=2026-01-01T00:00:00Z GIT_COMMITTER_DATE=2026-01-01T00:00:00Z g commit -m "$MARK subject"
  is "vault-git: an old last commit warns, with its time" "$(VAULT_PATH=$V VAULT_SYNC_WARN_HOURS=1 "$O/vault-git")" \
    "$VG"'"warn","at":"2026-01-01T00:00:00Z","reason":"sync_overdue"}'
  # git empties FETCH_HEAD when a fetch starts, and a failed fetch leaves it empty with a fresh mtime.
  : >"$V/.git/FETCH_HEAD"
  is "vault-git: a failed fetch (an empty FETCH_HEAD) is not a sync" \
    "$(VAULT_PATH=$V VAULT_SYNC_WARN_HOURS=1 "$O/vault-git")" \
    "$VG"'"warn","at":"2026-01-01T00:00:00Z","reason":"sync_overdue"}'
  printf '%s\t\tbranch main of x\n' 0000000000000000000000000000000000000000 >"$V/.git/FETCH_HEAD"
  like "vault-git: a fresh fetch is ok" "$(VAULT_PATH=$V VAULT_SYNC_WARN_HOURS=1 "$O/vault-git")" "$VG"'"ok","at":"*Z"}'
  check "vault-git left the repo alone" sh -c "[ -z \"\$(git -C '$V' status --porcelain)\" ]"
else
  t_skip "vault-git against a repo (no git here)"
  V=$T_TMP/absent
fi

# ---- the real collectors through build.sh ----
J=$T_TMP/out5/status.json
mkdir -p "$LG_STATE/sessions"
sum "$(date -u +%Y-%m-%dT%H:%M:%SZ)" ',"last_activity":null' >"$LG_STATE/sessions/summary.json"
check "build with the real collectors exits 0" \
  build "$T_TMP/out5" OPTIONAL_COLLECTORS="vault-git status-file" VAULT_PATH="$V" STATUS_FILE="$SF"
ids_box=uptime:box,disk:box,tailscale:box
eq "every check, in order" "$J" 'd.checks.map((x) => x.id + ":" + x.group).join()' \
  "$ids_box,service:portal,version:portal,update:portal,vault_git:optional,status_file:optional"
eq "the counts of the sessions build, from the state directory" "$J" '[d.agents.sessions, d.agents.waiting].join()' 4,2
eq "none of them is unknown" "$J" 'd.checks.filter((x) => x.state === "unknown").length' 0
eq "status file: the count and nothing else" "$J" '[c("status_file").value, c("status_file").unit].join()' "3,open"
eq "tailscale: a word from the list" "$J" 'c("tailscale").value' connected
eq "uptime: a number of seconds" "$J" 'Number.isInteger(c("uptime").value) + c("uptime").unit' trueseconds
check "no text from the status file, the vault or tailscale in status.json" no_marker "$J"
check "nor in the page" no_marker "$T_TMP/out5/index.html"
check "nor in the remembered state" no_marker "$LG_STATE/status/last_ok.json"
check "meta: eleven rows" grep -qx 'count=11' "$T_TMP/meta"
if command -v dash >/dev/null 2>&1; then
  check "build.sh runs under dash" env LG_ROOT="$FAKE" LG_FEATURES_DIR="$FAKE/features" \
    LG_FEATURE_NAME=status OPTIONAL_COLLECTORS=status-file \
    STATUS_FILE="$SF" dash "$FAKE/features/status/build.sh" "$T_TMP/out6"
  eq "and gives the same checks" "$T_TMP/out6/status.json" 'd.checks.map((x) => x.id).join()' \
    "uptime,disk,tailscale,service,version,update,status_file"
  # dash keeps errexit on inside lg_timeout's watchdog, which once turned every timeout into reason exit.
  check "build.sh with a slow collector runs under dash" env LG_ROOT="$FAKE" LG_FEATURES_DIR="$FAKE/features" \
    LG_FEATURE_NAME=status LG_COLLECTORS_DIR="$INJ" LG_COLLECTOR_TIMEOUT=1 OPTIONAL_COLLECTORS= \
    LG_TEST_TOGGLE="$TOGGLE" dash "$FAKE/features/status/build.sh" "$T_TMP/out7"
  eq "and a timeout is still reason timeout" "$T_TMP/out7/status.json" \
    '[c("slow").state, c("slow").reason].join()' "unknown,timeout"
  for f in "$C"/[0-9]* "$O/status-file" "$O/vault-git"; do
    check "collector ${f##*/} runs under dash" env STATUS_FILE="$SF" VAULT_PATH="$V" dash "$f"
  done
else
  t_skip "dash is not installed: build.sh and the collectors ran under /bin/sh only"
fi
rm -f "$LG_STATE/serve.pid" "$LG_STATE/serve.started"

t_summary
