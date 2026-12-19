// Resolves a feature.toml the way the shell resolves its manifest, for the parity check in tests/core.sh:
// `node tests/manifest-parity.mjs <feature.toml>` prints KEY=value for each manifest key, with the config keys taken
// from the environment, as the core exports them. It reads the strict subset of TOML that
// features/notes/feature.toml describes and refuses anything else, including a key it does not know. It goes at
// PR 18 with the manifests (design/rust.md); the Rust loader reads the same files as TOML.
import { readFileSync } from "node:fs";

const KEYS = ["NAME", "ROUTE", "BUILD", "INTERVAL", "TITLE", "SUMMARY", "CSP", "SLASH", "ROOT_FILES", "FINGERPRINT",
  "TIMEOUT", "ENABLED"];
const KNOWN = new Set(["name", "route", "build", "interval", "title", "summary", "csp", "slash", "root_files",
  "fingerprint", "timeout", "enabled_if"]);

const file = process.argv[2];
const die = (msg) => {
  process.stderr.write(`manifest-parity: ${file}: ${msg}\n`);
  process.exit(1);
};

const STRING = /^"(?:[^"\\\n]|\\["\\])*"$/;
const INT = /^(0|[1-9][0-9]*)$/;
const str = (t) => JSON.parse(t);

// value TEXT: a string, a whole number, an array of strings or an inline table of strings and whole numbers.
function value(t) {
  t = t.trim();
  if (STRING.test(t)) return str(t);
  if (INT.test(t)) return Number(t);
  if (t.startsWith("[") && t.endsWith("]")) {
    const items = [];
    let rest = t.slice(1, -1).trim();
    while (rest) {
      const m = rest.match(/^("(?:[^"\\\n]|\\["\\])*")\s*(,\s*|$)/);
      if (!m) die(`not an array of strings: ${t}`);
      items.push(str(m[1]));
      rest = rest.slice(m[0].length);
    }
    return items;
  }
  if (t.startsWith("{") && t.endsWith("}")) {
    const table = {};
    for (const part of t.slice(1, -1).split(",")) {
      const m = part.trim().match(/^([a-z_]+)\s*=\s*(.+)$/);
      if (!m) die(`not an inline table: ${t}`);
      const v = m[2].trim();
      if (!STRING.test(v) && !INT.test(v)) die(`an inline table holds strings and whole numbers: ${t}`);
      table[m[1]] = value(v);
    }
    return table;
  }
  return die(`not a value this subset reads: ${t}`);
}

const doc = {};
const lines = readFileSync(file, "utf8").split("\n");
for (let i = 0; i < lines.length; i++) {
  let line = lines[i];
  if (/^\s*(#.*)?$/.test(line)) continue;
  const m = line.match(/^([a-z_]+) = (.*)$/);
  if (!m) die(`line ${i + 1} is not 'key = value'`);
  let text = m[2];
  // An array may run over several lines, with a comma after its last item.
  if (text === "[") {
    const items = [];
    for (i++; i < lines.length && lines[i] !== "]"; i++) {
      const item = lines[i].trim().replace(/,$/, "");
      if (!STRING.test(item)) die(`line ${i + 1} is not one string of an array`);
      items.push(item);
    }
    if (i >= lines.length) die("an array is not closed");
    text = `[${items.join(", ")}]`;
  }
  if (!KNOWN.has(m[1])) die(`'${m[1]}' is not a feature key`);
  if (m[1] in doc) die(`'${m[1]}' is set twice`);
  doc[m[1]] = value(text);
}

const env = process.env;
let interval = doc.interval;
if (typeof interval === "object") {
  const raw = env[interval.key] ?? "";
  interval = /^[1-9][0-9]*$/.test(raw) ? Number(raw) : interval.default;
  if (doc.interval.min !== undefined && interval < doc.interval.min) interval = doc.interval.min;
}
const resolved = {
  NAME: doc.name ?? "",
  ROUTE: doc.route ?? "",
  BUILD: doc.build ?? "",
  INTERVAL: interval ?? "",
  TITLE: doc.title ?? "",
  SUMMARY: doc.summary ?? "",
  CSP: (doc.csp ?? []).join("; "),
  SLASH: doc.slash ?? "redirect",
  ROOT_FILES: (doc.root_files ?? []).join(" "),
  FINGERPRINT: doc.fingerprint ?? "",
  TIMEOUT: doc.timeout ?? 900,
  ENABLED: doc.enabled_if === undefined || (env[doc.enabled_if] ?? "") !== "" ? "yes" : "no",
};
for (const k of KEYS) process.stdout.write(`${k}=${resolved[k]}\n`);
