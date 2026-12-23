// Turns one `ps` listing, this account's session registry and its transcripts into sessions.json.
// The only writer of the feature's output. No dependencies.
//
// Two layers. `collect` assembles a candidate document from the inputs. `emit` then rebuilds it field by field
// under the policy in design/visibility.md ("The data"): counts, timestamps, enumerations, allow-listed names,
// a pattern-checked project folder name and redacted identifiers. Whatever is not named there is dropped, so a
// bug in `collect`, or a hostile registry file, still cannot put a command line, a path, a prompt or a session
// name into the output.
//
// usage: node sanitize.mjs --ps FILE --ps-rc N --accounts NAME:UID,… --self-uid N --claude-dir DIR --state DIR
//                          --out FILE [--interval SECONDS] [--names on] [--now ISO]
//        node sanitize.mjs --filter FILE --accounts NAME:UID,… --out FILE [--names on] [--now ISO]
//   --names on     show project folder names; anything else, or nothing, leaves them out
//   --ps FILE      what collect-ps.sh wrote; --ps-rc its exit status (124 = timed out)
//   --state DIR    private state: the salt, history.json (for the ended list), cache.json (transcript counts) and
//                  summary.json (counts and two times, which the status build reads)
//   --filter FILE  run only the policy over a candidate document; this is how the tests attack it
// Prints "count=<sessions>" on stdout. Exits non-zero only when FILE could not be written or the state is broken.

import crypto from "node:crypto";
import fs from "node:fs";
import { BRANCH_CLASSES, MODES, RE_MODEL_OUT, TOOLS, readFacts } from "./facts.mjs";
import { get, int, iso, isObject, isoFromSeconds, num1, oneOf, own, privateDir, readSmallJson, str } from "./lib.mjs";
import { openChecked, readFrom, writeJson } from "./lib.mjs";

const SCHEMA = 1;
const CAP_SESSIONS = 32;
const CAP_PROCS = 128;
const CAP_DEPTH = 8;
const CAP_ENDED = 50;
const CAP_ACCOUNTS = 8;
const ENDED_KEEP_S = 24 * 3600;
const PS_CAP = 4 * 1024 * 1024;
const REGISTRY_CAP = 16 * 1024;
const STATE_CAP = 1024 * 1024;
const START_SLACK_S = 2; // Linux derives a start time from the boot time, and it can move by a second
const ELAPSED_MAX = 20 * 366 * 86400;
const RSS_MAX = 1e10;
const CPU_MAX = 100000;

const RE_ID = /^[a-f0-9]{8}$/;
const RE_HASH6 = /^[a-f0-9]{6}$/;
const RE_ACCOUNT = /^[A-Za-z_][A-Za-z0-9._-]{0,31}$/;
const RE_VERSION = /^\d{1,4}\.\d{1,4}\.\d{1,5}$/;
const RE_PROJECT = /^[A-Za-z0-9][A-Za-z0-9._-]{0,31}$/;
const RE_SALT = /^[a-f0-9]{32,64}$/;
const SOURCES = ["ok", "missing", "rejected", "failed"];
const KINDS = ["interactive", "background", "other"];
const ACTIVITIES = ["working", "waiting", "idle", "unknown"];
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

// Executable names that may be shown. Anything else is "other".
const EXES = new Set(
  (
    "claude sh bash zsh dash fish ksh tmux screen script login sshd ssh scp rsync sudo env xargs timeout nohup " +
    "node npm npx pnpm yarn bun deno tsc tsx esbuild vite vitest jest eslint prettier playwright " +
    "python pip pipx uv uvx pytest ruff mypy ruby gem bundle perl php java javac gradle mvn kotlin " +
    "go gofmt cargo rustc rustup cc gcc clang ld make cmake ninja swift swiftc xcodebuild " +
    "git gh hub jj docker podman kubectl helm tofu terraform ansible caddy nginx " +
    "awk sed grep rg fd find sort uniq head tail cat tee tr cut wc ls cp mv rm mkdir stat du df diff patch " +
    "curl wget tar gzip gunzip zip unzip jq yq sqlite3 psql mysql redis-cli less more vi vim nvim nano " +
    "ps top htop kill sleep date caffeinate osascript open launchctl systemctl journalctl tailscale " +
    "shellcheck shfmt rumdl ec actionlint zizmor chrome chromium firefox ffmpeg pandoc other"
  ).split(" "),
);

function warn(msg) {
  process.stderr.write(`sessions: ${msg}\n`);
}

function parseArgs(argv) {
  const a = new Map();
  for (let i = 0; i + 1 < argv.length; i += 2) {
    if (argv[i].startsWith("--")) a.set(argv[i].slice(2), argv[i + 1]);
  }
  return a;
}

// ---- the policy -------------------------------------------------------------------------------------------------

// The name shown for an executable: its basename, without a login shell's "-" or an interpreter's version
// ("python3.12" is "python"), when that is on the list. The path it came with stops here.
export function exeName(comm) {
  if (typeof comm !== "string") return "other";
  let base = comm.trim();
  base = base.slice(base.lastIndexOf("/") + 1).replace(/^-/, "");
  if (base === "Google Chrome" || base.startsWith("Google Chrome Helper")) base = "chrome";
  const m = /^(python|node|ruby|perl|php|pip)[0-9.]+$/.exec(base);
  if (m) base = m[1];
  return EXES.has(base) ? base : "other";
}

// A project folder's name as it may be shown, or null. This is a check of shape, not a list of names: it keeps
// out what a folder name should never be mistaken for (a token, a hash, a host name, a home directory), and it
// cannot tell a private project name from a public one. SESSIONS_NAMES is the switch for that.
export function projectShown(v, accounts) {
  const name = str(v, RE_PROJECT);
  if (!name) return null;
  if (name.split(".").length > 2) return null; // two dots or more: a host name
  if (accounts.some((a) => a.toLowerCase() === name.toLowerCase())) return null; // a home directory: a login
  for (const part of name.split(/[._-]/)) {
    if (part.length > 16) return null; // no word is this long; a token is
    if (part.length >= 8 && /^[0-9a-f]+$/i.test(part) && /\d/.test(part)) return null; // a hash
  }
  return name;
}

function emitTree(node, depth, budget) {
  if (!isObject(node)) return null;
  budget.left -= 1;
  const out = {
    exe: exeName(get(node, "exe")),
    elapsed_s: int(get(node, "elapsed_s"), 0, ELAPSED_MAX),
    cpu_pct: num1(get(node, "cpu_pct"), 0, CPU_MAX),
    rss_kb: int(get(node, "rss_kb"), 0, RSS_MAX),
    children: [],
  };
  const children = get(node, "children");
  if (!Array.isArray(children)) return out;
  for (const child of children) {
    if (depth >= CAP_DEPTH || budget.left <= 0) {
      budget.cut = true;
      break;
    }
    const c = emitTree(child, depth + 1, budget);
    if (c) out.children.push(c);
  }
  return out;
}

function emitTool(t) {
  if (!isObject(t)) return null;
  const name = oneOf(get(t, "name"), TOOLS);
  return name ? { name, since: iso(get(t, "since")) } : null;
}

function emitCounts(c) {
  if (!isObject(c)) return null;
  const out = {};
  for (const k of ["turns", "tool_calls", "subagents_total", "subagents_running"]) {
    out[k] = int(get(c, k), 0, 1e9);
    if (out[k] === null) return null;
  }
  return out;
}

// One session, or null when it lacks what every session must have. A session of another account keeps its
// processes and nothing else, whatever the candidate claims.
function emitSession(s, isOwn, ctx) {
  if (!isObject(s)) return null;
  const id = str(get(s, "id"), RE_ID);
  const started = iso(get(s, "started"));
  const budget = { left: CAP_PROCS, cut: false };
  const tree = emitTree(get(s, "tree"), 1, budget);
  if (!id || !started || !tree) return null;
  const totals = get(s, "totals");
  const registry = isOwn && get(s, "source") === "registry";
  const activity = registry ? (oneOf(get(s, "activity"), ACTIVITIES) ?? "unknown") : "unknown";
  const project = registry && ctx.names ? projectShown(get(s, "project"), ctx.accounts) : null;
  return {
    id,
    source: registry ? "registry" : "ps",
    headless: get(s, "headless") === true,
    kind: registry ? (oneOf(get(s, "kind"), KINDS) ?? "other") : null,
    activity,
    activity_since: registry && activity !== "unknown" ? iso(get(s, "activity_since")) : null,
    started,
    pid: int(get(s, "pid"), 1, 99999999),
    version: registry ? str(get(s, "version"), RE_VERSION) : null,
    project,
    project_hash: registry ? str(get(s, "project_hash"), RE_HASH6) : null,
    branch_class: project ? oneOf(get(s, "branch_class"), BRANCH_CLASSES) : null,
    model: registry ? str(get(s, "model"), RE_MODEL_OUT) : null,
    permission_mode: registry ? oneOf(get(s, "permission_mode"), MODES) : null,
    last_activity: registry ? iso(get(s, "last_activity")) : null,
    current_tool: registry && activity === "working" ? emitTool(get(s, "current_tool")) : null,
    counts: registry ? emitCounts(get(s, "counts")) : null,
    totals: {
      procs: int(get(totals, "procs"), 1, 1e6) ?? 1,
      rss_kb: int(get(totals, "rss_kb"), 0, RSS_MAX) ?? 0,
      cpu_pct: num1(get(totals, "cpu_pct"), 0, CPU_MAX) ?? 0,
    },
    truncated: get(s, "truncated") === true || budget.cut,
    tree,
  };
}

// The ended list, newest first. An entry dated after "now" is one the clock has stepped back from: it is hidden
// from the page, and kept (KEEP_AHEAD, for the history file) so that it returns when the clock is right again.
function emitEnded(list, ctx, keepAhead) {
  const out = [];
  const seen = new Set();
  if (!Array.isArray(list)) return out;
  for (const e of list) {
    const id = str(get(e, "id"), RE_ID);
    const account = get(e, "account");
    const firstMissing = iso(get(e, "first_missing"));
    if (!id || seen.has(id) || !ctx.accounts.includes(account) || !firstMissing) continue;
    const age = ctx.nowS - Date.parse(firstMissing) / 1000;
    if (age > ENDED_KEEP_S || age < (keepAhead ? -ENDED_KEEP_S : -300)) continue;
    seen.add(id);
    out.push({
      id,
      account,
      headless: get(e, "headless") === true,
      kind: oneOf(get(e, "kind"), KINDS),
      started: iso(get(e, "started")),
      last_seen: iso(get(e, "last_seen")),
      first_missing: firstMissing,
    });
  }
  out.sort((a, b) => (a.first_missing < b.first_missing ? 1 : a.first_missing > b.first_missing ? -1 : 0));
  return out.slice(0, CAP_ENDED);
}

// The whole document. ctx: { accounts: [name…] in config order, uids, now: ISO, nowS, interval, names }.
export function emit(c, ctx) {
  const doc = isObject(c) ? c : {};
  const candidates = Array.isArray(get(doc, "groups")) ? get(doc, "groups").filter(isObject) : [];
  const groups = [];
  const seen = new Set();
  const counts = { sessions: 0, working: 0, waiting: 0, idle: 0, unknown: 0 };
  let truncated = get(doc, "truncated") === true;
  for (const account of ctx.accounts) {
    const g = candidates.find((x) => get(x, "account") === account);
    const isOwn = get(g, "own") === true;
    const sessions = [];
    for (const s of Array.isArray(get(g, "sessions")) ? get(g, "sessions") : []) {
      const e = emitSession(s, isOwn, ctx);
      if (!e || seen.has(e.id)) continue;
      if (counts.sessions >= CAP_SESSIONS) {
        truncated = true;
        break;
      }
      seen.add(e.id);
      counts.sessions += 1;
      counts[e.activity] += 1;
      sessions.push(e);
    }
    groups.push({ account, own: isOwn, sessions });
  }
  const sources = get(doc, "sources");
  return {
    schema: SCHEMA,
    generated_at: ctx.now,
    interval: ctx.interval,
    names: ctx.names,
    sources: {
      ps: oneOf(get(sources, "ps"), SOURCES) ?? "failed",
      registry: oneOf(get(sources, "registry"), SOURCES) ?? "missing",
    },
    counts,
    truncated,
    groups,
    ended: emitEnded(get(doc, "ended"), ctx, false).filter((e) => !seen.has(e.id)),
  };
}

// ---- the process table ------------------------------------------------------------------------------------------

// "Fri Dec 18 12:00:00 2026", as `ps -o lstart` prints it under TZ=UTC and as the registry records it: seconds
// since the epoch, or null.
export function parseStart(v) {
  if (typeof v !== "string" || v.length > 40) return null;
  const m = /^[A-Z][a-z]{2}\s+([A-Z][a-z]{2})\s+(\d{1,2})\s+(\d{2}):(\d{2}):(\d{2})\s+(\d{4})$/.exec(v.trim());
  if (!m) return null;
  const month = MONTHS.indexOf(m[1]);
  if (month < 0) return null;
  const ms = Date.UTC(Number(m[6]), month, Number(m[2]), Number(m[3]), Number(m[4]), Number(m[5]));
  return Number.isFinite(ms) ? ms / 1000 : null;
}

// etime is [[dd-]hh:]mm:ss.
function parseElapsed(v) {
  const m = /^(?:(?:(\d+)-)?(\d+):)?(\d+):(\d+)$/.exec(v);
  if (!m) return 0;
  return Number(m[1] ?? 0) * 86400 + Number(m[2] ?? 0) * 3600 + Number(m[3]) * 60 + Number(m[4]);
}

const RE_PS = new RegExp(
  "^\\s*(\\d{1,8})\\s+(\\d{1,8})\\s+(\\d{1,10})\\s+" + // pid, ppid, uid
    "(\\w{3}\\s+\\w{3}\\s+\\d{1,2}\\s+\\d\\d:\\d\\d:\\d\\d\\s+\\d{4})\\s+" + // lstart
    "([\\d:-]{1,16})\\s+(\\d{1,5}(?:\\.\\d+)?)\\s+(\\d{1,12})\\s+(\\S{1,32})\\s+(.+)$", // etime, pcpu, rss, tty, comm
);

// pid -> { pid, ppid, uid, start, elapsed, cpu, rss, headless, comm }. Lines that do not parse are left out.
export function parsePs(text) {
  const procs = new Map();
  for (const line of text.split("\n")) {
    if (line.length > 4096) continue;
    const m = RE_PS.exec(line);
    if (!m) continue;
    const pid = Number(m[1]);
    const start = parseStart(m[4]);
    if (start === null || procs.has(pid)) continue;
    const comm = m[9].trim();
    procs.set(pid, {
      pid,
      ppid: Number(m[2]),
      uid: Number(m[3]),
      start,
      elapsed: parseElapsed(m[5]),
      cpu: Number(m[6]),
      rss: Number(m[7]),
      headless: m[8] === "?" || m[8] === "??" || m[8] === "-",
      comm,
      claude: comm.slice(comm.lastIndexOf("/") + 1) === "claude",
    });
  }
  return procs;
}

// A session root is a process named `claude` with no `claude` ancestor.
function isRoot(p, procs) {
  if (!p.claude) return false;
  const seen = new Set([p.pid]);
  let cur = procs.get(p.ppid);
  while (cur && !seen.has(cur.pid) && seen.size < 256) {
    if (cur.claude) return false;
    seen.add(cur.pid);
    cur = procs.get(cur.ppid);
  }
  return true;
}

// The root's tree, cut at the caps, with totals over everything under the root.
function buildTree(root, kids) {
  const totals = { procs: 0, rss_kb: 0, cpu_pct: 0 };
  const visited = new Set();
  let kept = 0;
  let truncated = false;
  const walk = (p, depth) => {
    visited.add(p.pid);
    totals.procs += 1;
    totals.rss_kb += p.rss;
    totals.cpu_pct += p.cpu;
    const keep = depth <= CAP_DEPTH && kept < CAP_PROCS;
    if (keep) kept += 1;
    else truncated = true;
    const node = { exe: p.comm, elapsed_s: p.elapsed, cpu_pct: p.cpu, rss_kb: p.rss, children: [] };
    const children = (kids.get(p.pid) ?? []).filter((c) => !visited.has(c.pid));
    children.sort((a, b) => a.start - b.start || a.pid - b.pid);
    for (const c of children) {
      if (visited.has(c.pid) || totals.procs >= 100000) continue;
      const child = walk(c, depth + 1);
      if (child) node.children.push(child);
    }
    return keep ? node : null;
  };
  const tree = walk(root, 1);
  totals.cpu_pct = Math.round(totals.cpu_pct * 10) / 10;
  return { tree, totals, truncated };
}

// ---- private state ----------------------------------------------------------------------------------------------

// A failure of the private state whose fixed wording may reach the build log (an Error's own text may not).
class StateError extends Error {
  constructor(said) {
    super(said);
    this.said = said;
  }
}
const SALT_HELP = "delete sessions/salt in the state directory to make a new one (session ids will change)";

// The salt for the redacted identifiers: random, made once, kept in the private state directory. It is written
// whole under another name and linked into place, so a build that is killed leaves no half-written salt; an
// empty file (from before that, or a full disk) counts as no file.
function loadSalt(stateDir) {
  const file = `${stateDir}/salt`;
  for (let attempt = 0; attempt < 2; attempt += 1) {
    const o = openChecked(file);
    if (!o.error) {
      const bytes = readFrom(o.fd, 0, 128);
      fs.closeSync(o.fd);
      if (!bytes) throw new StateError(`the salt file could not be read; ${SALT_HELP}`);
      const salt = bytes.toString("utf8").trim();
      if (RE_SALT.test(salt)) return salt;
      if (salt !== "") throw new StateError(`the salt file is damaged; ${SALT_HELP}`);
      fs.unlinkSync(file);
    } else if (o.error !== "absent") {
      throw new StateError(`the salt file failed a safety check; ${SALT_HELP}`);
    }
    const tmp = `${file}.tmp.${process.pid}`;
    try {
      fs.writeFileSync(tmp, `${crypto.randomBytes(16).toString("hex")}\n`, { mode: 0o600 });
      fs.linkSync(tmp, file);
    } catch (e) {
      if (!e || e.code !== "EEXIST") throw e;
    } finally {
      fs.rmSync(tmp, { force: true });
    }
  }
  throw new StateError("the salt file could not be made");
}

function hash(salt, parts, length) {
  return crypto
    .createHash("sha256")
    .update([salt, ...parts].join("\0"))
    .digest("hex")
    .slice(0, length);
}

// history.json: { schema, live: [{ id, account, pid, start, headless, kind, started, last_seen }], ended: […] }.
// pid and start stay in this private file; they are how the next build knows a session it saw before.
function loadHistory(stateDir, accounts) {
  const h = { live: [], ended: [] };
  const r = readSmallJson(`${stateDir}/history.json`, STATE_CAP);
  if (r.error) return h;
  const live = get(r.obj, "live");
  if (Array.isArray(live)) {
    for (const e of live.slice(0, 4 * CAP_SESSIONS)) {
      const id = str(get(e, "id"), RE_ID);
      const account = get(e, "account");
      const pid = int(get(e, "pid"), 1, 99999999);
      const start = int(get(e, "start"), 0, 4102444800);
      if (!id || !accounts.includes(account) || pid === null || start === null) continue;
      h.live.push({
        id,
        account,
        pid,
        start,
        headless: get(e, "headless") === true,
        kind: oneOf(get(e, "kind"), KINDS),
        started: iso(get(e, "started")),
        last_seen: iso(get(e, "last_seen")),
      });
    }
  }
  const ended = get(r.obj, "ended");
  if (Array.isArray(ended)) h.ended = ended.slice(0, 4 * CAP_ENDED);
  return h;
}

function loadCache(stateDir) {
  const r = readSmallJson(`${stateDir}/cache.json`, STATE_CAP);
  const entries = r.error ? undefined : get(r.obj, "entries");
  return isObject(entries) ? entries : {};
}

// summary.json: what the status page may say about the sessions. Counts and times, taken from the finished document,
// so nothing the policy dropped can come back. The time of the last activity is carried from the summary before:
// it stays true after the session it came from has ended.
const SUMMARY_CAP = 4096;
function summaryOf(doc, before) {
  const times = doc.groups
    .flatMap((g) => g.sessions.map((s) => s.last_activity))
    .filter((t) => t !== null)
    .map((t) => (t > doc.generated_at ? doc.generated_at : t)); // written while this build ran
  const known = iso(get(before, "last_activity"));
  if (known && known <= doc.generated_at) times.push(known);
  return {
    schema: SCHEMA,
    at: doc.generated_at,
    ...doc.counts,
    ended_24h: doc.ended.length,
    last_activity: times.sort().pop() ?? null,
  };
}

// ---- the registry -----------------------------------------------------------------------------------------------

// The registry record for PID, joined to the process by pid and start. The start may differ by START_SLACK_S, the
// same allowance the id has: on Linux two readings of one process can be a second apart. Returns { rec } on a match,
// { state: "rejected" } for a file that failed a check, and {} when there is no file or it describes another
// process (a pid that was reused).
function registryRecord(dir, p) {
  const r = readSmallJson(`${dir}/${p.pid}.json`, REGISTRY_CAP);
  if (r.error === "absent") return {};
  if (r.error) return { state: "rejected" };
  const start = parseStart(get(r.obj, "procStart"));
  if (get(r.obj, "pid") !== p.pid || start === null || Math.abs(start - p.rawStart) > START_SLACK_S) return {};
  return { rec: r.obj };
}

function activityOf(status) {
  if (status === "busy") return "working";
  if (status === "waiting") return "waiting"; // for an answer; what it waits for is not read
  if (status === "idle") return "idle";
  return "unknown";
}

function projectName(cwd) {
  if (typeof cwd !== "string" || !cwd.startsWith("/")) return null;
  const trimmed = cwd.replace(/\/+$/, "");
  return trimmed.slice(trimmed.lastIndexOf("/") + 1);
}

// ---- assembly ---------------------------------------------------------------------------------------------------

function collect(args, ctx, accountUids) {
  const stateDir = args.get("state");
  const selfUid = Number(args.get("self-uid"));
  const claudeDir = args.get("claude-dir");
  const salt = loadSalt(stateDir);
  const history = loadHistory(stateDir, ctx.accounts);
  const cache = loadCache(stateDir);
  const doc = { sources: { ps: "failed", registry: "missing" }, groups: [], ended: history.ended, truncated: false };

  const o = args.get("ps-rc") === "0" ? openChecked(args.get("ps")) : { error: "failed" };
  let procs = new Map();
  if (!o.error) {
    const bytes = readFrom(o.fd, 0, PS_CAP + 1);
    fs.closeSync(o.fd);
    if (bytes && bytes.length <= PS_CAP) procs = parsePs(bytes.toString("utf8"));
  }
  if (procs.size === 0) {
    // Nothing is known this time, so nothing is said to have ended either.
    return doc;
  }
  doc.sources.ps = "ok";

  const kids = new Map();
  for (const p of procs.values()) {
    if (!kids.has(p.ppid)) kids.set(p.ppid, []);
    kids.get(p.ppid).push(p);
  }
  const registryDir = `${claudeDir}/sessions`;
  const dirState = privateDir(registryDir);
  doc.sources.registry = dirState;

  const roots = [...procs.values()].filter((p) => accountUids.has(p.uid) && isRoot(p, procs));
  roots.sort((a, b) => a.start - b.start || a.pid - b.pid);
  const byAccount = new Map(ctx.accounts.map((a) => [a, []]));
  const live = [];
  const nextCache = {};
  for (const p of roots) {
    const account = accountUids.get(p.uid);
    const isOwn = p.uid === selfUid;
    // The start this session was first seen with is the one it keeps, so its id does not change.
    p.rawStart = p.start;
    const before = history.live.find(
      (e) => e.account === account && e.pid === p.pid && Math.abs(e.start - p.start) <= START_SLACK_S,
    );
    if (before) p.start = before.start;
    const id = hash(salt, [account, String(p.pid), String(p.start)], 8);
    const { tree, totals, truncated } = buildTree(p, kids);
    const s = {
      id,
      source: "ps",
      headless: p.headless,
      started: isoFromSeconds(p.start),
      pid: p.pid,
      totals,
      truncated,
      tree,
    };
    if (isOwn && dirState === "ok") {
      const r = registryRecord(registryDir, p);
      if (r.state === "rejected") doc.sources.registry = "rejected";
      if (r.rec) {
        const rec = r.rec;
        const since = get(rec, "statusUpdatedAt");
        s.source = "registry";
        s.activity = activityOf(get(rec, "status"));
        s.activity_since = typeof since === "number" ? isoFromSeconds(since / 1000) : null;
        s.kind = typeof get(rec, "kind") === "string" ? (oneOf(get(rec, "kind"), KINDS) ?? "other") : "other";
        s.version = get(rec, "version");
        const cwd = get(rec, "cwd");
        if (typeof cwd === "string") {
          s.project = projectName(cwd);
          s.project_hash = hash(salt, ["project", cwd], 6);
        }
        const f = readFacts(claudeDir, cwd, get(rec, "sessionId"), own(cache, id) ? cache[id] : null, ctx.nowS);
        if (f) {
          nextCache[id] = f.entry;
          s.model = f.facts.model;
          s.permission_mode = f.facts.permission_mode;
          s.branch_class = f.facts.branch_class;
          s.last_activity = f.facts.last_activity;
          s.current_tool = f.facts.current_tool;
          s.counts = {
            turns: f.facts.turns,
            tool_calls: f.facts.tool_calls,
            subagents_total: f.facts.subagents_total,
            subagents_running: f.facts.subagents_running,
          };
        }
      }
    }
    byAccount.get(account).push(s);
    live.push({
      id,
      account,
      pid: p.pid,
      start: p.start,
      headless: p.headless,
      kind: s.kind ?? null,
      started: s.started,
      last_seen: ctx.now,
    });
  }
  for (const account of ctx.accounts) {
    doc.groups.push({ account, own: ctx.uids.get(account) === selfUid, sessions: byAccount.get(account) });
  }

  // What the last build saw and this one does not has ended, to within one interval.
  const now = new Set(live.map((e) => e.id));
  const gone = history.live
    .filter((e) => !now.has(e.id))
    .map((e) => ({
      id: e.id,
      account: e.account,
      headless: e.headless,
      kind: e.kind,
      started: e.started,
      last_seen: e.last_seen,
      first_missing: ctx.now,
    }));
  doc.ended = [...gone, ...history.ended];
  doc.next = { live, cache: nextCache };
  return doc;
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  const out = args.get("out");
  if (!out || !args.has("accounts")) {
    warn("usage: see the top of sanitize.mjs");
    return 2;
  }
  const now = iso(args.get("now")) ?? `${new Date().toISOString().slice(0, 19)}Z`;
  const interval = /^[1-9]\d{0,5}$/.test(args.get("interval") ?? "") ? Number(args.get("interval")) : 15;
  const accountUids = new Map(); // uid -> the account its sessions are listed under
  const uids = new Map(); // account -> uid
  const accounts = [];
  for (const pair of args.get("accounts").split(",")) {
    const m = /^([^:]+):(\d{1,10})$/.exec(pair);
    if (!m || !RE_ACCOUNT.test(m[1]) || accounts.includes(m[1]) || accounts.length >= CAP_ACCOUNTS) continue;
    accounts.push(m[1]);
    uids.set(m[1], Number(m[2]));
    // Two names for one uid: the first one listed has the sessions.
    if (!accountUids.has(Number(m[2]))) accountUids.set(Number(m[2]), m[1]);
  }
  const ctx = { accounts, uids, now, nowS: Date.parse(now) / 1000, interval, names: args.get("names") === "on" };

  let candidate;
  if (args.has("filter")) {
    const r = readSmallJson(args.get("filter"), 64 * 1024 * 1024);
    candidate = r.error ? {} : r.obj;
  } else {
    candidate = collect(args, ctx, accountUids);
  }
  const doc = emit(candidate, ctx);
  try {
    writeJson(out, doc);
  } catch (e) {
    warn(`could not write the output: ${e && e.code ? e.code : "error"}`);
    return 1;
  }
  if (candidate.next) {
    // Saved after the output, and only from a build that read the process table.
    const stateDir = args.get("state");
    const keep = new Set(doc.groups.flatMap((g) => g.sessions.map((s) => s.id)));
    writeJson(`${stateDir}/history.json`, {
      schema: SCHEMA,
      live: candidate.next.live.filter((e) => keep.has(e.id)),
      ended: emitEnded(candidate.ended, ctx, true).filter((e) => !keep.has(e.id)),
    });
    const entries = {};
    for (const id of Object.keys(candidate.next.cache)) if (keep.has(id)) entries[id] = candidate.next.cache[id];
    writeJson(`${stateDir}/cache.json`, { schema: SCHEMA, entries });
    // The page is already written and does not need this file, so a failure here never fails the build.
    try {
      const summary = `${stateDir}/summary.json`;
      writeJson(summary, summaryOf(doc, readSmallJson(summary, SUMMARY_CAP).obj));
    } catch (e) {
      warn(`could not write the summary: ${e && e.code ? e.code : "error"}`);
    }
  }
  process.stdout.write(`count=${doc.counts.sessions}\n`);
  return 0;
}

try {
  process.exitCode = main();
} catch (e) {
  // Error text can carry a path, so only its name reaches the build log, or the fixed wording of a StateError.
  if (e instanceof StateError) warn(`failed: ${e.said}`);
  else warn(`failed: ${e && e.name ? e.name : "error"}${e && e.code ? ` ${e.code}` : ""}`);
  process.exitCode = 1;
}
