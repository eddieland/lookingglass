// Draws /status and fills in the landing page from /status.json. Read-only: one GET, repeated on an interval.
// Every string reaches the page through textContent, so nothing in status.json can become markup.
(function () {
  "use strict";

  // Lets the stylesheet tell "still loading" from "JavaScript is off" before the body is drawn.
  document.documentElement.classList.add("lg-js");

  var WORD = { ok: "OK", warn: "Warning", fail: "Failing", unknown: "Unknown", stale: "Stale" };
  var REASON = {
    timeout: "Timed out",
    exit: "Exited with an error",
    bad_json: "Unreadable output",
    missing: "Not found",
    not_built: "Not built yet",
    no_output: "Produced no page",
  };
  var BUILD = { exit: "Build failed", timeout: "Build timed out", no_output: "Build produced no page" };
  var GROUPS = [
    ["box", "Box"],
    ["services", "Services"],
    ["portal", "Portal"],
    ["optional", "Optional"],
  ];
  var WORST_FIRST = ["fail", "unknown", "warn"];
  var AGENTS_URL = "/sessions";
  var ENDED_CAP = 50; // the sessions build keeps no more ended sessions than this
  var FETCH_TIMEOUT = 10000;
  var TICK = 10000;

  var data = null; // the last good status.json
  var failed = false; // the last fetch did not produce one
  var skew = 0; // browser clock minus server clock, so a wrong phone clock does not read as stale
  var busy = false;
  var timer = 0;
  var live = false; // the event stream is open: it says when to fetch, and the timer is only a fallback
  var LIVE_POLL = 300; // seconds between fetches while the stream is open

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
  function duration(s) {
    var d = Math.floor(s / 86400);
    var h = Math.floor((s % 86400) / 3600);
    var m = Math.floor((s % 3600) / 60);
    if (d) return d + " d " + h + " h";
    if (h) return h + " h " + m + " min";
    return m + " min";
  }
  function join(parts) {
    return parts
      .filter(function (p) {
        return p;
      })
      .join(" · ");
  }

  function total() {
    var c = data.counts;
    return c.ok + c.warn + c.fail + c.unknown;
  }
  function isStale() {
    return failed || !data || now() - ms(data.generated_at) > 3 * data.interval * 1000;
  }
  // A state the page does not know is shown as Unknown; nothing can be trusted once the data is stale.
  function shown(state) {
    if (isStale()) return "stale";
    return Object.prototype.hasOwnProperty.call(WORD, state) ? state : "unknown";
  }
  function overall() {
    if (!data) return "stale";
    return total() === 0 && !isStale() ? "unknown" : shown(data.state);
  }

  // Reuses the badge that is already there, so a change of state can animate and nothing is redrawn for no reason.
  function badge(old, state) {
    var b = old || el("span", "lg-badge");
    setText(b, WORD[state]);
    setState(b, state);
    return b;
  }

  function reason(code) {
    return Object.prototype.hasOwnProperty.call(REASON, code) ? REASON[code] : words(code);
  }
  function measure(c) {
    if (c.value == null) return "";
    if (c.unit === "seconds" && typeof c.value === "number") return duration(c.value);
    if (typeof c.value !== "number") return words(c.value);
    if (!c.unit) return String(c.value);
    return c.value + (c.unit.charAt(0) === "%" ? "" : " ") + c.unit;
  }
  function featureValue(f) {
    var size = f.count != null ? f.count + (f.count_unit ? " " + f.count_unit : "") : "";
    if (f.state === "ok") return size;
    if (f.state === "fail") {
      var what = Object.prototype.hasOwnProperty.call(BUILD, f.reason) ? BUILD[f.reason] : "Build failed";
      return what + " · " + (f.built_at ? "serving the last good build" : "nothing to serve yet");
    }
    return join([f.reason ? reason(f.reason) : "", size]);
  }
  function built(f) {
    var w = when(f.built_at);
    return w ? "built " + w : "";
  }

  function rows() {
    var out = data.checks.map(function (c) {
      var at = when(c.at);
      var lastOk = ms(c.last_ok_at);
      var fine = lastOk == null ? "" : "last OK " + age(lastOk);
      return {
        group: c.group,
        label: c.label,
        state: c.state,
        v: join([c.reason ? reason(c.reason) : "", measure(c)]),
        t: at || (c.state !== "ok" ? fine : ""),
        since: fine,
      };
    });
    data.features.forEach(function (f) {
      out.push({
        group: "portal",
        label: (f.title || f.name) + " build",
        state: f.state,
        v: featureValue(f),
        t: built(f),
        since: built(f),
      });
    });
    return out;
  }
  function checkRow(name, v, t, state) {
    var li = el("li", "lg-check");
    var n = el("span", "n");
    var m = el("span", "m");
    n.append(name);
    if (v) m.append(el("span", "v", v));
    if (t) m.append(el("span", "t", t));
    li.append(n, m);
    if (state) li.append(badge(null, state));
    return li;
  }

  function sentence(state) {
    if (failed) return "Status is unavailable";
    var c = data.counts;
    var n = total();
    if (state === "stale") return "Status is stale";
    if (n === 0) return "No checks reported";
    if (state === "fail") return c.fail + " of " + n + " failing";
    if (state === "unknown") return c.unknown + " of " + n + " could not be checked";
    if (state === "warn") return c.warn + " of " + n + plural(c.warn, " needs", " need") + " attention";
    return plural(n, "The 1 check is OK", "All " + n + " checks OK");
  }

  function verdict() {
    var box = $(".lg-verdict");
    if (!box) return;
    var h = $("h1", box);
    var fresh = $(".lg-fresh", box);
    var old = $(".lg-badge", box);
    if (!data && !failed) {
      setState(box, "loading");
      setText(h, "Reading status…");
      setText(fresh, "");
      if (old) old.remove();
      return;
    }
    var state = overall();
    setState(box, state);
    setText(h, sentence(state));
    if (!old) h.after(badge(null, state));
    else badge(old, state);
    setText(
      fresh,
      data
        ? (state === "stale" ? "Last update " : "Updated ") + when(data.generated_at)
        : "The page could not read status.json.",
    );
  }

  function notice() {
    var n = $(".lg-notice[data-lg-stale]");
    if (!n) return;
    var stale = !!data && !failed && isStale();
    if (stale) {
      // Built from text nodes and one <code>, and only when the sentence changes.
      var since = clock(ms(data.generated_at));
      if (n.dataset.since !== since) {
        n.dataset.since = since;
        n.textContent = "";
        n.append(
          "The status updater has not written since " +
            since +
            ". The values shown are the last ones it recorded. Run ",
          el("code", null, "./lookingglass doctor"),
          " on the box.",
        );
      }
    }
    n.hidden = !stale;
  }

  function link(href, cls, text) {
    var a = el("a", cls, text);
    a.href = href;
    return a;
  }

  // What needs a look, worst first: every check and build that is not OK, then the sessions waiting for an answer.
  function needs() {
    var list = [];
    var all = rows();
    WORST_FIRST.forEach(function (state) {
      all.forEach(function (r) {
        if (shown(r.state) === state) list.push(checkRow(r.label, r.v, r.since, state));
      });
    });
    var n = data.agents ? data.agents.waiting : 0;
    if (n) {
      var v = n + plural(n, " session needs", " sessions need") + " an answer";
      list.push(checkRow(link(AGENTS_URL, "", "Agents waiting"), v));
    }
    return list;
  }

  // One line on the agent sessions. Stale counts carry their time.
  function agentsFact() {
    var g = data.agents;
    var known = g.working + g.waiting + g.idle;
    var parts = ["working", "waiting", "idle", "unknown"]
      .filter(function (k) {
        return g[k];
      })
      .map(function (k) {
        return g[k] + " " + k;
      });
    var last = ms(g.last_activity);
    // On a phone the line wraps between two facts, not inside one.
    var whole = function (s) {
      return s.replace(/ /g, "\u00a0");
    };
    return join([
      !g.sessions
        ? "none running"
        : known
          ? parts.join(", ")
          : g.sessions + plural(g.sessions, " session", " sessions"),
      g.ended_24h ? whole(g.ended_24h + (g.ended_24h >= ENDED_CAP ? " or more" : "") + " ended in 24 h") : "",
      whole(isStale() ? "as of " + clock(ms(g.at)) : last == null ? "" : "last active " + age(last)),
    ]);
  }

  // "Needs you", or one quiet line. Stale data makes no claim about what needs a look: the verdict speaks for it.
  function needsBlock(max) {
    if (!data || isStale()) return null;
    var list = needs();
    if (!list.length) return total() ? el("p", "lg-quiet", "No check needs a look") : null;
    var sec = el("section", "lg-group");
    var ul = el("ul", "lg-list");
    ul.append.apply(ul, list.slice(0, max || list.length));
    if (max && list.length > max) ul.append(checkRow(link("/status", "", "and " + (list.length - max) + " more")));
    sec.append(el("h2", null, "Needs you"), ul);
    return sec;
  }

  // The block under the verdict. What has not changed is left alone, so a tap or the keyboard focus is never lost
  // to the age that ticks in the agents line.
  function glance() {
    var root = $("#lg-glance");
    if (!root) return;
    if (data || failed) root.removeAttribute("data-state");
    else setState(root, "loading");

    var old = $(".lg-group, .lg-quiet", root);
    var next = needsBlock(Number(root.dataset.lgMax));
    if (!next) {
      if (old) old.remove();
    } else if (!old) {
      root.prepend(next);
    } else if (!next.isEqualNode(old)) {
      var href = old.contains(document.activeElement) ? document.activeElement.getAttribute("href") : null;
      old.replaceWith(next);
      if (href) {
        // Each address is in the list once at most.
        var same = $('a[href="' + href + '"]', next);
        if (same) same.focus({ preventScroll: true });
      }
    }

    var line = $(".lg-agents", root);
    if (!data || !data.agents) {
      if (line) line.remove();
      return;
    }
    if (!line) {
      line = link(AGENTS_URL, "lg-agents");
      var text = el("span");
      text.append(el("span", "n", "Agents"), " ", el("span", "f"));
      line.append(text);
      root.append(line);
    }
    setText($(".f", line), agentsFact());
  }

  function groups() {
    var root = $("#lg-groups");
    if (!root || !data) return;
    var all = rows();
    var frag = document.createDocumentFragment();
    GROUPS.forEach(function (g) {
      var mine = all.filter(function (r) {
        return r.group === g[0];
      });
      if (!mine.length) return;
      var sec = el("section", "lg-group");
      var ul = el("ul", "lg-list");
      sec.append(el("h2", null, g[1]), ul);
      mine.forEach(function (r) {
        ul.append(checkRow(r.label, r.v, r.t, shown(r.state)));
      });
      frag.append(sec);
    });
    root.replaceChildren(frag);
  }

  // What a landing card says: the status card carries the roll-up, any other card its own feature's build, or
  // the feature's own check when it has one.
  function cardFact(name) {
    if (name === "status") {
      var n = total();
      var bad = n - data.counts.ok;
      if (n === 0) return { state: "unknown", fact: "No checks reported" };
      return {
        state: data.state,
        fact:
          n +
          plural(n, " check", " checks") +
          " · " +
          (bad ? bad + plural(bad, " needs", " need") + " a look" : "all OK") +
          (isStale() ? " as of " + clock(ms(data.generated_at)) : ""),
      };
    }
    var f = data.features.filter(function (x) {
      return x.name === name;
    })[0];
    if (!f) return null;
    var size = f.count != null ? f.count + (f.count_unit ? " " + f.count_unit : "") : "";
    // A check named after the feature is the feature's own verdict (the tofu check, for one). While the build is
    // good and that check is not, the card says what the check says, so it never reads OK above a failing page.
    var own = data.checks.filter(function (c) {
      return c.id === name.replace(/-/g, "_");
    })[0];
    if (f.state === "ok" && own && own.state !== "ok") {
      return { state: own.state, fact: join([own.reason ? reason(own.reason) : "", measure(own)]) || size };
    }
    return { state: f.state, fact: join([size, built(f)]) || (f.reason ? reason(f.reason) : "") };
  }

  function cards() {
    document.querySelectorAll(".lg-card").forEach(function (card) {
      var old = $(".lg-badge", card);
      var fact = $(".f", card);
      var info = data ? cardFact(card.dataset.feature) : null;
      if (!info) {
        // No status entry (or no data at all): the card stays a plain link, without a badge.
        if (old) old.remove();
        setText(fact, "");
        return;
      }
      var state = shown(info.state);
      if (!old) card.insertBefore(badge(null, state), fact);
      else badge(old, state);
      setText(fact, info.fact);
    });
  }

  function meta() {
    if (!data) return;
    document.querySelectorAll(".lg-host").forEach(function (n) {
      setText(n, data.host);
    });
    document.querySelectorAll(".lg-interval").forEach(function (n) {
      setText(n, String(data.interval));
    });
  }

  function render() {
    verdict();
    notice();
    glance();
    groups();
    cards();
    meta();
  }

  function isObject(x) {
    return x !== null && typeof x === "object" && !Array.isArray(x);
  }
  // The agents' counts, or null: a status.json from before they were there has none.
  function cleanAgents(g) {
    if (!isObject(g) || ms(g.at) == null) return null;
    var out = { at: g.at, last_activity: ms(g.last_activity) == null ? null : g.last_activity };
    var whole = ["sessions", "working", "waiting", "idle", "unknown", "ended_24h"].every(function (k) {
      out[k] = g[k];
      return typeof g[k] === "number" && isFinite(g[k]) && g[k] >= 0;
    });
    return whole ? out : null;
  }
  // Keeps what the page can draw and repairs the rest, so one odd field never blanks the page.
  // Returns null when the document is not a status.json at all.
  function clean(d) {
    if (!isObject(d) || ms(d.generated_at) == null) return null;
    var counts = isObject(d.counts) ? d.counts : {};
    var count = function (k) {
      return typeof counts[k] === "number" && counts[k] >= 0 ? counts[k] : 0;
    };
    var list = function (a) {
      return Array.isArray(a) ? a.filter(isObject) : [];
    };
    var text = function (x) {
      return typeof x === "string" ? x : null;
    };
    var value = function (x) {
      return typeof x === "string" || (typeof x === "number" && isFinite(x)) ? x : null;
    };
    return {
      generated_at: d.generated_at,
      interval: typeof d.interval === "number" && d.interval > 0 ? d.interval : 60,
      host: text(d.host) || "",
      state: text(d.state) || "unknown",
      counts: { ok: count("ok"), warn: count("warn"), fail: count("fail"), unknown: count("unknown") },
      checks: list(d.checks).map(function (c) {
        return {
          id: text(c.id),
          group: text(c.group) || "box",
          label: text(c.label) || text(c.id) || "Check",
          state: text(c.state) || "unknown",
          value: value(c.value),
          unit: text(c.unit),
          at: text(c.at),
          last_ok_at: text(c.last_ok_at),
          reason: text(c.reason),
        };
      }),
      features: list(d.features).map(function (f) {
        return {
          name: text(f.name) || "",
          title: text(f.title),
          state: text(f.state) || "unknown",
          built_at: text(f.built_at),
          count: typeof f.count === "number" && isFinite(f.count) ? f.count : null,
          count_unit: text(f.count_unit),
          reason: text(f.reason),
        };
      }),
      agents: cleanAgents(d.agents),
    };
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
    var ctl = typeof AbortController === "function" ? new AbortController() : null;
    var giveUp = setTimeout(function () {
      if (ctl) ctl.abort();
    }, FETCH_TIMEOUT);
    var sent = Date.now();
    fetch("/status.json", { cache: "no-store", signal: ctl ? ctl.signal : undefined })
      .then(function (r) {
        if (!r.ok) throw new Error("status " + r.status);
        var served = r.headers ? Date.parse(r.headers.get("Date") || "") : NaN;
        return r.json().then(function (d) {
          var good = clean(d);
          if (!good) throw new Error("not a status document");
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

  // The Rust server's event stream (design/live.md) says when a build has published, so the page fetches then
  // instead of on a timer. Where there is none (Caddy answers 404, or 503 when too many are open) the browser
  // gives up on it and the timer goes on as before.
  function listen() {
    if (typeof EventSource !== "function") return;
    var events;
    try {
      events = new EventSource("/api/v1/events");
    } catch (e) {
      return; // a page opened from disk, as the gallery is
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
    events.addEventListener("build", function () {
      if (!document.hidden) load();
    });
  }

  function start() {
    render();
    load();
    listen();
    setInterval(function () {
      if (!document.hidden) render();
    }, TICK);
    document.addEventListener("visibilitychange", function () {
      if (document.hidden) return;
      render();
      load();
    });
  }

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", start);
  else start();
})();
