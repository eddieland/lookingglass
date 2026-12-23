#!/bin/sh
# Tests for the sessions feature's data side: collect-ps.sh, build.sh, sanitize.mjs and facts.mjs.
# The promise under test: whatever the process table, the session registry and the transcripts hold,
# sessions.json stays valid and carries only what design/visibility.md lists: counts, times, fixed words,
# allow-listed names, a checked folder name and redacted ids. Never a command line, a path, a session name or a
# transcript's text.
# Every input here is synthetic. Nothing reads the real ~/.claude: LG_SESSIONS_CLAUDE_DIR points into the temp dir.
set -u

ROOT=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
# shellcheck source=tests/lib.sh
. "$ROOT/tests/lib.sh"

LG_ROOT=$ROOT
export LG_ROOT
# shellcheck source=lib/util.sh
. "$ROOT/lib/util.sh"

t_tmpdir
t_conf "SESSIONS_USERS=portal admin worker" "SESSIONS_NAMES=on"
t_load_config

# The sanitiser needs the pinned Node.
t_tools

FEATURE=$ROOT/features/sessions
FIX=$ROOT/tests/fixtures/sessions
MARK=FIXTURE-SECRET-MARKER
NOW=2026-12-18T19:00:00Z
UUID=11111111-2222-4333-8444-555555555555
CLAUDE=$T_TMP/claude
PROJECT_DIR=$CLAUDE/projects/-home-portal-work-fixture-project

# q FILE EXPR: evaluate EXPR against the parsed FILE (d), with s(pid) and g(account) to pick a session or a group.
q() {
  "$LG_NODE" -e '
    const d = JSON.parse(require("fs").readFileSync(process.argv[1], "utf8"));
    const all = d.groups.flatMap((x) => x.sessions);
    const s = (pid) => all.find((x) => x.pid === pid) || {};
    const g = (account) => d.groups.find((x) => x.account === account) || { sessions: [] };
    const flat = (n) => [n.exe, ...n.children.flatMap(flat)];
    const depth = (n) => 1 + Math.max(0, ...n.children.map(depth));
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
valid_json() { "$LG_NODE" -e 'JSON.parse(require("fs").readFileSync(process.argv[1], "utf8"))' "$1"; }
# clean DIR…: none of the strings that must never leave their source is anywhere under DIR.
clean() { ! grep -rqE "$MARK|/home/portal|fixture session name|ttys00|secret-tool|Some Helper" "$@"; }

# Stand-ins for ps and id, so a build sees the fixture's process table and the fixture's accounts.
cat >"$T_TMP/ps" <<'EOF'
#!/bin/sh
case ${LG_TEST_PS:-} in
  fail) echo "ps: FIXTURE-SECRET-MARKER could not be read" >&2 && exit 1 ;;
  slow) exec sleep 3117 ;;
  endless) while :; do echo "1 0 0 Tue Dec  1 08:00:00 2026 00:01 0.0 1 ?? /sbin/launchd"; done ;;
esac
case " $* " in
  *args* | *command* | *" -E "* | *" e "*)
    echo "the collector asked ps for a command line or an environment" >&2
    exit 9
    ;;
esac
printf '%s\n' "$*" >"${LG_TEST_PS_ARGS:-/dev/null}"
exec cat "$LG_TEST_PS"
EOF
cat >"$T_TMP/id" <<'EOF'
#!/bin/sh
# id -un, id -u and id -u NAME, answered from LG_TEST_IDS ("name:uid …"); the first entry is this account.
first=${LG_TEST_IDS%% *}
case "$1 ${2:-}" in
  "-un ") echo "${first%%:*}" && exit 0 ;;
  "-u ") echo "${first##*:}" && exit 0 ;;
esac
for pair in $LG_TEST_IDS; do
  [ "${pair%%:*}" = "$2" ] && echo "${pair##*:}" && exit 0
done
exit 1
EOF
chmod +x "$T_TMP/ps" "$T_TMP/id"

# build OUTDIR [VAR=VALUE…]: run build.sh the way the core does, against the fixtures.
# The feature's keys come from the environment t_load_config left above (SESSIONS_USERS="portal admin worker",
# SESSIONS_NAMES=on). An argument NOKEYS=1 drops all three first, as a config that sets none of them would.
build() {
  _out=$1
  shift
  rm -rf "$_out"
  : >"$T_TMP/meta"
  _keys=
  if [ "${1:-}" = NOKEYS=1 ]; then
    shift
    _keys='-u SESSIONS_USERS -u SESSIONS_NAMES -u SESSIONS_INTERVAL'
  fi
  # shellcheck disable=SC2086  # _keys is a list of words
  env $_keys LG_FEATURE_NAME=sessions LG_FEATURE_META="$T_TMP/meta" \
    LG_SESSIONS_PS="$T_TMP/ps" LG_SESSIONS_ID="$T_TMP/id" \
    LG_SESSIONS_CLAUDE_DIR="$CLAUDE" LG_SESSIONS_NOW="$NOW" LG_TEST_PS="$FIX/ps-macos.txt" \
    LG_TEST_IDS="portal:501 admin:502 worker:503" "$@" \
    "$FEATURE/build.sh" "$_out" >"$T_TMP/build.log" 2>&1
}

# registry PID START STATUS [KEY=JSON…]: write a registry file the way a session does, plus what must never leave it.
registry() {
  _pid=$1 _start=$2 _status=$3
  shift 3
  "$LG_NODE" -e '
    const [file, pid, start, status, mark, uuid, ...extra] = process.argv.slice(1);
    const doc = {
      pid: Number(pid), sessionId: uuid, cwd: "/home/portal/work/fixture-project", startedAt: 1797595200000,
      procStart: start, version: "2.0.0", kind: "interactive", entrypoint: "cli",
      messagingSocketPath: "/home/portal/" + mark + ".sock", name: mark + " fixture session name",
      nameSource: "auto", status, updatedAt: 1797620100000, statusUpdatedAt: 1797620100000,
    };
    for (const kv of extra) doc[kv.slice(0, kv.indexOf("="))] = JSON.parse(kv.slice(kv.indexOf("=") + 1));
    require("fs").writeFileSync(file, JSON.stringify(doc));
  ' "$CLAUDE/sessions/$_pid.json" "$_pid" "$_start" "$_status" "$MARK" "$UUID" "$@"
}

mkdir -p "$CLAUDE/sessions" "$PROJECT_DIR/$UUID/subagents/workflows/wf_1"
chmod 700 "$CLAUDE/sessions"
# 1797620100000 ms is 2026-12-18T18:55:00Z.
registry 4242 "Fri Dec 18 12:00:24 2026" busy
registry 4300 "Fri Dec 18 18:50:00 2026" idle 'sessionId="00000000-0000-4000-8000-000000000000"' 'kind="daemon"'
# The pid is right and the start is not: a file left behind by an earlier process with this pid.
registry 4400 "Fri Dec 18 03:00:00 2026" busy
# The key file next to a registry file must never be opened: one is a FIFO, which would hang a reader.
printf '%s\n' "$MARK" >"$CLAUDE/sessions/4300.00000000.key"
mkfifo "$CLAUDE/sessions/4242.00000000.key"

# A transcript with the marker in every field that holds content (a tool call's id is one), a broken first line
# and a 400 KB row.
"$LG_NODE" -e '
  const [file, mark] = process.argv.slice(1);
  const base = { isSidechain: false, cwd: "/home/portal/" + mark, sessionId: "x", gitBranch: "feature/" + mark };
  const rows = [
    { type: "permission-mode", permissionMode: "acceptEdits" },
    { type: "ai-title", aiTitle: mark + " title" },
    { type: "last-prompt", lastPrompt: mark },
    { ...base, type: "user", message: { role: "user", content: mark + " prompt" }, timestamp: "2026-12-18T18:00:00Z" },
    { ...base, type: "assistant", timestamp: "2026-12-18T18:00:05Z", message: { model: "claude-fable-5-2-20261101",
      content: [{ type: "thinking", thinking: mark }, { type: "text", text: mark },
        { type: "tool_use", id: "toolu_" + mark, name: "Read", input: { file_path: "/home/portal/" + mark } }] } },
    { ...base, type: "user", toolUseResult: { stdout: mark }, timestamp: "2026-12-18T18:00:06Z",
      message: { content: [{ type: "tool_result", tool_use_id: "toolu_" + mark, content: mark }] } },
    { ...base, type: "assistant", timestamp: "2026-12-18T18:00:07Z", message: { model: "claude-fable-5-2",
      content: [{ type: "tool_use", id: "toolu_02", name: "mcp__" + mark + "__send", input: { body: mark } },
        { type: "tool_use", id: "toolu_03", name: mark + "Tool", input: {} }] } },
    { ...base, type: "user", toolUseResult: {}, message: { content: [
      { type: "tool_result", tool_use_id: "toolu_02", content: mark },
      { type: "tool_result", tool_use_id: "toolu_03", content: mark }] } },
    { type: "api-request-blob", message: { content: [{ type: "text", text: mark.repeat(20000) }] } },
    { ...base, isSidechain: true, type: "assistant", message: { model: "claude-haiku-4-5",
      content: [{ type: "tool_use", id: "toolu_side", name: "Grep", input: {} }] } },
    { ...base, type: "user", isMeta: true, message: { content: mark } },
    { ...base, type: "user", message: { content: [{ type: "text", text: mark }] }, timestamp: "2026-12-18T18:30:00Z" },
    { ...base, type: "assistant", timestamp: "2026-12-18T18:58:30Z", message: { model: "<synthetic>",
      content: [{ type: "tool_use", id: mark + "-04", name: "Bash", input: { command: "echo " + mark } }] } },
    // Rows nobody typed, in the shape a session writes them: the echo of a slash command, its output and a
    // notice of a background task. None is a turn, and none ends the tool that is running.
    { ...base, type: "user", rowSource: "local", promptId: "p1", message: { content: "<command-name>" + mark } },
    { ...base, type: "user", rowSource: "local", promptId: "p1",
      message: { content: "<local-command-stdout>" + mark } },
    { ...base, type: "user", promptSource: "system", rowSource: "recorded", turnPromptId: "t1",
      origin: { kind: "task-notification" }, message: { content: [{ type: "text", text: mark }] } },
  ];
  const text = "{ this first line is broken " + mark + "\n" + rows.map((r) => JSON.stringify(r)).join("\n") + "\n";
  require("fs").writeFileSync(file, text);
' "$PROJECT_DIR/$UUID.jsonl" "$MARK"
printf '{"type":"user","message":{"content":"%s"}}\n' "$MARK" >"$PROJECT_DIR/$UUID/subagents/agent-a1.jsonl"
cp "$PROJECT_DIR/$UUID/subagents/agent-a1.jsonl" "$PROJECT_DIR/$UUID/subagents/workflows/wf_1/agent-b2.jsonl"
printf '%s\n' "$MARK" >"$PROJECT_DIR/$UUID/subagents/workflows/wf_1/journal.jsonl"
# One subagent wrote 30 s before the build's clock, the other long ago.
TZ=UTC0 touch -t 202612181859.30 "$PROJECT_DIR/$UUID/subagents/agent-a1.jsonl"
TZ=UTC0 touch -t 202001010000 "$PROJECT_DIR/$UUID/subagents/workflows/wf_1/agent-b2.jsonl"

# ---- feature.toml ----
resolved() { t_resolved sessions "$@"; }
is "feature.toml: NAME" "$(resolved NAME)" sessions
is "feature.toml: ROUTE" "$(resolved ROUTE)" /sessions
is "feature.toml: SLASH=both" "$(resolved SLASH)" both
is "feature.toml: no ROOT_FILES, so no copy of the data at the root" "$(resolved ROOT_FILES)" ""
is "feature.toml: no CSP of its own, so the portal's default-src 'self'" "$(resolved CSP)" ""
is "feature.toml: INTERVAL is 15 when SESSIONS_INTERVAL is unset" "$(resolved INTERVAL)" 15
is "feature.toml: INTERVAL follows SESSIONS_INTERVAL" "$(resolved INTERVAL SESSIONS_INTERVAL=30)" 30
is "feature.toml: INTERVAL is never under 10" "$(resolved INTERVAL SESSIONS_INTERVAL=5)" 10
is "feature.toml: INTERVAL ignores a value that is not a number" "$(resolved INTERVAL SESSIONS_INTERVAL=soon)" 15

# ---- the collector ----
check_fails "collect-ps.sh never asks for a command line or the environment" sh -c \
  'grep -v "^#" "$1" | grep -Eq "(^|[^a-z])(args|command|cmd|environ|eww)([^a-z]|\$)"' sh \
  "$FEATURE/collect-ps.sh"
LG_SESSIONS_PS=$T_TMP/ps LG_TEST_PS=$FIX/ps-macos.txt LG_TEST_PS_ARGS=$T_TMP/ps.args "$FEATURE/collect-ps.sh" \
  "$T_TMP/ps.out"
is "collect-ps.sh makes one call, for the skeleton only, one -o a column (procps needs that)" \
  "$(cat "$T_TMP/ps.args")" "-A -o pid= -o ppid= -o uid= -o lstart= -o etime= -o pcpu= -o rss= -o tty= -o comm="
is "what it writes is every process of the listing" "$(wc -l <"$T_TMP/ps.out" | tr -d ' ')" 25
check_fails "  with a name cut to one plain word: no path, no text with a space" \
  grep -Eq "$MARK|Some|Applications|/bin/|Helper" "$T_TMP/ps.out"
is "  a path's last part, a login shell, a versioned interpreter, the browser and anything else" \
  "$(awk '{ print $13 }' "$T_TMP/ps.out" | LC_ALL=C sort -u | tr '\n' ' ')" \
  "-zsh Claude bash caffeinate claude curl git launchd make node other python3.12 secret-tool zsh "
check_fails "a ps that fails is a failure of the collector" env LG_SESSIONS_PS=false "$FEATURE/collect-ps.sh" \
  "$T_TMP/ps.out"
if "$FEATURE/collect-ps.sh" "$T_TMP/ps.real" 2>/dev/null &&
  grep -Eq '^ *[0-9]+ +[0-9]+ +[0-9]+ +[A-Z][a-z]+ +[A-Z][a-z]+ +[0-9]+ +[0-9:]+ +[0-9]{4} ' "$T_TMP/ps.real"; then
  ok "this box's own ps answers that call in the shape the parser reads"
else
  fail "this box's own ps answers that call in the shape the parser reads"
fi

# ---- one build from the macOS fixture ----
J=$T_TMP/out1/sessions.json
check "build exits 0" build "$T_TMP/out1"
check "sessions.json is valid JSON" valid_json "$J"
for f in index.html session.html sessions.js sessions.css; do
  check "$f is written next to it" test -s "$T_TMP/out1/$f"
done
check "no leftover run directory" sh -c "! ls -d '$LG_STATE'/sessions/run.* 2>/dev/null | grep -q ."
is "the build reports its count to the core" "$(tr '\n' ' ' <"$T_TMP/meta")" "count=6 count_unit=sessions "
eq "top-level keys in order" "$J" 'Object.keys(d).join()' \
  "schema,generated_at,interval,names,sources,counts,truncated,groups,ended"
eq "session keys in order" "$J" 'Object.keys(s(4242)).join()' \
  "id,source,headless,kind,activity,activity_since,started,pid,version,project,project_hash,branch_class,model,\
permission_mode,last_activity,current_tool,counts,totals,truncated,tree"
eq "two-space JSON with a final newline" "$J" \
  'require("fs").readFileSync(process.argv[1], "utf8") === JSON.stringify(d, null, 2) + "\n"' true
eq "schema, time and interval" "$J" '[d.schema, d.generated_at, d.interval].join()' "1,$NOW,15"
eq "both sources read" "$J" '[d.sources.ps, d.sources.registry].join()' "ok,ok"
eq "one group per configured account, in config order" "$J" 'd.groups.map((x) => x.account + ":" + x.own).join()' \
  "portal:true,admin:false,worker:false"
eq "sessions per group, oldest first" "$J" 'd.groups.map((x) => x.sessions.map((y) => y.pid).join("+")).join()' \
  "4242+4400+7001+4300,5100,5200"
eq "counts" "$J" 'JSON.stringify(d.counts)' '{"sessions":6,"working":1,"waiting":0,"idle":1,"unknown":4}'
eq "an account that is not listed is dropped" "$J" 'JSON.stringify(s(5300))' '{}'
eq "the desktop app is not a session" "$J" 'JSON.stringify(s(5400))' '{}'
eq "a claude under a claude is a child, not a session" "$J" 'JSON.stringify(s(61006))' '{}'
eq "a line with no start time is not a process" "$J" 'JSON.stringify(s(8000))' '{}'
eq "ids are 8 hex and distinct" "$J" \
  '[all.every((x) => /^[a-f0-9]{8}$/.test(x.id)), new Set(all.map((x) => x.id)).size].join()' "true,6"

eq "the tree: root first, children by start, names from the allow-list" "$J" 'flat(s(4242).tree).join()' \
  "claude,caffeinate,zsh,git,other,other,claude,node"
eq "a login shell and a versioned interpreter keep their plain names" "$J" \
  '[flat(s(5100).tree).join("+"), flat(s(4300).tree).join("+")].join()' "claude+bash+make,claude+python"
eq "a node carries a name, three figures and its children, and nothing else" "$J" \
  'Object.keys(s(4242).tree.children[1]).join()' "exe,elapsed_s,cpu_pct,rss_kb,children"
eq "elapsed, CPU and memory are read" "$J" \
  '[s(4242).tree.elapsed_s, s(4242).tree.cpu_pct, s(4242).tree.rss_kb].join()' "25176,7.5,500000"
eq "totals cover the whole tree" "$J" 'JSON.stringify(s(4242).totals)' '{"procs":8,"rss_kb":773720,"cpu_pct":23.6}'
eq "a parent cycle ends: the session has its one child" "$J" \
  '[flat(s(7001).tree).join("+"), s(7001).totals.procs].join()' "claude+zsh,2"
eq "headless is 'the root has no tty'" "$J" '[4242, 4300, 5100, 5200].map((p) => s(p).headless).join()' \
  "false,true,false,true"
eq "the root pid is shown, and the start is the ps start in UTC" "$J" '[s(4242).pid, s(4242).started].join()' \
  "4242,2026-12-18T12:00:24Z"
check_fails "no child pid is in the output" grep -Eq '6100[0-9]|6102[0-9]|6103[0-9]|7002' "$J"

# The join to the registry: pid and start.
eq "busy in the registry, same pid and start: working" "$J" \
  '[s(4242).source, s(4242).activity, s(4242).activity_since, s(4242).kind, s(4242).version].join()' \
  "registry,working,2026-12-18T18:55:00Z,interactive,2.0.0"
eq "idle in the registry: idle; a kind off the list is 'other'" "$J" \
  '[s(4300).source, s(4300).activity, s(4300).kind].join()' "registry,idle,other"
eq "a registry file for an earlier process with this pid is not used" "$J" \
  '[s(4400).source, s(4400).activity, s(4400).kind, s(4400).version, s(4400).model].join()' "ps,unknown,,,"
eq "a session with no registry file has no status" "$J" '[s(7001).source, s(7001).activity].join()' "ps,unknown"
eq "another account is processes only" "$J" \
  '["source", "activity", "kind", "version", "project", "model", "counts", "current_tool"]
    .map((k) => s(5100)[k]).join()' \
  "ps,unknown,,,,,,"

# The facts from the transcript.
eq "model, with its date dropped; a synthetic row does not replace it" "$J" 's(4242).model' "claude-fable-5-2"
eq "permission mode" "$J" 's(4242).permission_mode' "acceptEdits"
eq "turns and tool calls: meta rows, results, sidechain rows and rows nobody typed are not counted" "$J" \
  '[s(4242).counts.turns, s(4242).counts.tool_calls].join()' "2,4"
eq "the running tool is the one with no result yet; a row nobody typed does not end it" "$J" \
  'JSON.stringify(s(4242).current_tool)' \
  '{"name":"Bash","since":"2026-12-18T18:58:30Z"}'
eq "subagents: every transcript, and those written in the last minute" "$J" \
  '[s(4242).counts.subagents_total, s(4242).counts.subagents_running].join()' "2,1"
eq "the project is the folder's basename, the branch a class" "$J" \
  '[s(4242).project, s(4242).branch_class, /^[a-f0-9]{6}$/.test(s(4242).project_hash)].join()' \
  "fixture-project,other,true"
eq "a session with no transcript has a status and no facts" "$J" \
  '[s(4300).activity, s(4300).model, s(4300).counts, s(4300).last_activity].join()' "idle,,,"
eq "last activity is a time" "$J" '/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$/.test(s(4242).last_activity)' true

check "nothing from a name, a path, a command line or a transcript is in the output" clean "$T_TMP/out1"
check "nor in the feature's state: the history and the transcript cache" clean "$LG_STATE/sessions"
check_fails "the build log does not carry it either" grep -q "$MARK" "$T_TMP/build.log"
case $(ls -ld "$LG_STATE/sessions") in
  drwx------*) ok "the state directory is private" ;;
  *) fail "the state directory is private" ;;
esac
check "the salt is 32 hex" grep -Eq '^[a-f0-9]{32}$' "$LG_STATE/sessions/salt"

# ---- the counts for the status page ----
SUM=$LG_STATE/sessions/summary.json
eq_sum() {
  _got=$("$LG_NODE" -e 'const d = JSON.parse(require("fs").readFileSync(process.argv[1], "utf8"));
    process.stdout.write(String(eval(process.argv[2])))' "$SUM" "$2" 2>&1)
  is "$1" "$_got" "$3"
}
eq_sum "summary.json: counts and two times, and no other key" 'Object.keys(d).join()' \
  "schema,at,sessions,working,waiting,idle,unknown,ended_24h,last_activity"
eq_sum "  the counts are those of sessions.json" \
  '[d.at, d.sessions, d.working, d.waiting, d.idle, d.unknown, d.ended_24h].join()' "$NOW,6,1,0,1,4,0"
# The transcript was written just now, long after this build's own clock, so its time is held to the build's.
eq_sum "  the last activity is never after the build" 'd.last_activity' "$NOW"
check_fails "  no account, folder name, id, model or tool is in it" \
  grep -Eq "portal|admin|fixture-project|$(q "$J" 's(4242).id')|claude|Bash|/" "$SUM"
case $(ls -l "$SUM") in
  -rw-------*) ok "  the file is private" ;;
  *) fail "  the file is private" ;;
esac

# ---- a second build: stable ids, the cache, the ended list ----
ID_4242=$(q "$J" 's(4242).id')
ID_4300=$(q "$J" 's(4300).id')
ID_4400=$(q "$J" 's(4400).id')
J=$T_TMP/out2/sessions.json
printf '%s\n' '{"type":"user","message":{"content":"x"},"isSidechain":false}' >>"$PROJECT_DIR/$UUID.jsonl"
# The row is still being written: no newline yet.
printf '%s' '{"type":"user","message":{"content":"half a row' >>"$PROJECT_DIR/$UUID.jsonl"
# 4300 is gone, and 4400 is a new process with an old pid. 4242's start is a second off, as on Linux.
sed -e '/^4300 /d' -e '/^61010 /d' -e 's/^4400 900 501 Fri Dec 18 14:00:00/4400 900 501 Fri Dec 18 19:10:00/' \
  -e 's/^4242 900 501 Fri Dec 18 12:00:24/4242 900 501 Fri Dec 18 12:00:25/' "$FIX/ps-macos.txt" >"$T_TMP/ps2.txt"
check "second build exits 0" build "$T_TMP/out2" LG_TEST_PS="$T_TMP/ps2.txt" LG_SESSIONS_NOW=2026-12-18T19:15:00Z
eq "a session keeps its id from build to build, and through a start that moved by a second" "$J" \
  '[s(4242).id, s(4242).started, s(4242).activity].join()' "$ID_4242,2026-12-18T12:00:24Z,working"
eq "only the new rows of a transcript are read: the counts go on from the cache" "$J" \
  '[s(4242).counts.turns, s(4242).counts.tool_calls, s(4242).model].join()' "3,4,claude-fable-5-2"
eq "a new turn clears a tool that never got its result" "$J" 's(4242).current_tool' null
eq "a session that is gone is in the ended list, with when it was last seen and first missing" "$J" \
  'JSON.stringify(d.ended.find((x) => x.id === "'"$ID_4300"'"))' \
  "{\"id\":\"$ID_4300\",\"account\":\"portal\",\"headless\":true,\"kind\":\"other\",\
\"started\":\"2026-12-18T18:50:00Z\",\"last_seen\":\"$NOW\",\"first_missing\":\"2026-12-18T19:15:00Z\"}"
eq "a reused pid is a new session, and the old one has ended" "$J" \
  '[s(4400).id !== "'"$ID_4400"'", d.ended.some((x) => x.id === "'"$ID_4400"'"), d.ended.length].join()' \
  "true,true,2"
eq "counts follow" "$J" 'JSON.stringify(d.counts)' '{"sessions":5,"working":1,"waiting":0,"idle":0,"unknown":4}'
eq_sum "summary.json follows: the ended ones are counted" '[d.at, d.sessions, d.ended_24h].join()' \
  "2026-12-18T19:15:00Z,5,2"
check "still nothing that must not leave" clean "$T_TMP/out2" "$LG_STATE/sessions"

# A failing or slow ps: valid JSON, exit 0, and nothing is said to have ended.
J=$T_TMP/out3/sessions.json
check "a failing ps still builds (exit 0)" build "$T_TMP/out3" LG_TEST_PS=fail LG_SESSIONS_NOW=2026-12-18T19:16:00Z
eq "ps failed: the source says so, no session is listed, the ended list stays" "$J" \
  '[d.sources.ps, d.counts.sessions, d.groups.map((x) => x.sessions.length).join("+"), d.ended.length].join()' \
  "failed,0,0+0+0,2"
eq_sum "  the summary is left as it was, to grow old: no count is made up" '[d.at, d.sessions].join()' \
  "2026-12-18T19:15:00Z,5"
check "the build log says that ps failed, and with what status" grep -q "could not be read (status 1, " \
  "$T_TMP/build.log"
check_fails "  and none of what ps printed: error text can carry a path" grep -q "$MARK" "$T_TMP/build.log"
check_fails "  nor does the output" grep -rq "$MARK" "$T_TMP/out3"
start=$(lg_now)
check "a ps that hangs still builds (exit 0)" build "$T_TMP/out3" LG_TEST_PS=slow LG_SESSIONS_PS_TIMEOUT=1 \
  LG_SESSIONS_NOW=2026-12-18T19:17:00Z
took=$(($(lg_now) - start))
if [ "$took" -lt 15 ]; then ok "it cost one timeout (${took}s)"; else fail "the build took ${took}s"; fi
eq "ps timed out: failed" "$J" 'd.sources.ps' failed
check_fails "no stray sleep from the hung ps" sh -c "ps -A -o command | grep -q '^sleep 3117\$'"
check "a ps that never stops printing still builds (exit 0)" build "$T_TMP/out3" LG_TEST_PS=endless \
  LG_SESSIONS_NOW=2026-12-18T19:17:30Z
eq "an endless listing: failed" "$J" 'd.sources.ps' failed
J=$T_TMP/out4/sessions.json
check "the next good build exits 0" build "$T_TMP/out4" LG_TEST_PS="$T_TMP/ps2.txt" LG_SESSIONS_NOW=2026-12-18T19:18:00Z
eq "after the failures the same sessions are live and none of them ended" "$J" \
  '[s(4242).id, d.counts.sessions, d.ended.length].join()' "$ID_4242,5,2"
# A clock that steps back (a correction after wake) hides the finished list and does not erase it.
J=$T_TMP/out4b/sessions.json
build "$T_TMP/out4b" LG_TEST_PS="$T_TMP/ps2.txt" LG_SESSIONS_NOW=2026-12-18T18:00:00Z
eq "the clock an hour behind: entries dated after it are not shown" "$J" 'd.ended.length' 0
build "$T_TMP/out4b" LG_TEST_PS="$T_TMP/ps2.txt" LG_SESSIONS_NOW=2026-12-18T19:19:00Z
eq "  and they are back once the clock is right" "$J" \
  '[d.ended.length, d.ended.some((x) => x.id === "'"$ID_4300"'"), s(4242).id].join()' "2,true,$ID_4242"
J=$T_TMP/out5/sessions.json
check "a build a day later exits 0" build "$T_TMP/out5" LG_TEST_PS="$T_TMP/ps2.txt" LG_SESSIONS_NOW=2026-12-19T19:15:01Z
eq "ended entries age out after 24 h" "$J" 'd.ended.length' 0

# ---- the start time moves by a second (Linux) ----
# The registry says :24. ps says :25 on the first sighting, then :24, then :25 again: one session, one id, and
# its status on every build.
sed 's/^4242 900 501 Fri Dec 18 12:00:24/4242 900 501 Fri Dec 18 12:00:25/' "$FIX/ps-macos.txt" >"$T_TMP/ps-j1.txt"
sed 's/^4242 900 501 Fri Dec 18 12:00:24/4242 900 501 Fri Dec 18 12:00:27/' "$FIX/ps-macos.txt" >"$T_TMP/ps-j3.txt"
J=$T_TMP/out-jitter/sessions.json
jitter=
for f in "$T_TMP/ps-j1.txt" "$FIX/ps-macos.txt" "$T_TMP/ps-j1.txt" "$T_TMP/ps-j1.txt"; do
  build "$T_TMP/out-jitter" LG_STATE="$T_TMP/state-jitter" LG_TEST_PS="$f"
  jitter="$jitter$(q "$J" '[s(4242).id, s(4242).source, s(4242).activity].join()') "
done
is "a start one second off the registry's, from the first sighting on: the same id and the status each time" \
  "$(printf '%s' "$jitter" | tr ' ' '\n' | sort -u | sed 's/^[a-f0-9]\{8\},//' | tr '\n' ' ')" "registry,working "
build "$T_TMP/out-jitter" LG_STATE="$T_TMP/state-jitter3" LG_TEST_PS="$T_TMP/ps-j3.txt"
eq "a start three seconds off is another process: not joined" "$J" '[s(4242).source, s(4242).activity].join()' \
  "ps,unknown"

# ---- a session that waits for an answer ----
rm -rf "$T_TMP/c-wait"
mkdir -p "$T_TMP/c-wait"
cp -R "$CLAUDE/sessions" "$T_TMP/c-wait/sessions" 2>/dev/null
rm -f "$T_TMP/c-wait/sessions"/*.key
chmod 700 "$T_TMP/c-wait/sessions"
SUM=$T_TMP/state-wait/sessions/summary.json
J=$T_TMP/out-wait/sessions.json
# wait_status WORD: a build in which the registry gives WORD, and what it waits for, as the status of 4242.
wait_status() {
  "$LG_NODE" -e '
    const [from, to, status, mark] = process.argv.slice(1);
    const d = JSON.parse(require("fs").readFileSync(from, "utf8"));
    require("fs").writeFileSync(to, JSON.stringify({ ...d, status, waitingFor: mark }));
  ' "$CLAUDE/sessions/4242.json" "$T_TMP/c-wait/sessions/4242.json" "$1" "$MARK"
  build "$T_TMP/out-wait" LG_SESSIONS_CLAUDE_DIR="$T_TMP/c-wait" LG_STATE="$T_TMP/state-wait"
}
wait_status waiting
eq "waiting in the registry: waiting, with its time and no tool" "$J" \
  '[s(4242).source, s(4242).activity, s(4242).activity_since, s(4242).current_tool].join()' \
  "registry,waiting,2026-12-18T18:55:00Z,"
eq "  and counted" "$J" 'JSON.stringify(d.counts)' '{"sessions":6,"working":0,"waiting":1,"idle":1,"unknown":4}'
eq_sum "  in the summary too" 'd.waiting' 1
eq_sum "with no transcript to read, no activity is made up" 'd.last_activity' null
check "  what it waits for is nowhere: not in the output, not in the state" clean "$T_TMP/out-wait" "$T_TMP/state-wait"
sed 's/"last_activity": null/"last_activity": "2026-12-18T17:00:00Z"/' "$SUM" >"$T_TMP/sum" && cp "$T_TMP/sum" "$SUM"
for word in Waiting 'waiting ' waiting_for_input blocked; do
  wait_status "$word"
  eq "any word but that one is unknown: '$word'" "$J" '[s(4242).activity, d.counts.waiting].join()' "unknown,0"
done
eq_sum "the last activity is carried from summary to summary" 'd.last_activity' "2026-12-18T17:00:00Z"
sed 's/2026-12-18T17/2030-01-01T17/' "$SUM" >"$T_TMP/sum" && cp "$T_TMP/sum" "$SUM"
wait_status waiting
eq_sum "  but not one from the future" 'd.last_activity' null
# The page comes first: a summary that cannot be written costs the status page its line, not the sessions their build.
rm -f "$SUM" && mkdir "$SUM"
check "a summary that cannot be written does not fail the build" wait_status waiting
eq "  and the page has the sessions" "$J" 'd.counts.waiting' 1
rmdir "$SUM"

# ---- the registry as hostile input ----
# reg_case DESC SETUP_COMMAND WANT_SOURCE: a fresh registry holding only what SETUP makes for pid 4242.
reg_case() {
  rm -rf "$T_TMP/c2" "$T_TMP/out-reg"
  mkdir -p "$T_TMP/c2/sessions"
  chmod 700 "$T_TMP/c2/sessions"
  (cd "$T_TMP/c2/sessions" && eval "$2")
  build "$T_TMP/out-reg" LG_SESSIONS_CLAUDE_DIR="$T_TMP/c2" LG_STATE="$T_TMP/state-reg"
  eq "$1" "$T_TMP/out-reg/sessions.json" '[d.sources.registry, s(4242).source, s(4242).activity].join()' "$3,ps,unknown"
  check "  and nothing of the file is in the output" clean "$T_TMP/out-reg"
}
GOOD=$CLAUDE/sessions/4242.json
reg_case "a symlinked registry file is rejected" "ln -s '$GOOD' 4242.json" rejected
reg_case "a registry file with a second link is rejected" "cp '$GOOD' real && ln real 4242.json" rejected
reg_case "a registry file over 16 KB is rejected" \
  "{ cat '$GOOD'; head -c 20000 /dev/zero | tr '\\0' ' '; } >4242.json" rejected
reg_case "a registry file that is not JSON is rejected" "printf '%s' '{\"pid\":4242,$MARK' >4242.json" rejected
reg_case "a registry file that is a JSON array is rejected" "printf '[4242,\"%s\"]' '$MARK' >4242.json" rejected
reg_case "a registry directory where a file should be is rejected" "mkdir 4242.json" rejected
reg_case "a registry directory others can write is not read" "cp '$GOOD' 4242.json && chmod 777 ." rejected
reg_case "a registry file with no start time is not joined" \
  "sed 's/\"procStart\":\"[^\"]*\",//' '$GOOD' >4242.json" ok
reg_case "a registry file with another pid inside is not joined" \
  "sed 's/\"pid\":4242/\"pid\":4300/' '$GOOD' >4242.json" ok
rm -rf "$T_TMP/out-reg"
build "$T_TMP/out-reg" LG_SESSIONS_CLAUDE_DIR="$T_TMP/absent" LG_STATE="$T_TMP/state-reg"
eq "no registry directory at all: missing, and the sessions are still listed" "$T_TMP/out-reg/sessions.json" \
  '[d.sources.registry, d.counts.sessions, d.counts.unknown].join()' "missing,6,6"

# Markup and wrong types in every registry field this feature reads.
rm -rf "$T_TMP/c2/sessions"/* "$T_TMP/c2/sessions"/.[!.]* 2>/dev/null
chmod 700 "$T_TMP/c2/sessions"
"$LG_NODE" -e '
  const [file, mark] = process.argv.slice(1);
  const bad = "<img src=x onerror=alert(1)>" + mark;
  require("fs").writeFileSync(file, JSON.stringify({
    pid: 4242, procStart: "Fri Dec 18 12:00:24 2026", status: bad, statusUpdatedAt: bad, kind: bad, version: bad,
    cwd: "/home/portal/" + bad, sessionId: "../../" + mark, name: bad, __proto__: { polluted: bad },
    constructor: { prototype: { polluted: bad } },
  }));
' "$T_TMP/c2/sessions/4242.json" "$MARK"
build "$T_TMP/out-reg" LG_SESSIONS_CLAUDE_DIR="$T_TMP/c2" LG_STATE="$T_TMP/state-reg"
eq "markup in every registry field: joined, and every field falls back" "$T_TMP/out-reg/sessions.json" \
  '[s(4242).source, s(4242).activity, s(4242).activity_since, s(4242).kind, s(4242).version, s(4242).project,
    s(4242).model, ({}).polluted].join()' "registry,unknown,,other,,,,"
check "  and none of it is in the output" clean "$T_TMP/out-reg"
check_fails "  not even the tag" grep -rq "onerror" "$T_TMP/out-reg/sessions.json"

# A transcript reached through a link is not read.
rm -rf "$T_TMP/c3"
mkdir -p "$T_TMP/c3/sessions" "$T_TMP/c3/projects/-home-portal-work-fixture-project"
chmod 700 "$T_TMP/c3/sessions"
cp "$GOOD" "$T_TMP/c3/sessions/4242.json"
ln -s "$PROJECT_DIR/$UUID.jsonl" "$T_TMP/c3/projects/-home-portal-work-fixture-project/$UUID.jsonl"
build "$T_TMP/out-reg" LG_SESSIONS_CLAUDE_DIR="$T_TMP/c3" LG_STATE="$T_TMP/state-reg"
eq "a symlinked transcript is not read: the session keeps its status and has no facts" \
  "$T_TMP/out-reg/sessions.json" '[s(4242).activity, s(4242).model, s(4242).counts].join()' "working,,"

# ---- config ----
J=$T_TMP/out-conf/sessions.json
# Names are shown only when the config says "on" (or yes, 1, true, in any case). Everything else is off.
for v in '' off OFF Off none disabled 'on please' 2; do
  build "$T_TMP/out-conf" NOKEYS=1 LG_STATE="$T_TMP/state-conf" SESSIONS_NAMES="$v"
  eq "SESSIONS_NAMES='$v': names are off" "$J" '[d.names, s(4242).project, s(4242).branch_class].join()' "false,,"
done
for v in on ON Yes 1 true; do
  build "$T_TMP/out-conf" NOKEYS=1 LG_STATE="$T_TMP/state-conf" SESSIONS_NAMES="$v"
  eq "SESSIONS_NAMES=$v: names are on" "$J" '[d.names, s(4242).project].join()' "true,fixture-project"
done
"$LG_NODE" "$FEATURE/sanitize.mjs" --filter /dev/null --accounts portal:501 --out "$T_TMP/names.json" >/dev/null
eq "the sanitiser on its own shows no name without --names on" "$T_TMP/names.json" 'd.names' false
build "$T_TMP/out-conf" NOKEYS=1 LG_STATE="$T_TMP/state-conf" SESSIONS_NAMES=off
eq "SESSIONS_NAMES=off: no project and no branch, the hash stays" "$J" \
  '[d.names, s(4242).project, s(4242).branch_class, /^[a-f0-9]{6}$/.test(s(4242).project_hash), s(4242).model].join()' \
  "false,,,true,claude-fable-5-2"
check_fails "  and the name is nowhere in the output" grep -rq "fixture-project" "$T_TMP/out-conf"
eq "SESSIONS_USERS unset: this account alone" "$J" 'd.groups.map((x) => x.account + ":" + x.own).join()' "portal:true"
# shellcheck disable=SC2016  # the $(id) is meant to arrive as text
build "$T_TMP/out-conf" NOKEYS=1 LG_STATE="$T_TMP/state-conf" SESSIONS_INTERVAL=40 \
  SESSIONS_USERS='worker,nobody-here portal ../etc $(id) worker'
eq "SESSIONS_USERS: config order, commas or blanks; unknown, malformed and repeated names are left out" "$J" \
  'd.groups.map((x) => x.account + ":" + x.own + ":" + x.sessions.length).join()' "worker:false:1,portal:true:4"
eq "SESSIONS_INTERVAL reaches the document" "$J" 'd.interval' 40
check "an unknown account is named in the build log" grep -q "nobody-here" "$T_TMP/build.log"
build "$T_TMP/out-conf" NOKEYS=1 LG_STATE="$T_TMP/state-conf" SESSIONS_INTERVAL=3
eq "SESSIONS_INTERVAL is never under 10" "$J" 'd.interval' 10
cp "$LG_CONF" "$T_TMP/own.conf"
printf "SESSIONS_USERS='admin'\nSESSIONS_NAMES='on'\n" >>"$T_TMP/own.conf"
(
  LG_CONF=$T_TMP/own.conf
  t_load_config
  build "$T_TMP/out-conf" LG_STATE="$T_TMP/state-conf"
)
eq "the keys reach the build from lookingglass.conf, through the core" "$J" \
  '[d.groups.map((x) => x.account).join("+"), d.names].join()' "admin,true"
# One session: the unit the landing card prints agrees with the count.
printf '%s\n' "4242 1 501 Fri Dec 18 12:00:24 2026 06:59:36 7.5 502880 ttys001 claude" >"$T_TMP/ps-one.txt"
build "$T_TMP/out-conf" NOKEYS=1 LG_STATE="$T_TMP/state-one" LG_TEST_PS="$T_TMP/ps-one.txt"
is "one session is '1 session' to the core, not '1 sessions'" "$(tr '\n' ' ' <"$T_TMP/meta")" \
  "count=1 count_unit=session "

# ---- the Linux dialect ----
J=$T_TMP/out-linux/sessions.json
check "a build from Linux ps output exits 0" build "$T_TMP/out-linux" NOKEYS=1 LG_STATE="$T_TMP/state-linux" \
  LG_TEST_PS="$FIX/ps-linux.txt" LG_TEST_IDS="portal:1001 admin:1002" \
  SESSIONS_USERS="portal admin" LG_SESSIONS_CLAUDE_DIR="$T_TMP/absent"
eq "Linux: sessions, with headless from the '?' tty" "$J" \
  'd.groups.map((x) => x.sessions.map((y) => y.pid + ":" + y.headless).join("+")).join()' \
  "2000:false+2100:true,2200:false"
eq "Linux: a name cut at 15 characters and a name with a space are 'other'" "$J" \
  '[flat(s(2000).tree).join("+"), flat(s(2200).tree).join("+")].join()' "claude+bash+python+other,claude+other"

# ---- the caps ----
J=$T_TMP/out-caps/sessions.json
awk 'BEGIN {
  t = "Fri Dec 18 12:00:00 2026 07:00:00 0.5 1000"
  for (i = 1; i <= 40; i++) printf "%d 1 501 %s ?? claude\n", 1000 + i, t
  printf "3000 1 502 %s ttys001 claude\n", t
  for (i = 1; i <= 300; i++) printf "%d 3000 502 %s ttys001 /bin/sleep\n", 30000 + i, t
  printf "4000 1 503 %s ttys002 claude\n", t
  for (i = 1; i <= 12; i++) printf "%d %d 503 %s ttys002 /bin/sh\n", 4000 + i, 4000 + i - 1, t
}' >"$T_TMP/ps-caps.txt"
check "a build over every cap exits 0" build "$T_TMP/out-caps" NOKEYS=1 LG_STATE="$T_TMP/state-caps" \
  LG_TEST_PS="$T_TMP/ps-caps.txt" SESSIONS_USERS="admin worker portal" \
  LG_SESSIONS_CLAUDE_DIR="$T_TMP/absent"
eq "32 sessions at most, and the document says it was cut" "$J" \
  '[d.counts.sessions, d.truncated, g("portal").sessions.length].join()' "32,true,30"
eq "128 processes a session at most; the totals still count them all" "$J" \
  '[flat(s(3000).tree).length, s(3000).truncated, s(3000).totals.procs].join()' "128,true,301"
eq "8 levels at most" "$J" '[depth(s(4000).tree), s(4000).truncated, s(4000).totals.procs].join()' "8,true,13"

# ---- the policy on its own: a candidate document made to hurt ----
J=$T_TMP/filtered.json
# shellcheck disable=SC2016  # JavaScript, not shell
"$LG_NODE" -e '
  const [file, mark] = process.argv.slice(1);
  const bad = "claude --append-system-prompt " + mark + " /home/portal/" + mark + " <script>alert(1)</script>";
  const node = (exe, children) => ({ exe, elapsed_s: 5, cpu_pct: 1, rss_kb: 10, pid: 77, args: bad, children });
  const session = (over) => ({
    id: "a1b2c3d4", source: "registry", headless: false, kind: "interactive", activity: "working",
    activity_since: "2026-12-18T18:00:00Z", started: "2026-12-18T12:00:00Z", pid: 4242, version: "2.0.0",
    project: "fixture-project", project_hash: "abcdef", branch_class: "default", model: "claude-fable-5-2",
    permission_mode: "plan", last_activity: "2026-12-18T18:59:00Z", current_tool: { name: "Bash", since: null },
    counts: { turns: 1, tool_calls: 2, subagents_total: 3, subagents_running: 0 },
    totals: { procs: 2, rss_kb: 20, cpu_pct: 2 }, tree: node("claude", [node("zsh", [])]), ...over,
  });
  const text = JSON.stringify({
    schema: 99, generated_at: bad, host: bad, counts: { sessions: 9999, working: bad },
    sources: { ps: bad, registry: "rejected", transcripts: bad },
    groups: [
      { account: "portal", own: true, name: bad, sessions: [
        session({}),
        session({ id: "b1b2c3d4", name: bad, title: bad, cwd: bad, args: bad, env: { TOKEN: mark },
          kind: bad, activity: bad, activity_since: bad, version: bad, project: "../" + mark, branch_class: mark,
          model: bad, permission_mode: bad, last_activity: bad, pid: "4242; rm -rf", project_hash: bad,
          current_tool: { name: bad, since: bad, input: bad }, counts: { turns: bad },
          totals: { procs: -5, rss_kb: 1e99, cpu_pct: "NaN" },
          tree: node(bad, [node("/usr/bin/" + mark, []), node("x".repeat(5000), []), "not a node", null]) }),
        session({ id: "../../etc/passwd" }),
        session({ id: "c1b2c3d4", started: bad }),
        session({ id: "d1b2c3d4", tree: bad }),
        session({ id: "a1b2c3d4" }),
        session({ id: "e1b2c3d4", project: "a".repeat(41), model: "gpt-" + mark, version: "1.2" }),
        bad, null, 7,
      ] },
      { account: "admin", own: false, sessions: [session({ id: "f1b2c3d4" })] },
      { account: mark, own: true, sessions: [session({ id: "01b2c3d4" })] },
    ],
    ended: [
      { id: "0f9e8d7c", account: "portal", headless: true, kind: "other", started: "2026-12-18T18:00:00Z",
        last_seen: "2026-12-18T18:03:00Z", first_missing: "2026-12-18T18:03:15Z", name: bad, exit: bad },
      { id: "1f9e8d7c", account: mark, first_missing: "2026-12-18T18:03:15Z" },
      { id: "2f9e8d7c", account: "portal", first_missing: bad },
      { id: "3f9e8d7c", account: "portal", first_missing: "2026-12-17T18:03:15Z" },
      { id: bad, account: "portal", first_missing: "2026-12-18T18:03:15Z" },
      { id: "a1b2c3d4", account: "portal", first_missing: "2026-12-18T18:03:15Z" },
    ],
    extra: bad, huge: mark.repeat(250000),
  }).replace("{", `{"__proto__":{"polluted":"${mark}"},"constructor":{"prototype":{"polluted":"${mark}"}},`);
  require("fs").writeFileSync(file, text);
' "$T_TMP/candidate.json" "$MARK"
# filter on|off: run the policy alone over the candidate, with names on or off.
filter() {
  "$LG_NODE" "$FEATURE/sanitize.mjs" --filter "$T_TMP/candidate.json" --accounts portal:501,admin:502 --now "$NOW" \
    --out "$J" --names "$1" >/dev/null
}
check "the policy takes a hostile 5 MB document and exits 0" filter on
check "its output is valid JSON" valid_json "$J"
check_fails "none of the hostile text is in it" grep -Eq "$MARK|script|append-system-prompt|passwd|rm -rf|gpt-" "$J"
eq "the document's own fields are rebuilt, not copied" "$J" \
  '[d.schema, d.generated_at, d.interval, Object.keys(d).length, Object.keys(d.sources).join("+"), d.sources.ps,
    d.sources.registry, ({}).polluted].join()' "1,$NOW,15,9,ps+registry,failed,rejected,"
eq "sessions with a bad id, no start or no tree are dropped; a repeated id is listed once" "$J" \
  'g("portal").sessions.map((x) => x.id).join()' "a1b2c3d4,b1b2c3d4,e1b2c3d4"
eq "the counts are counted, not copied" "$J" 'JSON.stringify(d.counts)' \
  '{"sessions":4,"working":2,"waiting":0,"idle":0,"unknown":2}'
eq "a good session passes whole" "$J" \
  'Object.values(g("portal").sessions[0]).map((v) => (v && typeof v === "object" ? "*" : v)).join()' \
  "a1b2c3d4,registry,false,interactive,working,2026-12-18T18:00:00Z,2026-12-18T12:00:00Z,4242,2.0.0,\
fixture-project,abcdef,default,claude-fable-5-2,plan,2026-12-18T18:59:00Z,*,*,*,false,*"
eq "a hostile session keeps its id and start, and every other field falls back" "$J" \
  'Object.values(g("portal").sessions[1]).slice(0, 17).map((v) => (v === null ? "-" : v)).join()' \
  "b1b2c3d4,registry,false,other,unknown,-,2026-12-18T12:00:00Z,-,-,-,-,-,-,-,-,-,-"
eq "  its totals are clamped" "$J" 'JSON.stringify(g("portal").sessions[1].totals)' \
  '{"procs":1,"rss_kb":0,"cpu_pct":0}'
eq "  its tree keeps the shape and loses the names" "$J" 'flat(g("portal").sessions[1].tree).join()' "other,other,other"
eq "  a node has no pid and no arguments" "$J" 'Object.keys(g("portal").sessions[0].tree.children[0]).join()' \
  "exe,elapsed_s,cpu_pct,rss_kb,children"
eq "a name too long, a model and a version off the pattern are dropped" "$J" \
  '[g("portal").sessions[2].project, g("portal").sessions[2].model, g("portal").sessions[2].version].join()' ",,"
eq "another account's session is cut down to its processes, whatever the candidate says" "$J" \
  '["source", "activity", "kind", "version", "project", "project_hash", "branch_class", "model", "permission_mode",
    "last_activity", "current_tool", "counts"].map((k) => g("admin").sessions[0][k]).join()' "ps,unknown,,,,,,,,,,"
eq "a group for an account that is not configured is dropped" "$J" 'd.groups.map((x) => x.account).join()' \
  "portal,admin"
eq "ended: only whole entries of configured accounts, inside 24 h, and not one that is live" "$J" \
  'd.ended.map((x) => x.id + ":" + Object.keys(x).length).join()' "0f9e8d7c:7"
check "names off in the policy: the project is dropped" filter off
eq "  dropped" "$J" '[d.names, g("portal").sessions[0].project, g("portal").sessions[0].branch_class].join()' "false,,"
# A project name is checked for its shape: what could be a token, a hash, a host or a login is not shown.
# shellcheck disable=SC2016  # JavaScript, not shell
"$LG_NODE" -e '
  const names = ["garden-notes", "site.v2", "ghp_0123456789abcdefghijABCDEFGHIJ", "0123456789abcdefghijABCDEFGHIJ",
    "host-1.tailnet-name.ts.net", "portal", "Admin", "deadbeef01-build", "a-name-of-thirty-three-characters", "x y",
    "first.last"];
  const tree = { exe: "claude", elapsed_s: 5, cpu_pct: 1, rss_kb: 10, children: [] };
  const sessions = names.map((project, i) => ({ id: (0xa0000000 + i).toString(16), source: "registry", project,
    started: "2026-12-18T12:00:00Z", totals: { procs: 1, rss_kb: 10, cpu_pct: 1 }, tree }));
  const doc = { groups: [{ account: "portal", own: true, sessions }] };
  require("fs").writeFileSync(process.argv[1], JSON.stringify(doc));
' "$T_TMP/candidate.json"
filter on
eq "project names: a token, a hash, a host name, an account's name, a long name and a name with a space are dropped" \
  "$J" 'g("portal").sessions.map((x) => x.project || "-").join()' "garden-notes,site.v2,-,-,-,-,-,-,-,-,first.last"
"$LG_NODE" -e 'require("fs").writeFileSync(process.argv[1], JSON.stringify({ ended: Array.from({ length: 80 },
  (_, i) => ({ id: (0x10000000 + i).toString(16), account: "portal",
    first_missing: new Date(Date.parse("2026-12-18T10:00:00Z") + i * 60000).toISOString() })) }))' \
  "$T_TMP/candidate.json"
filter on
eq "ended: the newest 50, newest first" "$J" '[d.ended.length, d.ended[0].id, d.ended[49].id].join()' \
  "50,1000004f,1000001e"
printf 'not json %s' "$MARK" >"$T_TMP/candidate.json"
check "a candidate that is not JSON gives an empty, valid document" filter on
eq "  empty" "$J" '[d.sources.ps, d.counts.sessions, d.groups.length, d.ended.length].join()' "failed,0,2,0"
check_fails "the sanitiser fails loudly when it cannot write" \
  "$LG_NODE" "$FEATURE/sanitize.mjs" --filter "$T_TMP/candidate.json" --accounts portal:501 --out "$T_TMP/no/such/dir/x"

# A 400 KB row and a broken first line were in the first transcript. A row too long to keep is skipped, in one
# build or across two, and the rows after it still count.
rm -rf "$T_TMP/c4"
mkdir -p "$T_TMP/c4/sessions" "$T_TMP/c4/projects/-home-portal-work-fixture-project"
chmod 700 "$T_TMP/c4/sessions"
cp "$GOOD" "$T_TMP/c4/sessions/4242.json"
BIG=$T_TMP/c4/projects/-home-portal-work-fixture-project/$UUID.jsonl
turn='{"type":"user","isSidechain":false,"message":{"content":"x"}}'
{
  printf '%s\n' "$turn"
  printf '{"type":"user","message":{"content":"'
  head -c 5000000 /dev/zero | tr '\0' 'x'
} >"$BIG"
J=$T_TMP/out-big/sessions.json
build "$T_TMP/out-big" LG_SESSIONS_CLAUDE_DIR="$T_TMP/c4" LG_STATE="$T_TMP/state-big"
eq "a 5 MB row that has not ended yet: the rows before it are counted" "$J" 's(4242).counts.turns' 1
printf '"}}\n%s\n' "$turn" >>"$BIG"
build "$T_TMP/out-big" LG_SESSIONS_CLAUDE_DIR="$T_TMP/c4" LG_STATE="$T_TMP/state-big"
eq "  once it ends it is skipped, and the row after it is counted" "$J" 's(4242).counts.turns' 2
printf '%s\n' "$turn" >"$BIG"
build "$T_TMP/out-big" LG_SESSIONS_CLAUDE_DIR="$T_TMP/c4" LG_STATE="$T_TMP/state-big"
eq "a transcript that got shorter is read again from the start" "$J" 's(4242).counts.turns' 1
printf '{"schema":1,"entries":{"%s":{"dev":"x","turns":"%s","model":"%s","pending":[{"id":"a","name":"%s"}]}}}' \
  "$(q "$J" 's(4242).id')" "$MARK" "$MARK" "$MARK" >"$T_TMP/state-big/sessions/cache.json"
build "$T_TMP/out-big" LG_SESSIONS_CLAUDE_DIR="$T_TMP/c4" LG_STATE="$T_TMP/state-big"
eq "a damaged cache is thrown away, not trusted" "$J" '[s(4242).counts.turns, s(4242).model].join()' "1,"
check "  and nothing of it is in the output" clean "$T_TMP/out-big"
# The cache holds a hash of a pending tool call's id, and an entry from before that (the id itself) is dropped.
check_fails "no tool call id is in the cache as text" grep -Eq 'toolu_|"id": "[^"]*[^a-f0-9"]' \
  "$LG_STATE/sessions/cache.json" "$T_TMP/state-big/sessions/cache.json"
: >"$T_TMP/state-big/sessions/salt"
check "an empty salt (a write that was cut short) is made again, and the build goes on" build "$T_TMP/out-big" \
  LG_SESSIONS_CLAUDE_DIR="$T_TMP/c4" LG_STATE="$T_TMP/state-big"
check "  a whole salt is in place, and nothing is left beside it" sh -c \
  'grep -Eq "^[a-f0-9]{32}\$" "$1/salt" && ! ls "$1" | grep -q "^salt\.tmp"' sh "$T_TMP/state-big/sessions"
printf 'x' >"$T_TMP/state-big/sessions/salt"
check_fails "a damaged salt fails the build, so the last good page stays" build "$T_TMP/out-big" \
  LG_SESSIONS_CLAUDE_DIR="$T_TMP/c4" LG_STATE="$T_TMP/state-big"
check_fails "  and no page is written" test -e "$T_TMP/out-big/index.html"
check "  and the build log names the file and the remedy" grep -q "salt file is damaged; delete sessions/salt" \
  "$T_TMP/build.log"

# ---- a real process named claude, seen through the real ps ----
# A program copied to the name `claude` is a session root to the collector. Its own command line, its child's
# command line and its directory all hold the marker. Whatever this box's ps prints, none may get out.
# The copy is the pinned Node on macOS, which kills a copy of one of its own binaries, and /bin/sh elsewhere:
# on Linux `comm` is the main thread's name, and Node names that thread itself.
mkdir -p "$T_TMP/bin" "$T_TMP/$MARK-dir"
FAKE_KIND=''
if [ "$(uname -s)" != Darwin ] && cp /bin/sh "$T_TMP/bin/claude" 2>/dev/null &&
  "$T_TMP/bin/claude" -c : 2>/dev/null; then
  FAKE_KIND="sh"
elif cp "$LG_NODE" "$T_TMP/bin/claude" 2>/dev/null && "$T_TMP/bin/claude" -e 0 2>/dev/null; then
  FAKE_KIND="node"
fi
if [ -n "$FAKE_KIND" ]; then
  # Started by a subshell that exits at once, so the process has no ancestor but init: run from inside a real
  # Claude session, it would otherwise be one more child of that session and not a session of its own.
  if [ "$FAKE_KIND" = sh ]; then
    # shellcheck disable=SC2016
    (cd "$T_TMP/$MARK-dir" && "$T_TMP/bin/claude" -c '
      echo "$$" >"$2"
      sh -c "sleep 30; : $1"
      :
    ' claude "$MARK" "$T_TMP/fake.pid" >/dev/null 2>&1 &)
  else
    (cd "$T_TMP/$MARK-dir" && "$T_TMP/bin/claude" -e '
      require("fs").writeFileSync(process.argv[2], String(process.pid));
      require("child_process").spawnSync("sh", ["-c", "sleep 30; : " + process.argv[1]], { stdio: "ignore" });
    ' "$MARK" "$T_TMP/fake.pid" >/dev/null 2>&1 &)
  fi
  sleep 2
  FAKE_PID=$(cat "$T_TMP/fake.pid" 2>/dev/null) || FAKE_PID=0
  t_kill_later "$FAKE_PID"
  J=$T_TMP/out-real/sessions.json
  rm -rf "$T_TMP/out-real"
  env -u SESSIONS_USERS -u SESSIONS_NAMES -u SESSIONS_INTERVAL LG_FEATURE_NAME=sessions \
    LG_SESSIONS_CLAUDE_DIR="$T_TMP/absent" LG_STATE="$T_TMP/state-real" \
    "$FEATURE/build.sh" "$T_TMP/out-real" >"$T_TMP/build.log" 2>&1
  is "a build through the real ps exits 0" "$?" 0
  eq "the real ps is read" "$J" 'd.sources.ps' ok
  eq "the process named claude is a session of this account, with its child under it" "$J" \
    "[s($FAKE_PID).source, s($FAKE_PID).tree.exe, s($FAKE_PID).tree.children.length > 0, d.groups[0].own].join()" \
    "ps,claude,true,true"
  check_fails "its child's command line and directory are nowhere in the output" grep -rq "$MARK" "$T_TMP/out-real"
  check_fails "  nor in the state" grep -rq "$MARK" "$T_TMP/state-real"
  lg_kill_tree TERM "$FAKE_PID"
else
  t_skip "a real process named claude (no copy of a program runs under that name here)"
fi

# ---- the pages ----
for f in index.html session.html; do
  check_fails "$f has no inline script, style or handler" \
    grep -Eqi '<script[^>]*>[^<]|<style|[[:space:]]style=|[[:space:]]on[a-z]+=' "$T_TMP/out1/$f"
  check_fails "$f names no other host" grep -Eqi '(src|href)="(https?:)?//' "$T_TMP/out1/$f"
  check_fails "$f has no button or form" grep -Eqi '<(button|form|input|select|textarea)' "$T_TMP/out1/$f"
  check "$f loads the shared stylesheet and the feature's own files" sh -c \
    'grep -q "href=\"/assets/lg.css\"" "$1" && grep -q "href=\"/sessions/sessions.css\"" "$1" &&
      grep -q "src=\"/sessions/sessions.js\"" "$1"' sh "$T_TMP/out1/$f"
  check "$f carries the bar with Sessions marked current" \
    grep -q '<a href="/sessions" aria-current="page">Sessions</a>' "$T_TMP/out1/$f"
  check "$f links to the data for a reader without JavaScript" grep -q 'href="/sessions/sessions.json"' "$T_TMP/out1/$f"
done
check "sessions.js parses" "$LG_NODE" --check "$FEATURE/page/sessions.js"
MARKUP='innerHTML *=[^=]|outerHTML|insertAdjacentHTML|document\.write|eval\(|new Function|setAttribute\("(on|style)'
check_fails "sessions.js never writes markup or evaluates text" grep -Eq "$MARKUP" "$FEATURE/page/sessions.js"
check_fails "sessions.js fetches one same-origin document and nothing else" \
  sh -c 'grep -E "fetch\(|XMLHttpRequest|WebSocket|sendBeacon|https?://" "$1" | grep -qv "fetch(JSON_URL"' sh \
  "$FEATURE/page/sessions.js"
check "sessions.js opens one event stream, the portal's" sh -c \
  '[ "$(grep -c "new EventSource(" "$1")" -eq 1 ] && grep -q "new EventSource(\"/api/v1/events\")" "$1"' sh \
  "$FEATURE/page/sessions.js"
check_fails "sessions.css names no other host and imports nothing" grep -Eq 'url\(|@import|https?:' \
  "$FEATURE/page/sessions.css"

t_summary
