#!/bin/sh
# Tests for the tofu feature: collect.mjs, build.sh, the page shells, the optional status check, and the routes.
# The promise under test: the drop directory belongs to another account, and whatever is put there, tofu.json
# stays valid, shows only what features/tofu/SCHEMA.md allows, and never carries a value under a denied name.
set -u

ROOT=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
# shellcheck source=tests/lib.sh
. "$ROOT/tests/lib.sh"

LG_ROOT=$ROOT
export LG_ROOT
# shellcheck source=lib/util.sh
. "$ROOT/lib/util.sh"
# shellcheck source=lib/config.sh
. "$ROOT/lib/config.sh"

t_tmpdir
t_conf
lg_load_config

# The collector needs the pinned Node and the routes need Caddy. Reuse what the caller resolved, else resolve
# them the way the CLI does.
LG_CACHE=${LG_CACHE:-$ROOT/.cache}
LG_BIN=${LG_BIN:-$ROOT/.bin}
export LG_STATE LG_CACHE LG_BIN
# shellcheck source=lib/versions.sh
. "$ROOT/lib/versions.sh"
# shellcheck source=lib/tools.sh
. "$ROOT/lib/tools.sh"
lg_tools_ensure
export LG_NODE

FIX=$ROOT/tests/fixtures/tofu
F=$ROOT/features/tofu
COLLECT=$F/collect.mjs
NOW=2026-12-18T14:03:00Z
MARK=TOFU-HOSTILE-MARKER
NEWEST=20261218T091000Z-drift-bbbbbbb
# The strings the exporter's raw fixtures hold and nothing served may: tests/fixtures/tofu/README.md.
RAW_MARKS='SENSITIVE-MARKER|UNMARKED-DENY-MARKER|dummy-passphrase|COPYMARK|CM41|99900001|NAMEMARK'

# q FILE EXPR: evaluate EXPR against the parsed FILE (d). r is the first root and run(id) one of its runs; in a
# run's own file res(address) is a resource and attr(address, path) one of its attributes; pick(o, "a,b") lists
# those values of o.
q() {
  "$LG_NODE" -e '
    const d = JSON.parse(require("fs").readFileSync(process.argv[1], "utf8"));
    const r = (d.roots || [])[0] || {};
    const run = (id) => (r.runs || []).find((x) => x.id === id) || {};
    const res = (a) => (d.resources || []).find((x) => x.address === a) || { attrs: [] };
    const attr = (a, p) => res(a).attrs.find((x) => x.path === p) || {};
    const pick = (o, keys) => keys.split(",").map((k) => o[k]);
    const v = eval(process.argv[2]);
    process.stdout.write(typeof v === "string" ? v : JSON.stringify(v === undefined ? "undefined" : v));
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
# glue PART…: the parts as one word, for an expected value that is longer than a line.
glue() { printf '%s' "$@"; }
valid_json() { "$LG_NODE" -e 'JSON.parse(require("fs").readFileSync(process.argv[1], "utf8"))' "$1"; }
# clean DIR…: none of the strings that must never be served is anywhere under DIR.
clean() {
  ! grep -rqE "$MARK|$RAW_MARKS" "$@"
}
# collect OUT DROP [ARG…]: run the collector the way build.sh does, at a fixed time.
collect() {
  _out=$1 _drop=$2
  shift 2
  rm -rf "$_out"
  "$LG_NODE" "$COLLECT" --out "$_out" --drop "$_drop" --now "$NOW" --interval 60 "$@" \
    >"$T_TMP/stdout" 2>"$T_TMP/stderr"
}
# mkrun DROP ROOT ID [OBJECT]: write a valid run file, with the keys of the JavaScript object OBJECT laid over it.
mkrun() {
  mkdir -p "$1/$2/runs"
  _mr=${4:-}
  [ -n "$_mr" ] || _mr='{}'
  # shellcheck disable=SC2016  # the dollars are JavaScript's
  "$LG_NODE" -e '
    const [file, root, id, extra] = process.argv.slice(1);
    const [stamp, kind, commit] = id.split("-");
    const at = stamp.replace(/^(....)(..)(..)T(..)(..)(..)Z$/, "$1-$2-$3T$4:$5:$6Z");
    const doc = { schema: 1, root, id, kind, result: "ok", at, commit, pr: null, run_url: null, tofu_version: "1.13.11",
      counts: { add: 0, change: 0, destroy: 0, import: 0, forget: 0 }, resources_total: 0, truncated: false,
      resources: [] };
    require("fs").writeFileSync(file, JSON.stringify(Object.assign(doc, eval("(" + extra + ")"))));
  ' "$1/$2/runs/$3.json" "$2" "$3" "$_mr"
}

# ---- manifest ----
# manifest KEY [VAR=VALUE…]: the manifest's value of KEY with those variables, and no other of the feature's keys,
# in the environment: the core exports them from lookingglass.conf.
manifest() {
  _key=$1
  shift
  # shellcheck disable=SC2016  # expanded by the inner shell
  env -u TOFU_DROP_DIR -u TOFU_INTERVAL "$@" F="$F" KEY="$_key" sh -c \
    '. "$F/manifest"; eval "printf \"%s\" \"\${$KEY:-}\""'
}
is "manifest: NAME" "$(manifest NAME)" tofu
is "manifest: ROUTE" "$(manifest ROUTE)" /tofu
is "manifest: SLASH=both" "$(manifest SLASH)" both
is "manifest: ROOT_FILES" "$(manifest ROOT_FILES)" tofu.json
is "manifest: no FINGERPRINT" "$(manifest FINGERPRINT)" ""
is "manifest: no CSP of its own, so the portal's policy applies" "$(manifest CSP)" ""
is "manifest: INTERVAL defaults to 60" "$(manifest INTERVAL)" 60
is "manifest: INTERVAL follows TOFU_INTERVAL in the config" "$(manifest INTERVAL TOFU_INTERVAL=300)" 300
is "manifest: an INTERVAL under 10 s is 10" "$(manifest INTERVAL TOFU_INTERVAL=3)" 10
is "manifest: an INTERVAL that is not a number is 60" "$(manifest INTERVAL "TOFU_INTERVAL=1; rm")" 60
is "manifest: off while TOFU_DROP_DIR is empty" "$(manifest ENABLED)" no
is "manifest: on once it is set" "$(manifest ENABLED TOFU_DROP_DIR=/x TOFU_INTERVAL=30)" yes
# shellcheck source=lib/features.sh
. "$ROOT/lib/features.sh"
is "a feature that is off is not listed: no link, no card, no route, no build" \
  "$(lg_features | tr '\n' ' ')" "notes sessions status "
cp "$LG_CONF" "$T_TMP/on.conf"
echo "TOFU_DROP_DIR=/x" >>"$T_TMP/on.conf"
# shellcheck disable=SC2016
is "and is listed once the config sets its key" \
  "$(LG_CONF=$T_TMP/on.conf "${SH:-sh}" -c '. "$1/lib/util.sh"; . "$1/lib/config.sh"; . "$1/lib/features.sh"
    lg_load_config; lg_features' sh "$ROOT" | tr '\n' ' ')" "notes sessions status tofu "
# shellcheck disable=SC2016
is "also for a process that has only the environment the core left, under dash or sh" \
  "$(env -i PATH="$PATH" LG_ROOT="$ROOT" TOFU_DROP_DIR=/x "${SH:-sh}" -c \
    '. "$LG_ROOT/lib/util.sh"; . "$LG_ROOT/lib/features.sh"; lg_features' | tr '\n' ' ')" "notes sessions status tofu "

# ---- the exporter's fixtures ----
O=$T_TMP/fix
J=$O/tofu.json
check "fixtures: the collector exits 0" collect "$O" "$FIX/drop" --check "$T_TMP/check.json"
check "tofu.json is valid JSON" valid_json "$J"
check "it reports the run count" grep -qx 'count=9' "$T_TMP/stdout"
eq "top-level keys in order" "$J" 'Object.keys(d).join()' \
  "schema,generated_at,interval,source,state,reason,stale_after_hours,status_check,counts,roots"
eq "schema, time and interval" "$J" '[d.schema, d.generated_at, d.interval].join()' "1,$NOW,60"
eq "two-space JSON with a final newline" "$J" \
  'require("fs").readFileSync(process.argv[1], "utf8") === JSON.stringify(d, null, 2) + "\n"' true
eq "counts" "$J" 'd.counts' '{"roots":1,"runs":9,"ignored":0}'
eq "one root, named after its directory" "$J" 'd.roots.map((x) => x.root).join()' example-root
eq "runs are newest first" "$J" 'r.runs.map((x) => x.id.slice(0, 22)).join()' \
  "20261218T091000Z-drift,20261217T193000Z-plan-,20261217T190000Z-plan-,20261217T180000Z-plan-,\
20261217T170000Z-plan-,20261217T160000Z-plan-,20261217T151500Z-apply,20261217T150000Z-plan-,20261216T091000Z-drift"
eq "run keys in order" "$J" 'Object.keys(r.runs[0]).join()' \
  "id,kind,result,state,at,commit,pr,run_number,tofu_version,counts,resources_total,resources_shown,truncated,detail"
eq "a run row: kind, time, commit, pull request, counts" "$J" \
  'JSON.stringify(pick(run("20261217T150000Z-plan-aaaaaaa"), "kind,at,commit,pr,counts"))' \
  '["plan","2026-12-17T15:00:00Z","aaaaaaa",26,{"add":4,"change":7,"destroy":4,"import":2,"forget":1}]'
eq "badge: a drift run with differences warns" "$J" "run('$NEWEST').state" warn
eq "badge: a drift run without is ok" "$J" 'run("20261216T091000Z-drift-1111111").state' ok
eq "badge: a failed plan fails" "$J" 'run("20261217T160000Z-plan-ccccccc").state' fail
eq "badge: a plan that destroys is ok, the counts say so" "$J" \
  '(({ state, counts }) => state + counts.destroy)(run("20261217T150000Z-plan-aaaaaaa"))' ok4
eq "the oversized run says it is cut" "$J" \
  'pick(run("20261217T180000Z-plan-eeeeeee"), "truncated,resources_total,resources_shown").join()' \
  "true,522,500"
eq "the state panel" "$J" 'r.tfstate' \
  "$(glue '{"at":"2026-12-18T09:10:00Z","current":true,"serial":2,"serial_at":"2026-12-16T09:10:00Z",' \
    '"tofu_version":"1.13.11","resources_total":13,"types":[{"type":"terraform_data","count":13}]}')"
eq "last apply and last drift" "$J" \
  '[r.last_apply.result, r.last_apply.id, r.last_drift.result, r.last_drift.differing].join()' \
  "ok,20261217T151500Z-apply-bbbbbbb,changes,3"
eq "feature state: the last drift run found differences, so warn" "$J" '[d.state, d.reason, r.state, r.stale].join()' \
  "warn,drift,warn,false"
eq "R13.4: generated_at, interval and the newest run's id are in tofu.json" "$J" \
  "typeof d.generated_at + typeof d.interval + JSON.stringify(d).includes('\"$NEWEST\"')" stringnumbertrue
check_fails "the run's address on another host is not in tofu.json" grep -rq 'github\.com' "$O"
eq "only its number is" "$J" "run('$NEWEST').run_number" 912180910
check "no marker from the raw plans in anything written" clean "$O"

D=$O/runs/example-root/20261217T150000Z-plan-aaaaaaa.json
check "each run has a file of its own" valid_json "$D"
eq "nine of them" "$J" \
  'require("fs").readdirSync(require("path").dirname(process.argv[1]) + "/runs/example-root").length' 9
eq "the detail repeats the row and adds the resources" "$D" \
  '[d.schema, d.root, d.id, d.kind, d.resources.length, d.resources_total].join()' \
  "1,example-root,20261217T150000Z-plan-aaaaaaa,plan,15,15"
eq "resource keys in order" "$D" 'Object.keys(d.resources[0]).join()' \
  "address,mode,type,name,module,actions,replace_order,reason,attrs_total,attrs_truncated,attrs"
eq "an attribute holds only what is set: no null value, no false flag" "$D" \
  '[...new Set(d.resources.flatMap((x) => x.attrs.map((a) => Object.keys(a).join())))].sort().join(" ")' \
  "path,after path,before path,before,after path,before,unknown path,sensitive path,sensitive,unknown path,unknown"
eq "every action kind comes through" "$D" '[...new Set(d.resources.flatMap((x) => x.actions))].sort().join()' \
  "create,delete,forget,import,replace,update"
eq "both replace orders" "$D" 'd.resources.filter((x) => x.replace_order).map((x) => x.replace_order).join()' \
  "delete_then_create,create_then_delete"
eq "before and after of a changed attribute" "$D" \
  'JSON.stringify(attr("terraform_data.settings", "input.description"))' \
  '{"path":"input.description","before":"Example widget","after":"Example widget, renamed"}'
eq "a number and a boolean keep their type" "$D" \
  '[typeof attr("terraform_data.retired", "input.size").before,
    attr("terraform_data.settings", "input.merge.rebase").after].join()' \
  "number,true"
eq "a sensitive attribute has no value" "$D" 'JSON.stringify(attr("terraform_data.hook", "input.auth"))' \
  '{"path":"input.auth","sensitive":true}'
eq "an unknown one has no value after" "$D" \
  '(({ before, after, unknown }) => [before, after, unknown].join())(attr("terraform_data.rebuilt", "output"))' \
  "payload,,true"
eq "a module address with a for_each key" "$D" \
  'res("module.group.terraform_data.member[\"bob\"]").actions.join()' delete
D=$O/runs/example-root/20261217T151500Z-apply-bbbbbbb.json
eq "an apply: what the plan could not know is there, read from the state after it" "$D" \
  '[attr("terraform_data.fresh", "id").after, attr("terraform_data.settings", "output.visibility").after,
    d.resources.flatMap((x) => x.attrs).filter((a) => a.unknown).length].join()' \
  "bedc9983-f7d0-c52a-8c10-9b2ddb09c514,public,0"
eq "an apply: a copy of a sensitive value is still hidden" "$D" \
  'JSON.stringify(attr("terraform_data.hook", "output.auth"))' '{"path":"output.auth","sensitive":true}'
D=$O/runs/example-root/20261217T180000Z-plan-eeeeeee.json
eq "oversized: 200 of 252 attributes, and it says so" "$D" \
  '(({ attrs, attrs_total, attrs_truncated }) =>
    [attrs.length, attrs_total, attrs_truncated].join())(res("terraform_data.wide"))' \
  "200,252,true"
eq "oversized: the long value is 2 000 characters and marked" "$D" \
  '(({ after, truncated, cut }) => [after.length, truncated, cut].join())(attr("terraform_data.long", "input.blob"))' \
  "2000,true,after"
D=$O/runs/example-root/20261217T190000Z-plan-fffffff.json
eq "copies and names: what the exporter hid stays hidden, addresses included" "$D" \
  '[d.resources.map((x) => x.address).filter((x) => x.includes("(sensitive)")).length,
    attr("terraform_data.names", "input.api_key").sensitive,
    attr("terraform_data.names", "input.author").after].join()' \
  "2,true,someone else"
eq "and a ruleset going to disabled is shown as that" "$D" \
  '(({ before, after }) => before + ">" + after)(attr("example_ruleset.main", "enforcement"))' "active>disabled"
D=$O/runs/example-root/20261217T193000Z-plan-abcabca.json
eq "shapes: a number too long for JSON, an emptied object and an emptied list say what they are" "$D" \
  "$(glue '[JSON.stringify(attr("terraform_data.shapes", "input.big")), ' \
    'attr("terraform_data.shapes", "input.emptied").after_as, ' \
    'attr("terraform_data.shapes", "input.cleared").after_as].join(" ")')" \
  "$(glue '{"path":"input.big","before":"12345678901234567890","before_as":"number",' \
    '"after":"12345678901234567891","after_as":"number"} object list')"
D=$O/runs/example-root/20261217T160000Z-plan-ccccccc.json
eq "a failed run: failed, and nothing more" "$D" '[d.result, d.state, d.resources.length, d.resources_total].join()' \
  "failed,fail,0,0"
eq "the status check's line" "$T_TMP/check.json" 'JSON.stringify(d)' \
  "$(glue '{"id":"tofu","group":"optional","label":"OpenTofu","state":"warn","value":3,"unit":"differing",' \
    '"at":"2026-12-18T09:10:00Z","reason":"drift"}')"
cp "$J" "$T_TMP/keep.json"
collect "$O" "$FIX/drop"
check "same input, same bytes" cmp -s "$J" "$T_TMP/keep.json"

# ---- feature state ----
H=$T_TMP/health
O=$T_TMP/out
J=$O/tofu.json
mkrun "$H" one 20261218T100000Z-apply-aaaaaaa '{result: "failed"}'
mkrun "$H" one 20261218T090000Z-drift-aaaaaaa '{result: "changes", resources_total: 2}'
collect "$O" "$H" --check "$T_TMP/check.json"
eq "the newest apply failed: fail, whatever the drift run says" "$J" '[d.state, d.reason].join()' "fail,apply_failed"
eq "the check says fail too" "$T_TMP/check.json" 'pick(d, "state,reason,value,unit").join()' \
  "fail,apply_failed,2,runs"
mkrun "$H" one 20261218T110000Z-apply-bbbbbbb
collect "$O" "$H"
eq "a later apply that finished: back to the drift warning" "$J" '[d.state, d.reason].join()' "warn,drift"
mkrun "$H" one 20261218T120000Z-drift-bbbbbbb '{result: "failed"}'
collect "$O" "$H"
eq "a drift run that did not finish: warn" "$J" '[d.state, d.reason, r.runs[0].state].join()' "warn,drift_failed,fail"
mkrun "$H" one 20261218T130000Z-drift-bbbbbbb
mkrun "$H" one 20261218T133000Z-plan-ccccccc '{result: "failed", pr: 9}'
collect "$O" "$H"
eq "no drift and a good apply: ok, and a failed plan on a pull request does not change that" "$J" \
  '[d.state, d.reason, r.runs[0].state].join()' "ok,,fail"
collect "$O" "$H" --now 2026-12-20T12:59:00Z
eq "47 h 59 min after the newest drift run: still ok" "$J" '[d.state, r.stale].join()' "ok,false"
# The plan of 13:30 is newer than the drift run of 13:00. It must not keep "no drift" alive.
collect "$O" "$H" --now 2026-12-20T13:01:00Z --check "$T_TMP/check.json"
eq "48 h without a drift run, whatever else ran: warn" "$J" '[d.state, d.reason, r.stale].join()' \
  "warn,drift_stale,false"
eq "and the check carries the reason" "$T_TMP/check.json" '[d.state, d.reason].join()' "warn,drift_stale"
collect "$O" "$H" --now 2026-12-20T13:31:00Z
eq "48 h without any run: warn" "$J" '[d.state, d.reason, r.stale].join()' "warn,no_recent_run,true"
# A dead drift job under a steady flow of pull requests: the reviewer's case.
DS=$T_TMP/driftstale
mkrun "$DS" one 20261118T091000Z-drift-aaaaaaa
mkrun "$DS" one 20261217T200000Z-plan-bbbbbbb '{pr: 3}'
collect "$O" "$DS"
eq "a drift run a month old and a plan from yesterday: warn, not 'no drift'" "$J" \
  '[d.state, d.reason, r.last_drift.at].join()' "warn,drift_stale,2026-11-18T09:10:00Z"
ND=$T_TMP/nodrift
mkrun "$ND" one 20261218T120000Z-plan-aaaaaaa
collect "$O" "$ND"
eq "plans only, the oldest two hours old: ok, there has been no time for a drift run" "$J" \
  '[d.state, d.reason].join()' "ok,"
mkrun "$ND" one 20261215T120000Z-apply-aaaaaaa
collect "$O" "$ND"
eq "plans and applies for three days and never a drift run: warn" "$J" '[d.state, d.reason, r.last_drift].join()' \
  "warn,drift_stale,"
mkrun "$H" two 20261218T130000Z-apply-ddddddd '{result: "failed"}'
collect "$O" "$H"
eq "two roots: the worst one decides, each keeps its own state" "$J" \
  '[d.state, d.counts.roots, d.roots.map((x) => x.root + ":" + x.state).join()].join()' "fail,2,one:ok,two:fail"
# state.json outlives the run files: the exporter prunes them, and carries the last apply and drift forward.
P=$T_TMP/pruned
mkrun "$P" one 20261218T130000Z-plan-aaaaaaa
printf '%s' '{"schema":1,"root":"one","at":"2026-12-18T13:00:00Z","current":false,"serial":null,"serial_at":null,' \
  '"tofu_version":null,"resources_total":null,"by_type":{},' \
  '"last_apply":{"at":"2026-12-01T00:00:00Z","result":"failed","id":"20261201T000000Z-apply-aaaaaaa"},' \
  '"last_drift":null}' >"$P/one/state.json"
collect "$O" "$P"
eq "a failed apply known only from state.json still fails the feature" "$J" \
  '[d.state, d.reason, r.last_apply.id, r.tfstate.current, r.tfstate.serial].join()' \
  "fail,apply_failed,20261201T000000Z-apply-aaaaaaa,false,"

# ---- nothing to read ----
collect "$O" ""
eq "no drop directory configured" "$J" '[d.source, d.state, d.reason, d.roots.length].join()' \
  "not_configured,unknown,not_configured,0"
check "it still reports a count" grep -qx 'count=0' "$T_TMP/stdout"
collect "$O" "$T_TMP/absent" --check "$T_TMP/check.json"
eq "a drop directory that is set and cannot be listed: a warning" "$J" '[d.source, d.state, d.reason].join()' \
  "missing,warn,drop_missing"
eq "the check says the same" "$T_TMP/check.json" '[d.state, d.reason, d.value].join()' "warn,drop_missing,"
collect "$O" relative/path
eq "a drop directory that is not an absolute path" "$J" 'd.source' missing
mkdir -p "$T_TMP/empty/quiet/runs"
collect "$O" "$T_TMP/empty"
eq "a root with no runs yet: unknown, no_runs" "$J" \
  '[d.source, d.state, d.reason, r.runs.length, d.counts.ignored].join()' \
  "ok,unknown,no_runs,0,0"
# An empty root (a new one before its first export, or a stray directory) has no say next to one with a verdict.
cp -R "$FIX/drop/example-root" "$T_TMP/empty/"
collect "$O" "$T_TMP/empty" --check "$T_TMP/check.json"
eq "an empty root beside one with drift: the drift decides, and its reason is the one reported" "$J" \
  '[d.state, d.reason, d.roots.map((x) => x.root + ":" + x.state + ":" + x.reason).join()].join()' \
  "warn,drift,example-root:warn:drift,quiet:unknown:no_runs"
eq "and on the check" "$T_TMP/check.json" '[d.state, d.reason, d.value, d.unit].join()' "warn,drift,3,differing"
ln -s "$FIX/drop" "$T_TMP/droplink"
collect "$O" "$T_TMP/droplink"
eq "a drop directory that is a link is not followed" "$J" '[d.source, d.roots.length].join()' "missing,0"
check_fails "an unwritable output path is an error" "$LG_NODE" "$COLLECT" --out /dev/null/x --drop "$FIX/drop"

# ---- a hostile drop directory ----
X=$T_TMP/hostile
R=$X/bad/runs
mkdir -p "$X"
# Outside the drop directory: what a link must never reach. Each is a run file that would pass every check.
S=$T_TMP/secret
mkrun "$S" bad 20261218T010000Z-plan-0000001 "{resources_total: 1, resources: [{address: 'linked.$MARK',
  actions: ['create'], attrs: []}]}"
mkrun "$S" linked 20261218T010000Z-plan-0000001 "{root: 'linked', commit: '$MARK'}"
printf '{"schema":1,"root":"bad","at":"2026-12-18T01:00:00Z","by_type":{"linked_%s":1}}' "$MARK" >"$S/state.json"

mkrun "$X" bad 20261218T020000Z-plan-0000002 "{pr: 7, resources_total: 3, extra: '$MARK', __proto__: {x: '$MARK'},
  resources: [
    {address: 'thing.token_holder', mode: 'managed', type: 'thing', name: 'token_holder', module: null,
      actions: ['update'], attrs_total: 9, lineage: '$MARK', attrs: [
      {path: 'x.token', before: '$MARK', after: '$MARK', sensitive: false, unknown: false, truncated: false},
      {path: 'x.Client-Secret', before: '$MARK', after: 1},
      {path: 'env[\"API PASSWORD\"]', before: null, after: '$MARK'},
      {path: 'ssh.private-key', before: '$MARK', after: null},
      {path: 'marked', before: '$MARK', after: '$MARK', sensitive: true},
      {path: 'later', before: 'kept', after: '$MARK', unknown: true},
      {path: 'html', before: '<img src=x onerror=alert(1)>', after: '\"><script>alert(2)</script>'},
      {path: 'nested', before: {deep: '$MARK'}, after: ['$MARK']},
      {path: 'plain', before: 'a', after: 'b', note: '$MARK'}]},
    {address: 'thing.<b>bold</b>\u202e\u0007\n', actions: ['delete'], reason: 'Free text $MARK', mode: '$MARK',
      replace_order: '$MARK', attrs: 'not a list'},
    {address: 'thing.badaction', actions: ['$MARK'], attrs: []},
    {address: 'thing.twice', actions: ['create', 'create'], attrs: []},
    '$MARK', null, 7, ['$MARK']]}"
ln -s "$S/bad/runs/20261218T010000Z-plan-0000001.json" "$R/20261218T010000Z-plan-0000001.json"
mkfifo "$R/20261218T030000Z-plan-0000003.json"
mkdir "$R/20261218T040000Z-plan-0000004.json"
dd if=/dev/zero of="$R/20261218T050000Z-plan-0000005.json" bs=1048576 count=50 2>/dev/null
# One byte over the limit, and otherwise a run file like any other.
mkrun "$X" bad 20261218T060000Z-plan-0000006 "{pad: '$MARK'}"
"$LG_NODE" -e '
  const fs = require("fs");
  const doc = JSON.parse(fs.readFileSync(process.argv[1], "utf8"));
  doc.pad = doc.pad.padEnd(doc.pad.length + 1048577 - fs.statSync(process.argv[1]).size, "x");
  fs.writeFileSync(process.argv[1], JSON.stringify(doc));
' "$R/20261218T060000Z-plan-0000006.json"
is "the file over the limit is 1 MiB and one byte" \
  "$(wc -c <"$R/20261218T060000Z-plan-0000006.json" | tr -d ' ')" 1048577
printf '{"schema":1,"root":"bad","id":"20261218T070000Z-plan-0000007","note":"%s\377\376"}' "$MARK" \
  >"$R/20261218T070000Z-plan-0000007.json"
printf 'not json %s' "$MARK" >"$R/20261218T080000Z-plan-0000008.json"
awk 'BEGIN { for (i = 0; i < 30000; i++) printf "["; printf "\n" }' >"$R/20261218T081000Z-plan-0000081.json"
mkrun "$X" bad 20261218T090000Z-plan-0000009 "{schema: 2, commit: '$MARK'}"
mkrun "$X" bad 20261218T091000Z-plan-0000091 "{root: 'other'}"
mkrun "$X" bad 20261218T092000Z-plan-0000092 "{id: '20261218T092000Z-plan-0000093'}"
mkrun "$X" bad 20261218T093000Z-plan-0000093 "{kind: 'apply'}"
mkrun "$X" bad 20261218T094000Z-apply-0000094 "{result: 'changes'}"
mkrun "$X" bad 20261218T095000Z-plan-0000095 "{at: '2026-02-30T00:00:00Z'}"
mkrun "$X" bad 20991231T235959Z-plan-0000099 "{at: '2099-12-31T23:59:59Z'}"
# Wrong types everywhere.
printf '%s' '{"schema":"1","root":["bad"],"id":{},"kind":7,"result":null,"at":20261218,"commit":true,"pr":"x",' \
  '"counts":[],"resources":{"0":1},"truncated":"yes"}' >"$R/20261218T100000Z-plan-0000100.json"
mkrun "$X" bad 20261218T110000Z-plan-0000110 "{commit: 7, pr: '$MARK', run_url: 'https://evil.example/$MARK',
  tofu_version: ['$MARK'], counts: {add: -1, change: 1.5, destroy: '$MARK', import: 1e99, forget: 2},
  resources_total: '$MARK', truncated: '$MARK', resources: '$MARK'}"
cp "$FIX/raw/05-sensitive-unknown.plan.json" "$R/20261218T120000Z-plan-0000120.json"
printf '%s' "$MARK" >"$R/.tmp.$MARK"
printf '%s' "$MARK" >"$R/README-$MARK.txt"
printf '%s' "$MARK" >"$R/20261218T130000Z-plan-0000130.json.bak"
# state.json: a real one with more in it than the schema has.
printf '%s' '{"schema":1,"root":"bad","at":"2026-12-18T02:00:00Z","current":"yes","serial":-4,' \
  '"serial_at":"yesterday","tofu_version":"<b>","resources_total":"many","lineage":"' "$MARK" '",' \
  '"outputs":{"k":"' "$MARK" '"},"by_type":{"ok_type":2,"Bad Type ' "$MARK" '":3,"neg":-1,"__proto__":4},' \
  '"last_apply":{"at":"soon","result":"ok","id":"x"},' \
  '"last_drift":{"at":"2026-12-17T00:00:00Z","result":"ok","id":"' "$MARK" '","differing":"' "$MARK" '"}}' \
  >"$X/bad/state.json"
# Roots that are not roots.
ln -s "$S/linked" "$X/linked"
mkdir -p "$X/Bad_Name-$MARK/runs" "$X/.hidden/runs" "$X/statelink/runs" "$X/runslink"
printf '%s' "$MARK" >"$X/a-file-$MARK"
ln -s "$S/state.json" "$X/statelink/state.json"
mkrun "$X" statelink 20261218T020000Z-drift-0000002
ln -s "$S/bad/runs" "$X/runslink/runs"

O=$T_TMP/hout
J=$O/tofu.json
start=$(lg_now)
check "a hostile drop directory: the collector exits 0" collect "$O" "$X"
took=$(($(lg_now) - start))
if [ "$took" -lt 20 ]; then ok "and does not wait on the FIFO (${took}s)"; else fail "the collector took ${took}s"; fi
check "tofu.json is valid JSON" valid_json "$J"
check "no marker reaches anything written" clean "$O"
check "nor the build log" clean "$T_TMP/stderr" "$T_TMP/stdout"
eq "three roots: the link, the bad name, the hidden one and the file are not roots" "$J" \
  'd.roots.map((x) => x.root).join()' "bad,runslink,statelink"
eq "of bad's files, two are runs" "$J" 'r.runs.map((x) => x.id).join()' \
  "20261218T110000Z-plan-0000110,20261218T020000Z-plan-0000002"
eq "everything else is counted, never described" "$J" '[r.ignored, d.counts.ignored].join()' "19,24"
eq "a linked runs directory gives no runs, a linked state.json no state" "$J" \
  'd.roots.slice(1).map((x) => [x.runs.length, x.tfstate, x.ignored].join()).join(" ")' "0,,1 1,,1"
eq "wrong types in the header fields become nothing" "$J" 'JSON.stringify(r.runs[0])' \
  "$(glue '{"id":"20261218T110000Z-plan-0000110","kind":"plan","result":"ok","state":"ok",' \
    '"at":"2026-12-18T11:00:00Z",' \
    '"commit":null,"pr":null,"run_number":null,"tofu_version":null,' \
    '"counts":{"add":0,"change":0,"destroy":0,"import":0,"forget":2},"resources_total":0,"resources_shown":0,' \
    '"truncated":false,"detail":"runs/bad/20261218T110000Z-plan-0000110.json"}')"
eq "hostile state.json: only what fits is kept" "$J" 'JSON.stringify(r.tfstate)' \
  "$(glue '{"at":"2026-12-18T02:00:00Z","current":false,"serial":null,"serial_at":null,"tofu_version":null,' \
    '"resources_total":null,"types":[{"type":"ok_type","count":2}]}')"
eq "and its last drift keeps no id that is not one" "$J" 'JSON.stringify(r.last_drift)' \
  '{"at":"2026-12-17T00:00:00Z","result":"ok","id":null,"differing":null}'
eq "nothing leaks onto Object.prototype" "$J" '[({}).x, ({}).polluted].join()' ","
check "only the two runs have a file" \
  sh -c '[ "$(ls "$1/runs/bad" | wc -l)" -eq 2 ] && [ ! -e "$1/runs/linked" ]' sh "$O"

D=$O/runs/bad/20261218T020000Z-plan-0000002.json
eq "unknown keys are dropped" "$D" 'Object.keys(d).join()' \
  "schema,root,id,kind,result,state,at,commit,pr,run_number,tofu_version,counts,resources_total,resources_shown,\
truncated,detail,resources"
eq "entries that are not resources are dropped, and the run says it is cut" "$D" \
  '[d.resources.length, d.resources_total, d.truncated].join()' "2,3,true"
T=thing.token_holder
eq "x.token: unmarked, and removed here by its name" "$D" "JSON.stringify(attr('$T', 'x.token'))" \
  '{"path":"x.token","sensitive":true}'
eq "so are Client-Secret, a quoted map key and private-key" "$D" \
  "['x.Client-Secret', 'env[\"API PASSWORD\"]', 'ssh.private-key']
    .map((p) => pick(attr('$T', p), 'sensitive,before,after').join()).join(' ')" \
  "true,, true,, true,,"
eq "an entry marked sensitive that still carries values loses them" "$D" \
  "(({ sensitive, before, after }) => [sensitive, before, after].join())(attr('$T', 'marked'))" "true,,"
eq "an entry marked unknown has no value after" "$D" \
  "(({ unknown, before, after }) => [unknown, before, after].join())(attr('$T', 'later'))" "true,kept,"
eq "markup in a value stays text, byte for byte" "$D" "attr('$T', 'html').before + attr('$T', 'html').after" \
  '<img src=x onerror=alert(1)>"><script>alert(2)</script>'
eq "a list or an object as a value drops the entry, and the resource says so" "$D" \
  "[res('$T').attrs.some((a) => a.path === 'nested'),
    ...pick(res('$T'), 'attrs_total,attrs_truncated'), res('$T').attrs.length].join()" \
  "false,9,true,8"
eq "an attribute's unknown keys are dropped" "$D" "Object.keys(attr('$T', 'plain')).join()" "path,before,after"
eq "control characters and a bidi override in an address are replaced; free text in enumerations is dropped" "$D" \
  '(({ address, reason, mode, replace_order, attrs }) =>
    JSON.stringify([address.replace(/\ufffd/g, "?"), reason, mode, replace_order, attrs]))(d.resources[1])' \
  '["thing.<b>bold</b>???",null,null,null,[]]'

# Names and shapes that mean a credential, in a file from an exporter that hid none of them; and the three
# optional keys, which are kept only when they say something this file allows.
N=$T_TMP/names
mkrun "$N" n 20261218T020000Z-plan-0000002 "{resources_total: 1, resources: [{address: 'thing.x', actions: ['update'],
  attrs: [
    {path: 'input.api_key', before: '$MARK', after: 'x'}, {path: 'input.Access-Key', before: '$MARK', after: 'x'},
    {path: 'authorization', before: '$MARK', after: 'x'}, {path: 'input.pem_file', before: '$MARK', after: 'x'},
    {path: 'input.key', before: '$MARK', after: 'x'}, {path: 'labels[\"Key\"]', before: '$MARK', after: 'x'},
    {path: 'auth', before: '$MARK', after: 'x'}, {path: 'x.dsn', before: '$MARK', after: 'x'},
    {path: 'x.connection_string[0]', before: '$MARK', after: 'x'},
    {path: 'homepage', before: 'https://user:$MARK@h.invalid/', after: 'x'},
    {path: 'callback', before: 'x', after: 'see https://h.invalid/cb?t=$MARK'},
    {path: 'body', before: '-----BEGIN CERTIFICATE-----\\n$MARK', after: null},
    {path: 'author', before: 'a', after: 'b'}, {path: 'deploy_keys_enabled', before: false, after: true},
    {path: 'required_signatures', before: true, after: false},
    {path: 'site', before: 'https://h.invalid/a', after: 'https://h.invalid/b'},
    {path: 'big', before: '12345678901234567890', after: '1e5x', before_as: 'number', after_as: 'number'},
    {path: 'obj', before: '{}', after: '{\"a\":1}', before_as: 'object', after_as: 'object'},
    {path: 'lst', before: null, after: '[]', after_as: 'list', before_as: 'list', cut: ['after', 'nonsense', 7]},
    {path: 'cutp', before: 'a', after: 'b', truncated: true, cut: 'before'},
    {path: 'cutq', before: 'a', after: 7, cut: ['before', 'after']}]}]}"
collect "$O" "$N"
D=$O/runs/n/20261218T020000Z-plan-0000002.json
check "names: no marker reaches anything written" clean "$O"
eq "names: api_key, authorization, pem, dsn and the like are removed here, and key and auth as whole names" "$D" \
  'd.resources[0].attrs.filter((a) => a.sensitive).map((a) => a.path).join(" ")' \
  "$(glue 'input.api_key input.Access-Key authorization input.pem_file input.key labels["Key"] auth x.dsn ' \
    'x.connection_string[0] homepage callback body')"
eq "names: author, deploy_keys_enabled, required_signatures and a plain URL are shown" "$D" \
  "['author', 'deploy_keys_enabled', 'required_signatures', 'site'].map((p) => attr('thing.x', p).after).join()" \
  "b,true,false,https://h.invalid/b"
eq "before_as and after_as are kept only where the text is what they say" "$D" \
  "['big', 'obj', 'lst'].map((p) => pick(attr('thing.x', p), 'before_as,after_as').join()).join(' ')" \
  "number, object, ,list"
eq "cut names the parts that were cut, from its own list" "$D" \
  "['lst', 'cutp', 'cutq'].map((p) => pick(attr('thing.x', p), 'truncated,cut').join(':')).join(' ')" \
  "true:after true: true:before"

# A file that says one time in its name and another inside could sort itself first for ever.
PN=$T_TMP/pinned
mkrun "$PN" one 20261218T091000Z-drift-aaaaaaa '{result: "changes", resources_total: 3}'
mkrun "$PN" one 20301218T091000Z-drift-bbbbbbb '{at: "2026-12-01T00:00:00Z"}'
mkrun "$PN" one 20261218T101000Z-plan-ccccccc '{at: "2026-12-18T10:10:01Z"}'
collect "$O" "$PN"
eq "a run whose id and time disagree is dropped, and the real drift warning stands" "$J" \
  '[d.state, d.reason, r.runs.map((x) => x.id).join(), r.ignored, r.last_drift.differing].join()' \
  "warn,drift,20261218T091000Z-drift-aaaaaaa,2,3"

# A run file never changes, so a build links the last build's copy instead of writing it again.
# shellcheck disable=SC2012
inode() { ls -i "$1" | awk '{ print $1 }'; }
collect "$T_TMP/l1" "$FIX/drop"
collect "$T_TMP/l2" "$FIX/drop" --prev "$T_TMP/l1"
is "an unchanged run is the same file as in the build before" \
  "$(inode "$T_TMP/l2/runs/example-root/$NEWEST.json")" "$(inode "$T_TMP/l1/runs/example-root/$NEWEST.json")"
check "with the same bytes" cmp -s "$T_TMP/l2/runs/example-root/$NEWEST.json" \
  "$T_TMP/fix/runs/example-root/$NEWEST.json"
cp -R "$FIX/drop" "$T_TMP/changed"
mkrun "$T_TMP/changed" example-root "$NEWEST" '{result: "changes", resources_total: 1}'
collect "$T_TMP/l3" "$T_TMP/changed" --prev "$T_TMP/l1"
L1=$(inode "$T_TMP/l1/runs/example-root/$NEWEST.json")
if [ "$(inode "$T_TMP/l3/runs/example-root/$NEWEST.json")" != "$L1" ]; then
  ok "a run that did change is written anew"
else
  fail "a run that did change is written anew"
fi
eq "with what it says now" "$T_TMP/l3/runs/example-root/$NEWEST.json" 'd.resources_total' 1
ln -s "$T_TMP/l1/runs/example-root/$NEWEST.json" "$T_TMP/l1/runs/example-root/20261217T160000Z-plan-ccccccc.json.new"
mv "$T_TMP/l1/runs/example-root/20261217T160000Z-plan-ccccccc.json.new" \
  "$T_TMP/l1/runs/example-root/20261217T160000Z-plan-ccccccc.json"
collect "$T_TMP/l4" "$FIX/drop" --prev "$T_TMP/l1"
eq "a link in the build before is not linked to" "$T_TMP/l4/runs/example-root/20261217T160000Z-plan-ccccccc.json" \
  'd.result' failed

# The collector's own caps, on a file the exporter's caps would never let through.
C=$T_TMP/caps
mkrun "$C" big 20261218T020000Z-plan-0000002 "{resources: Array.from({length: 520}, (_, i) => ({
  address: i ? 'thing.n' + i : 'thing.' + 'a'.repeat(400), actions: ['create'],
  attrs: i ? [] : Array.from({length: 230}, (_, j) => ({
    path: j ? 'p' + j : 'p'.repeat(400), before: null, after: j === 1 ? '\ud83d\ude00'.repeat(2500) : 'v'}))}))}"
collect "$O" "$C"
D=$O/runs/big/20261218T020000Z-plan-0000002.json
eq "500 resources of 520, 200 attributes of 230, and both say so" "$D" \
  '[d.resources.length, d.resources_total, d.truncated, d.resources[0].attrs.length,
    ...pick(d.resources[0], "attrs_total,attrs_truncated")].join()' \
  "500,520,true,200,230,true"
eq "an address and a path are cut at 300 characters" "$D" \
  '[d.resources[0].address.length, d.resources[0].attrs[0].path.length, d.resources[0].attrs[0].truncated].join()' \
  "300,300,true"
eq "a value is cut at 2 000 characters, never through one" "$D" \
  '(({ after, truncated }) => [[...after].length, after.isWellFormed(), truncated].join())(d.resources[0].attrs[1])' \
  "2000,true,true"

# Ten thousand run files: the newest 50 are shown, and the build does not read the rest.
M=$T_TMP/many
mkdir -p "$M/busy/runs"
"$LG_NODE" -e '
  const fs = require("fs");
  for (let i = 0; i < 10000; i++) {
    const stamp = new Date(Date.UTC(2026, 0, 1) + i * 60000).toISOString().replace(/[-:]|\.000/g, "");
    const id = stamp + "-plan-" + i.toString(16).padStart(7, "0");
    const at = new Date(Date.UTC(2026, 0, 1) + i * 60000).toISOString().replace(".000", "");
    const doc = { schema: 1, root: "busy", id, kind: "plan", result: "ok", at, resources: [] };
    fs.writeFileSync(process.argv[1] + "/" + id + ".json", JSON.stringify(doc));
  }' "$M/busy/runs"
start=$(lg_now)
collect "$O" "$M"
took=$(($(lg_now) - start))
if [ "$took" -lt 20 ]; then ok "10 000 run files: ${took}s"; else fail "10 000 run files took ${took}s"; fi
eq "the newest 50 are listed, the rest counted as older" "$J" \
  '[r.runs.length, r.runs_found, r.runs_older, r.ignored, r.runs[0].id].join()' \
  "50,10000,9950,0,20260107T223900Z-plan-000270f"
check "and only those 50 get a file" sh -c '[ "$(ls "$1/runs/busy" | wc -l)" -eq 50 ]' sh "$O"

# ---- build.sh ----
# A root with the real status and tofu features only, so nothing here builds the notes.
FAKE=$T_TMP/root
mkdir -p "$FAKE/features"
for e in "$ROOT"/*; do
  [ "${e##*/}" = features ] || ln -s "$e" "$FAKE/${e##*/}"
done
ln -s "$ROOT/features/status" "$FAKE/features/status"
ln -s "$ROOT/features/tofu" "$FAKE/features/tofu"
# build SHELL OUTDIR VAR=VALUE…: run build.sh the way the core does, with the feature's keys as given and no other.
build() {
  _sh=$1 _out=$2
  shift 2
  rm -rf "$_out"
  : >"$T_TMP/meta"
  # The binary that renders the pages reads the config file, so the keys go there too, as a real build has them.
  {
    grep -v -e '^TOFU_DROP_DIR=' -e '^TOFU_INTERVAL=' -e '^SITE_TITLE=' "$LG_CONF"
    printf "SITE_TITLE='T <&> title'\n"
    for _kv in "$@"; do
      case $_kv in
        TOFU_DROP_DIR=* | TOFU_INTERVAL=*) printf "%s='%s'\n" "${_kv%%=*}" "${_kv#*=}" ;;
      esac
    done
  } >"$T_TMP/build.conf"
  env -u TOFU_DROP_DIR -u TOFU_INTERVAL "$@" \
    LG_ROOT="$FAKE" LG_FEATURES_DIR="$FAKE/features" LG_FEATURE_NAME=tofu LG_FEATURE_META="$T_TMP/meta" \
    LG_TOFU_NOW="$NOW" SITE_TITLE='T <&> title' LG_CONF="$T_TMP/build.conf" \
    "$_sh" "$FAKE/features/tofu/build.sh" "$_out" >"$T_TMP/build.log" 2>&1
}
B=$T_TMP/b1
check "build.sh with the fixtures exits 0" build sh "$B" "TOFU_DROP_DIR=$FIX/drop" TOFU_INTERVAL=120
check "it writes the list, the run page, the stylesheet and the script" \
  test -s "$B/index.html" -a -s "$B/run.html" -a -s "$B/tofu.css" -a -s "$B/tofu.js"
eq "tofu.json: the fixtures, at the configured interval" "$B/tofu.json" '[d.source, d.counts.runs, d.interval].join()' \
  "ok,9,120"
eq "tofu.json: the status check is not turned on in this config" "$B/tofu.json" 'd.status_check' false
check "meta: the count of runs" grep -qx 'count=9' "$T_TMP/meta"
check "meta: count_unit" grep -qx 'count_unit=runs' "$T_TMP/meta"
check "the status check's file is written into the state directory" valid_json "$LG_STATE/tofu/check.json"
check "the list page carries the bar, with OpenTofu marked current" \
  grep -q '<a href="/tofu" aria-current="page">OpenTofu</a>' "$B/index.html"
check "the run page too" grep -q '<a href="/tofu" aria-current="page">OpenTofu</a>' "$B/run.html"
check "SITE_TITLE is escaped" grep -q '<title>OpenTofu · T &lt;&amp;&gt; title</title>' "$B/index.html"
check_fails "no template token is left in a page" grep -q '@LG_' "$B/index.html" "$B/run.html"
check "nothing built carries a marker" clean "$B"
B=$T_TMP/b2
check "build.sh with no TOFU_DROP_DIR exits 0" build sh "$B"
check "the page says the feature is not set up" grep -q 'OpenTofu is not set up' "$B/index.html"
check "and so does the run page" cmp -s "$B/index.html" "$B/run.html"
check_fails "that page runs no script" grep -q '<script' "$B/index.html"
eq "tofu.json says so too" "$B/tofu.json" '[d.source, d.state, d.interval].join()' "not_configured,unknown,60"
check_fails "meta: no count, so the card shows none" grep -q count "$T_TMP/meta"
B=$T_TMP/b3
check "build.sh with a hostile drop directory exits 0" build sh "$B" "TOFU_DROP_DIR=$X"
check "and nothing it built carries a marker" clean "$B" "$LG_STATE/tofu"
if command -v dash >/dev/null 2>&1; then
  B=$T_TMP/b4
  check "build.sh runs under dash" build dash "$B" "TOFU_DROP_DIR=$FIX/drop"
  eq "and gives the same runs" "$B/tofu.json" 'd.counts.runs' 9
else
  t_skip "dash is not installed: build.sh ran under /bin/sh only"
fi

# ---- the status check ----
CK=$ROOT/features/status/collectors-optional/tofu
build sh "$T_TMP/b5" "TOFU_DROP_DIR=$FIX/drop"
is "status check: the last build's verdict" "$("$CK")" \
  "$(glue '{"id":"tofu","group":"optional","label":"OpenTofu","state":"warn","value":3,"unit":"differing",' \
    '"at":"2026-12-18T09:10:00Z","reason":"drift"}')"
touch -t 202601010000 "$LG_STATE/tofu/check.json"
is "status check: a file nobody has rewritten for an hour" "$("$CK")" \
  '{"id":"tofu","group":"optional","label":"OpenTofu","state":"warn","reason":"not_updating"}'
rm -f "$LG_STATE/tofu/check.json"
is "status check: no file yet" "$("$CK")" \
  '{"id":"tofu","group":"optional","label":"OpenTofu","state":"warn","reason":"not_built"}'
if command -v dash >/dev/null 2>&1; then check "status check runs under dash" dash "$CK"; fi

# ---- the pages ----
PG=$F/page
check_fails "the pages name no other host" grep -Eq '(https?:)?//[A-Za-z0-9]' "$PG/index.html" "$PG/run.html" \
  "$PG/unconfigured.html" "$PG/tofu.css"
check_fails "the script names no other host" grep -Eq '["'\''`](https?:)?//' "$PG/tofu.js"
check_fails "no inline script, style or handler" grep -Eqi '<style|<script>|style=| on[a-z]+=' "$PG/index.html" \
  "$PG/run.html" "$PG/unconfigured.html"
check_fails "no button, form or input: links only" \
  grep -Eqi '<(button|form|input|select|textarea|details)|createElement\("(button|form|input)' \
  "$PG/index.html" "$PG/run.html" "$PG/unconfigured.html" "$PG/tofu.js"
check_fails "the script never writes markup" \
  grep -Eq 'innerHTML|outerHTML|insertAdjacentHTML|document\.write|eval\(|Function\(' \
  "$PG/tofu.js"
check "the script is valid JavaScript" "$LG_NODE" --check "$PG/tofu.js"
check "the only requests it makes are to /tofu.json and /tofu/runs/" sh -c \
  '[ "$(grep -c "get(\"/tofu" "$1")" -eq 3 ] && [ "$(grep -c "fetch(" "$1")" -eq 1 ]' sh "$PG/tofu.js"
check "it opens one event stream, the portal's" sh -c \
  '[ "$(grep -c "new EventSource(" "$1")" -eq 1 ] && grep -q "new EventSource(\"/api/v1/events\")" "$1"' sh \
  "$PG/tofu.js"

# ---- the routes ----
LG_FEATURES_DIR=$FAKE/features
export LG_FEATURES_DIR
# Not set up: the feature is off, so the portal has no card, no link and no route for it.
check "lookingglass build without TOFU_DROP_DIR exits 0" "$ROOT/lookingglass" build
check_fails "the landing page has no OpenTofu card or link" grep -qi 'tofu' "$LG_STATE/site/index.html"
check_fails "nothing was built for it" test -e "$LG_STATE/www/tofu"
check_fails "and the Caddyfile has no route for it" sh -c '
  . "$LG_ROOT/lib/util.sh"; . "$LG_ROOT/lib/config.sh"; . "$LG_ROOT/lib/features.sh"; . "$LG_ROOT/lib/caddyfile.sh"
  lg_load_config && lg_caddyfile_print | grep -q "feature: tofu"'
t_conf "TOFU_DROP_DIR=$FIX/drop" OPTIONAL_COLLECTORS=tofu STATUS_INTERVAL=2
lg_load_config
LOGIN='Tailscale-User-Login: someone@example.com'
req() {
  _rq_path=$1
  shift
  lg_curl_backend "$_rq_path" -s -o "$T_TMP/body" -D "$T_TMP/head" -w '%{http_code}' "$@" 2>/dev/null
}
head_has() { tr -d '\r' <"$T_TMP/head" | grep -qi -e "$1"; }
check "lookingglass build with the tofu feature exits 0" "$ROOT/lookingglass" build
check "the landing page has the card" grep -q 'data-feature="tofu" href="/tofu"' "$LG_STATE/site/index.html"
check "with its line" grep -q 'State, plans and drift' "$LG_STATE/site/index.html"
check "the Caddyfile has its route" sh -c '
  . "$LG_ROOT/lib/util.sh"; . "$LG_ROOT/lib/config.sh"; . "$LG_ROOT/lib/features.sh"; . "$LG_ROOT/lib/caddyfile.sh"
  lg_load_config && lg_caddyfile_print | grep -q "feature: tofu"'
check "a second build" "$ROOT/lookingglass" build tofu
is "links every run file from the first instead of writing it again" \
  "$(find "$LG_STATE/www/tofu/versions" -name '*-*-*.json' -links 1 | grep -c .)" 0
eq "tofu.json: the status check is on" "$LG_STATE/www/tofu/current/tofu.json" 'd.status_check' true
"$ROOT/lookingglass" serve >"$T_TMP/serve.log" 2>&1 &
t_kill_later $!
n=0
until [ "$(req /)" = 403 ] || [ "$n" -ge 60 ]; do
  sleep 1
  n=$((n + 1))
done
is "serve answers" "$(req /)" 403
is "/tofu is 200" "$(req /tofu -H "$LOGIN")" 200
check "it is the list page" grep -q 'data-tofu="list"' "$T_TMP/body"
check "under the portal's policy" head_has "^Content-Security-Policy: default-src 'self'; base-uri 'none'"
is "/tofu/ is 200" "$(req /tofu/ -H "$LOGIN")" 200
is "/tofu/run is 200, whatever the query" "$(req "/tofu/run?id=$MARK%3Cb%3E" -H "$LOGIN")" 200
check "it is the run page" grep -q 'data-tofu="run"' "$T_TMP/body"
check_fails "which echoes nothing of the query" grep -q "$MARK" "$T_TMP/body"
is "/tofu/tofu.js is 200" "$(req /tofu/tofu.js -H "$LOGIN")" 200
is "/tofu/tofu.css is 200" "$(req /tofu/tofu.css -H "$LOGIN")" 200
is "/tofu.json is 200" "$(req /tofu.json -H "$LOGIN")" 200
check "served as JSON" head_has '^Content-Type: application/json'
cp "$T_TMP/body" "$T_TMP/served.json"
eq "with the fixtures' runs" "$T_TMP/served.json" '[d.schema, d.counts.runs, r.runs[0].id].join()' "1,9,$NEWEST"
is "a run's own file is 200" "$(req "/tofu/runs/example-root/$NEWEST.json" -H "$LOGIN")" 200
check "served as JSON too" head_has '^Content-Type: application/json'
is "a run that is not there is 404" "$(req /tofu/runs/example-root/nope.json -H "$LOGIN")" 404
is "/tofu without a login is 403" "$(req /tofu)" 403
is "/tofu.json without a login is 403" "$(req /tofu.json)" 403
is "a run's file without a login is 403" "$(req "/tofu/runs/example-root/$NEWEST.json")" 403
is "POST /tofu is 405" "$(req /tofu -X POST -H "$LOGIN")" 405
is "POST /tofu.json is 405" "$(req /tofu.json -X POST -H "$LOGIN" -d x=1)" 405
is "/status.json is 200" "$(req /status.json -H "$LOGIN")" 200
# The first status build ran before the first tofu build; the scheduler's next one sees its verdict.
n=0
until req /status.json -H "$LOGIN" >/dev/null && grep -q '"reason": "drift"' "$T_TMP/body" || [ "$n" -ge 30 ]; do
  sleep 1
  n=$((n + 1))
done
cp "$T_TMP/body" "$T_TMP/status.json"
eq "status.json lists the feature's build" "$T_TMP/status.json" \
  'pick(d.features.find((x) => x.name === "tofu"), "route,state,count,count_unit").join()' \
  "/tofu,ok,9,runs"
eq "and the OpenTofu check: a state, a count, a time and a reason" "$T_TMP/status.json" \
  'pick(d.checks.find((x) => x.id === "tofu"), "group,label,state,unit,reason").join()' \
  "optional,OpenTofu,warn,differing,drift"
check_fails "status.json carries no resource address" grep -q 'terraform_data' "$T_TMP/status.json"

t_summary
