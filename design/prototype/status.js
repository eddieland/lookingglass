// Renders /status and overlays the landing page from status.json. Read-only: one GET, no other requests.
(function () {
  var $ = function (s, r) {
    return (r || document).querySelector(s);
  };
  var el = function (tag, cls, text) {
    var e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text != null) e.textContent = text;
    return e;
  };
  var WORD = { ok: "OK", warn: "Warning", fail: "Failing", unknown: "Unknown", stale: "Stale" };
  var REASON = {
    timeout: "Timed out",
    exit: "Exited with an error",
    bad_json: "Unreadable output",
    missing: "Not found",
  };
  var GROUPS = [
    ["box", "Box"],
    ["portal", "Portal"],
    ["optional", "Optional"],
  ];
  var data = null,
    failed = false;

  function age(t) {
    var s = Math.max(0, Math.round((Date.now() - new Date(t)) / 1000));
    if (s < 90) return s + " s ago";
    var m = Math.round(s / 60);
    if (m < 90) return m + " min ago";
    var h = Math.round(m / 60);
    if (h < 36) return h + " h ago";
    return Math.round(h / 24) + " d ago";
  }
  function clock(t) {
    var d = new Date(t),
      n = new Date(),
      p = function (x) {
        return String(x).padStart(2, "0");
      };
    var hm = p(d.getHours()) + ":" + p(d.getMinutes());
    return d.toDateString() === n.toDateString()
      ? hm
      : d.getDate() + " " + d.toLocaleString("en", { month: "short" }) + " " + hm;
  }
  function when(t) {
    return age(t) + " · " + clock(t);
  }
  function duration(s) {
    var d = Math.floor(s / 86400),
      h = Math.floor((s % 86400) / 3600),
      m = Math.floor((s % 3600) / 60);
    return d ? d + " d " + h + " h" : h ? h + " h " + m + " min" : m + " min";
  }
  function badge(state) {
    var b = el("span", "lg-badge", WORD[state] || state);
    b.dataset.state = state;
    return b;
  }
  function isStale() {
    return failed || !data || Date.now() - new Date(data.generated_at) > 3 * data.interval * 1000;
  }
  function shown(state) {
    return isStale() ? "stale" : state;
  }

  function rows() {
    var out = data.checks.map(function (c) {
      var v = [];
      if (c.reason) v.push(REASON[c.reason] || c.reason.replace(/_/g, " "));
      if (c.value != null)
        v.push(
          c.unit === "seconds" ? duration(c.value) : c.value + (c.unit ? (c.unit[0] === "%" ? "" : " ") + c.unit : ""),
        );
      var t = c.at ? when(c.at) : c.state !== "ok" && c.last_ok_at ? "last OK " + age(c.last_ok_at) : "";
      return { group: c.group, label: c.label, state: c.state, v: v.join(" · "), t: t };
    });
    data.features.forEach(function (f) {
      var v = f.state === "ok" ? f.count + " " + f.count_unit : "Build failed · serving the last good build";
      out.push({ group: "portal", label: f.title + " build", state: f.state, v: v, t: "built " + when(f.built_at) });
    });
    return out;
  }

  function verdict() {
    var box = $(".lg-verdict");
    if (!box) return;
    var h = $("h1", box),
      fresh = $(".lg-fresh", box),
      old = $(".lg-badge", box);
    if (old) old.remove();
    if (!data && !failed) {
      box.dataset.state = "loading";
      h.textContent = "Reading status…";
      fresh.textContent = "";
      return;
    }
    var c = data ? data.counts : null,
      n = c ? c.ok + c.warn + c.fail + c.unknown : 0,
      state = shown(data ? data.state : "stale");
    box.dataset.state = state;
    h.textContent = failed
      ? "Status is unavailable"
      : state === "stale"
        ? "Status is stale"
        : state === "fail"
          ? c.fail + " of " + n + " failing"
          : state === "unknown"
            ? c.unknown + " of " + n + " could not be checked"
            : state === "warn"
              ? c.warn + " of " + n + (c.warn === 1 ? " needs" : " need") + " attention"
              : "All " + n + " checks OK";
    h.after(badge(state));
    fresh.textContent = !data
      ? "The page could not read status.json."
      : (state === "stale" ? "Last update " : "Updated ") + when(data.generated_at);
  }

  function notice() {
    var n = $(".lg-notice");
    if (!n) return;
    var stale = data && isStale() && !failed;
    n.hidden = !stale;
    if (stale) {
      n.textContent = "";
      n.append(
        "The status updater has not written since " +
          clock(data.generated_at) +
          ". The values below are the last ones it recorded. Run ",
        el("code", null, "./lookingglass doctor"),
        " on the box.",
      );
    }
  }

  function groups() {
    var root = $("#lg-groups");
    if (!root || !data) return;
    root.textContent = "";
    var all = rows();
    GROUPS.forEach(function (g) {
      var mine = all.filter(function (r) {
        return r.group === g[0];
      });
      if (!mine.length) return;
      var sec = el("section", "lg-group"),
        ul = el("ul", "lg-list");
      sec.append(el("h2", null, g[1]), ul);
      mine.forEach(function (r) {
        var li = el("li", "lg-check"),
          m = el("span", "m");
        m.append(el("span", "v", r.v), el("span", "t", r.t));
        li.append(el("span", "n", r.label), m, badge(shown(r.state)));
        ul.append(li);
      });
      root.append(sec);
    });
  }

  function cards() {
    document.querySelectorAll(".lg-card").forEach(function (card) {
      var old = $(".lg-badge", card);
      if (old) old.remove();
      var f = $(".f", card);
      f.textContent = "";
      if (!data) return;
      var name = card.dataset.feature,
        state,
        fact;
      if (name === "status") {
        var c = data.counts,
          n = c.ok + c.warn + c.fail + c.unknown,
          bad = n - c.ok;
        state = data.state;
        fact =
          n +
          " checks · " +
          (bad ? bad + (bad === 1 ? " needs" : " need") + " a look" : "all OK") +
          (isStale() ? " as of " + clock(data.generated_at) : "");
      } else {
        var ft = data.features.filter(function (x) {
          return x.name === name;
        })[0];
        if (!ft) return;
        state = ft.state;
        fact = ft.count + " " + ft.count_unit + " · built " + when(ft.built_at);
      }
      $(".s", card).after(badge(shown(state)));
      f.textContent = fact;
    });
  }

  function meta() {
    var m = $("#lg-host");
    if (m && data) m.textContent = data.host;
  }
  function render() {
    verdict();
    notice();
    groups();
    cards();
    meta();
  }
  function load() {
    var p = window.LG_FIXTURE
      ? window.LG_FIXTURE()
      : fetch("/status.json", { cache: "no-store" }).then(function (r) {
          if (!r.ok) throw 0;
          return r.json();
        });
    data = window.LG_FIXTURE ? null : data;
    render();
    p.then(
      function (d) {
        data = d;
        failed = false;
        render();
      },
      function () {
        failed = true;
        render();
      },
    );
  }
  load();
  setInterval(function () {
    if (!document.hidden) render();
  }, 10000);
  setInterval(function () {
    if (!document.hidden && !window.LG_FIXTURE) load();
  }, 60000);
  addEventListener("hashchange", load);
  document.addEventListener("visibilitychange", function () {
    if (!document.hidden) render();
  });
})();
