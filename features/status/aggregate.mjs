// Merges raw collector output and the feature build states into status.json. No dependencies.
//
// Everything read here is treated as hostile: a collector may print anything. Only fields that pass the patterns
// below reach the output, so "states, timestamps and counts only" holds in the data, whatever a collector does.
//
// usage: node aggregate.mjs --raw DIR --out FILE [--features FILE] [--build-dir DIR] [--memory FILE]
//                           [--agents FILE] [--agents-interval SECONDS] [--interval SECONDS] [--host NAME] [--now ISO]
//   DIR/index         one line per collector that was run: SEQ <tab> c|o <tab> FILENAME
//   DIR/SEQ.out       what it printed;  DIR/SEQ.rc  its exit status (124 = timed out, "missing" = no such file)
//   --features FILE   one line per feature: NAME <tab> ROUTE <tab> TITLE
//   --agents FILE     the counts the sessions build left, written again every --agents-interval seconds
// Prints "count=<checks + features>" on stdout. Exits non-zero only when FILE could not be written.

import fs from "node:fs";
import os from "node:os";

const SCHEMA = 1;
const OUTPUT_CAP = 64 * 1024;
const SMALL_CAP = 64 * 1024;
const AGENTS_CAP = 4096;
const AGENTS_MAX_AGE_S = 300;
const AGENTS_AHEAD_S = 60;
const AGENTS_COUNT_MAX = 9999;
const MAX_ITEMS = 64;
const MAX_ROWS = 32;

const RE_ID = /^[a-z][a-z0-9_]{0,31}$/;
const RE_LABEL = /^[A-Za-z][A-Za-z0-9 ]{0,31}$/;
const RE_VALUE = /^[a-z][a-z_]{0,23}$/;
const RE_UNIT = /^[a-z%][a-z% ]{0,15}$/;
const RE_REASON = /^[a-z_]{1,24}$/;
const RE_ISO = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d{1,9})?Z$/;
const RE_FILE = /^[A-Za-z0-9._-]{1,64}$/;
const RE_FEATURE = /^[a-z][a-z0-9-]{0,31}$/;
const RE_ROUTE = /^\/[A-Za-z0-9._-]{1,32}$/;
const RE_COUNT = /^\d{1,15}$/;
const RE_COUNT_UNIT = /^[a-z]{1,12}$/;
const GROUPS = ["box", "services", "portal", "optional"];
const CHECK_STATES = ["ok", "warn", "fail"];
const WORST_FIRST = ["fail", "unknown", "warn", "ok"];

const own = (o, k) => Object.prototype.hasOwnProperty.call(o, k);
const isObject = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
const str = (v, re) => (typeof v === "string" && re.test(v) ? v : null);
const oneOf = (v, list) => (typeof v === "string" && list.includes(v) ? v : null);

function warn(msg) {
  process.stderr.write(`status: ${msg}\n`);
}

function parseArgs(argv) {
  const a = new Map();
  for (let i = 0; i + 1 < argv.length; i += 2) {
    if (argv[i].startsWith("--")) a.set(argv[i].slice(2), argv[i + 1]);
  }
  return a;
}

// Reads at most cap + 1 bytes, so a collector that printed a gigabyte costs nothing. Null when unreadable, and,
// when STRICT, when FILE is a link or anything else but a regular file.
function readCapped(file, cap, strict = false) {
  let fd;
  try {
    const { O_RDONLY, O_NOFOLLOW, O_NONBLOCK } = fs.constants;
    fd = fs.openSync(file, strict ? O_RDONLY | O_NOFOLLOW | O_NONBLOCK : "r");
    if (strict && !fs.fstatSync(fd).isFile()) return null;
    const buf = Buffer.alloc(cap + 1);
    let n = 0;
    while (n < buf.length) {
      const got = fs.readSync(fd, buf, n, buf.length - n, null);
      if (got === 0) break;
      n += got;
    }
    return { bytes: buf.subarray(0, n), over: n > cap };
  } catch {
    return null;
  } finally {
    if (fd !== undefined) {
      try {
        fs.closeSync(fd);
      } catch {
        // nothing to do
      }
    }
  }
}

// Strict UTF-8 text of a small file, or null.
function readText(file, cap, strict = false) {
  const r = readCapped(file, cap, strict);
  if (!r || r.over) return null;
  try {
    return new TextDecoder("utf-8", { fatal: true }).decode(r.bytes);
  } catch {
    return null;
  }
}

// An ISO-8601 UTC time, normalised to whole seconds, or null. Rejects dates that do not exist (30 February).
function iso(v) {
  if (typeof v !== "string" || !RE_ISO.test(v)) return null;
  const ms = Date.parse(v);
  if (!Number.isFinite(ms)) return null;
  const out = new Date(ms).toISOString().slice(0, 19);
  return out === v.slice(0, 19) ? `${out}Z` : null;
}

function host(v) {
  const short = String(v ?? "")
    .split(".")[0]
    .replace(/[^A-Za-z0-9-]/g, "")
    .slice(0, 63);
  return short || "unknown";
}

// A broken collector printed no id, so one is made from its file name: "10-uptime" gives "uptime".
function idFromFile(file) {
  const id = file
    .toLowerCase()
    .replace(/^[0-9]+-/, "")
    .replace(/[^a-z0-9_]/g, "_")
    .replace(/^[^a-z]+/, "")
    .slice(0, 32);
  return RE_ID.test(id) ? id : "collector";
}

function labelFromId(id) {
  const words = id.replace(/_+/g, " ").trim();
  const label = (words.charAt(0).toUpperCase() + words.slice(1)).slice(0, 32);
  return RE_LABEL.test(label) ? label : "Check";
}

function unique(id, used) {
  if (!used.has(id)) return id;
  for (let n = 2; ; n += 1) {
    const next = `${id.slice(0, 28)}_${n}`;
    if (!used.has(next)) return next;
  }
}

// last_ok.json: {schema, checks: {id: time of the last ok}, collectors: {source: {id, group, label}}}.
// The second map is how a collector that breaks keeps its row's id, group and label.
function loadMemory(file) {
  const mem = { checks: new Map(), collectors: new Map() };
  if (!file) return mem;
  const text = readText(file, 4 * SMALL_CAP);
  if (text === null) return mem;
  let j;
  try {
    j = JSON.parse(text);
  } catch {
    return mem;
  }
  if (!isObject(j)) return mem;
  if (own(j, "checks") && isObject(j.checks)) {
    for (const k of Object.keys(j.checks).slice(0, 4 * MAX_ITEMS)) {
      const at = iso(j.checks[k]);
      if (RE_ID.test(k) && at) mem.checks.set(k, at);
    }
  }
  if (own(j, "collectors") && isObject(j.collectors)) {
    for (const k of Object.keys(j.collectors).slice(0, 4 * MAX_ITEMS)) {
      const c = j.collectors[k];
      if (!/^[co]\/[A-Za-z0-9._-]{1,64}$/.test(k) || !isObject(c)) continue;
      const id = own(c, "id") ? str(c.id, RE_ID) : null;
      const group = own(c, "group") ? oneOf(c.group, GROUPS) : null;
      const label = own(c, "label") ? str(c.label, RE_LABEL) : null;
      if (id && group && label) mem.collectors.set(k, { id, group, label });
    }
  }
  return mem;
}

function saveMemory(file, checks, collectors) {
  if (!file) return;
  const doc = { schema: SCHEMA, checks: Object.fromEntries(checks), collectors: Object.fromEntries(collectors) };
  const tmp = `${file}.tmp.${process.pid}`;
  try {
    fs.writeFileSync(tmp, `${JSON.stringify(doc, null, 2)}\n`);
    fs.renameSync(tmp, file);
  } catch (e) {
    warn(`could not save ${file}: ${e && e.code ? e.code : "error"}`);
    try {
      fs.unlinkSync(tmp);
    } catch {
      // nothing to do
    }
  }
}

function readIndex(rawDir) {
  const text = rawDir ? readText(`${rawDir}/index`, SMALL_CAP) : null;
  if (text === null) return [];
  const out = [];
  for (const line of text.split("\n")) {
    const f = line.split("\t");
    if (f.length !== 3 || !/^\d{1,4}$/.test(f[0]) || !/^[co]$/.test(f[1]) || !RE_FILE.test(f[2])) continue;
    out.push({ seq: f[0], kind: f[1], file: f[2] });
    if (out.length === MAX_ITEMS) break;
  }
  return out;
}

// Why a collector's result cannot be used, or the object it printed.
function collectorResult(rawDir, seq) {
  const rc = (readText(`${rawDir}/${seq}.rc`, 64) ?? "").trim();
  if (rc === "missing") return { reason: "missing" };
  if (rc === "124") return { reason: "timeout" };
  if (rc !== "0") return { reason: "exit" };
  const raw = readCapped(`${rawDir}/${seq}.out`, OUTPUT_CAP);
  if (!raw || raw.over) return { reason: "bad_json" };
  try {
    const obj = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(raw.bytes));
    return isObject(obj) ? { obj } : { reason: "bad_json" };
  } catch {
    return { reason: "bad_json" };
  }
}

// One row a collector printed, or null when a required field is missing or does not match.
function rowOf(o, mem, now) {
  const get = (k) => (isObject(o) && own(o, k) ? o[k] : undefined);
  const id = str(get("id"), RE_ID);
  const group = oneOf(get("group"), GROUPS);
  const label = str(get("label"), RE_LABEL);
  const state = oneOf(get("state"), CHECK_STATES);
  if (!id || !group || !label || !state) return null;
  const v = get("value");
  const value = typeof v === "number" ? (Number.isFinite(v) ? v : null) : str(v, RE_VALUE);
  return {
    id,
    group,
    label,
    state,
    value,
    unit: value === null ? null : str(get("unit"), RE_UNIT),
    at: iso(get("at")),
    last_ok_at: state === "ok" ? now : (mem.checks.get(id) ?? null),
    reason: str(get("reason"), RE_REASON),
  };
}

function buildChecks(rawDir, mem, now) {
  const checks = [];
  const used = new Set();
  const nextChecks = new Map();
  const nextCollectors = new Map();
  const add = (check) => {
    used.add(check.id);
    if (check.last_ok_at) nextChecks.set(check.id, check.last_ok_at);
    checks.push(check);
  };

  for (const { seq, kind, file } of readIndex(rawDir)) {
    const key = `${kind}/${file}`;
    const known = mem.collectors.get(key);
    const res = collectorResult(rawDir, seq);
    const o = res.obj;

    // {"rows": [...]}: a collector with a row for each thing it checks, or none.
    if (o && own(o, "rows") && Array.isArray(o.rows)) {
      for (const printed of o.rows.slice(0, MAX_ROWS)) {
        const row = rowOf(printed, mem, now);
        // Two rows claiming one id: the first keeps it.
        if (row && !used.has(row.id)) add(row);
        else warn(`collector ${file}: a row with ${row ? "a duplicate id" : "a bad field"}, ignored`);
      }
      continue;
    }

    const row = rowOf(o, mem, now);
    if (row) {
      if (used.has(row.id)) {
        warn(`collector ${file}: duplicate id, ignored`);
        continue;
      }
      nextCollectors.set(key, { id: row.id, group: row.group, label: row.label });
      add(row);
      continue;
    }
    // One row per broken collector, under the name it had when it last worked.
    const get = (k) => (o && own(o, k) ? o[k] : undefined);
    const uid = unique(str(get("id"), RE_ID) ?? known?.id ?? idFromFile(file), used);
    if (known) nextCollectors.set(key, known);
    add({
      id: uid,
      group: oneOf(get("group"), GROUPS) ?? known?.group ?? (kind === "o" ? "optional" : "box"),
      label: str(get("label"), RE_LABEL) ?? known?.label ?? labelFromId(uid),
      state: "unknown",
      value: null,
      unit: null,
      at: null,
      last_ok_at: mem.checks.get(uid) ?? null,
      reason: res.reason ?? "bad_json",
    });
  }
  return { checks, nextChecks, nextCollectors };
}

// build/<name>.state is plain key=value, written by the core after every build attempt.
function featureState(buildDir, name) {
  const f = { state: "unknown", built_at: null, attempted_at: null, count: null, count_unit: null, reason: null };
  if (!buildDir || !fs.existsSync(`${buildDir}/${name}.state`)) return { ...f, reason: "not_built" };
  const text = readText(`${buildDir}/${name}.state`, SMALL_CAP);
  if (text === null) return { ...f, reason: "bad_state" };
  const kv = new Map();
  for (const line of text.split("\n")) {
    const i = line.indexOf("=");
    if (i > 0 && !kv.has(line.slice(0, i))) kv.set(line.slice(0, i), line.slice(i + 1).trim());
  }
  const state = oneOf(kv.get("state"), ["ok", "fail"]);
  if (!state) return { ...f, reason: "bad_state" };
  const count = kv.get("count");
  return {
    state,
    built_at: iso(kv.get("built_at")),
    attempted_at: iso(kv.get("attempted_at")),
    count: typeof count === "string" && RE_COUNT.test(count) ? Number(count) : null,
    count_unit: str(kv.get("count_unit"), RE_COUNT_UNIT),
    reason: state === "fail" ? str(kv.get("reason"), RE_REASON) : null,
  };
}

function buildFeatures(listFile, buildDir) {
  const text = listFile ? readText(listFile, SMALL_CAP) : null;
  if (text === null) return [];
  const features = [];
  const seen = new Set();
  for (const line of text.split("\n")) {
    const f = line.split("\t");
    const name = str(f[0], RE_FEATURE);
    if (!name || seen.has(name)) continue;
    seen.add(name);
    // The title comes from a manifest in the repo, not from a collector: any printable text, kept short.
    const title = String(f[2] ?? "")
      .replace(/[\u0000-\u001f\u007f]/g, " ")
      .trim()
      .slice(0, 48);
    const s = featureState(buildDir, name);
    features.push({
      name,
      route: str(f[1], RE_ROUTE) ?? `/${name}`,
      title: title || name,
      state: s.state,
      built_at: s.built_at,
      attempted_at: s.attempted_at,
      count: s.count,
      count_unit: s.count_unit,
      reason: s.reason,
    });
    if (features.length === MAX_ITEMS) break;
  }
  return features;
}

// What the sessions build counted, or null when there is nothing to go by: no file, one that is too old, or one with
// a single field that is not what it should be. Counts and times only, and no say in the roll-up.
function buildAgents(file, interval, now) {
  const text = file ? readText(file, AGENTS_CAP, true) : null;
  if (text === null) return null;
  let j;
  try {
    j = JSON.parse(text);
  } catch {
    return null;
  }
  if (!isObject(j)) return null;
  const get = (k) => (own(j, k) ? j[k] : undefined);
  const out = {};
  for (const k of ["sessions", "working", "waiting", "idle", "unknown", "ended_24h"]) {
    const n = get(k);
    if (!Number.isInteger(n) || n < 0 || n > AGENTS_COUNT_MAX) return null;
    out[k] = n;
  }
  if (out.working + out.waiting + out.idle + out.unknown !== out.sessions) return null;
  out.last_activity = iso(get("last_activity"));
  out.at = iso(get("at"));
  if (!out.at || (get("last_activity") !== null && !out.last_activity)) return null;
  if (out.last_activity && out.last_activity > out.at) return null;
  const age = (Date.parse(now) - Date.parse(out.at)) / 1000;
  return age > Math.max(AGENTS_MAX_AGE_S, 3 * interval) || age < -AGENTS_AHEAD_S ? null : out;
}

function rollUp(checks, features) {
  const counts = { ok: 0, warn: 0, fail: 0, unknown: 0 };
  for (const x of [...checks, ...features]) counts[x.state] += 1;
  const state = WORST_FIRST.find((s) => counts[s] > 0) ?? "unknown";
  return { state, counts };
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  const out = args.get("out");
  if (!out) {
    warn("usage: aggregate.mjs --raw DIR --out FILE [--features FILE] [--build-dir DIR] [--memory FILE] ...");
    return 2;
  }
  const now = iso(args.get("now")) ?? `${new Date().toISOString().slice(0, 19)}Z`;
  const seconds = (k, otherwise) => (/^[1-9]\d{0,6}$/.test(args.get(k) ?? "") ? Number(args.get(k)) : otherwise);
  const interval = seconds("interval", 60);

  let checks = [];
  let features = [];
  let agents = null;
  try {
    const mem = loadMemory(args.get("memory"));
    const built = buildChecks(args.get("raw"), mem, now);
    checks = built.checks;
    features = buildFeatures(args.get("features"), args.get("build-dir"));
    saveMemory(args.get("memory"), built.nextChecks, built.nextCollectors);
  } catch (e) {
    // Never reached in testing. If it is, an empty list (overall "unknown") is the honest answer.
    warn(`aggregation failed: ${e && e.name ? e.name : "error"}`);
    checks = [];
    features = [];
  }
  try {
    agents = buildAgents(args.get("agents"), seconds("agents-interval", 15), now);
  } catch (e) {
    // On its own, so the agents' counts can never cost the page its checks.
    warn(`agents: ${e && e.name ? e.name : "error"}`);
  }

  const { state, counts } = rollUp(checks, features);
  const doc = {
    schema: SCHEMA,
    generated_at: now,
    interval,
    host: host(args.get("host") ?? os.hostname()),
    state,
    counts,
    checks,
    features,
    agents,
  };
  const tmp = `${out}.tmp.${process.pid}`;
  try {
    fs.writeFileSync(tmp, `${JSON.stringify(doc, null, 2)}\n`);
    fs.renameSync(tmp, out);
  } catch (e) {
    warn(`could not write ${out}: ${e && e.code ? e.code : "error"}`);
    return 1;
  }
  process.stdout.write(`count=${checks.length + features.length}\n`);
  return 0;
}

process.exitCode = main();
