// Draws /tofu (the list) and /tofu/run (one run) from /tofu.json and /tofu/runs/<root>/<id>.json.
// Read-only: GET requests to this portal and nothing else. Every string reaches the page through textContent, so
// an address or a value from a plan can never become markup. The only elements made here that can be activated
// are links, and every link points inside /tofu.
// The helpers at the top are a copy of the ones in /assets/status.js (design/visibility.md, "Build plan").
(function () {
  "use strict";

  // Lets the stylesheet tell "still loading" from "JavaScript is off" before the body is drawn.
  document.documentElement.classList.add("lg-js");

  var WORD = { ok: "OK", warn: "Warning", fail: "Failing", unknown: "Unknown", stale: "Stale" };
  var KIND = { plan: "Plan", apply: "Apply", drift: "Drift check" };
  var ACTION = {
    create: "Create",
    update: "Update",
    delete: "Destroy",
    replace: "Replace",
    read: "Read",
    import: "Import",
    forget: "Forget",
  };
  var ORDER = { delete_then_create: "delete, then create", create_then_delete: "create, then delete" };
  var RE_ROOT = /^[a-z0-9][a-z0-9._-]{0,63}$/;
  var RE_ID = /^[0-9]{8}T[0-9]{6}Z-(plan|apply|drift)-[0-9a-f]{7}$/;
  var RE_INDEX = /^(0|[1-9][0-9]{0,3})$/;
  var FETCH_TIMEOUT = 10000;
  var TICK = 10000;
  var TYPES_SHOWN = 20;
  // Attribute rows drawn on one page. A run may hold 500 resources of 200 attributes each; past this many rows
  // a resource shows a link to a page of its own instead.
  var ATTR_BUDGET = 1200;
  // A run with more resources than this opens as an index, one line a resource, grouped by what happens to it.
  var INDEX_OVER = 50;
  // The order of that index and of the panels: what goes away first.
  var GROUPS = ["delete", "replace", "create", "update", "import", "forget", "read"];
  // Strings shorter than this are compared by eye; in longer ones the part that differs is marked.
  var MARK_OVER = 40;

  var page = "";
  var data = null; // the last good tofu.json
  var failed = false; // the last fetch did not produce one
  var skew = 0; // browser clock minus server clock, so a wrong phone clock does not read as stale
  var drawn = ""; // what the list was last built from: it is rebuilt only when this changes
  var busy = false;
  var timer = 0;
  var run = null; // /tofu/run: the run's own document
  var runState = "loading"; // loading, ready, gone (not listed, or a malformed address) or failed

  function $(sel, root) {
    return (root || document).querySelector(sel);
  }
  function el(tag, cls, text) {
    var e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text != null) e.textContent = text;
    return e;
  }
  // Writes only on change: the verdict is a live region, and an unchanged sentence must not be announced again.
  function setText(node, text) {
    if (node && node.textContent !== text) node.textContent = text;
  }
  function setState(node, state) {
    if (node.dataset.state !== state) node.dataset.state = state;
  }
  function has(o, k) {
    return Object.prototype.hasOwnProperty.call(o, k);
  }
  function isObject(x) {
    return x !== null && typeof x === "object" && !Array.isArray(x);
  }
  function list(a) {
    return Array.isArray(a) ? a.filter(isObject) : [];
  }
  function text(x) {
    return typeof x === "string" ? x : null;
  }
  function num(x) {
    return typeof x === "number" && isFinite(x) && x >= 0 ? x : null;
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
  function words(s) {
    return String(s).replace(/_/g, " ");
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
  function join(parts) {
    return parts
      .filter(function (p) {
        return p;
      })
      .join(" · ");
  }
  // `word` is for the two badges that are not states: a finished run that changes or destroys resources.
  function badge(old, state, word) {
    var b = old || el("span", "lg-badge");
    setText(b, word || WORD[state]);
    setState(b, state);
    return b;
  }
  // A time that is kept current: the ticker rewrites every one of these in place.
  function timeEl(iso, pre) {
    var t = el("span", "t", (pre || "") + when(iso));
    t.dataset.at = iso;
    if (pre) t.dataset.pre = pre;
    return t;
  }
  function tickTimes() {
    document.querySelectorAll("#tf-body [data-at]").forEach(function (t) {
      setText(t, (t.dataset.pre || "") + when(t.dataset.at));
    });
  }

  function isStale() {
    return failed || !data || now() - ms(data.generated_at) > 3 * data.interval * 1000;
  }
  // A state the page does not know is shown as Unknown; nothing can be trusted once the data is stale.
  function shown(state) {
    if (isStale()) return "stale";
    return has(WORD, state) ? state : "unknown";
  }

  // ---- what a run says ----

  function runTitle(r) {
    var kind = has(KIND, r.kind) ? KIND[r.kind] : "Run";
    return r.pr != null ? kind + " for pull request #" + r.pr : kind;
  }
  // OpenTofu's own summary line, in its words, with what goes away first and in bold: "4 to destroy · 4 to add ·
  // 7 to change". Each count is one unbreakable piece. A drift run says how many resources differ instead.
  function runCounts(r) {
    var box = el("span", "v");
    var c = r.counts;
    var done = r.kind === "apply";
    var parts = [];
    var add = function (n, todo, did, strong) {
      if (n) parts.push(el(strong ? "strong" : "span", strong ? "tf-c tf-gone" : "tf-c", n + (done ? did : todo)));
    };
    if (r.result === "failed") parts.push(el("span", "tf-c", "Did not finish"));
    else if (r.kind === "drift" && r.resources_total) {
      var n = r.resources_total;
      parts.push(el("span", "tf-c", n + plural(n, " resource differs", " resources differ")));
    } else {
      add(c.destroy, " to destroy", " destroyed", true);
      add(c.import, " to import", " imported");
      add(c.add, " to add", " added");
      add(c.change, " to change", " changed");
      add(c.forget, " to forget", " forgotten");
    }
    if (!parts.length) {
      var none = r.kind === "drift" ? "No differences" : r.kind === "apply" ? "Nothing to apply" : "No changes";
      parts.push(el("span", "tf-c", none));
    }
    parts.forEach(function (part, i) {
      if (i) box.append(" · ");
      box.append(part);
    });
    return box;
  }
  // The badge of a run: its state, except that a run which finished is not "OK" when it changes or destroys
  // resources. Those say so in a word, in a badge with no state colour.
  // `state` is the run's state as the page may show it now (Stale, on a list that is out of date).
  function runBadge(old, r, state) {
    if (state !== "ok" || r.kind === "drift") return badge(old, state);
    var done = r.kind === "apply";
    if (r.counts.destroy) return badge(old, "destroys", done ? "Destroyed" : "Destroys");
    if (r.result === "changes") return badge(old, "changes", "Changes");
    return badge(old, state);
  }
  function runHref(root, id, index) {
    return (
      "/tofu/run?root=" +
      encodeURIComponent(root) +
      "&id=" +
      encodeURIComponent(id) +
      (index == null ? "" : "&r=" + index)
    );
  }

  // ---- the shared verdict ----

  // `fresh` is a string or a node; `mark` is a badge that is already drawn (a run's), else the state's own.
  function verdict(state, sentence, fresh, mark) {
    var box = $(".lg-verdict");
    if (!box) return;
    var h = $("h1", box);
    var old = $(".lg-badge", box);
    setState(box, state);
    setText(h, sentence);
    if (state === "loading") {
      if (old) old.remove();
    } else if (mark) {
      if (old) old.replaceWith(mark);
      else h.after(mark);
    } else if (!old) h.after(badge(null, state));
    else badge(old, state);
    var line = $(".lg-fresh", box);
    if (typeof fresh === "string") setText(line, fresh);
    else line.replaceChildren(fresh);
  }

  // Notices are fixed sentences with counts and times in them. Redrawn only when one changes.
  function notices(texts) {
    var root = $("#tf-notices");
    if (!root) return;
    var key = texts.join("\n");
    if (root.dataset.key === key) return;
    root.dataset.key = key;
    root.replaceChildren.apply(
      root,
      texts.map(function (t) {
        return el("p", "lg-notice", t);
      }),
    );
  }
  function staleNotice() {
    if (!data || failed || !isStale()) return [];
    return [
      "The OpenTofu page has not been rebuilt since " +
        clock(ms(data.generated_at)) +
        ". What is shown is the last build. Run ./lookingglass doctor on the box.",
    ];
  }

  // ---- /tofu: the list ----

  function listSentence() {
    var roots = data.roots;
    var worst = roots.filter(function (r) {
      return r.state === data.state;
    })[0];
    var name = worst && roots.length > 1 ? worst.root + ": " : "";
    var drift = worst ? worst.last_drift : null;
    var apply = worst ? worst.last_apply : null;
    switch (data.reason) {
      case "apply_failed":
        return name + "The last apply failed";
      case "drift":
        if (drift && drift.differing != null) {
          return name + "Drift: " + drift.differing + plural(drift.differing, " resource differs", " resources differ");
        }
        return name + "The last drift check found differences";
      case "drift_failed":
        return name + "The last drift check did not finish";
      case "no_recent_run":
        return name + "Nothing has run in the last " + data.stale_after_hours + " h";
      case "drift_stale":
        return name + (drift ? "The last drift check ran " + age(ms(drift.at)) : "No drift check has run");
      case "no_runs":
        return "No runs yet";
      case "drop_missing":
        return "The drop directory cannot be read";
      case "not_configured":
        return "OpenTofu is not set up";
      case "collect_failed":
        return "The runs could not be read";
    }
    if (data.state !== "ok") return "The state of the runs is not known";
    // Only what is true of the last drift check and the last apply: a failed plan on a pull request has its own
    // row below and is no part of this sentence.
    var noDrift = drift && drift.result === "ok";
    var applied = apply && apply.result === "ok";
    if (noDrift) return name + (applied ? "No drift, and the last apply finished" : "No drift");
    return name + (applied ? "The last apply finished; no drift check yet" : "No drift check or apply yet");
  }

  function listNotices() {
    var out = staleNotice();
    if (data.source === "missing") {
      out.push(
        "TOFU_DROP_DIR does not name a directory this account can list. The exporting account owns it; " +
          "features/tofu/SCHEMA.md has the layout.",
      );
    }
    if (data.reason === "no_runs") {
      out.push("Nothing has been exported yet. The exporter writes after its first plan, apply or drift run.");
    }
    if (!data.status_check && data.source === "ok") {
      out.push(
        "This verdict is on this page only. To put it on the landing page and on /status, add tofu to " +
          "OPTIONAL_COLLECTORS in lookingglass.conf.",
      );
    }
    var n = data.counts.ignored;
    if (n) {
      out.push(
        n +
          plural(n, " entry", " entries") +
          " in the drop directory did not match the schema and " +
          plural(n, "was", "were") +
          " left out.",
      );
    }
    return out;
  }

  // One row of the state panel: a name, a value (text or a node), a time and a badge. When it names a run that
  // is listed, the whole row is the link to it, as a run's own row is.
  function fact(label, value, time, mark, href) {
    var li = el("li", href ? "tf-row" : "lg-check");
    var row = href ? el("a", "tf-run tf-fact") : li;
    if (href) {
      row.href = href;
      li.append(row);
    }
    var m = el("span", "m");
    if (typeof value === "string") m.append(el("span", "v", value));
    else m.append(value);
    if (time) m.append(time);
    row.append(el("span", "n", label), m);
    if (mark) row.append(mark);
    return li;
  }
  function listed(root, ref) {
    var hit =
      ref &&
      ref.id &&
      root.runs.some(function (r) {
        return r.id === ref.id;
      });
    return hit ? runHref(root.root, ref.id) : null;
  }

  function statePanel(root) {
    var ul = el("ul", "lg-list tf-state");
    var d = root.last_drift;
    var a = root.last_apply;
    if (d) {
      var dv =
        d.result === "failed"
          ? "Did not finish"
          : d.result === "ok"
            ? "No differences"
            : d.differing != null
              ? d.differing + plural(d.differing, " resource differs", " resources differ")
              : "Differences found";
      var ds = d.result === "failed" ? "fail" : d.result === "ok" ? "ok" : "warn";
      ul.append(fact("Last drift check", dv, timeEl(d.at), badge(null, shown(ds)), listed(root, d)));
    } else ul.append(fact("Last drift check", "None yet", null, null, null));
    if (a) {
      var failedApply = a.result === "failed";
      ul.append(
        fact(
          "Last apply",
          failedApply ? "Did not finish" : "Finished",
          timeEl(a.at),
          badge(null, shown(failedApply ? "fail" : "ok")),
          listed(root, a),
        ),
      );
    } else ul.append(fact("Last apply", "None yet", null, null, null));
    var plan = root.runs.filter(function (r) {
      return r.kind === "plan";
    })[0];
    if (plan) {
      var mark = runBadge(null, plan, shown(plan.state));
      ul.append(fact("Last plan", runCounts(plan), timeEl(plan.at), mark, runHref(root.root, plan.id)));
    }

    var s = root.tfstate;
    if (!s) {
      ul.append(fact("State", "No summary yet", null, null, null));
      return ul;
    }
    var size =
      s.resources_total != null
        ? s.resources_total +
          plural(s.resources_total, " resource", " resources") +
          (s.types.length ? " of " + s.types.length + plural(s.types.length, " type", " types") : "")
        : "Not read yet";
    ul.append(fact("State", join([size, s.current ? "" : "could not be read by the last run"]), null, null, null));
    if (s.serial != null) {
      ul.append(fact("Serial", String(s.serial), ms(s.serial_at) != null ? timeEl(s.serial_at, "since ") : null));
    }
    if (s.tofu_version) ul.append(fact("Version", s.tofu_version, null, null, null));
    return ul;
  }

  function typesPanel(types) {
    var ul = el("ul", "lg-list");
    types.slice(0, TYPES_SHOWN).forEach(function (t) {
      var li = el("li", "tf-type");
      li.append(el("code", null, t.type), el("span", "c", String(t.count)));
      ul.append(li);
    });
    var more = types.length - TYPES_SHOWN;
    if (more > 0) {
      ul.append(el("li", "tf-more", "and " + more + " more " + plural(more, "type", "types") + ", in tofu.json"));
    }
    return ul;
  }

  function runRow(root, r) {
    var li = el("li", "tf-row");
    var a = el("a", "tf-run");
    a.href = runHref(root.root, r.id);
    var n = el("span", "n", has(KIND, r.kind) ? KIND[r.kind] : "Run");
    if (r.pr != null) n.append(el("span", "tf-ref", "#" + r.pr));
    if (r.commit) n.append(el("code", "tf-ref", r.commit));
    var m = el("span", "m");
    m.append(runCounts(r));
    if (r.at) m.append(timeEl(r.at));
    a.append(n, m, runBadge(null, r, shown(r.state)));
    li.append(a);
    return li;
  }

  function section(title, body) {
    var sec = el("section", "lg-group");
    sec.append(el("h2", null, title), body);
    return sec;
  }

  function drawList() {
    if (!data && !failed) return verdict("loading", "Reading the runs…", "");
    if (!data) {
      notices([]);
      return verdict("stale", "OpenTofu data is unavailable", "The page could not read tofu.json.");
    }
    var state = shown(data.state);
    verdict(
      state,
      failed ? "OpenTofu data is unavailable" : state === "stale" ? "OpenTofu data is stale" : listSentence(),
      (state === "stale" ? "Last update " : "Updated ") + when(data.generated_at),
    );
    notices(listNotices());
    setText($(".tf-every"), "updates every " + data.interval + " s · ");

    // The rows are links. Rebuilding them every ten seconds would take the keyboard focus off the one in use, so
    // between two builds only the times are rewritten, and after a rebuild the focus goes back to the same link.
    var body = $("#tf-body");
    var key = data.generated_at + "|" + state;
    if (key === drawn) return tickTimes();
    drawn = key;
    var held = document.activeElement;
    var heldHref = held && body.contains(held) ? held.getAttribute("href") : null;

    var frag = document.createDocumentFragment();
    var many = data.roots.length > 1;
    var rank = function (r) {
      return r.state === "fail" ? 0 : r.state === "warn" ? 1 : 2;
    };
    // The root that needs a look comes first; the rest keep their order by name.
    data.roots
      .slice()
      .sort(function (a, b) {
        return rank(a) - rank(b);
      })
      .forEach(function (root) {
        var of = many ? " · " + root.root : "";
        frag.append(section(many ? "State" + of : "State · " + root.root, statePanel(root)));
        var ul = el("ul", "lg-list");
        root.runs.forEach(function (r) {
          ul.append(runRow(root, r));
        });
        if (!root.runs.length) ul.append(el("li", "tf-more", "No runs yet"));
        var older = root.runs_older;
        if (older > 0) ul.append(el("li", "tf-more", "and " + older + " older, not shown"));
        frag.append(section("Recent runs" + of, ul));
        if (root.tfstate && root.tfstate.types.length) {
          frag.append(section("Resources by type" + of, typesPanel(root.tfstate.types)));
        }
      });
    body.replaceChildren(frag);
    if (heldHref) {
      Array.prototype.some.call(body.querySelectorAll("a"), function (a) {
        if (a.getAttribute("href") !== heldHref) return false;
        a.focus({ preventScroll: true });
        return true;
      });
    }
  }

  // ---- /tofu/run: one run ----

  // How one side of an attribute is shown. A string is in quotes, so "true" and true differ, with its line breaks
  // and inner quotes as they are (the collector has already replaced every other control character). A string
  // that is compact JSON, as jsonencode() writes it, is laid out over lines, and says so. A value the exporter
  // cut ends in an ellipsis and the words, where its closing quote would be.
  function shape(v, as, cut) {
    if (typeof v === "number" || typeof v === "boolean") return { text: String(v), open: "", close: "" };
    if (typeof v !== "string") return null;
    // Digits too long for a JSON number, and an emptied list or object: text in the file, not strings in the plan.
    if (as) return { text: v, open: "", close: "" };
    if (cut) return { text: v, open: '"', close: "…", cut: true };
    if (v.length > 2 && (v.charAt(0) === "{" || v.charAt(0) === "[")) {
      try {
        var parsed = JSON.parse(v);
        // Only when laying it out loses nothing: the text is exactly what this JSON would be written as.
        if (JSON.stringify(parsed) === v) {
          return { text: JSON.stringify(parsed, null, 2), open: "", close: "", json: true };
        }
      } catch (e) {
        // not JSON: a string like any other
      }
    }
    return { text: v, open: '"', close: '"' };
  }
  // Where two texts start and stop differing: [length of the common start, length of the common end]. Never
  // inside a surrogate pair.
  function differing(a, b) {
    var max = Math.min(a.length, b.length);
    var head = 0;
    while (head < max && a.charCodeAt(head) === b.charCodeAt(head)) head += 1;
    if (head && (a.charCodeAt(head - 1) & 0xfc00) === 0xd800) head -= 1;
    var tail = 0;
    while (tail < max - head && a.charCodeAt(a.length - 1 - tail) === b.charCodeAt(b.length - 1 - tail)) tail += 1;
    if (tail && (a.charCodeAt(a.length - tail) & 0xfc00) === 0xdc00) tail -= 1;
    return [head, tail];
  }
  // The parts of text `a` to mark as different from text `b`, as [start, end] pairs. Text over several lines is
  // compared line by line: a line the other side does not have is marked, without its indent. One line is
  // marked from where the two start to differ to where they stop. A mark is there to find a small change in a
  // long value, so when more than half would be marked, nothing is.
  function marks(a, b) {
    if (a === b || Math.max(a.length, b.length) <= MARK_OVER) return [];
    var out = marked(a, b);
    var sum = out.reduce(function (n, span) {
      return n + span[1] - span[0];
    }, 0);
    return sum * 2 > a.length ? [] : out;
  }
  function marked(a, b) {
    if (a.indexOf("\n") < 0 || b.indexOf("\n") < 0) {
      var d = differing(a, b);
      return a.length - d[1] > d[0] ? [[d[0], a.length - d[1]]] : [];
    }
    var theirs = {};
    b.split("\n").forEach(function (line) {
      theirs["=" + line.trim()] = true;
    });
    var out = [];
    var at = 0;
    a.split("\n").forEach(function (line) {
      var body = line.trim();
      if (body && !theirs["=" + body]) {
        var start = at + line.indexOf(body);
        out.push([start, start + body.length]);
      }
      at += line.length + 1;
    });
    return out;
  }
  function value(sh, spans) {
    if (!sh) return el("span", "tf-word", "not set");
    var box = el("span", "tf-val");
    if (sh.json) box.append(el("span", "tf-word tf-note", "JSON text, laid out"));
    var code = el("code", "tf-v");
    var t = sh.text;
    var at = 0;
    code.append(sh.open);
    spans.forEach(function (span) {
      code.append(t.slice(at, span[0]), el("mark", "tf-diff", t.slice(span[0], span[1])));
      at = span[1];
    });
    code.append(t.slice(at) + sh.close);
    box.append(code);
    if (sh.cut) {
      // Counted in characters, as the exporter cuts.
      var chars = Array.from(t).length.toLocaleString("en");
      box.append(el("span", "tf-word tf-note", "cut after " + chars + " characters"));
    }
    return box;
  }
  function side(label, node) {
    var row = el("div", "tf-side");
    row.append(el("span", "tf-label", label), node);
    return row;
  }
  function cutWords(a) {
    if (!a.truncated) return "";
    var parts = a.cut.filter(function (x) {
      return x === "path" || x === "before" || x === "after";
    });
    return parts.length ? parts.join(" and ") + " cut" : "cut at the exporter's limit";
  }
  function attrRow(a, shows) {
    var li = el("li", "tf-attr");
    var head = el("div", "tf-pathline");
    head.append(el("code", "tf-path", a.path));
    // Said here, before the values, and again at the end of each value that was cut.
    var cut = cutWords(a);
    if (cut) head.append(el("span", "tf-cut", cut));
    li.append(head);
    if (a.sensitive) {
      li.append(side("value", el("span", "tf-word", "sensitive")));
      return li;
    }
    var before = shows.before ? shape(a.before, a.before_as, a.cut.indexOf("before") >= 0) : null;
    var after = shows.after && !a.unknown ? shape(a.after, a.after_as, a.cut.indexOf("after") >= 0) : null;
    var both = before && after;
    if (shows.before) li.append(side("before", value(before, both ? marks(before.text, after.text) : [])));
    if (shows.after) {
      var word = a.unknown ? el("span", "tf-word", "known after apply") : null;
      li.append(side("after", word || value(after, both ? marks(after.text, before.text) : [])));
    }
    return li;
  }

  function actionWords(r) {
    var w = r.actions
      .map(function (a) {
        return has(ACTION, a) ? ACTION[a] : "Change";
      })
      .join(", then ");
    return w.charAt(0) + w.slice(1).toLowerCase();
  }
  // Which sides a resource's attributes have: a create has no "before", a delete or a forget no "after".
  function sides(r) {
    var only = r.actions.length === 1 ? r.actions[0] : "";
    return { before: only !== "create", after: only !== "delete" && only !== "forget" };
  }
  function removes(r) {
    return r.actions.indexOf("delete") >= 0 || r.actions.indexOf("replace") >= 0;
  }
  // Which group a resource is listed under: what goes away first, else its first action that is not the import.
  function group(r) {
    if (r.actions.indexOf("delete") >= 0) return "delete";
    if (r.actions.indexOf("replace") >= 0) return "replace";
    var first = r.actions.filter(function (a) {
      return a !== "import";
    })[0];
    return GROUPS.indexOf(first) >= 0 ? first : "import";
  }
  // The resources' positions in the order they are shown. A position is also the `r` of a resource's own page.
  function ordered(resources) {
    return resources
      .map(function (x, i) {
        return i;
      })
      .sort(function (a, b) {
        return GROUPS.indexOf(group(resources[a])) - GROUPS.indexOf(group(resources[b])) || a - b;
      });
  }
  function actionTag(r) {
    var tag = el("span", "tf-act", actionWords(r));
    // Destroys and replaces say so in words; the heavier tag only makes them easier to find in a long list.
    if (removes(r)) tag.dataset.weight = "strong";
    return tag;
  }

  function resource(r, index, full) {
    var art = el("article", "tf-res");
    var head = el("header", "tf-head");
    head.append(actionTag(r), el("code", "tf-addr", r.address));
    art.append(head);
    var why = join([
      r.replace_order && has(ORDER, r.replace_order) ? ORDER[r.replace_order] : "",
      r.reason ? words(r.reason) : "",
      r.actions.indexOf("forget") >= 0 ? "leaves the state, is not destroyed" : "",
      r.mode === "data" ? "data source" : "",
    ]);
    if (why) art.append(el("p", "tf-why", why));

    if (!r.attrs.length) {
      art.append(el("p", "tf-why", r.attrs_total ? "Its attributes were cut." : "No attribute changes."));
      return art;
    }
    if (!full) {
      var a = el("a", "tf-show", "Show " + r.attrs.length + plural(r.attrs.length, " attribute", " attributes"));
      a.href = runHref(run.root, run.id, index);
      var p = el("p", "tf-why");
      p.append(a);
      art.append(p);
      return art;
    }
    var ul = el("ul", "tf-attrs");
    var shows = sides(r);
    r.attrs.forEach(function (x) {
      ul.append(attrRow(x, shows));
    });
    art.append(ul);
    if (r.attrs_truncated) {
      art.append(el("p", "tf-cut", "Showing " + r.attrs.length + " of " + r.attrs_total + " changed attributes."));
    }
    return art;
  }

  // A large run as an index: one line a resource, each the link to that resource's own page, under a heading
  // for what happens to it. What is destroyed or replaced comes first.
  function indexList(r, order) {
    var frag = document.createDocumentFragment();
    var open = null;
    var ul = null;
    var close = function () {
      if (!ul) return;
      var n = ul.children.length;
      frag.append(section(ACTION[open] + " · " + n + plural(n, " resource", " resources"), ul));
    };
    order.forEach(function (i) {
      var x = r.resources[i];
      var g = group(x);
      if (g !== open) {
        close();
        open = g;
        ul = el("ul", "lg-list");
      }
      var li = el("li", "tf-row");
      var a = el("a", "tf-line");
      a.href = runHref(r.root, r.id, i);
      a.append(actionTag(x), el("code", "tf-addr", x.address));
      var n = x.attrs_total;
      a.append(el("span", "tf-n", n ? n + plural(n, " attribute", " attributes") : "no attributes"));
      li.append(a);
      ul.append(li);
    });
    close();
    return frag;
  }

  function facts(r) {
    var dl = el("dl", "tf-facts");
    var add = function (k, v, code) {
      if (v == null || v === "") return;
      var dd = el("dd");
      if (code) dd.append(el("code", null, v));
      else dd.textContent = v;
      dl.append(el("dt", null, k), dd);
    };
    add("Root", r.root, true);
    add("Result", r.result === "failed" ? "Did not finish" : r.result === "changes" ? "Changes" : "No changes");
    add("When", when(r.at));
    add("Commit", r.commit, true);
    add("Pull request", r.pr != null ? "#" + r.pr : null);
    add("Workflow run", r.run_number);
    add("Version", r.tofu_version);
    return dl;
  }

  function wanted() {
    var q = new URLSearchParams(location.search);
    var id = q.get("id") || "";
    var root = q.get("root") || "";
    var index = q.get("r");
    if (!RE_ID.test(id) || (root && !RE_ROOT.test(root))) return null;
    return { id: id, root: root, index: index != null && RE_INDEX.test(index) ? Number(index) : null };
  }

  function drawRun() {
    var body = $("#tf-body");
    if (runState === "loading") return verdict("loading", "Reading the run…", "");
    if (runState !== "ready") {
      notices([]);
      body.replaceChildren();
      // The address is never echoed: a bad one says the same as a run that has been pruned.
      if (runState === "gone") {
        return verdict("unknown", "This run is not listed", "It may have been pruned: the newest 50 are kept.");
      }
      return verdict("stale", "The run could not be read", "The page could not read its data.");
    }
    var r = run;
    var fresh = document.createDocumentFragment();
    fresh.append(runCounts(r), " · " + when(r.at));
    var state = has(WORD, r.state) ? r.state : "unknown";
    verdict(state, runTitle(r), fresh, runBadge(null, r, state));

    var one = wanted();
    var index = one && one.index != null && one.index < r.resources.length ? one.index : null;
    var note = [];
    if (r.result === "failed") {
      note.push("This run did not finish. No plan output and no error text is exported, so there is nothing more.");
    } else if (r.resources_shown < r.resources_total) {
      note.push(
        "Showing " +
          r.resources_shown +
          " of " +
          r.resources_total +
          " resources: the run is larger than the exporter's limits. The counts above cover all of them.",
      );
    } else if (r.truncated) {
      note.push("Some values or attribute lists in this run were cut at the exporter's limits. Each one says so.");
    }
    var order = ordered(r.resources);
    var asIndex = index == null && r.resources.length > INDEX_OVER;
    if (asIndex) note.push("A large run: each line below opens one resource, with every attribute it changes.");
    notices(note);

    var frag = document.createDocumentFragment();
    var panel = el("div", "tf-panel");
    panel.append(facts(r));
    frag.append(section("Run", panel));

    if (index != null) {
      var back = el("a", null, "All " + r.resources.length + " resources of this run");
      back.href = runHref(r.root, r.id);
      var p = el("p", "tf-back");
      p.append(back);
      var wrap = el("div", "tf-list");
      wrap.append(resource(r.resources[index], index, true));
      frag.append(p, section("Resource " + (index + 1) + " of " + r.resources.length, wrap));
    } else if (asIndex) {
      frag.append(indexList(r, order));
    } else if (r.resources.length) {
      var all = el("div", "tf-list");
      var left = ATTR_BUDGET;
      order.forEach(function (i) {
        var x = r.resources[i];
        var full = x.attrs.length <= left;
        if (full) left -= x.attrs.length;
        all.append(resource(x, i, full));
      });
      var n = r.resources.length;
      frag.append(section(n + plural(n, " resource", " resources"), all));
    }
    body.replaceChildren(frag);
  }

  // The run's document as the page uses it, or null when it is not one.
  function cleanRun(d, want) {
    if (!isObject(d) || d.id !== want.id || d.root !== want.root || ms(d.at) == null) return null;
    var c = isObject(d.counts) ? d.counts : {};
    return {
      root: d.root,
      id: d.id,
      kind: text(d.kind) || "",
      result: text(d.result) || "",
      state: text(d.state) || "unknown",
      at: d.at,
      commit: text(d.commit),
      pr: num(d.pr),
      run_number: text(d.run_number),
      tofu_version: text(d.tofu_version),
      counts: {
        add: num(c.add) || 0,
        change: num(c.change) || 0,
        destroy: num(c.destroy) || 0,
        import: num(c.import) || 0,
        forget: num(c.forget) || 0,
      },
      resources_total: num(d.resources_total) || 0,
      resources_shown: num(d.resources_shown) || 0,
      truncated: d.truncated === true,
      resources: list(d.resources).map(function (r) {
        return {
          address: text(r.address) || "",
          mode: text(r.mode),
          actions: Array.isArray(r.actions) ? r.actions.filter(text) : [],
          replace_order: text(r.replace_order),
          reason: text(r.reason),
          attrs_total: num(r.attrs_total) || 0,
          attrs_truncated: r.attrs_truncated === true,
          attrs: list(r.attrs).map(function (a) {
            return {
              path: text(a.path) || "",
              before: a.before,
              after: a.after,
              before_as: text(a.before_as),
              after_as: text(a.after_as),
              sensitive: a.sensitive === true,
              unknown: a.unknown === true,
              truncated: a.truncated === true,
              cut: Array.isArray(a.cut) ? a.cut.filter(text) : [],
            };
          }),
        };
      }),
    };
  }

  // ---- loading ----

  // Keeps what the page can draw and repairs the rest. Null when the document is not a tofu.json at all.
  function clean(d) {
    if (!isObject(d) || ms(d.generated_at) == null) return null;
    var counts = isObject(d.counts) ? d.counts : {};
    var ref = function (x, differing) {
      if (!isObject(x) || ms(x.at) == null) return null;
      var out = { at: x.at, result: text(x.result) || "", id: text(x.id) };
      if (differing) out.differing = num(x.differing);
      return out;
    };
    return {
      generated_at: d.generated_at,
      interval: typeof d.interval === "number" && d.interval > 0 ? d.interval : 60,
      source: text(d.source) || "",
      state: text(d.state) || "unknown",
      reason: text(d.reason),
      stale_after_hours: num(d.stale_after_hours) || 48,
      status_check: d.status_check !== false,
      counts: { ignored: num(counts.ignored) || 0 },
      roots: list(d.roots)
        .filter(function (r) {
          return typeof r.root === "string" && RE_ROOT.test(r.root);
        })
        .map(function (r) {
          var s = isObject(r.tfstate) ? r.tfstate : null;
          return {
            root: r.root,
            state: text(r.state) || "unknown",
            last_apply: ref(r.last_apply, false),
            last_drift: ref(r.last_drift, true),
            runs_older: num(r.runs_older) || 0,
            tfstate: s && {
              current: s.current === true,
              serial: num(s.serial),
              serial_at: text(s.serial_at),
              tofu_version: text(s.tofu_version),
              resources_total: num(s.resources_total),
              types: list(s.types).filter(function (t) {
                return typeof t.type === "string" && num(t.count) != null;
              }),
            },
            runs: list(r.runs)
              .filter(function (x) {
                return typeof x.id === "string" && RE_ID.test(x.id);
              })
              .map(function (x) {
                var c = isObject(x.counts) ? x.counts : {};
                return {
                  id: x.id,
                  kind: text(x.kind) || "",
                  result: text(x.result) || "",
                  state: text(x.state) || "unknown",
                  at: ms(x.at) != null ? x.at : null,
                  commit: text(x.commit),
                  pr: num(x.pr),
                  resources_total: num(x.resources_total) || 0,
                  counts: {
                    add: num(c.add) || 0,
                    change: num(c.change) || 0,
                    destroy: num(c.destroy) || 0,
                    import: num(c.import) || 0,
                    forget: num(c.forget) || 0,
                  },
                };
              }),
          };
        }),
    };
  }

  function get(url) {
    var ctl = typeof AbortController === "function" ? new AbortController() : null;
    var giveUp = setTimeout(function () {
      if (ctl) ctl.abort();
    }, FETCH_TIMEOUT);
    var sent = Date.now();
    return fetch(url, { cache: "no-store", signal: ctl ? ctl.signal : undefined }).then(function (r) {
      var served = r.headers ? Date.parse(r.headers.get("Date") || "") : NaN;
      // The Date header has one-second resolution; ignore a difference that small.
      var off = isNaN(served) ? 0 : (sent + Date.now()) / 2 - served;
      var done = function (body) {
        clearTimeout(giveUp);
        return { status: r.status, body: body, skew: Math.abs(off) > 5000 ? off : 0 };
      };
      if (!r.ok) return done(null);
      return r.json().then(done);
    });
  }

  function schedule() {
    clearTimeout(timer);
    var s = data ? Math.min(Math.max(data.interval, 5), 3600) : 60;
    timer = setTimeout(function () {
      if (!document.hidden) load();
    }, s * 1000);
  }

  function load() {
    if (busy) return;
    busy = true;
    get("/tofu.json")
      .then(function (res) {
        var good = clean(res.body);
        if (!good) throw new Error("not a tofu document");
        skew = res.skew;
        data = good;
        failed = false;
      })
      .catch(function () {
        failed = true;
      })
      .then(function () {
        busy = false;
        drawList();
        schedule();
      });
  }

  // One run is read once: a run file never changes. The list is asked first when the address names no root.
  function loadRun() {
    var want = wanted();
    if (!want) {
      runState = "gone";
      return drawRun();
    }
    var find = want.root
      ? Promise.resolve(want.root)
      : get("/tofu.json").then(function (res) {
          var d = clean(res.body);
          var hit = d
            ? d.roots.filter(function (r) {
                return r.runs.some(function (x) {
                  return x.id === want.id;
                });
              })[0]
            : null;
          return hit ? hit.root : "";
        });
    find
      .then(function (root) {
        if (!root) return { status: 404, body: null, skew: 0 };
        want.root = root;
        // Both parts have passed their patterns above, so the path can only name a file under /tofu/runs/.
        return get("/tofu/runs/" + root + "/" + want.id + ".json");
      })
      .then(function (res) {
        skew = res.skew;
        run = res.status === 404 ? null : cleanRun(res.body, want);
        runState = run ? "ready" : res.status === 404 ? "gone" : "failed";
      })
      .catch(function () {
        runState = "failed";
      })
      .then(drawRun);
  }

  function start() {
    var main = $("main[data-tofu]");
    page = main ? main.dataset.tofu : "";
    if (page === "run") {
      drawRun();
      loadRun();
      return;
    }
    if (page !== "list") return;
    drawList();
    load();
    setInterval(function () {
      if (!document.hidden && (data || failed)) drawList();
    }, TICK);
    document.addEventListener("visibilitychange", function () {
      if (document.hidden) return;
      drawList();
      load();
    });
  }

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", start);
  else start();
})();
