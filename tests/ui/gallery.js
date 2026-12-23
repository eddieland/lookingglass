// Gallery only, never served. Stands in for /status.json in the frames of gallery.html so the real status.js can
// be watched in every state from disk. The frame's query picks the state and the variations:
//   ?state=ok|warn|fail|unknown|stale|empty|loading|failed   &title=long   &extra=1   &rows=20   &long=1
(function () {
  "use strict";
  var q = new URLSearchParams(location.search);
  var state = q.get("state") || "ok";
  var ISO = /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$/;

  // The fixtures are static, so every time in them is moved by one offset: generated 40 s ago, or 14 min ago
  // for the stale one, which must stay older than three intervals.
  function shift(x, by) {
    if (typeof x === "string" && ISO.test(x)) return new Date(Date.parse(x) + by).toISOString().replace(".000", "");
    if (Array.isArray(x)) {
      return x.map(function (v) {
        return shift(v, by);
      });
    }
    if (x && typeof x === "object") {
      var o = {};
      Object.keys(x).forEach(function (k) {
        o[k] = shift(x[k], by);
      });
      return o;
    }
    return x;
  }

  function vary(d) {
    var i;
    if (q.get("rows")) {
      // Twenty rows: the page just gets longer.
      for (i = d.checks.length + d.features.length; i < Number(q.get("rows")); i++) {
        d.checks.push({
          id: "extra_" + i,
          group: "optional",
          label: "Extra check " + i,
          state: "ok",
          value: i,
          unit: "items",
          at: null,
          last_ok_at: d.generated_at,
          reason: null,
        });
        d.counts.ok++;
      }
    }
    if (q.get("long")) {
      // The longest value the aggregator lets through: it wraps under the name, never under the badge.
      d.checks[1].value = "abcdefghijklmnopqrstuvwx";
      d.checks[1].unit = "abcdefghijklmnop";
      d.checks[1].reason = "abcdefghijklmnopqrstuvwx";
      d.checks[1].label = "A label of thirty two characters";
      d.features[0].count = 123456789012;
      d.features[0].count_unit = "abcdefghijkl";
    }
    return d;
  }

  function document_() {
    var src = window.LG_FIXTURES[state];
    var age = state === "stale" ? 14 * 60000 : 40000;
    return vary(shift(src, Date.now() - age - Date.parse(src.generated_at)));
  }

  window.fetch = function () {
    if (state === "loading") return new Promise(function () {});
    if (state === "failed") return Promise.reject(new Error("gallery: fetch failed"));
    return Promise.resolve({
      ok: true,
      json: function () {
        return Promise.resolve(document_());
      },
    });
  };

  document.addEventListener("DOMContentLoaded", function () {
    var title = document.querySelector(".lg-title");
    if (q.get("title") === "long" && title) {
      title.textContent = "A deliberately long site title that has to wrap onto a second line on a narrow screen";
    }
    var cards = document.querySelector(".lg-cards");
    if (q.get("extra") && cards) {
      // A feature with no entry in status.json: a card without a badge.
      var card = cards.firstElementChild.cloneNode(true);
      card.dataset.feature = "extra";
      card.querySelector(".n").textContent = "Extra";
      card.querySelector(".s").textContent = "A feature with no status entry";
      cards.append(card);
    }
  });
})();
