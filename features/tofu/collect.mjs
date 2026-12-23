// Reads the OpenTofu drop directory (SCHEMA.md) and writes what the /tofu pages show. No dependencies.
//
// The drop directory is written by another account, so everything in it is hostile input: only regular files are
// opened, never through a link, never past a size cap; every field is checked against SCHEMA.md and anything else
// is dropped; a file that does not fit is left out and counted, without a word about why. The exporter has already
// removed sensitive values. This file removes them again by name and by shape, so a value under a key such as
// `token`, a PEM block or a URL with a user name cannot reach a page even when the exporter let it through.
//
// usage: node collect.mjs --out DIR [--drop DIR] [--interval SECONDS] [--check FILE] [--prev DIR]
//                         [--status-check yes|no] [--now ISO]
//   DIR/tofu.json                  the roots, each with its state summary and its runs, newest first
//   DIR/runs/<root>/<id>.json      one run in full: its resources and every changed attribute
//   --drop DIR                     the drop directory; absent or empty means the feature is not set up
//   --check FILE                   also write one status-collector object there (collectors-optional/tofu)
//   --prev DIR                     the build that is live now: a run file that has not changed is linked from
//                                  there instead of being written again (run files never change)
//   --status-check yes|no          whether that status check is turned on; tofu.json says so, for the page
// Prints "count=<runs>" on stdout. Exits non-zero only when the output could not be written.

import fs from "node:fs";

const SCHEMA = 1;
const RUN_CAP = 1024 * 1024;
const STATE_CAP = 64 * 1024;
const TOTAL_CAP = 64 * 1024 * 1024; // what one build reads at most, over every root
const MAX_ROOTS = 8;
const MAX_RUNS = 50; // the exporter keeps 50 files a root
const MAX_TRIED = 200; // run files opened per root while looking for MAX_RUNS good ones
const MAX_ENTRIES = 20000; // directory entries looked at, per directory
const MAX_RESOURCES = 500;
const MAX_ATTRS = 200;
const MAX_TYPES = 200;
const MAX_TEXT = 300; // address, module, path
const MAX_NAME = 100; // type, name
const MAX_VALUE = 2000;
const MAX_COUNT = 1e9;
const STALE_HOURS = 48; // the drift workflow runs once a day: two days without a drift run is two missed
const FUTURE_MS = 10 * 60 * 1000; // a run dated later than this from now is not believed

const RE_ROOT = /^[a-z0-9][a-z0-9._-]{0,63}$/;
const RE_ID = /^[0-9]{8}T[0-9]{6}Z-(plan|apply|drift)-[0-9a-f]{7}$/;
const RE_ISO = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$/;
const RE_COMMIT = /^[0-9a-f]{7}$/;
const RE_RUN_URL = new RegExp(
  "^https://github\\.com/[A-Za-z0-9._-]{1,100}/[A-Za-z0-9._-]{1,100}/actions/runs/([0-9]{1,20})$",
);
const RE_VERSION = /^[0-9]+\.[0-9]+\.[0-9]+[-+.0-9A-Za-z]{0,40}$/;
const RE_TYPE = /^[a-z][a-z0-9_]{0,99}$/;
const RE_REASON = /^[a-z_]{1,80}$/;
// SCHEMA.md, "What the exporter removes", rule 2. It is tried on the whole path, map keys included, so it hides a
// little more than the exporter does. That is the safe side. `key` and `auth` only count as a whole segment:
// inside a longer name they are words like `deploy_keys_enabled` and `author`.
const RE_DENY = new RegExp(
  "secret|token|password|passphrase|credential|private[-_]?key|encrypted[-_]?value|plaintext[-_]?value" +
    "|api[-_]?key|access[-_]?key|authorization|pem|dsn|connection[-_]?string" +
    '|(?:^|[."\\[])(?:key|auth)(?:$|[."\\[\\]])',
  "i",
);
// The same rule's shapes: a PEM block, and a URL that carries a user name or a query string.
const RE_SECRET_SHAPE =
  /-----BEGIN |[A-Za-z][A-Za-z0-9+.-]*:\/\/[^\s/?#]+@|[A-Za-z][A-Za-z0-9+.-]*:\/\/[^\s?#]+\?\S/;
// What a string value stands for when the exporter says it is not a string in the plan (`before_as`, `after_as`).
const AS = {
  number: /^-?[0-9]{1,400}(?:\.[0-9]{1,400})?(?:[eE][-+]?[0-9]{1,4})?$/,
  object: /^\{\}$/,
  list: /^\[\]$/,
};
const CUT_PARTS = ["path", "before", "after"];
// Characters that draw nothing or reorder the text around them: C0 and C1 controls, and the bidi overrides.
const RE_CONTROL = /[\u0000-\u001f\u007f-\u009f\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069\ufeff]/g;
const RE_CONTROL_VALUE =
  /[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069\ufeff]/g;
const KINDS = ["plan", "apply", "drift"];
const RESULTS = ["ok", "changes", "failed"];
const ACTIONS = ["create", "update", "delete", "replace", "read", "import", "forget"];
const ORDERS = ["delete_then_create", "create_then_delete"];
const COUNT_KEYS = ["add", "change", "destroy", "import", "forget"];
const WORST_FIRST = ["fail", "warn", "ok"];

const own = (o, k) => Object.prototype.hasOwnProperty.call(o, k);
const get = (o, k) => (own(o, k) ? o[k] : undefined);
const isObject = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
const str = (v, re) => (typeof v === "string" && re.test(v) ? v : null);
const oneOf = (v, list) => (typeof v === "string" && list.includes(v) ? v : null);
const count = (v) => (Number.isSafeInteger(v) && v >= 0 && v <= MAX_COUNT ? v : null);

function warn(msg) {
  process.stderr.write(`tofu: ${msg}\n`);
}

function parseArgs(argv) {
  const a = new Map();
  for (let i = 0; i + 1 < argv.length; i += 2) {
    if (argv[i].startsWith("--")) a.set(argv[i].slice(2), argv[i + 1]);
  }
  return a;
}

// An ISO-8601 UTC time to the second, or null. Rejects dates that do not exist (30 February).
function iso(v) {
  if (typeof v !== "string" || !RE_ISO.test(v)) return null;
  const ms = Date.parse(v);
  if (!Number.isFinite(ms)) return null;
  return `${new Date(ms).toISOString().slice(0, 19)}Z` === v ? v : null;
}

// Text for a page: whole characters only, no control characters, cut at max characters.
// Returns [text, wasCut]. `keepLines` keeps tab and newline, which a value may really hold.
function text(v, max, keepLines) {
  let s = v.toWellFormed().replace(keepLines ? RE_CONTROL_VALUE : RE_CONTROL, "\ufffd");
  if (s.length <= max) return [s, false];
  // Count characters, not UTF-16 units, as the exporter does.
  let n = 0;
  let i = 0;
  while (i < s.length && n < max) {
    i += s.codePointAt(i) > 0xffff ? 2 : 1;
    n += 1;
  }
  if (i >= s.length) return [s, false];
  s = s.slice(0, i);
  return [s, true];
}

// ---- reading, with nothing taken on trust ----

// True when PATH is a directory itself, not a link to one.
function isRealDir(path) {
  try {
    return fs.lstatSync(path).isDirectory();
  } catch {
    return false;
  }
}

// The names in a directory, at most MAX_ENTRIES of them. Null when it cannot be listed.
function listDir(path) {
  if (!isRealDir(path)) return null;
  let dir;
  try {
    dir = fs.opendirSync(path);
    const names = [];
    let over = false;
    for (;;) {
      const e = dir.readSync();
      if (!e) break;
      if (names.length === MAX_ENTRIES) {
        over = true;
        break;
      }
      names.push(e.name);
    }
    return { names, over };
  } catch {
    return null;
  } finally {
    try {
      if (dir) dir.closeSync();
    } catch {
      // nothing to do
    }
  }
}

// The object in a JSON file, or null. The file must be a regular file of at most `cap` bytes that is not reached
// through a link: it is checked by name, opened without following a link and without waiting (a FIFO would block
// for ever), and checked again on the open descriptor, which must be the file that was looked at.
function readObject(path, cap, budget) {
  let fd;
  try {
    const before = fs.lstatSync(path);
    if (!before.isFile() || before.size > cap) return null;
    fd = fs.openSync(path, fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW | fs.constants.O_NONBLOCK);
    const st = fs.fstatSync(fd);
    if (!st.isFile() || st.size > cap || st.ino !== before.ino || st.dev !== before.dev) return null;
    const buf = Buffer.alloc(cap + 1);
    let n = 0;
    while (n < buf.length) {
      const got = fs.readSync(fd, buf, n, buf.length - n, null);
      if (got === 0) break;
      n += got;
    }
    budget.left -= n;
    if (n > cap) return null;
    const obj = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(buf.subarray(0, n)));
    return isObject(obj) ? obj : null;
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

// ---- one run file ----

// One changed attribute, or null when the entry cannot be used. Only what is set is written: no `before` or
// `after` that is null, no flag that is false. A run may hold 100 000 of these, and the page reads every one.
function cleanAttr(a) {
  if (!isObject(a) || typeof get(a, "path") !== "string" || a.path === "") return null;
  const [path, pathCut] = text(a.path, MAX_TEXT, false);
  const out = { path };
  const unknown = get(a, "unknown") === true;
  const shaped = (v) => typeof v === "string" && RE_SECRET_SHAPE.test(v);
  if (get(a, "sensitive") === true || RE_DENY.test(a.path) || shaped(get(a, "before")) || shaped(get(a, "after"))) {
    out.sensitive = true;
    if (unknown) out.unknown = true;
    if (pathCut) [out.truncated, out.cut] = [true, ["path"]];
    return out;
  }
  const said = Array.isArray(get(a, "cut")) ? a.cut : [];
  const cut = new Set(pathCut ? ["path"] : []);
  for (const side of ["before", "after"]) {
    const v = get(a, side);
    if (v === null || v === undefined || (side === "after" && unknown)) continue;
    if (typeof v === "boolean") out[side] = v;
    else if (typeof v === "number" && Number.isFinite(v)) out[side] = v;
    else if (typeof v === "string") {
      const [str, wasCut] = text(v, MAX_VALUE, true);
      out[side] = str;
      if (wasCut || said.includes(side)) cut.add(side);
      const as = get(a, `${side}_as`);
      if (typeof as === "string" && own(AS, as) && AS[as].test(str)) out[`${side}_as`] = as;
    } else return null; // a list or an object: the exporter never writes one
  }
  if (unknown) out.unknown = true;
  if (said.includes("path")) cut.add("path");
  if (get(a, "truncated") === true || cut.size) {
    out.truncated = true;
    // Which parts, when that is known: the page says so beside each. An older exporter only says "something".
    if (cut.size) out.cut = CUT_PARTS.filter((part) => cut.has(part));
  }
  return out;
}

// One resource of a run, or null when the entry cannot be used.
function cleanResource(r) {
  if (!isObject(r) || typeof get(r, "address") !== "string" || r.address === "") return null;
  const acts = get(r, "actions");
  if (!Array.isArray(acts) || acts.length < 1 || acts.length > 2) return null;
  if (!acts.every((x) => ACTIONS.includes(x)) || acts[0] === acts[1]) return null;
  const [address, addressCut] = text(r.address, MAX_TEXT, false);
  const short = (v, max) => (typeof v === "string" && v !== "" ? text(v, max, false)[0] : null);
  const listed = Array.isArray(get(r, "attrs")) ? r.attrs : [];
  const attrs = [];
  let lost = listed.length > MAX_ATTRS;
  for (const a of listed.slice(0, MAX_ATTRS)) {
    const c = cleanAttr(a);
    if (c) attrs.push(c);
    else lost = true;
  }
  // The exporter's total when it gives one, and never less than what was listed here.
  const total = Math.max(count(get(r, "attrs_total")) ?? 0, attrs.length + Math.max(0, listed.length - MAX_ATTRS));
  return {
    address,
    mode: oneOf(get(r, "mode"), ["managed", "data"]),
    type: short(get(r, "type"), MAX_NAME),
    name: short(get(r, "name"), MAX_NAME),
    module: short(get(r, "module"), MAX_TEXT),
    actions: acts.slice(),
    replace_order: acts.includes("replace") ? oneOf(get(r, "replace_order"), ORDERS) : null,
    reason: str(get(r, "reason"), RE_REASON),
    attrs_total: total,
    attrs_truncated: get(r, "attrs_truncated") === true || lost || addressCut || total > attrs.length,
    attrs,
  };
}

// The run in FILE, checked, or null. `root` and `id` are the directory and the file name it must agree with.
function cleanRun(d, root, id, now) {
  if (get(d, "schema") !== SCHEMA || get(d, "root") !== root || get(d, "id") !== id) return null;
  const kind = oneOf(get(d, "kind"), KINDS);
  const result = oneOf(get(d, "result"), RESULTS);
  const at = iso(get(d, "at"));
  if (!kind || !result || !at) return null;
  // The id carries the kind and the time, an apply never has the result `changes`, and a run cannot be from the
  // future. The exporter makes the id and `at` from one clock reading; a file where they differ could sort itself
  // first for ever under a time that says otherwise.
  if (id.split("-")[1] !== kind || (kind === "apply" && result === "changes")) return null;
  if (id.slice(0, 16) !== at.replace(/[-:]/g, "") || Date.parse(at) > now + FUTURE_MS) return null;

  const counts = {};
  const given = isObject(get(d, "counts")) ? d.counts : {};
  for (const k of COUNT_KEYS) counts[k] = count(get(given, k)) ?? 0;

  // A failed run has no resources, whatever the file says: no plan text is ever shown for one.
  const listed = result !== "failed" && Array.isArray(get(d, "resources")) ? d.resources : [];
  const resources = [];
  let lost = listed.length > MAX_RESOURCES;
  for (const r of listed.slice(0, MAX_RESOURCES)) {
    const c = cleanResource(r);
    if (c) resources.push(c);
    else lost = true;
  }
  if (result === "failed") for (const k of COUNT_KEYS) counts[k] = 0;
  const over = Math.max(0, listed.length - MAX_RESOURCES);
  const total = result === "failed" ? 0 : Math.max(count(get(d, "resources_total")) ?? 0, resources.length + over);
  const commit = str(get(d, "commit"), RE_COMMIT);
  const url = typeof get(d, "run_url") === "string" ? RE_RUN_URL.exec(d.run_url) : null;
  const pr = count(get(d, "pr"));
  return {
    id,
    kind,
    result,
    // What the badge says: a drift run that found differences is a warning, a run that did not finish a failure.
    state: result === "failed" ? "fail" : kind === "drift" && result === "changes" ? "warn" : "ok",
    at,
    commit: commit === "0000000" ? null : commit,
    pr: pr === null || pr === 0 ? null : pr,
    // The run's page is on another host, and the portal links nowhere outside itself: only its number is kept.
    run_number: url ? url[1] : null,
    tofu_version: str(get(d, "tofu_version"), RE_VERSION),
    counts,
    resources_total: total,
    resources_shown: resources.length,
    truncated:
      get(d, "truncated") === true ||
      lost ||
      total > resources.length ||
      resources.some((r) => r.attrs_truncated || r.attrs.some((a) => a.truncated)),
    resources,
  };
}

// ---- state.json ----

function cleanRef(v, withDiffering) {
  if (!isObject(v)) return null;
  const at = iso(get(v, "at"));
  const result = oneOf(get(v, "result"), RESULTS);
  if (!at || !result) return null;
  const ref = { at, result, id: str(get(v, "id"), RE_ID) };
  if (withDiffering) ref.differing = count(get(v, "differing"));
  return ref;
}

function cleanState(d, root, now) {
  if (get(d, "schema") !== SCHEMA || get(d, "root") !== root) return null;
  const at = iso(get(d, "at"));
  if (!at || Date.parse(at) > now + FUTURE_MS) return null;
  const types = [];
  const given = isObject(get(d, "by_type")) ? d.by_type : {};
  for (const k of Object.keys(given).slice(0, 4 * MAX_TYPES)) {
    const n = count(given[k]);
    if (RE_TYPE.test(k) && n !== null && types.length < MAX_TYPES) types.push({ type: k, count: n });
  }
  // Most first, then by name: the order the page shows.
  types.sort((a, b) => b.count - a.count || (a.type < b.type ? -1 : 1));
  const notLater = (ref) => (ref && Date.parse(ref.at) <= now + FUTURE_MS ? ref : null);
  return {
    at,
    current: get(d, "current") === true,
    serial: count(get(d, "serial")),
    serial_at: iso(get(d, "serial_at")),
    tofu_version: str(get(d, "tofu_version"), RE_VERSION),
    resources_total: count(get(d, "resources_total")),
    types,
    last_apply: notLater(cleanRef(get(d, "last_apply"), false)),
    last_drift: notLater(cleanRef(get(d, "last_drift"), true)),
  };
}

// ---- one root ----

function newer(a, b) {
  if (!a) return b;
  if (!b) return a;
  return Date.parse(b.at) > Date.parse(a.at) ? b : a;
}

// The root's health. Fail: the newest apply failed. Warn: the newest drift run found differences or did not
// finish; nothing at all has run for two days; or no drift run has, whatever else did (a pull request's plan must
// not keep "no drift" alive after the scheduled drift job has stopped). Unknown: nothing has run at all.
function rootHealth(runs, tfstate, now) {
  const pick = (kind) => {
    const r = runs.find((x) => x.kind === kind);
    return r ? { at: r.at, result: r.result, id: r.id, differing: r.resources_total } : null;
  };
  const apply = newer(tfstate ? tfstate.last_apply : null, pick("apply"));
  const drift = newer(tfstate ? tfstate.last_drift : null, pick("drift"));
  const newest = runs.length ? runs[0].at : (newer(apply, drift)?.at ?? null);
  const old = (at) => at !== null && now - Date.parse(at) > STALE_HOURS * 3600 * 1000;
  const stale = old(newest);
  // With no drift run on record, the oldest run known stands in: two days of other runs and still no drift check.
  const first = [runs.length ? runs[runs.length - 1].at : null, apply ? apply.at : null].filter(Boolean).sort()[0];
  const driftStale = old(drift ? drift.at : (first ?? null));
  let state = "ok";
  let reason = null;
  if (apply && apply.result === "failed") [state, reason] = ["fail", "apply_failed"];
  else if (newest === null) [state, reason] = ["unknown", "no_runs"];
  else if (drift && drift.result === "changes") [state, reason] = ["warn", "drift"];
  else if (drift && drift.result === "failed") [state, reason] = ["warn", "drift_failed"];
  else if (stale) [state, reason] = ["warn", "no_recent_run"];
  else if (driftStale) [state, reason] = ["warn", "drift_stale"];
  return {
    state,
    reason,
    stale,
    newest_run_at: newest,
    last_apply: apply ? { at: apply.at, result: apply.result, id: apply.id } : null,
    last_drift: drift
      ? { at: drift.at, result: drift.result, id: drift.id, differing: drift.differing ?? null }
      : null,
  };
}

// Reads one root directory. `details` collects what goes into runs/<root>/<id>.json.
function readRoot(drop, root, now, budget, details) {
  const dir = `${drop}/${root}`;
  let ignored = 0;

  let tfstate = null;
  if (fs.existsSync(`${dir}/state.json`) || isLink(`${dir}/state.json`)) {
    const d = readObject(`${dir}/state.json`, STATE_CAP, budget);
    tfstate = d ? cleanState(d, root, now) : null;
    if (!tfstate) ignored += 1;
  }

  const runs = [];
  let found = 0;
  let tried = 0;
  const listing = listDir(`${dir}/runs`);
  if (!listing) {
    if (fs.existsSync(`${dir}/runs`) || isLink(`${dir}/runs`)) ignored += 1;
  } else {
    const ids = [];
    for (const name of listing.names) {
      if (name.startsWith(".")) continue; // the exporter's temporary files: not part of the contract
      const id = name.endsWith(".json") ? name.slice(0, -5) : "";
      if (RE_ID.test(id)) ids.push(id);
      else ignored += 1;
    }
    if (listing.over) ignored += 1;
    // The names start with the UTC time, so newest first is the names in reverse.
    ids.sort().reverse();
    found = ids.length;
    for (const id of ids) {
      if (runs.length === MAX_RUNS || tried === MAX_TRIED || budget.left <= 0) break;
      tried += 1;
      const d = readObject(`${dir}/runs/${id}.json`, RUN_CAP, budget);
      const run = d ? cleanRun(d, root, id, now) : null;
      if (!run) {
        ignored += 1;
        continue;
      }
      const { resources, ...summary } = run;
      summary.detail = `runs/${root}/${id}.json`;
      runs.push(summary);
      details.push({ root, id, doc: { schema: SCHEMA, root, ...summary, resources } });
    }
  }

  return {
    root,
    ...rootHealth(runs, tfstate, now),
    ignored,
    runs_found: found,
    runs_older: found - tried,
    tfstate: summary(tfstate),
    runs,
  };
}

// The state summary as the page gets it. The two "last" entries have moved to the root, where rootHealth has
// set them beside what the run files say.
function summary(tfstate) {
  if (!tfstate) return null;
  const { last_apply: _a, last_drift: _d, ...rest } = tfstate;
  return rest;
}

function isLink(path) {
  try {
    return fs.lstatSync(path).isSymbolicLink();
  } catch {
    return false;
  }
}

// ---- the whole drop directory ----

function collect(drop, now) {
  const details = [];
  const doc = { source: "ok", state: "unknown", reason: null, ignored: 0, roots: [] };
  if (!drop) return { doc: { ...doc, source: "not_configured", reason: "not_configured" }, details };
  const listing = drop.startsWith("/") ? listDir(drop) : null;
  // A drop directory that is configured and cannot be listed is a fault to look at, not a state to wait out.
  if (!listing) return { doc: { ...doc, source: "missing", state: "warn", reason: "drop_missing" }, details };

  const budget = { left: TOTAL_CAP };
  const names = [];
  for (const name of listing.names) {
    if (name.startsWith(".")) continue;
    if (RE_ROOT.test(name) && isRealDir(`${drop}/${name}`)) names.push(name);
    else doc.ignored += 1;
  }
  if (listing.over) doc.ignored += 1;
  names.sort();
  doc.ignored += Math.max(0, names.length - MAX_ROOTS);
  for (const name of names.slice(0, MAX_ROOTS)) {
    const root = readRoot(drop, name, now, budget, details);
    doc.ignored += root.ignored;
    doc.roots.push(root);
  }
  // A root with nothing in it yet has no say while another root has something to report.
  const worst = WORST_FIRST.map((s) => doc.roots.find((r) => r.state === s)).find(Boolean);
  if (!worst) return { doc: { ...doc, reason: "no_runs" }, details };
  doc.state = worst.state;
  doc.reason = worst.reason;
  return { doc, details };
}

// The one object collectors-optional/tofu prints: a state, a count and a time, like any other check on /status.
// A collector has no `unknown`, so "nothing to judge by" is a warning with its reason.
function checkLine(doc) {
  const c = { id: "tofu", group: "optional", label: "OpenTofu", state: doc.state === "unknown" ? "warn" : doc.state };
  const worst = doc.roots.find((r) => r.state === doc.state);
  const drift = worst && worst.last_drift;
  if (doc.reason === "drift" && drift && drift.differing !== null) {
    c.value = drift.differing;
    c.unit = "differing";
  } else if (doc.roots.length) {
    c.value = doc.roots.reduce((n, r) => n + r.runs.length, 0);
    c.unit = "runs";
  }
  const times = doc.roots.map((r) => r.newest_run_at).filter(Boolean).sort();
  if (times.length) c.at = times[times.length - 1];
  if (doc.reason) c.reason = doc.reason.slice(0, 24);
  return c;
}

function writeFile(file, body) {
  const tmp = `${file}.tmp.${process.pid}`;
  fs.writeFileSync(tmp, body);
  fs.renameSync(tmp, file);
}

// Writes one run's file, or links the live build's copy when that holds the same bytes: a run never changes,
// and a build every minute would otherwise rewrite every run for ever. Returns true when it was linked.
function writeDetail(file, body, prev) {
  if (prev) {
    try {
      const st = fs.lstatSync(prev);
      if (st.isFile() && st.size === body.length && fs.readFileSync(prev).equals(body)) {
        fs.linkSync(prev, file);
        return true;
      }
    } catch {
      // no earlier copy, or it cannot be linked: write it
    }
  }
  fs.writeFileSync(file, body);
  return false;
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  const out = args.get("out");
  if (!out) {
    warn("usage: collect.mjs --out DIR [--drop DIR] [--interval SECONDS] [--check FILE] [--prev DIR] [--now ISO]");
    return 2;
  }
  const nowIso = iso(args.get("now")) ?? `${new Date().toISOString().slice(0, 19)}Z`;
  const now = Date.parse(nowIso);
  const interval = /^[1-9]\d{0,6}$/.test(args.get("interval") ?? "") ? Number(args.get("interval")) : 60;

  let got;
  try {
    got = collect(args.get("drop") ?? "", now);
  } catch (e) {
    // Never reached in testing. If it is, "unknown" with nothing listed is the honest answer.
    warn(`collection failed: ${e && e.name ? e.name : "error"}`);
    const doc = { source: "failed", state: "unknown", reason: "collect_failed", ignored: 0, roots: [] };
    got = { doc, details: [] };
  }
  const runs = got.doc.roots.reduce((n, r) => n + r.runs.length, 0);
  const doc = {
    schema: SCHEMA,
    generated_at: nowIso,
    interval,
    source: got.doc.source,
    state: got.doc.state,
    reason: got.doc.reason,
    stale_after_hours: STALE_HOURS,
    // False: the verdict above is on this page only, not on / or /status (OPTIONAL_COLLECTORS has no `tofu`).
    status_check: args.get("status-check") !== "no",
    counts: { roots: got.doc.roots.length, runs, ignored: got.doc.ignored },
    roots: got.doc.roots,
  };
  if (got.doc.ignored) warn(`${got.doc.ignored} entries of the drop directory were ignored`);

  try {
    fs.mkdirSync(out, { recursive: true });
    const prev = args.get("prev");
    for (const d of got.details) {
      const name = `runs/${d.root}/${d.id}.json`;
      fs.mkdirSync(`${out}/runs/${d.root}`, { recursive: true });
      writeDetail(`${out}/${name}`, Buffer.from(`${JSON.stringify(d.doc)}\n`), prev ? `${prev}/${name}` : null);
    }
    writeFile(`${out}/tofu.json`, `${JSON.stringify(doc, null, 2)}\n`);
  } catch (e) {
    warn(`could not write to ${out}: ${e && e.code ? e.code : "error"}`);
    return 1;
  }
  if (args.get("check")) {
    try {
      writeFile(args.get("check"), `${JSON.stringify(checkLine(got.doc))}\n`);
    } catch (e) {
      warn(`could not write ${args.get("check")}: ${e && e.code ? e.code : "error"}`);
    }
  }
  process.stdout.write(`count=${runs}\n`);
  return 0;
}

process.exitCode = main();
