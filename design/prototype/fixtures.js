// Prototype only: stands in for /status.json and lets the viewer force a state and a theme through the hash.
(function () {
  function parse() {
    var p = (location.hash || "#ok").slice(1).split("-");
    return { state: p[0] || "ok", theme: p[1] || "" };
  }
  function apply() {
    var t = parse().theme;
    if (t) document.documentElement.dataset.theme = t;
    else delete document.documentElement.dataset.theme;
  }
  apply();
  addEventListener("hashchange", apply);
  var iso = function (ms) {
    return new Date(ms).toISOString();
  };
  window.LG_FIXTURE = function () {
    var s = parse().state,
      now = Date.now(),
      M = 60000,
      H = 3600000,
      D = 86400000;
    if (s === "loading") return new Promise(function () {});
    var gen = now - (s === "stale" ? 14 * M : 40000);
    var checks = [
      {
        id: "uptime",
        group: "box",
        label: "Uptime",
        state: "ok",
        value: 12 * 86400 + 4 * 3600,
        unit: "seconds",
        at: null,
        last_ok_at: iso(gen),
        reason: null,
      },
      {
        id: "disk",
        group: "box",
        label: "Disk",
        state: "ok",
        value: 81,
        unit: "% free",
        at: null,
        last_ok_at: iso(gen),
        reason: null,
      },
      {
        id: "tailscale",
        group: "box",
        label: "Tailscale",
        state: "ok",
        value: "connected",
        unit: null,
        at: null,
        last_ok_at: iso(gen),
        reason: null,
      },
      {
        id: "service",
        group: "portal",
        label: "Service",
        state: "ok",
        value: "running",
        unit: null,
        at: iso(now - 12 * D - 4 * H),
        last_ok_at: iso(gen),
        reason: null,
      },
      {
        id: "vault_git",
        group: "optional",
        label: "Vault sync",
        state: "ok",
        value: null,
        unit: null,
        at: iso(now - 22 * M),
        last_ok_at: iso(gen),
        reason: null,
      },
    ];
    var notes = {
      name: "notes",
      route: "/notes",
      title: "Notes",
      state: "ok",
      built_at: iso(gen - 2 * M),
      attempted_at: iso(gen - 2 * M),
      count: 212,
      count_unit: "pages",
      reason: null,
    };
    if (s === "warn" || s === "fail") {
      checks[4].state = "warn";
      checks[4].at = iso(now - 3 * H - 5 * M);
      checks[4].last_ok_at = iso(now - 2 * H);
    }
    if (s === "fail") {
      checks[2] = {
        id: "tailscale",
        group: "box",
        label: "Tailscale",
        state: "unknown",
        value: null,
        unit: null,
        at: null,
        last_ok_at: iso(now - 3 * M),
        reason: "timeout",
      };
      notes.state = "fail";
      notes.reason = "exit";
      notes.built_at = iso(now - 18 * M);
      notes.attempted_at = iso(now - 3 * M);
    }
    var all = checks
        .map(function (c) {
          return c.state;
        })
        .concat(notes.state),
      counts = { ok: 0, warn: 0, fail: 0, unknown: 0 };
    all.forEach(function (x) {
      counts[x]++;
    });
    var state = counts.fail ? "fail" : counts.unknown ? "unknown" : counts.warn ? "warn" : "ok";
    return Promise.resolve({
      schema: 1,
      generated_at: iso(gen),
      interval: 60,
      host: "examplebox",
      state: state,
      counts: counts,
      checks: checks,
      features: [notes],
    });
  };
})();
