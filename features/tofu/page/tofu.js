// Draws /tofu (every root, or one of them) and /tofu/run (one run) from /tofu.json and /tofu/runs/<root>/<id>.json.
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
  // Runs on a root's own page. The rest are one link away, so the resources below them stay in reach on a phone.
  var RUNS_SHOWN = 10;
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
  // How /tofu/run shows addresses: "tree", the steps resources share written once, or "flat", each in full. Kept
  // in the page's address (`&view=flat`), so every link of the run keeps it.
  var view = "tree";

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
  // A root's own page, or the page with every one of its runs.
  function rootHref(root, all) {
    return "/tofu?root=" + encodeURIComponent(root) + (all ? "&runs=all" : "");
  }
  // `as` is the view the link opens in, when it is not the one shown now.
  function runHref(root, id, index, as) {
    return (
      "/tofu/run?root=" +
      encodeURIComponent(root) +
      "&id=" +
      encodeURIComponent(id) +
      (index == null ? "" : "&r=" + index) +
      ((as || view) === "flat" ? "&view=flat" : "")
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

  // What /tofu's address asks for: one root, and whether every run of it. `root` is "" for the page of all roots
  // and null for a name that cannot be one.
  function listWanted() {
    var q = new URLSearchParams(location.search);
    var root = q.get("root") || "";
    return { root: root && !RE_ROOT.test(root) ? null : root, all: q.get("runs") === "all" };
  }

  // What there is to say about one root, without its name.
  function rootSentence(root) {
    var drift = root.last_drift;
    var apply = root.last_apply;
    switch (root.reason) {
      case "apply_failed":
        return "The last apply failed";
      case "drift":
        if (drift && drift.differing != null) {
          return "Drift: " + drift.differing + plural(drift.differing, " resource differs", " resources differ");
        }
        return "The last drift check found differences";
      case "drift_failed":
        return "The last drift check did not finish";
      case "no_recent_run":
        return "Nothing has run in the last " + data.stale_after_hours + " h";
      case "drift_stale":
        return drift ? "The last drift check ran " + age(ms(drift.at)) : "No drift check has run";
      case "no_runs":
        return "No runs yet";
    }
    if (root.state !== "ok") return "The state of the runs is not known";
    // Only what is true of the last drift check and the last apply: a failed plan on a pull request has its own
    // row below and is no part of this sentence.
    var applied = apply && apply.result === "ok";
    if (drift && drift.result === "ok") return applied ? "No drift, and the last apply finished" : "No drift";
    return applied ? "The last apply finished; no drift check yet" : "No drift check or apply yet";
  }

  function listSentence() {
    switch (data.reason) {
      case "no_runs":
        return "No runs yet";
      case "drop_missing":
        return "The drop directory cannot be read";
      case "not_configured":
        return "OpenTofu is not set up";
      case "collect_failed":
        return "The runs could not be read";
    }
    var roots = data.roots;
    if (roots.length > 1 && data.state === "ok") {
      // Said of every root only when it is true of every root.
      var each = function (k) {
        return roots.every(function (r) {
          return r[k] && r[k].result === "ok";
        });
      };
      if (!each("last_drift")) return "Nothing failed, and no drift found";
      return each("last_apply") ? "No drift in any root, and every last apply finished" : "No drift in any root";
    }
    var worst = roots.filter(function (r) {
      return r.state === data.state;
    })[0];
    if (!worst) return "The state of the runs is not known";
    return (roots.length > 1 ? worst.root + ": " : "") + rootSentence(worst);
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

  // The last run of each kind: what a glance at a root is for, and all that the page of several roots shows of one.
  function lastRuns(root) {
    var ul = el("ul", "lg-list");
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
    return ul;
  }

  function statePanel(root) {
    var ul = lastRuns(root);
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

  // A root on the page of several: its name, what is wrong when something is, the last run of each kind, and the
  // link to everything else about it.
  function rootSection(root, state) {
    var sec = el("section", "lg-group tf-root");
    var head = el("div", "tf-roothead");
    head.append(el("h2", null, root.root));
    if (state !== "ok" && state !== "stale") {
      head.append(badge(null, state));
      if (root.reason !== "no_runs") head.append(el("p", null, rootSentence(root)));
    }
    var ul = lastRuns(root);
    var n = root.runs.length;
    var size = root.tfstate ? root.tfstate.resources_total : null;
    var holds = join([
      n ? n + plural(n, " run", " runs") : "No runs yet",
      size != null ? size + plural(size, " resource", " resources") : "",
    ]);
    ul.append(fact("Runs and resources", holds, null, null, rootHref(root.root)));
    sec.append(head, ul);
    return sec;
  }

  function runsSection(root, all) {
    var ul = el("ul", "lg-list");
    var n = root.runs.length;
    // One run over the limit is shown, not swapped for a link to it.
    var some = !all && n > RUNS_SHOWN + 1;
    (some ? root.runs.slice(0, RUNS_SHOWN) : root.runs).forEach(function (r) {
      ul.append(runRow(root, r));
    });
    if (!n) ul.append(el("li", "tf-more", "No runs yet"));
    if (some) ul.append(fact("All " + n + " runs", "", null, null, rootHref(root.root, true)));
    else if (root.runs_older > 0) ul.append(el("li", "tf-more", "and " + root.runs_older + " older, not shown"));
    return section(all ? "All runs" : "Recent runs", ul);
  }

  // The link above the verdict: from a root's runs to the root, and from a root to all of them when there are more.
  function drawBack(want) {
    var back = $(".tf-back");
    if (!back) return;
    var up = want.all && want.root;
    back.hidden = want.root === "" || (!up && !!data && data.roots.length === 1 && data.roots[0].root === want.root);
    var a = $("a", back);
    setText(a, up ? want.root : "All roots");
    a.setAttribute("href", up ? rootHref(want.root) : "/tofu");
  }

  function drawList() {
    var want = listWanted();
    drawBack(want);
    if (!data && !failed) return verdict("loading", "Reading the runs…", "");
    if (!data) {
      notices([]);
      return verdict("stale", "OpenTofu data is unavailable", "The page could not read tofu.json.");
    }
    // The root the page is about: the one the address names, or the only one there is. Null: all of them.
    var one = data.roots.filter(function (r) {
      return want.root === "" ? data.roots.length === 1 : r.root === want.root;
    })[0];
    var gone = !one && want.root !== "";
    var state = shown(gone ? "unknown" : one ? one.state : data.state);
    var said = listSentence();
    if (gone) said = "This root is not listed";
    else if (want.root) said = one.root + ": " + rootSentence(one);
    verdict(
      state,
      failed ? "OpenTofu data is unavailable" : state === "stale" ? "OpenTofu data is stale" : said,
      (state === "stale" ? "Last update " : "Updated ") + when(data.generated_at),
    );
    // What concerns the whole drop directory is said once, on the page of all roots.
    notices(want.root === "" ? listNotices() : staleNotice());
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
    if (one) {
      if (!want.all) frag.append(section("State", statePanel(one)));
      frag.append(runsSection(one, want.all));
      if (!want.all && one.tfstate && one.tfstate.types.length) {
        frag.append(section("Resources by type", typesPanel(one.tfstate.types)));
      }
    } else if (!gone) {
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
          frag.append(rootSection(root, shown(root.state)));
        });
    }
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
  // A value the plan could not know. The exporter reads it from the state after an apply; where it could not,
  // the value is set but the run does not have it, and "known after apply" would read as if the apply were
  // still to come.
  function unknownWord() {
    return el("span", "tf-word", run && run.kind === "apply" ? "set by the apply" : "known after apply");
  }
  function hasUnknown(r) {
    return r.resources.some(function (x) {
      return x.attrs.some(function (a) {
        return a.unknown && !a.sensitive;
      });
    });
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
      var word = a.unknown ? unknownWord() : null;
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

  // `label` is the address after the branches above the resource, when it is drawn in a tree.
  function resource(r, index, full, label) {
    var art = el("article", "tf-res");
    art.id = "tf-r" + index;
    var head = el("header", "tf-head");
    head.append(actionTag(r), el("code", "tf-addr", label || r.address));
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

  // An address as the steps of a tree: each module call, each key and the resource itself is one step, so
  // `module.app["a"].example_part.x[0]` is `module.app`, `["a"]`, `example_part.x`, `[0]`. Written back with
  // `spell`, the steps are the address again; one that is not (cut, or not an address at all) is one step.
  function steps(a) {
    var raw = [];
    var word = "";
    var i = 0;
    var flush = function () {
      raw.push(word);
      word = "";
    };
    while (i < a.length) {
      var c = a.charAt(i);
      if (c === ".") {
        flush();
        i += 1;
      } else if (c === "[") {
        if (word) flush();
        var j = i + 1;
        var quoted = false;
        while (j < a.length) {
          var d = a.charAt(j);
          if (quoted) {
            if (d === "\\") j += 1;
            else if (d === '"') quoted = false;
          } else if (d === '"') quoted = true;
          else if (d === "]") break;
          j += 1;
        }
        raw.push(a.slice(i, j + 1));
        i = j + 1;
        // The dot after a key only separates it from the next step.
        if (a.charAt(i) === ".") i += 1;
      } else {
        word += c;
        i += 1;
      }
    }
    if (word || !raw.length || a.charAt(a.length - 1) === ".") flush();
    // Words go together: `module` with its name, `data` with a type and a name, a type with its name.
    var out = [];
    var isKey = function (s) {
      return s != null && s.charAt(0) === "[";
    };
    for (var k = 0; k < raw.length; k += 1) {
      var s = raw[k];
      if (isKey(s)) {
        out.push(s);
        continue;
      }
      var take = s === "data" ? 2 : 1;
      while (take > 0 && k + 1 < raw.length && !isKey(raw[k + 1])) {
        k += 1;
        s += "." + raw[k];
        take -= 1;
      }
      out.push(s);
    }
    return spell(out) === a ? out : [a];
  }
  // An address as its steps without keys, each with the keys that follow it: `module.app["a"].x.y[0]` is
  // [["module.app", ['["a"]']], ["x.y", ["[0]"]]]. Resources whose steps are the same come from one block of the
  // configuration, and a large run is mostly many of those.
  function knots(a) {
    var out = [];
    steps(a).forEach(function (p) {
      if (p.charAt(0) !== "[") out.push([p, []]);
      else if (out.length) out[out.length - 1][1].push(p);
      else out.push(["", [p]]);
    });
    return out;
  }
  function spell(parts) {
    return parts.reduce(function (s, p, i) {
      return i && p.charAt(0) !== "[" ? s + "." + p : s + p;
    }, "");
  }
  // Things with addresses as a tree of their common steps, in the order they come: a step that only leads on to
  // one other is merged with it, so every branch holds at least two things. Each node is {parts, items, kids}:
  // its own steps (after its parent's), what is at that address and what is below it.
  function grow(entries) {
    var root = { parts: [], items: [], kids: [], at: {} };
    entries.forEach(function (e) {
      var node = root;
      e.parts.forEach(function (p) {
        if (!has(node.at, "=" + p)) {
          var kid = { parts: [p], items: [], kids: [], at: {} };
          node.at["=" + p] = kid;
          node.kids.push(kid);
        }
        node = node.at["=" + p];
      });
      node.items.push(e.item);
    });
    var squash = function (node) {
      node.kids = node.kids.map(function (kid) {
        while (!kid.items.length && kid.kids.length === 1) {
          var only = kid.kids[0];
          kid = { parts: kid.parts.concat(only.parts), items: only.items, kids: only.kids };
        }
        squash(kid);
        return kid;
      });
      return node;
    };
    return squash(root);
  }
  // Every item of a tree in the order it is drawn.
  function walk(node, fn) {
    node.items.forEach(fn);
    node.kids.forEach(function (kid) {
      walk(kid, fn);
    });
  }
  // A tree as nested lists. A branch is its steps and how many resources are under it, with what is under it
  // drawn inside; `leaf(item, label)` draws one item, where `label` is the item's steps after its parent's.
  // `count(item)` is how many resources an item stands for.
  function drawTree(root, leaf, count) {
    var item = function (ul, x, label) {
      var li = el("li");
      li.append(leaf(x, label));
      ul.append(li);
    };
    var nodes = function (ul, kids) {
      kids.forEach(function (n) {
        var label = spell(n.parts);
        if (!n.kids.length && n.items.length === 1) return item(ul, n.items[0], label);
        var total = 0;
        walk(n, function (x) {
          total += count(x);
        });
        var head = el("div", "tf-branch");
        head.append(el("code", "tf-addr", label), el("span", "tf-n", total + plural(total, " resource", " resources")));
        var inner = el("ul", "tf-tree");
        n.items.forEach(function (x) {
          item(inner, x, label);
        });
        nodes(inner, n.kids);
        var li = el("li", "tf-twig");
        li.append(head, inner);
        ul.append(li);
      });
    };
    var top = el("ul", "tf-tree");
    root.items.forEach(function (x) {
      item(top, x, "");
    });
    nodes(top, root.kids);
    return top;
  }
  // The text of a resource's link in a block: the keys that tell it from the block's other resources, without the
  // brackets when there is one ("item-a", 0), all of them when there are several, its whole address when none do.
  function keyLabel(x, k) {
    if (!k) return x.address;
    var one = /^\[([^\]]*)\]$/.exec(k);
    return one && (one[1].charAt(0) !== '"' || /^"([^"\\]|\\.)*"$/.test(one[1])) ? one[1] : k;
  }

  // What a resource changes, as one string: resources with the same one change the same attributes in the same
  // way, and are listed together under one description of it.
  function changeKey(x) {
    return [actionWords(x), x.attrs_total, x.attrs_truncated]
      .concat(
        x.attrs.map(function (a) {
          return a.path;
        }),
      )
      .join("\n");
  }
  // One attribute's change, as text that is the same when the change is.
  function sameKey(a) {
    return JSON.stringify([a.before, a.after, a.before_as, a.after_as, a.sensitive, a.unknown, a.cut]);
  }
  // Values are written into a block's description only when they are short: anything longer is on the
  // resource's own page.
  var SAME_SHORT = 60;
  var SAME_MOST = 4;
  var NAMES_MOST = 6;
  function shortValue(a, which) {
    if (a.sensitive) return el("span", "tf-word", "sensitive");
    if (which === "after" && a.unknown) return unknownWord();
    var cut = a.cut.indexOf(which) >= 0;
    var sh = shape(which === "after" ? a.after : a.before, which === "after" ? a.after_as : a.before_as, cut);
    if (!sh) return el("span", "tf-word", "not set");
    var t = sh.open + sh.text + sh.close;
    if (sh.json || sh.cut || t.length > SAME_SHORT || t.indexOf("\n") >= 0) return null;
    return el("code", "tf-v", t);
  }
  // The attributes every resource of a set changes in the same way, path and values, when they are few and
  // short; else null.
  function sameChange(xs) {
    var first = xs[0];
    if (!first.attrs.length || first.attrs.length > SAME_MOST || first.attrs_truncated) return null;
    var shows = sides(first);
    var ul = el("ul", "tf-same");
    for (var k = 0; k < first.attrs.length; k += 1) {
      var a = first.attrs[k];
      var key = sameKey(a);
      for (var m = 1; m < xs.length; m += 1) if (sameKey(xs[m].attrs[k]) !== key) return null;
      var li = el("li");
      li.append(el("code", "tf-path", a.path));
      var line = el("span", "tf-change");
      if (a.sensitive) line.append(shortValue(a, "before"));
      else {
        var before = shows.before ? shortValue(a, "before") : null;
        var after = shows.after ? shortValue(a, "after") : null;
        if ((shows.before && !before) || (shows.after && !after)) return null;
        if (before) line.append(before);
        if (before && after) line.append(el("span", "tf-to", " → "));
        if (after) line.append(after);
      }
      li.append(line);
      ul.append(li);
    }
    return ul;
  }
  // What one set of resources changes, in words: the attributes with their values when they are the same for
  // all, else the names of the first few.
  function changeWords(xs) {
    var x = xs[0];
    var box = el("div", "tf-sig");
    var head = el("p", "tf-sighead");
    var only = group(x);
    // The action is said by the heading of the group, unless this resource also does something else.
    if (x.actions.length !== 1 || x.actions[0] !== only) head.append(actionTag(x));
    var same = sameChange(xs);
    var n = xs.length;
    // What the attributes are to the resource: set by a create, held by what is destroyed or forgotten,
    // changed by the rest.
    var verb = only === "create" ? ["set", "Sets"] : only === "delete" || only === "forget" ? ["had", "Had"] : null;
    verb = verb || ["change", "Changes"];
    var who = n === 1 ? verb[1] : (n === 2 ? "Both " : "All " + n + " ") + verb[0];
    if (!x.attrs.length) {
      head.append(el("span", null, x.attrs_total ? "Attributes cut" : "No attribute changes"));
    } else if (same) {
      head.append(el("span", null, who + ":"));
    } else {
      var names = x.attrs.slice(0, NAMES_MOST).map(function (a) {
        return a.path;
      });
      var more = x.attrs_total - names.length;
      var span = el("span", null, who + " " + names.join(", "));
      if (more > 0) span.append(" and " + more + " more");
      head.append(span);
    }
    box.append(head);
    if (same) box.append(same);
    return box;
  }
  // A resource's link in a block. Its id is where the resource's own page sends "back" to.
  function keyLink(r, b, i) {
    var a = el("a", "tf-key");
    a.id = "tf-r" + i;
    a.href = runHref(r.root, r.id, i);
    a.append(el("code", null, keyLabel(r.resources[i], b.vary[i])));
    return a;
  }
  // More kinds of change than this in one block, and the rest are listed together as "other changes".
  var KINDS_MOST = 6;
  // How a large run is laid out: groups by what happens (what goes away first), in each the blocks of
  // configuration in the order of their first resource, in each the kinds of change, the largest first ("All
  // 12 change flag_a" before the 3 that also change their description). A kind is a list of
  // positions in r.resources; `other` marks the one that holds the rest when a block has too many kinds.
  // A block's steps for the tree: its steps without keys, and with each key that all its resources have, so that
  // a block of one resource is its address, and one of `module.app["a"]` alone sits under that. The keys that
  // differ are each resource's own (`vary`), the text of its link.
  function shared(r, b) {
    var ks = b.ids.map(function (i) {
      return knots(r.resources[i].address);
    });
    var same = ks[0].map(function (k, j) {
      return ks.every(function (o) {
        return o[j][1].join("") === k[1].join("");
      });
    });
    b.parts = [];
    ks[0].forEach(function (k, j) {
      if (k[0]) b.parts.push(k[0]);
      if (same[j]) b.parts.push.apply(b.parts, k[1]);
    });
    b.vary = {};
    b.ids.forEach(function (i, n) {
      b.vary[i] = ks[n]
        .filter(function (k, j) {
          return !same[j];
        })
        .map(function (k) {
          return k[1].join("");
        })
        .join("");
    });
  }
  // A run that is not large is laid out the same way without blocks: groups by what happens, in each the resources
  // as a tree of the steps of their addresses (`large` false). In a large run the tree is of the blocks.
  function layout(r, order, large) {
    var groups = [];
    var at = {};
    var into = function (list, map, key, make) {
      if (!has(map, key)) {
        map[key] = make();
        list.push(map[key]);
      }
      return map[key];
    };
    order.forEach(function (i) {
      var x = r.resources[i];
      var g = into(groups, at, "g=" + group(x), function () {
        return { name: group(x), ids: [], blocks: [], at: {}, large: large };
      });
      g.ids.push(i);
      if (!large) return;
      var bare = knots(x.address).map(function (k) {
        return k[0];
      });
      var b = into(g.blocks, g.at, "=" + bare.join("\n"), function () {
        return { ids: [], kinds: [], at: {} };
      });
      b.ids.push(i);
      into(b.kinds, b.at, "=" + changeKey(x), function () {
        return [];
      }).push(i);
    });
    groups.forEach(function (g) {
      g.blocks.forEach(function (b) {
        shared(r, b);
      });
      var entries = large
        ? g.blocks.map(function (b) {
            return { parts: b.parts, item: b };
          })
        : g.ids.map(function (i) {
            return { parts: steps(r.resources[i].address), item: i };
          });
      g.tree = grow(entries);
      // Whether the tree has a branch at all: when it has none, the two views are the same.
      g.branches = g.tree.kids.some(function (k) {
        return k.kids.length || k.items.length > 1;
      });
      // The flat view is a tree with no branches: everything at the top, in the order it comes.
      if (view === "flat") {
        g.tree = {
          parts: [],
          kids: [],
          items: entries.map(function (e) {
            return e.item;
          }),
        };
      }
      g.blocks.forEach(function (b) {
        b.kinds.sort(function (p, q) {
          return q.length - p.length || p[0] - q[0];
        });
        if (b.kinds.length > KINDS_MOST) {
          var rest = [].concat.apply([], b.kinds.splice(KINDS_MOST - 1)).sort(function (p, q) {
            return p - q;
          });
          rest.other = true;
          b.kinds.push(rest);
        }
      });
    });
    return groups;
  }
  // The positions of a run's resources in the order the page lists them.
  function laidOut(groups) {
    var out = [];
    groups.forEach(function (g) {
      walk(g.tree, function (item) {
        if (!g.large) return out.push(item);
        item.kinds.forEach(function (k) {
          out.push.apply(out, k);
        });
      });
    });
    return out;
  }
  // One block of configuration in a group: its address without keys, how many of its resources the run changes,
  // and those resources by what they change, each a link to its own page.
  // `label` is the block's steps after the branches above it in its group's tree.
  function block(r, b, label) {
    var art = el("article", "tf-res tf-block");
    var head = el("header", "tf-head");
    var n = b.ids.length;
    if (n === 1) {
      var only = el("a", "tf-addr", label || spell(b.parts));
      only.id = "tf-r" + b.ids[0];
      only.href = runHref(r.root, r.id, b.ids[0]);
      head.append(only);
    } else {
      head.append(el("code", "tf-addr", label || spell(b.parts)), el("span", "tf-n", n + " resources"));
    }
    art.append(head);
    b.kinds.forEach(function (ids) {
      var part = el("div", "tf-kind");
      if (ids.other) {
        var other = el("div", "tf-sig");
        other.append(el("p", "tf-sighead", ids.length + " with other changes, on each one's page"));
        part.append(other);
      } else {
        part.append(
          changeWords(
            ids.map(function (i) {
              return r.resources[i];
            }),
          ),
        );
      }
      if (n > 1) {
        var ul = el("ul", "tf-keys");
        ids.forEach(function (i) {
          var li = el("li");
          li.append(keyLink(r, b, i));
          ul.append(li);
        });
        part.append(ul);
      }
      art.append(part);
    });
    return art;
  }

  // A large run as an index: what happens, with counts, as links down to a group for each; in each group the
  // resources by the block of configuration they come from and by what they change. Every resource is a link to
  // its own page. What is destroyed or replaced comes first.
  function indexList(r, groups) {
    var frag = document.createDocumentFragment();
    var jump = el("ul", "lg-list tf-jump");
    groups.forEach(function (g) {
      var li = el("li");
      var a = el("a", "tf-line");
      a.href = "#tf-g-" + g.name;
      var tag = el("span", "tf-act", ACTION[g.name]);
      if (g.name === "delete" || g.name === "replace") tag.dataset.weight = "strong";
      var n = g.ids.length;
      a.append(tag, el("span", "tf-jn", n + plural(n, " resource", " resources")));
      li.append(a);
      jump.append(li);
    });
    frag.append(section("What happens", jump));
    groups.forEach(function (g) {
      var tree = drawTree(
        g.tree,
        function (b, label) {
          return block(r, b, label);
        },
        function (b) {
          return b.ids.length;
        },
      );
      frag.append(groupSection(g, tree));
    });
    return frag;
  }
  // The two views of a run's addresses, as links to the same page; the one shown is not a link.
  function viewSwitch(r) {
    var nav = el("nav", "tf-view");
    nav.setAttribute("aria-label", "How addresses are shown");
    nav.append(el("span", "tf-label", "Addresses"));
    [
      ["tree", "Tree"],
      ["flat", "In full"],
    ].forEach(function (v) {
      if (v[0] === view) return nav.append(el("strong", null, v[1]));
      var a = el("a", null, v[1]);
      a.href = runHref(r.root, r.id, null, v[0]);
      nav.append(a);
    });
    return nav;
  }
  function groupSection(g, body) {
    var n = g.ids.length;
    var sec = section(ACTION[g.name] + " · " + n + plural(n, " resource", " resources"), body);
    sec.id = "tf-g-" + g.name;
    return sec;
  }

  // The links of one resource's page: the one before and the one after in the order the run shows them, and
  // back to where it is in the index.
  function resourceNav(r, order, index) {
    var at = order.indexOf(index);
    var nav = el("nav", "tf-nav");
    nav.setAttribute("aria-label", "Resources of this run");
    var link = function (cls, words, i, hash) {
      var a = el("a", cls, words);
      a.href = runHref(r.root, r.id, i) + (hash || "");
      return a;
    };
    var prev = at > 0 ? link("tf-prev", "Previous", order[at - 1]) : el("span", "tf-prev");
    var next = at < order.length - 1 ? link("tf-next", "Next", order[at + 1]) : el("span", "tf-next");
    var all = link("tf-all", "All " + order.length, null, "#tf-r" + index);
    nav.append(prev, all, next);
    return { nav: nav, at: at };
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
    // An apply that finished is `ok` whatever it changed: `changes` is never used for one.
    var applied = r.kind === "apply" ? (r.resources_total ? "Applied" : "Nothing to apply") : "No changes";
    add("Result", r.result === "failed" ? "Did not finish" : r.result === "changes" ? "Changes" : applied);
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
    return {
      id: id,
      root: root,
      index: index != null && RE_INDEX.test(index) ? Number(index) : null,
      view: q.get("view") === "flat" ? "flat" : "tree",
    };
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
    // Back to the root this run belongs to, not to the page of all roots.
    var back = $(".tf-back a");
    if (back) {
      setText(back, r.root);
      back.setAttribute("href", rootHref(r.root));
    }
    var fresh = document.createDocumentFragment();
    fresh.append(runCounts(r), " · " + when(r.at));
    var state = has(WORD, r.state) ? r.state : "unknown";
    verdict(state, runTitle(r), fresh, runBadge(null, r, state));

    var one = wanted();
    view = one ? one.view : "tree";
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
    if (r.kind === "apply" && r.result !== "failed" && hasUnknown(r)) {
      note.push(
        "Values the plan could not know read “set by the apply”: the exporter could not read what they " +
          "became from the state after the apply.",
      );
    }
    // A large run is laid out as an index, a smaller one is shown whole, both in groups by what happens and in each
    // as a tree of addresses. A resource's page follows that order for "Previous" and "Next".
    var large = r.resources.length > INDEX_OVER;
    var groups = layout(r, ordered(r.resources), large);
    var order = laidOut(groups);
    var asIndex = index == null && large;
    var switchable =
      view === "flat" ||
      groups.some(function (g) {
        return g.branches;
      });
    if (asIndex) {
      note.push(
        "A large run, so its resources are grouped: by what happens to them, then by the block of configuration " +
          "they come from, under the parts of the address they share. Each name opens that resource with every " +
          "attribute it changes.",
      );
    }
    notices(note);

    var frag = document.createDocumentFragment();
    var panel = el("div", "tf-panel");
    panel.append(facts(r));
    var facts1 = section("Run", panel);

    if (index != null) {
      // One resource: it comes first, under the way to the one before and after it, which stays in one place
      // from one resource to the next. The run's facts are below.
      var nav = resourceNav(r, order, index);
      var wrap = el("div", "tf-list");
      wrap.append(resource(r.resources[index], index, true));
      frag.append(nav.nav, section("Resource " + (nav.at + 1) + " of " + order.length, wrap), facts1);
    } else if (asIndex) {
      frag.append(facts1);
      if (switchable) frag.append(viewSwitch(r));
      frag.append(indexList(r, groups));
    } else {
      frag.append(facts1);
      if (switchable && r.resources.length) frag.append(viewSwitch(r));
    }
    if (index == null && !asIndex && r.resources.length) {
      // The budget is spent in the order the resources are drawn.
      var left = ATTR_BUDGET;
      var full = {};
      order.forEach(function (i) {
        var x = r.resources[i];
        full[i] = x.attrs.length <= left;
        if (full[i]) left -= x.attrs.length;
      });
      groups.forEach(function (g) {
        var tree = drawTree(
          g.tree,
          function (i, label) {
            return resource(r.resources[i], i, full[i], label);
          },
          function () {
            return 1;
          },
        );
        frag.append(groupSection(g, tree));
      });
    }
    body.replaceChildren(frag);
    goToMark();
  }

  // After "All" on a resource's page, the index opens where that resource is, with its link in focus. The page
  // is drawn after it loads, so the browser's own jump to the address's #part has found nothing to go to.
  function goToMark() {
    var id = location.hash.slice(1);
    if (!/^tf-(r[0-9]{1,4}|g-[a-z]{1,8})$/.test(id)) return;
    var to = document.getElementById(id);
    if (!to) return;
    to.scrollIntoView({ block: "center" });
    if (to.tagName === "A") to.focus({ preventScroll: true });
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
            reason: text(r.reason),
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

  var FEATURE = "tofu";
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
    var s = live ? LIVE_POLL : data ? Math.min(Math.max(data.interval, 5), 3600) : 60;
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
    listen();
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
