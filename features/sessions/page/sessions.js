// Draws /sessions (the list) and /sessions/session?id=<8 hex> (one session) from /sessions/sessions.json.
// Read-only: one GET, repeated on an interval. Every string reaches the page through textContent, so nothing in
// sessions.json can become markup. The page helpers are this feature's own copy of the ones in /assets/status.js.
(function () {
  "use strict";

  // Lets the stylesheet tell "still loading" from "JavaScript is off" before the body is drawn.
  document.documentElement.classList.add("lg-js");

  var JSON_URL = "/sessions/sessions.json";
  var DETAIL_URL = "/sessions/session?id=";
  var WORD = { ok: "OK", unknown: "Unknown", stale: "Stale" };
  var ACTIVITY = { working: "working", waiting: "waiting", idle: "idle", ended: "ended" };
  // What the tag reads once the data is stale: the last thing known, said as the past.
  var ACTIVITY_WAS = { working: "was working", waiting: "was waiting", idle: "was idle", ended: "ended" };
  var SHOWN = ["working", "waiting", "idle"]; // what a live session may be; any other word is no tag
  var KIND = { interactive: "Interactive", background: "Background", other: "Other" };
  var MODE = {
    default: "default",
    acceptEdits: "accept edits",
    plan: "plan",
    bypassPermissions: "bypass permissions",
    auto: "auto",
    dontAsk: "do not ask",
    other: "other",
  };
  var RE_ID = /^[a-f0-9]{8}$/;
  var RE_WORD = /^[A-Za-z0-9][A-Za-z0-9._-]{0,39}$/;
  var FETCH_TIMEOUT = 10000;
  var TICK = 5000;
  var ENDED_SHOWN = 10;
  var DEPTH_PHONE = 4;
  var DEPTH_WIDE = 8;

  var page = "list";
  var wanted = null; // the id in the address, when it is well formed
  var allEnded = false;
  var data = null; // the last good sessions.json
  var failed = false; // the last fetch did not produce one
  var skew = 0; // browser clock minus server clock
  var busy = false;
  var timer = 0;
  var wide = typeof matchMedia === "function" ? matchMedia("(min-width: 600px)") : null;

  function $(sel, root) {
    return (root || document).querySelector(sel);
  }
  function el(tag, cls, text) {
    var e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text != null) e.textContent = text;
    return e;
  }
  // Writes only on change: the title panel is a live region, and an unchanged sentence must not be announced again.
  function setText(node, text) {
    if (node && node.textContent !== text) node.textContent = text;
  }
  function setState(node, state) {
    if (node.dataset.state !== state) node.dataset.state = state;
  }

  function now() {
    return Date.now() - skew;
  }
  function ms(t) {
    var n = typeof t === "string" ? Date.parse(t) : NaN;
    return isNaN(n) ? null : n;
  }
  function plural(n, one, many) {
    return n === 1 ? one : many;
  }
  function pad(n) {
    return (n < 10 ? "0" : "") + n;
  }
  function age(t) {
    var s = Math.max(0, Math.round((now() - t) / 1000));
    if (s < 90) return s + " s ago";
    var m = Math.round(s / 60);
    if (m < 90) return m + " min ago";
    var h = Math.round(m / 60);
    if (h < 36) return h + " h ago";
    return Math.round(h / 24) + " d ago";
  }
  // Browser zone, 24-hour, with the date once it is not today.
  function clock(t) {
    var d = new Date(t);
    var hm = pad(d.getHours()) + ":" + pad(d.getMinutes());
    if (d.toDateString() === new Date().toDateString()) return hm;
    return d.getDate() + " " + d.toLocaleString("en", { month: "short" }) + " " + hm;
  }
  function when(iso) {
    var t = ms(iso);
    return t == null ? "" : age(t) + " · " + clock(t);
  }
  // A length of time: "40 s", "4 min", "2 h 10 min", "3 d 4 h".
  function span(s) {
    s = Math.max(0, Math.round(s));
    if (s < 90) return s + " s";
    var d = Math.floor(s / 86400);
    var h = Math.floor((s % 86400) / 3600);
    var m = Math.floor((s % 3600) / 60);
    if (d) return d + " d " + h + " h";
    if (h) return h + " h " + m + " min";
    return m + " min";
  }
  // The same, in one unit, for a narrow column: "40 s", "4 min", "7 h", "3 d".
  function brief(s) {
    s = Math.max(0, Math.round(s));
    if (s < 90) return s + " s";
    var m = Math.round(s / 60);
    if (m < 90) return m + " min";
    var h = Math.round(m / 60);
    if (h < 36) return h + " h";
    return Math.round(h / 24) + " d";
  }
  // How long something had lasted at the moment the data speaks for (see ref).
  function since(iso) {
    var t = ms(iso);
    return t == null ? "" : span((ref() - t) / 1000);
  }
  function memory(kb) {
    if (kb < 1024) return kb + " KB";
    var mb = kb / 1024;
    if (mb < 1000) return Math.round(mb) + " MB";
    return (mb / 1024).toFixed(1) + " GB";
  }
  function percent(v) {
    return (v < 10 ? Math.round(v * 10) / 10 : Math.round(v)) + " %";
  }
  function join(parts) {
    return parts
      .filter(function (p) {
        return p;
      })
      .join(" · ");
  }

  // ---- what the page will draw ---------------------------------------------------------------------------------

  function isObject(x) {
    return x !== null && typeof x === "object" && !Array.isArray(x);
  }
  function text(x) {
    return typeof x === "string" ? x : null;
  }
  function count(x) {
    return typeof x === "number" && isFinite(x) && x >= 0 ? x : 0;
  }
  function word(x) {
    return typeof x === "string" && RE_WORD.test(x) ? x : null;
  }
  function list(a) {
    return Array.isArray(a) ? a.filter(isObject) : [];
  }
  function cleanNode(n, depth) {
    return {
      exe: word(n.exe) || "other",
      elapsed_s: count(n.elapsed_s),
      cpu_pct: count(n.cpu_pct),
      rss_kb: count(n.rss_kb),
      children:
        depth < 12
          ? list(n.children).map(function (c) {
              return cleanNode(c, depth + 1);
            })
          : [],
    };
  }
  function cleanSession(s) {
    var totals = isObject(s.totals) ? s.totals : {};
    var counts = isObject(s.counts) ? s.counts : null;
    var tool = isObject(s.current_tool) && word(s.current_tool.name) ? s.current_tool : null;
    return {
      id: s.id,
      headless: s.headless === true,
      kind: Object.prototype.hasOwnProperty.call(KIND, s.kind) ? s.kind : null,
      activity: SHOWN.indexOf(s.activity) >= 0 ? s.activity : "unknown",
      activity_since: text(s.activity_since),
      started: text(s.started),
      pid: typeof s.pid === "number" && isFinite(s.pid) ? s.pid : null,
      version: text(s.version),
      project: word(s.project),
      branch_class: s.branch_class === "default" || s.branch_class === "other" ? s.branch_class : null,
      model: word(s.model),
      permission_mode: Object.prototype.hasOwnProperty.call(MODE, s.permission_mode) ? s.permission_mode : null,
      last_activity: text(s.last_activity),
      tool: tool ? { name: tool.name, since: text(tool.since) } : null,
      counts: counts
        ? {
            turns: count(counts.turns),
            tool_calls: count(counts.tool_calls),
            subagents_total: count(counts.subagents_total),
            subagents_running: count(counts.subagents_running),
          }
        : null,
      procs: count(totals.procs) || 1,
      rss_kb: count(totals.rss_kb),
      cpu_pct: count(totals.cpu_pct),
      truncated: s.truncated === true,
      tree: cleanNode(isObject(s.tree) ? s.tree : {}, 1),
    };
  }
  // Keeps what the page can draw and repairs the rest, so one odd field never blanks the page.
  // Returns null when the document is not a sessions.json at all.
  function clean(d) {
    if (!isObject(d) || ms(d.generated_at) == null) return null;
    var sources = isObject(d.sources) ? d.sources : {};
    var groups = list(d.groups).map(function (g) {
      return {
        account: text(g.account) || "",
        own: g.own === true,
        sessions: list(g.sessions)
          .filter(function (s) {
            return RE_ID.test(s.id);
          })
          .map(cleanSession),
      };
    });
    var n = 0;
    var working = 0;
    var waiting = 0;
    var known = 0;
    groups.forEach(function (g) {
      g.sessions.forEach(function (s) {
        n += 1;
        if (s.activity === "working") working += 1;
        if (s.activity === "waiting") waiting += 1;
        if (s.activity !== "unknown") known += 1;
      });
    });
    return {
      generated_at: d.generated_at,
      interval: typeof d.interval === "number" && d.interval > 0 ? d.interval : 15,
      ps: sources.ps === "ok",
      registry: sources.registry !== "rejected",
      truncated: d.truncated === true,
      n: n,
      working: working,
      waiting: waiting,
      known: known,
      groups: groups,
      ended: list(d.ended)
        .filter(function (e) {
          return RE_ID.test(e.id);
        })
        .map(function (e) {
          return {
            id: e.id,
            account: text(e.account) || "",
            headless: e.headless === true,
            kind: Object.prototype.hasOwnProperty.call(KIND, e.kind) ? e.kind : null,
            started: text(e.started),
            last_seen: text(e.last_seen),
            first_missing: text(e.first_missing),
          };
        }),
    };
  }

  function isStale() {
    return failed || !data || now() - ms(data.generated_at) > 3 * data.interval * 1000;
  }
  // The badge is the health of the data, never of a session.
  function health() {
    if (isStale()) return "stale";
    return data.ps && data.registry ? "ok" : "unknown";
  }
  function badge(old, state) {
    var b = old || el("span", "lg-badge");
    setText(b, WORD[state]);
    setState(b, state);
    return b;
  }
  // The moment a length of time is measured to: now, or the time of the data once it is stale. A stale page must
  // not go on counting ("working for 3 h") as if it still knew.
  function ref() {
    return data && isStale() ? ms(data.generated_at) : now();
  }
  function asOf() {
    return data && isStale() ? " as of " + clock(ms(data.generated_at)) : "";
  }
  function tag(activity) {
    var t = el("span", "lgs-tag", (isStale() ? ACTIVITY_WAS : ACTIVITY)[activity]);
    t.dataset.activity = activity;
    return t;
  }
  function title(s) {
    return s.project || (s.headless ? "Headless run" : "Interactive session");
  }
  function find(id) {
    var hit = null;
    data.groups.forEach(function (g) {
      g.sessions.forEach(function (s) {
        if (s.id === id) hit = { session: s, group: g };
      });
    });
    return hit;
  }

  // ---- shared regions ------------------------------------------------------------------------------------------

  function freshness() {
    if (!data) return "The page could not read sessions.json.";
    return (isStale() ? "Last update " : "Updated ") + when(data.generated_at);
  }

  function notice() {
    var n = $("[data-lgs-notice]");
    if (!n) return;
    var key = "";
    if (data && !failed && isStale()) key = "stale " + clock(ms(data.generated_at));
    else if (data && !isStale() && !data.ps) key = "ps";
    else if (data && !isStale() && !data.registry) key = "registry";
    if (key && n.dataset.key !== key) {
      n.textContent = "";
      if (key === "ps") {
        n.append("The last build could not read the process table, so no session can be listed.");
      } else if (key === "registry") {
        n.append("A session status file failed a safety check and was not read, so a session may show no status.");
      } else {
        n.append(
          "The sessions updater has not written since " +
            clock(ms(data.generated_at)) +
            ". What is shown is the last it recorded. Run ",
          el("code", null, "./lookingglass doctor"),
          " on the box.",
        );
      }
    }
    n.dataset.key = key;
    n.hidden = !key;
  }

  function meta() {
    if (!data) return;
    document.querySelectorAll(".lgs-interval").forEach(function (n) {
      setText(n, String(data.interval));
    });
  }

  // Swaps the drawn rows in only when they differ, and keeps the keyboard's place on a link that is still there.
  function swap(root, frag) {
    var next = el("div");
    next.append(frag);
    if (next.innerHTML === root.innerHTML) return;
    var active = document.activeElement;
    var href = active && root.contains(active) ? active.getAttribute("href") : null;
    root.replaceChildren.apply(root, Array.prototype.slice.call(next.childNodes));
    if (!href) return;
    Array.prototype.some.call(root.querySelectorAll("a"), function (a) {
      if (a.getAttribute("href") !== href) return false;
      a.focus();
      return true;
    });
  }

  function group(heading) {
    var sec = el("section", "lg-group");
    sec.append(el("h2", null, heading));
    return sec;
  }
  function facts(rows) {
    var dl = el("dl", "lgs-facts");
    rows.forEach(function (r) {
      if (!r[1]) return;
      var row = el("div");
      row.append(el("dt", null, r[0]), el("dd", null, r[1]));
      dl.append(row);
    });
    return dl;
  }
  function figures(items) {
    var box = el("div", "lgs-figs");
    items.forEach(function (it) {
      var f = el("p", "lgs-fig");
      f.append(el("span", "k", it[0]), el("span", "l", it[1]));
      box.append(f);
    });
    return box;
  }

  // ---- the list ------------------------------------------------------------------------------------------------

  function sentence(state) {
    if (failed && !data) return "Sessions are unavailable";
    if (state === "stale") return failed ? "Sessions are unavailable" : "Sessions are stale";
    if (!data.ps) return "Sessions could not be read";
    if (data.n === 0) return "No Claude sessions are running";
    var s = data.n + plural(data.n, " session", " sessions");
    if (!data.known) return s;
    s += ", " + (data.working ? data.working : "none") + " working";
    return data.waiting ? s + ", " + data.waiting + " waiting" : s;
  }

  function row(href, name, id, v, t, activity, cls) {
    var li = el("li", "lgs-item");
    var a = el("a", "lgs-row" + (cls ? " " + cls : ""));
    a.href = href;
    var n = el("span", "n");
    n.append(el("span", "lgs-name", name), el("code", null, id));
    var m = el("span", "m");
    if (v) m.append(el("span", "v", v));
    if (t) m.append(el("span", "t", t));
    a.append(n, m);
    if (activity) a.append(tag(activity));
    li.append(a);
    return li;
  }

  function sessionRow(s) {
    var size = join([
      s.procs + plural(s.procs, " process", " processes"),
      memory(s.rss_kb),
      percent(s.cpu_pct) + " CPU",
    ]);
    var started = ms(s.started);
    return row(
      DETAIL_URL + s.id,
      title(s),
      s.id,
      size,
      started == null ? "" : (isStale() ? "was up " : "up ") + brief((ref() - started) / 1000),
      s.activity === "unknown" ? null : s.activity,
    );
  }

  function endedRow(e, withAccount) {
    var a = ms(e.started);
    var b = ms(e.last_seen);
    var end = ms(e.first_missing);
    return row(
      DETAIL_URL + e.id,
      e.headless ? "Headless run" : "Interactive session",
      e.id,
      join([withAccount ? e.account : "", a != null && b != null ? "ran " + span((b - a) / 1000) : ""]),
      end == null ? "" : "ended about " + clock(end),
      null,
      "lgs-ended",
    );
  }

  function drawList() {
    var box = $(".lg-verdict");
    var h = $("h1", box);
    var fresh = $(".lg-fresh", box);
    var old = $(".lg-badge", box);
    if (!data && !failed) return;
    var state = health();
    setState(box, state);
    setText(h, sentence(state));
    if (!old) h.after(badge(null, state));
    else badge(old, state);
    setText(fresh, freshness());

    var root = $("#lgs-groups");
    if (!root || !data) return;
    var frag = document.createDocumentFragment();
    if (data.ps) {
      data.groups.forEach(function (g) {
        var sec = group(g.account);
        var ul = el("ul", "lg-list");
        g.sessions.forEach(function (s) {
          ul.append(sessionRow(s));
        });
        if (!g.sessions.length) ul.append(el("li", "lgs-none", "No sessions running"));
        sec.append(ul);
        if (!g.own) sec.append(el("p", "lgs-note", "Processes only. Status is not available for this account."));
        frag.append(sec);
      });
      if (data.truncated) {
        frag.append(el("p", "lgs-note", "More sessions are running than this page lists."));
      }
    }
    if (data.ended.length) {
      var sec = group("Finished in the last 24 h");
      var ul = el("ul", "lg-list");
      var shown = allEnded ? data.ended : data.ended.slice(0, ENDED_SHOWN);
      shown.forEach(function (e) {
        ul.append(endedRow(e, data.groups.length > 1));
      });
      if (shown.length < data.ended.length) {
        var li = el("li", "lgs-item");
        var more = el("a", "lgs-more", "+" + (data.ended.length - shown.length) + " more");
        more.href = "/sessions?ended=all";
        li.append(more);
        ul.append(li);
      }
      sec.append(ul);
      frag.append(sec);
    }
    swap(root, frag);
  }

  // ---- one session ---------------------------------------------------------------------------------------------

  function descendants(node) {
    return node.children.reduce(function (n, c) {
      return n + 1 + descendants(c);
    }, 0);
  }
  function proc(node) {
    var r = el("div", "lgs-proc");
    r.append(
      el("code", null, node.exe),
      el("span", null, brief(node.elapsed_s)),
      el("span", null, percent(node.cpu_pct)),
      el("span", null, memory(node.rss_kb)),
    );
    return r;
  }
  function branch(node, depth, max) {
    var li = el("li");
    li.append(proc(node));
    if (!node.children.length) return li;
    if (depth >= max) {
      li.append(el("p", "lgs-deeper", "+" + descendants(node) + " deeper"));
      return li;
    }
    var ul = el("ul");
    node.children.forEach(function (c) {
      ul.append(branch(c, depth + 1, max));
    });
    li.append(ul);
    return li;
  }
  function tree(s) {
    var panel = el("div", "lgs-tree");
    var head = el("div", "lgs-proc lgs-head");
    ["Process", "Age", "CPU", "Memory"].forEach(function (label) {
      head.append(el("span", null, label));
    });
    var ul = el("ul");
    ul.append(branch(s.tree, 1, wide && wide.matches ? DEPTH_WIDE : DEPTH_PHONE));
    panel.append(head, ul);
    return panel;
  }

  // The sentence under a session's name. A time in a state is the registry's own, or it is not given: the age of
  // the process is not how long the session has been working.
  function status(s, own) {
    var stale = isStale();
    var held = since(s.activity_since);
    var length = held ? " for " + held : "";
    if (s.activity === "working") {
      var write = ms(s.last_activity);
      return (
        join([
          (stale ? "Was working" : "Working") + length,
          stale || write == null ? "" : "last write " + age(write),
        ]) + asOf()
      );
    }
    if (s.activity === "waiting") return (stale ? "Was waiting" : "Waiting") + " for an answer" + length + asOf();
    if (s.activity === "idle") return (stale ? "Was idle" : "Idle") + length + asOf();
    return (
      "Running for " +
      span(s.tree.elapsed_s) +
      asOf() +
      (own ? ". No status is recorded for this session." : ". Status is not available for this account.")
    );
  }

  function head(name, activity, sub, state) {
    var box = $(".lg-verdict");
    var h = $("h1", box);
    setState(box, state);
    setText(h, name);
    var marks = $(".lgs-marks", box);
    if (!marks) {
      marks = el("p", "lgs-marks");
      h.after(marks);
    }
    var want = (activity || "") + "/" + state + "/" + isStale();
    if (marks.dataset.key !== want) {
      marks.dataset.key = want;
      marks.replaceChildren();
      if (activity) marks.append(tag(activity));
      if (state !== "ok") marks.append(badge(null, state));
    }
    setText($(".lgs-sub", box), sub);
    setText($(".lg-fresh", box), freshness());
  }

  function drawSession() {
    if (!data && !failed) return;
    var root = $("#lgs-detail");
    var state = health();
    if (!data) {
      head("Sessions are unavailable", null, "", state);
      return;
    }
    var frag = document.createDocumentFragment();
    var hit = wanted ? find(wanted) : null;
    var ended = wanted
      ? data.ended.filter(function (e) {
          return e.id === wanted;
        })[0]
      : null;
    if (hit) {
      var s = hit.session;
      var doing = s.activity === "unknown" ? null : s.activity;
      head(s.project || "Session " + s.id, doing, status(s, hit.group.own), state);
      if (s.counts) {
        var stale = isStale();
        var write = ms(s.last_activity);
        var active = s.counts.subagents_running + " active in the ";
        var nowSec = group(stale ? "As of " + clock(ms(data.generated_at)) : "Right now");
        nowSec.append(
          facts([
            ["Tool running", s.tool ? join([s.tool.name, s.tool.since ? "for " + since(s.tool.since) : ""]) : "None"],
            ["Subagents", s.counts.subagents_total ? active + (stale ? "minute before" : "last minute") : ""],
            ["Last write", write == null ? "" : stale ? clock(write) : when(s.last_activity)],
          ]),
        );
        var soFar = group("So far");
        soFar.append(
          figures([
            [String(s.counts.turns), plural(s.counts.turns, "turn", "turns")],
            [String(s.counts.tool_calls), plural(s.counts.tool_calls, "tool call", "tool calls")],
            [String(s.counts.subagents_total), plural(s.counts.subagents_total, "subagent", "subagents")],
          ]),
        );
        frag.append(nowSec, soFar);
      }
      var procs = group("Processes");
      procs.append(
        figures([
          [String(s.procs), plural(s.procs, "process", "processes")],
          [memory(s.rss_kb), "memory"],
          [percent(s.cpu_pct), "CPU"],
        ]),
        tree(s),
      );
      if (s.truncated) procs.append(el("p", "lgs-note", "The tree was cut at 128 processes or 8 levels."));
      frag.append(procs);
      // What the session is comes last: it does not change, and what it is doing is what the page is opened for.
      var about = group("Session");
      about.append(
        facts([
          ["Account", hit.group.account],
          ["Id", s.project ? s.id : ""],
          ["Started", when(s.started)],
          ["Model", s.model],
          ["Permission mode", s.permission_mode ? MODE[s.permission_mode] : ""],
          ["Branch", s.branch_class ? (s.branch_class === "default" ? "the default branch" : "another branch") : ""],
          ["Root pid", s.pid == null ? "" : String(s.pid)],
          ["Kind", s.kind ? KIND[s.kind] : ""],
          ["Terminal", s.headless ? "none (headless)" : "attached"],
          ["Version", s.version],
        ]),
      );
      frag.append(about);
    } else if (ended) {
      var a = ms(ended.started);
      var b = ms(ended.last_seen);
      var end = ms(ended.first_missing);
      head(
        "Session " + ended.id,
        "ended",
        join([
          end == null ? "" : "Ended about " + clock(end),
          a != null && b != null ? "ran " + span((b - a) / 1000) : "",
        ]),
        state,
      );
      var was = group("Session");
      was.append(
        facts([
          ["Account", ended.account],
          ["Kind", ended.kind ? KIND[ended.kind] : ""],
          ["Terminal", ended.headless ? "none (headless)" : "attached"],
          ["Started", when(ended.started)],
          ["Last seen", when(ended.last_seen)],
          ["First missing", when(ended.first_missing)],
        ]),
      );
      frag.append(was);
    } else {
      // Also the answer to a malformed id, which is never shown back. With no process table the page does not
      // know whether the session is running, and says that instead.
      head(
        data.ps ? "This session is not listed" : "Sessions could not be read",
        null,
        data.ps ? "It has ended, or the link is wrong. Finished sessions are kept for 24 hours." : "",
        state,
      );
    }
    swap(root, frag);
  }

  // ---- loading -------------------------------------------------------------------------------------------------

  function render() {
    if (page === "session") drawSession();
    else drawList();
    notice();
    meta();
  }

  var FEATURE = "sessions";
  var live = false; // the event stream is open: it says when to fetch, and the timer is only a fallback
  var LIVE_POLL = 300; // seconds between fetches while the stream is open

  // The Rust server's event stream (design/live.md) says when this feature's build has published, so the page
  // fetches then instead of on a timer. Where there is none (Caddy answers 404, or 503 when too many are open) the
  // browser gives up on it and the timer goes on as before.
  function listen() {
    if (typeof EventSource !== "function") return;
    var events;
    try {
      events = new EventSource("/api/v1/events");
    } catch (e) {
      return;
    }
    events.addEventListener("open", function () {
      live = true;
      schedule();
    });
    events.addEventListener("error", function () {
      if (!live) return;
      live = false;
      schedule();
    });
    events.addEventListener("build", function (e) {
      var line = null;
      try {
        line = JSON.parse(e.data);
      } catch (err) {
        return;
      }
      if (line && line.feature === FEATURE && !document.hidden) load();
    });
  }

  function schedule() {
    clearTimeout(timer);
    var s = live ? LIVE_POLL : data ? Math.min(Math.max(data.interval, 5), 3600) : 15;
    timer = setTimeout(function () {
      if (!document.hidden) load();
    }, s * 1000);
  }

  function load() {
    if (busy) return;
    busy = true;
    var ctl = typeof AbortController === "function" ? new AbortController() : null;
    var giveUp = setTimeout(function () {
      if (ctl) ctl.abort();
    }, FETCH_TIMEOUT);
    var sent = Date.now();
    fetch(JSON_URL, { cache: "no-store", signal: ctl ? ctl.signal : undefined })
      .then(function (r) {
        if (!r.ok) throw new Error("status " + r.status);
        var served = r.headers ? Date.parse(r.headers.get("Date") || "") : NaN;
        return r.json().then(function (d) {
          var good = clean(d);
          if (!good) throw new Error("not a sessions document");
          // The Date header has one-second resolution; ignore a difference that small.
          var off = isNaN(served) ? 0 : (sent + Date.now()) / 2 - served;
          skew = Math.abs(off) > 5000 ? off : 0;
          data = good;
          failed = false;
        });
      })
      .catch(function () {
        failed = true;
      })
      .then(function () {
        clearTimeout(giveUp);
        busy = false;
        render();
        schedule();
      });
  }

  function start() {
    page = document.body.dataset.lgsPage === "session" ? "session" : "list";
    var query = new URLSearchParams(location.search);
    var id = query.get("id");
    wanted = typeof id === "string" && RE_ID.test(id) ? id : null;
    allEnded = query.get("ended") === "all";
    load();
    listen();
    setInterval(function () {
      if (!document.hidden) render();
    }, TICK);
    if (wide && wide.addEventListener) wide.addEventListener("change", render);
    document.addEventListener("visibilitychange", function () {
      if (document.hidden) return;
      render();
      load();
    });
  }

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", start);
  else start();
})();
