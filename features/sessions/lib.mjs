// Small helpers shared by sanitize.mjs and facts.mjs. No dependencies.
// Every file read here is treated as hostile: it is opened without following a link, checked on the open
// descriptor, and read up to a cap.

import fs from "node:fs";

export const own = (o, k) => Object.prototype.hasOwnProperty.call(o, k);
export const isObject = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
export const get = (o, k) => (isObject(o) && own(o, k) ? o[k] : undefined);
export const str = (v, re) => (typeof v === "string" && re.test(v) ? v : null);
export const oneOf = (v, list) => (typeof v === "string" && list.includes(v) ? v : null);

const RE_ISO = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d{1,9})?Z$/;

// An ISO-8601 UTC time, normalised to whole seconds, or null. Rejects dates that do not exist.
export function iso(v) {
  if (typeof v !== "string" || !RE_ISO.test(v)) return null;
  const ms = Date.parse(v);
  if (!Number.isFinite(ms)) return null;
  const out = new Date(ms).toISOString().slice(0, 19);
  return out === v.slice(0, 19) ? `${out}Z` : null;
}

// Seconds since the epoch as an ISO time, or null when out of range (2001 to 2100).
export function isoFromSeconds(s) {
  if (typeof s !== "number" || !Number.isFinite(s) || s < 978307200 || s > 4102444800) return null;
  return `${new Date(Math.floor(s) * 1000).toISOString().slice(0, 19)}Z`;
}

// An integer in [min, max], or null. Never a string, a float or a boolean.
export function int(v, min, max) {
  return typeof v === "number" && Number.isInteger(v) && v >= min && v <= max ? v : null;
}

// A finite number in [min, max] rounded to one decimal, or null.
export function num1(v, min, max) {
  if (typeof v !== "number" || !Number.isFinite(v) || v < min || v > max) return null;
  return Math.round(v * 10) / 10;
}

function close(fd) {
  try {
    fs.closeSync(fd);
  } catch {
    // nothing to do
  }
}

// Opens FILE for reading without following a link and checks the open descriptor: a regular file, owned by
// this account, with one link. Returns { fd, st }, or { error: "absent" } when there is no such file, or
// { error: "rejected" } for anything else. The caller closes fd.
export function openChecked(file) {
  let fd;
  try {
    fd = fs.openSync(file, fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW | fs.constants.O_NONBLOCK);
  } catch (e) {
    return { error: e && e.code === "ENOENT" ? "absent" : "rejected" };
  }
  try {
    const st = fs.fstatSync(fd);
    if (!st.isFile() || st.uid !== process.getuid() || st.nlink !== 1) {
      close(fd);
      return { error: "rejected" };
    }
    return { fd, st };
  } catch {
    close(fd);
    return { error: "rejected" };
  }
}

// Reads up to CAP bytes of an open descriptor from POSITION. Null on a read error.
export function readFrom(fd, position, cap) {
  try {
    const buf = Buffer.alloc(cap);
    let n = 0;
    while (n < cap) {
      const got = fs.readSync(fd, buf, n, cap - n, position + n);
      if (got === 0) break;
      n += got;
    }
    return buf.subarray(0, n);
  } catch {
    return null;
  }
}

// The object in a small JSON file that passes openChecked, as { obj }, or { error } as openChecked gives it.
// A file over CAP bytes, bad UTF-8, bad JSON or a JSON value that is not an object is "rejected".
export function readSmallJson(file, cap) {
  const o = openChecked(file);
  if (o.error) return o;
  try {
    if (o.st.size > cap) return { error: "rejected" };
    const bytes = readFrom(o.fd, 0, cap + 1);
    if (!bytes || bytes.length > cap) return { error: "rejected" };
    const obj = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
    return isObject(obj) ? { obj } : { error: "rejected" };
  } catch {
    return { error: "rejected" };
  } finally {
    close(o.fd);
  }
}

// A directory this account owns that nobody else can write, named without a link: "ok", "missing" or "rejected".
export function privateDir(dir) {
  try {
    const st = fs.lstatSync(dir);
    if (!st.isDirectory() || st.uid !== process.getuid() || (st.mode & 0o022) !== 0) return "rejected";
    return "ok";
  } catch (e) {
    return e && e.code === "ENOENT" ? "missing" : "rejected";
  }
}

// Replaces FILE with the JSON of DOC in one rename. Throws when it cannot.
export function writeJson(file, doc) {
  const tmp = `${file}.tmp.${process.pid}`;
  try {
    fs.writeFileSync(tmp, `${JSON.stringify(doc, null, 2)}\n`, { mode: 0o600 });
    fs.renameSync(tmp, file);
  } catch (e) {
    try {
      fs.unlinkSync(tmp);
    } catch {
      // nothing to do
    }
    throw e;
  }
}
