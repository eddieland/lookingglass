// Facts about one of this account's own sessions, taken from its transcript: a model name, a permission mode,
// counts, the tool that is running and how many subagent transcripts exist. No dependencies.
//
// A transcript is conversation content. This file reads it by key only: it looks at `type`, `isSidechain`,
// `isMeta`, `permissionMode`, `gitBranch`, `timestamp`, `message.model`, and in `message.content[]` at `type`,
// `name`, `id` and `tool_use_id`. Each value is mapped onto a fixed list (or counted) on the spot. No message
// text, tool input, tool result, path or title is ever copied, kept in the cache or returned. A tool call's id is
// text from the transcript too, so the cache keeps a hash of it. A row is a turn by its keys (`rowSource`,
// `promptSource`), never by what it says.

import crypto from "node:crypto";
import fs from "node:fs";
import { get, int, iso, isObject, isoFromSeconds, oneOf, openChecked, own, readFrom, str } from "./lib.mjs";

const CHUNK = 1024 * 1024;
const LINE_CAP = 4 * 1024 * 1024; // a longer row is skipped unread
const BUDGET = 32 * 1024 * 1024; // bytes of one transcript read in one build; the rest waits for the next
const PENDING_CAP = 32;
const WALK_CAP = 4000;
const WALK_DEPTH = 4;
const RUNNING_S = 60; // a subagent counts as running when its transcript was written this recently
const COUNT_MAX = 1e9;

const MODEL_FAMILIES = "opus|sonnet|haiku|fable|instant";
const RE_MODEL_NEW = new RegExp(`^claude-(${MODEL_FAMILIES})-(\\d{1,2})(?:-(\\d{1,2}))?(?:-\\d{8})?(?:\\[1m\\])?$`);
const RE_MODEL_OLD = new RegExp(`^claude-(\\d{1,2})(?:-(\\d{1,2}))?-(${MODEL_FAMILIES})(?:-\\d{8})?(?:\\[1m\\])?$`);
export const RE_MODEL_OUT = /^(claude-[a-z0-9-]{1,32}|other)$/;

export const MODES = ["default", "acceptEdits", "plan", "bypassPermissions", "auto", "dontAsk", "other"];
export const BRANCH_CLASSES = ["default", "other"];
// `mcp` stands for every mcp__* tool; `other` for any name not listed.
export const TOOLS = [
  "Agent",
  "AskUserQuestion",
  "Bash",
  "BashOutput",
  "Edit",
  "EnterPlanMode",
  "ExitPlanMode",
  "Glob",
  "Grep",
  "KillShell",
  "LSP",
  "Monitor",
  "MultiEdit",
  "NotebookEdit",
  "Read",
  "SendMessage",
  "Skill",
  "Task",
  "TaskCreate",
  "TaskGet",
  "TaskList",
  "TaskOutput",
  "TaskStop",
  "TaskUpdate",
  "TodoWrite",
  "ToolSearch",
  "WebFetch",
  "WebSearch",
  "Workflow",
  "Write",
  "mcp",
  "other",
];

const RE_UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const RE_TOOL_KEY = /^[a-f0-9]{16}$/;
const RE_AGENT_FILE = /^agent-[A-Za-z0-9_-]{1,80}\.jsonl$/;

// "claude-<family>-<n>-<n>" with the date and any suffix dropped, or "other".
export function modelName(v) {
  if (typeof v !== "string" || v.length > 64) return "other";
  let m = RE_MODEL_NEW.exec(v);
  if (m) return `claude-${m[1]}-${m[2]}${m[3] ? `-${m[3]}` : ""}`;
  m = RE_MODEL_OLD.exec(v);
  if (m) return `claude-${m[1]}${m[2] ? `-${m[2]}` : ""}-${m[3]}`;
  return "other";
}

export function toolName(v) {
  if (typeof v !== "string") return "other";
  if (v.startsWith("mcp__")) return "mcp";
  return TOOLS.includes(v) ? v : "other";
}

// What the cache keeps of a tool call's id: enough to pair a result with its call, and none of the id's text.
function toolKey(id) {
  if (typeof id !== "string" || id.length < 1 || id.length > 256) return null;
  return crypto.createHash("sha256").update(id).digest("hex").slice(0, 16);
}

function modeName(v) {
  return MODES.includes(v) ? v : "other";
}

// The branch name is compared here and goes no further.
function branchClass(v) {
  if (typeof v !== "string" || v === "" || v === "HEAD") return null;
  return v === "main" || v === "master" ? "default" : "other";
}

function fresh() {
  return {
    dev: 0,
    ino: 0,
    offset: 0,
    skip: false,
    turns: 0,
    tool_calls: 0,
    model: null,
    mode: null,
    branch: null,
    pending: [],
  };
}

// A cache entry as it may be trusted: the cache file is state on disk, so it is checked like any other input.
export function cleanEntry(e) {
  if (!isObject(e)) return null;
  const out = fresh();
  out.dev = int(get(e, "dev"), 0, Number.MAX_SAFE_INTEGER);
  out.ino = int(get(e, "ino"), 0, Number.MAX_SAFE_INTEGER);
  out.offset = int(get(e, "offset"), 0, Number.MAX_SAFE_INTEGER);
  out.turns = int(get(e, "turns"), 0, COUNT_MAX);
  out.tool_calls = int(get(e, "tool_calls"), 0, COUNT_MAX);
  if ([out.dev, out.ino, out.offset, out.turns, out.tool_calls].includes(null)) return null;
  out.skip = get(e, "skip") === true;
  out.model = str(get(e, "model"), RE_MODEL_OUT);
  out.mode = oneOf(get(e, "mode"), MODES);
  out.branch = oneOf(get(e, "branch"), BRANCH_CLASSES);
  const pending = get(e, "pending");
  if (Array.isArray(pending)) {
    for (const p of pending.slice(0, PENDING_CAP)) {
      const id = str(get(p, "id"), RE_TOOL_KEY);
      const name = oneOf(get(p, "name"), TOOLS);
      if (id && name) out.pending.push({ id, name, since: iso(get(p, "since")) });
    }
  }
  return out;
}

// One transcript row, already parsed. Updates the entry in place.
function row(e, j) {
  if (!isObject(j)) return;
  const type = get(j, "type");
  if (type === "permission-mode") {
    e.mode = modeName(get(j, "permissionMode"));
    return;
  }
  if (get(j, "isSidechain") === true) return;
  const branch = branchClass(get(j, "gitBranch"));
  if (branch) e.branch = branch;
  if (type !== "assistant" && type !== "user") return;
  const message = get(j, "message");
  const content = get(message, "content");
  const blocks = Array.isArray(content) ? content : [];

  if (type === "assistant") {
    const model = modelName(get(message, "model"));
    if (model !== "other" || !e.model) e.model = model;
    for (const b of blocks) {
      if (get(b, "type") !== "tool_use") continue;
      e.tool_calls = Math.min(e.tool_calls + 1, COUNT_MAX);
      const id = toolKey(get(b, "id"));
      if (!id) continue;
      e.pending.push({ id, name: toolName(get(b, "name")), since: iso(get(j, "timestamp")) });
      if (e.pending.length > PENDING_CAP) e.pending.shift();
    }
    return;
  }

  let result = false;
  for (const b of blocks) {
    if (get(b, "type") !== "tool_result") continue;
    result = true;
    const id = toolKey(get(b, "tool_use_id"));
    e.pending = e.pending.filter((p) => p.id !== id);
  }
  if (result || get(j, "isMeta") === true || own(j, "toolUseResult")) return;
  // Rows nobody typed: the echo of a slash command and its output carry `rowSource`, and a background task's
  // notice has a `promptSource` of "system". They are not turns and they interrupt nothing.
  if (own(j, "rowSource") || get(j, "promptSource") === "system") return;
  // A new turn: whatever was still waiting for a result was interrupted.
  e.turns = Math.min(e.turns + 1, COUNT_MAX);
  e.pending = [];
}

// Reads the rows added since the last build. Only whole lines are taken; a half-written last line waits.
function scan(fd, size, e) {
  let pos = e.offset;
  let committed = e.offset;
  let skipping = e.skip;
  let carry = [];
  let carried = 0;
  let spent = 0;
  while (pos < size && spent < BUDGET) {
    const buf = readFrom(fd, pos, Math.min(CHUNK, size - pos));
    if (!buf || buf.length === 0) break;
    spent += buf.length;
    let start = 0;
    for (;;) {
      const nl = buf.indexOf(10, start);
      if (nl === -1) break;
      if (!skipping) {
        const piece = buf.subarray(start, nl);
        const line = carried ? Buffer.concat([...carry, piece]) : piece;
        if (line.length > 1 && line.length <= LINE_CAP) {
          try {
            row(e, JSON.parse(line.toString("utf8")));
          } catch {
            // not JSON: a row this reader has nothing to take from
          }
        }
      }
      skipping = false;
      carry = [];
      carried = 0;
      start = nl + 1;
      committed = pos + start;
    }
    if (!skipping) {
      const tail = buf.subarray(start);
      carry.push(tail);
      carried += tail.length;
      if (carried > LINE_CAP) {
        skipping = true;
        carry = [];
        carried = 0;
      }
    }
    pos += buf.length;
  }
  e.skip = skipping;
  e.offset = skipping ? pos : committed;
}

// Counts the subagent transcripts under DIR: all of them, and those written in the last minute.
function subagents(dir, nowS) {
  let total = 0;
  let running = 0;
  let seen = 0;
  const walk = (d, depth) => {
    let entries;
    try {
      entries = fs.readdirSync(d, { withFileTypes: true });
    } catch {
      return;
    }
    for (const ent of entries) {
      seen += 1;
      if (seen > WALK_CAP) return;
      if (ent.isDirectory()) {
        if (depth < WALK_DEPTH && !ent.name.startsWith(".")) walk(`${d}/${ent.name}`, depth + 1);
      } else if (ent.isFile() && RE_AGENT_FILE.test(ent.name)) {
        total += 1;
        try {
          const st = fs.lstatSync(`${d}/${ent.name}`);
          if (st.isFile() && nowS - st.mtimeMs / 1000 <= RUNNING_S) running += 1;
        } catch {
          // gone since the listing
        }
      }
    }
  };
  walk(dir, 0);
  return { total, running };
}

// Where the transcript of a session started in CWD is kept: the directory is named after the path with every
// character outside A-Z a-z 0-9 turned into "-". The result has no "/" or "." in it, so it cannot leave projects/.
function projectDir(claudeDir, cwd) {
  return `${claudeDir}/projects/${cwd.replace(/[^A-Za-z0-9]/g, "-")}`;
}

// readFacts(CLAUDE_DIR, CWD, SESSION_ID, CACHED_ENTRY, NOW_SECONDS): { entry, facts } or null when the session
// has no transcript this account may read. `entry` is the cache entry to keep for the next build.
export function readFacts(claudeDir, cwd, sessionId, cached, nowS) {
  if (typeof cwd !== "string" || !cwd.startsWith("/") || cwd.length > 1024) return null;
  if (!str(sessionId, RE_UUID)) return null;
  const dir = projectDir(claudeDir, cwd);
  const o = openChecked(`${dir}/${sessionId}.jsonl`);
  if (o.error) return null;
  let e = cleanEntry(cached);
  try {
    if (!e || e.dev !== o.st.dev || e.ino !== o.st.ino || e.offset > o.st.size) e = fresh();
    e.dev = o.st.dev;
    e.ino = o.st.ino;
    scan(o.fd, o.st.size, e);
  } finally {
    try {
      fs.closeSync(o.fd);
    } catch {
      // nothing to do
    }
  }
  const sub = subagents(`${dir}/${sessionId}/subagents`, nowS);
  const last = e.pending.length ? e.pending[e.pending.length - 1] : null;
  return {
    entry: e,
    facts: {
      model: e.model,
      permission_mode: e.mode,
      branch_class: e.branch,
      last_activity: isoFromSeconds(o.st.mtimeMs / 1000),
      current_tool: last ? { name: last.name, since: last.since } : null,
      turns: e.turns,
      tool_calls: e.tool_calls,
      subagents_total: sub.total,
      subagents_running: sub.running,
    },
  };
}
