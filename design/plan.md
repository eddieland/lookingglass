# Design plan

What to build for the three surfaces in [SPEC.md](../SPEC.md): the landing page, the status page and the notes theme,
plus the error pages Caddy serves. It fixes the screens, the regions on each, the shared components, the state
vocabulary, the tokens and the data the pages read.

[`prototype/`](prototype/) shows all of it at real size. Open `prototype/index.html` in a browser: its controls switch
the screen, the state of the box, phone or desktop width and the theme. `prototype/lg.css` and `prototype/status.js`
are the reference for packages A, C and D below. Where they and this page differ, they win.

Decisions taken with Eddie:

- The landing page carries the health verdict.
- The notes theme may use Quartz config plus one custom stylesheet, with no custom Quartz components.
- The look is plain and conventional, with no visual metaphor.

## Surfaces

| Route          | Kind           | The visitor's job                                       | Rendered by                                                               | Source lives in              |
| -------------- | -------------- | ------------------------------------------------------- | ------------------------------------------------------------------------- | ---------------------------- |
| `/`            | Working screen | See whether the box is fine at a glance, then go on     | HTML generated from the feature manifests; state filled in by `status.js` | `site/`, `lib/landing.sh`    |
| `/status`      | Working screen | See which check is not fine and since when              | Static HTML shell; rows drawn by `status.js` from `/status.json`          | `features/status/page/`      |
| `/notes/*`     | Reading page   | Find and read a note                                    | Quartz v4, themed by config and one stylesheet                            | `features/notes/theme/`      |
| 403, 404, 503  | Dead end       | Understand why, and get back to `/`                     | Static HTML through Caddy `handle_errors`                                 | `site/errors/`               |
| `/status.json` | Data           | Agents and `doctor` read it                             | Status aggregator                                                         | `features/status/`           |

Rules that hold on every surface:

- One bar at the top of every portal page: the site title (links to `/`) and one link per feature. The current page
  is marked with `aria-current="page"`.
- One breakpoint at 600px. Below it everything is one column. Above it the content column is capped at 720px for
  working screens. Nothing stretches to fill a desktop window.
- No control changes anything. The only interactive elements are links. No buttons, forms, toggles or menus on `/` and
  `/status`.
- Links work with JavaScript off. State needs JavaScript; without it the page says so and links to `/status.json`.
- Every asset is same-origin. Caddy sends `Content-Security-Policy: default-src 'self'` on portal pages, so no inline
  script or style.
- Light and dark both ship and follow `prefers-color-scheme`. There is no theme switch.

## Look

White panels on a light grey page, the system font, one blue for links, and the green, amber and red everyone already
reads as fine, look soon and broken. It should sit comfortably beside the Tailscale admin console or a GitHub settings
page. The quality comes from ordinary things done carefully: one type scale, one spacing scale, aligned columns,
tabular numerals, real contrast in both themes, and nothing on the page that is not a state, a time, a count or a link.

### Colour tokens

| Token                        | Light                 | Dark                  | Used for                                     |
| ---------------------------- | --------------------- | --------------------- | -------------------------------------------- |
| `--lg-ground`                | `#F5F6F7`             | `#0F1114`             | Page background                              |
| `--lg-surface`               | `#FFFFFF`             | `#181B20`             | Panels: the bar, verdict, check lists, cards |
| `--lg-ink`                   | `#16181D`             | `#E8EAED`             | Text                                         |
| `--lg-ink-2`                 | `#5A616C`             | `#A0A7B2`             | Values, times, group headings                |
| `--lg-rule`                  | `#DDE0E4`             | `#2A2F37`             | 1px borders and row dividers                 |
| `--lg-accent`                | `#2456D6`             | `#8AB0FF`             | Links and focus rings only                   |
| `--lg-ok`                    | `#18794E`             | `#5FD08F`             | OK badge                                     |
| `--lg-warn`, `-tint`         | `#8F5200`, `#FBEBC8`  | `#EDB95E`, `#33290F`  | Warning badge, its fill, the warning verdict |
| `--lg-fail`, `-on`, `-tint`  | `#C4281C`, `#FFFFFF`, `#FCEBE9` | `#FF8E82`, `#1A0E0C`, `#33191A` | Failing badge (filled, text reversed) and the failing verdict |
| `--lg-mute`, `-tint`         | `#5F6670`, `#E9EBEE`  | `#9AA1AB`, `#23272E`  | Unknown and Stale badges, the stale verdict  |

State colours never decorate. The accent is never a state. Body text must reach 4.5:1 on its ground in both themes;
measure this before shipping, since it has not been measured yet.

### Type, space and shape

| Token       | Value                                                     | Used for                                               |
| ----------- | --------------------------------------------------------- | ------------------------------------------------------ |
| `--lg-ui`   | `system-ui, -apple-system, "Segoe UI", Roboto, sans-serif` | Everything, including note text, with tabular numerals |
| `--lg-code` | `ui-monospace, "SF Mono", Menlo, Consolas, monospace`     | Code only: commands, file names, code blocks in notes  |
| Sizes       | 0.8125, 0.875, 0.9375, 1.0625, 1.25, 1.5, 1.75 rem        | Fixed sizes, no fluid type. No other sizes.            |
| Weights     | 400, 500, 600                                             | 500 for badges and row names; 600 for titles           |
| Space       | 4, 8, 12, 16, 24, 32, 48 px                               | 16 page gutter on phones, 16 inside and between panels |
| Radius      | 6px panels, full pill badges                              | One radius for every panel                             |
| Borders     | 1px                                                       | Panels are bordered, not shadowed. No shadows.         |
| Motion      | 150ms ease-out                                            | Only when a badge or the verdict changes state         |

No fonts are downloaded. Motion is off under `prefers-reduced-motion`.

## State model

One vocabulary runs from collector output through `status.json` to the badge. A state always shows as a word, so
colour is never the only signal.

| State     | Means                                                         | Badge                                 | Verdict sentence when it is the worst state |
| --------- | ------------------------------------------------------------- | ------------------------------------- | ------------------------------------------- |
| `ok`      | The check ran and is fine                                     | "OK", green outline                   | All _n_ checks OK                           |
| `warn`    | The check ran and wants attention soon                        | "Warning", amber on an amber tint     | _k_ of _n_ need attention                   |
| `fail`    | The check ran and something is broken                         | "Failing", filled red, text reversed  | _k_ of _n_ failing                          |
| `unknown` | The collector timed out, crashed or printed bad JSON          | "Unknown", grey dashed outline        | _k_ of _n_ could not be checked             |
| `stale`   | The page's copy of `status.json` is too old to trust          | "Stale", grey dashed on a grey tint   | Status is stale                             |

- **Roll-up.** The overall state is the worst check: `fail`, then `unknown`, then `warn`, then `ok`. The aggregator
  computes it and writes it as `state`; the page does not recompute it.
- **Staleness.** `stale` is set by the browser, never by a collector. If `now - generated_at` exceeds three times
  `interval`, the verdict becomes Stale and every badge is redrawn as Stale with the last values still showing. This
  is the case where the scheduler has died: a static page would otherwise show its last OK for ever. A failed fetch is
  treated the same way, with the sentence "Status is unavailable".
- **Nothing disappears.** A failed or unknown check keeps its row. A feature whose build failed keeps serving its last
  good build, and its row says so.
- **Order.** Rows keep a fixed order inside fixed groups. They never re-sort by severity: position is how a daily
  visitor finds a row.
- **Times.** Relative first, absolute second: `40 s ago · 14:02`. Units are s, min, h, d. Absolute times use the
  browser's zone, 24-hour, with a date once it is not today (`17 Dec 14:02`).

## Screens

### Landing page `/`

1. **Bar.** `SITE_TITLE` on the left; a link per feature on the right, from the manifests.
2. **Verdict.** One sentence and one badge for the whole box, with a freshness line under them. The panel takes the
   state's tint when the state is not OK. It must be fully visible on a 390 by 844 phone without scrolling, together
   with every feature card for up to four features.
3. **Feature cards.** One per manifest, in directory order: title, one-line summary, the feature's badge, and one fact
   line of times and counts. The whole card is the link. One column on phones, two columns from 600px.
4. **Meta line.** Host name and a link to `/status.json`.

States to build: loading (the verdict reads "Reading status…", cards show no badge, nothing shifts when data lands),
all OK, warn, fail, unknown, stale, status fetch failed, JavaScript off (a `<noscript>` notice replaces the verdict), a
feature with no status entry (card without a badge), and a long `SITE_TITLE` (wraps, the links drop to a second row).

### Status page `/status`

1. **Bar**, with Status marked current.
2. **Verdict**, the same component as the landing page.
3. **Groups** in fixed order: **Box** (uptime, disk, Tailscale), **Portal** (service, one row per feature build),
   **Optional** (vault sync, status file; absent when no optional collector is enabled). Each group is a heading and
   one panel of rows.
4. **Row.** Name, a value line, the badge. On phones the row is two lines with the badge at the right. From 600px it
   is one line in four aligned columns: name, value, time, badge.
5. **Meta line.** Host, refresh interval, link to `/status.json`.

The page refetches `/status.json` every `interval` seconds while the tab is visible and once when it becomes visible
again. Ages tick every 10 seconds. States to build: the same list as the landing page, plus zero checks ("No checks
reported", treated as unknown), a value that is too long (wraps under the name, never under the badge), and twenty rows
(the page just gets longer; no pagination, no collapsing).

### Notes `/notes/*`

Quartz keeps its own page structure. The plan changes its colours, its type and which built-in parts show.
`prototype/notes.html` is a hand-made stand-in for that layout, not a Quartz build.

- **Phones.** Top: page title "Notes", search, the explorer as Quartz's own collapsible menu. Then breadcrumbs, the
  note title, date and reading time, tags, the body, backlinks, the footer.
- **Desktop.** Left column: title, search, explorer. Centre: the note at 68 characters wide. Right column: table of
  contents, backlinks.
- **Shown:** page title, search, explorer, breadcrumbs, article title, content meta, tag list, table of contents,
  backlinks, footer. **Removed:** the graph view and the dark-mode toggle (the theme follows the system, like the rest
  of the portal).
- **Way back.** The footer's `links` option carries "lookingglass" to `/` and "Status" to `/status`. With no custom
  components allowed, this is the only place Quartz config can put them.
- **Type.** Everything in `--lg-ui`, code in `--lg-code`. Set `fontOrigin: "local"` so Quartz fetches nothing from
  Google Fonts.
- **Colour.** Quartz's nine theme colours take these tokens: `light` = surface, `lightgray` = rule, `gray` = mute,
  `darkgray` and `dark` = ink, `secondary` = accent, `tertiary` = ink, `highlight` = accent at 10% opacity,
  `textHighlight` = warn tint.
- **Stylesheet.** `custom.scss` does three things only: tags as small bordered labels, callouts with a full 1px border
  and no side bar, and focus rings in the accent.
- **Nothing external.** The built site must reference no other host. Any Quartz plugin that pulls a script, font or
  stylesheet from a CDN is turned off or pointed at a local copy.

The Quartz option names above are from memory. Check each against the pinned Quartz version before relying on it.

States to build: a note, a folder listing, a tag listing, search with no results, Quartz's 404, and "notes have not
been built yet" (the portal's own 503 page, since Quartz has produced nothing to serve).

### Error pages

| Page | When                                       | Headline                         | Body                                                |
| ---- | ------------------------------------------ | -------------------------------- | --------------------------------------------------- |
| 403  | Missing or unlisted `Tailscale-User-Login` | You are not on the allow list    | What the owner changes. No links, no request data.  |
| 404  | No such route outside `/notes`             | Nothing at this address          | Links to `/` and each feature                       |
| 503  | A feature has no build to serve yet        | _Feature_ has not been built yet | Link to `/status` for the build state               |

All three use the bar and the verdict component, and load only `lg.css`. The 403 page never echoes a login or a header.

## Components

| Component    | Class                     | Anatomy                                                      | States                                                  |
| ------------ | ------------------------- | ------------------------------------------------------------ | ------------------------------------------------------- |
| Bar          | `.lg-bar`                 | `<header>`: title link, `<nav>` of feature links             | Current link; wrapped title; no links (403)             |
| Verdict      | `.lg-verdict`             | `<section aria-live="polite">`: sentence, badge, freshness   | Loading, each of the five states, unavailable           |
| Badge        | `.lg-badge`               | A dot and one word, `data-state` on the element              | `ok warn fail unknown stale`                            |
| Freshness    | `.lg-fresh`               | Relative age, then absolute time                             | Ticking, stale, unavailable                             |
| Check row    | `.lg-check` in `.lg-list` | `<li>`: name, value line, badge; `.lg-group` wraps a heading | Each state; with reason; with "last OK" time; long value |
| Feature card | `.lg-card`                | `<a>`: title, summary, badge, fact line                      | Each state; no status entry; hover and focus            |
| Notice       | `.lg-notice`              | A bordered paragraph                                         | Stale, JavaScript off                                   |

The meta line is plain small text and needs no component. There are no icons, no charts, no modals and no tooltips.

## Data the pages read

This is the shape the two working screens need. It is proposed here and is not yet in SPEC.md.

```json
{
  "schema": 1,
  "generated_at": "2026-12-18T14:03:00Z",
  "interval": 60,
  "host": "agentbox",
  "state": "fail",
  "counts": { "ok": 3, "warn": 1, "fail": 1, "unknown": 1 },
  "checks": [
    { "id": "disk", "group": "box", "label": "Disk", "state": "ok",
      "value": 81, "unit": "% free", "at": null, "last_ok_at": "2026-12-18T14:03:00Z", "reason": null },
    { "id": "tailscale", "group": "box", "label": "Tailscale", "state": "unknown",
      "value": null, "unit": null, "at": null, "last_ok_at": "2026-12-18T14:00:00Z", "reason": "timeout" }
  ],
  "features": [
    { "name": "notes", "route": "/notes", "title": "Notes", "state": "fail",
      "built_at": "2026-12-18T13:45:00Z", "attempted_at": "2026-12-18T14:00:00Z",
      "count": 212, "count_unit": "pages", "reason": "exit" }
  ]
}
```

- **A collector prints** one object: `id`, `group` (`box`, `portal` or `optional`), `label`, `state` (`ok`, `warn` or
  `fail`), and optionally `value` (a number, or a word from a fixed list such as `running` or `connected`), `unit`,
  `at` (an ISO time the value refers to) and `reason`.
- **The aggregator adds** `last_ok_at`, turns a timeout, non-zero exit or unparsable output into `state: "unknown"`
  with `reason` `timeout`, `exit` or `bad_json`, and writes the roll-up.
- **No free text.** `reason` matches `^[a-z_]{1,24}$` and `value` strings come from a fixed list in the collector. The
  aggregator drops anything else. This enforces "states, timestamps and counts only" in the data, so it does not rest
  on each collector's care.
- **The page** sets every string with `textContent`, never `innerHTML`.
- **Manifests gain two keys** for the landing page: `TITLE` ("Notes") and `SUMMARY` ("The vault, built by Quartz").
  The landing page is generated from manifests, so adding a feature directory adds its card and its bar link with no
  core edit.

## Build packages

```text
site/
  assets/lg.css         tokens and the seven components; the only stylesheet for portal pages
  assets/status.js      fetch, staleness, rendering; no dependencies
  errors/403.html 404.html 503.html
lib/landing.sh          writes index.html from the feature manifests
features/status/page/index.html   static shell for /status
features/notes/theme/   quartz.config.ts, quartz.layout.ts, custom.scss
tests/fixtures/status/  ok.json warn.json fail.json unknown.json stale.json empty.json
tests/ui/gallery.html   every component in every state, driven by the fixtures
```

| Package        | Builds                                                    | Needs        | Done when                                                                                                   |
| -------------- | --------------------------------------------------------- | ------------ | ----------------------------------------------------------------------------------------------------------- |
| A. Foundation  | `lg.css`, the fixtures, the gallery page                  | Nothing      | The gallery shows all seven components in every state, light and dark, at 390px and 1280px, no side scroll  |
| B. Status data | The collectors, the aggregator, `status.json` as above    | Nothing      | A broken or slow collector yields one `unknown` check and valid JSON; free text is dropped                  |
| C. Status page | `status.js` and the `/status` shell                       | A, B's shape | Each fixture renders as the prototype does; an old fixture renders stale; a failed fetch renders unavailable |
| D. Landing     | `lib/landing.sh` and the manifest keys                    | A, C         | A third fixture feature appears as a card and a bar link with no other change; links work without JavaScript |
| E. Error pages | The three pages and the Caddy `handle_errors` wiring      | A            | The smoke test's 403 request receives the 403 page; the page contains no request data                       |
| F. Notes theme | Quartz config, layout and `custom.scss`                   | A's tokens   | The fixture vault builds; no `src`, `href` or `@import` in the output names another host                    |
| G. Review      | Screenshots of every screen and state, both widths/themes | C to F       | Impeccable's detector and finish review pass, then DESIGN.md is written from what shipped                   |

A and B can start at once and in parallel. E and F only need A. Each package is one small pull request.

The prototype is a starting point, not shipped code. `prototype/fixtures.js` stands in for `/status.json` and forces a
state and theme through the URL hash; it is not part of the product. `prototype/status.js` already falls back to
fetching `/status.json` when no fixture is loaded.

## Open decisions

- **A link home at the top of notes.** Config and CSS alone can only put it in the footer. One small custom Quartz
  component would put "lookingglass" in the notes header. Recommended, but outside what was agreed.
- **Thresholds.** When disk space or vault sync age becomes `warn` or `fail` is for the collector authors and Eddie.
  The design only needs the three states.
- **History.** A strip of each check's last runs would show when a problem began. It needs the aggregator to keep a
  short log, so it is left out of version 1.
- **Host name on the page.** The meta line shows it. Drop it if the tailnet name should not appear on screen.

## Decisions made during the build

What changed between this plan and what shipped. The prototype is kept as it was.

- **File names.** `lib/landing.sh` became `lib/site.sh`, and `site/errors/` became `site/templates/` (the pages are
  templates; `lg_site_build` renders them into `.run/site/`, which is what Caddy serves).
- **The 403 page inlines its stylesheet** and gets a dedicated policy (`default-src 'none'; style-src
  'unsafe-inline'; …`), because a denied visitor is refused `/assets/lg.css` as well. Its bar has the title as plain
  text and no links. The 404 and 503 pages load `lg.css` normally; the 503 text is generic ("This page has not been
  built yet"), and the 404 links `/` while the bar carries the feature links.
- **`status.json` as shipped** is the shape under "Data the pages read", schema 1. `features[]` leaves out the status
  feature itself, feature states count toward `counts` and the roll-up, and nullable fields are `null`, never absent.
  Reasons beyond `timeout`, `exit` and `bad_json`: `missing`, `low_space`, `starting`, `never_synced`,
  `sync_overdue`, `not_built`, `bad_state`, `no_output`, `publish`. Fixtures use the host `examplebox`.
- **Quartz layout wrappers.** "Config plus one stylesheet, no custom components" could not remove two things Quartz
  v4.5.2 always prints: a `preconnect` to a CDN and social `<meta>` tags with an absolute URL in the head, and the
  "Created with Quartz" link in the footer. `quartz.layout.ts` wraps the built-in `Head` and `Footer` and drops those
  elements from what they render; the footer's portal links also get `data-router-ignore` so Quartz's router does a
  full page load. `features/notes/check-output.mjs` fails a build that names another host.
- **The notes policy needs `'unsafe-inline'` and `'unsafe-eval'`** for scripts and `'unsafe-inline'` for styles
  (Quartz's inline scripts, the explorer's `new Function()`, highlighting and MathJax `style` attributes). No other
  host is allowed, so an external image or frame in a note is blocked rather than fetched.
- **`custom.scss` has seven blocks, not three:** the dark colours under `prefers-color-scheme` (the toggle component
  that would set them is removed), tags, callouts (with ink-coloured titles: the type colours fail 4.5:1 without
  Quartz's tinted background), focus rings, the footer at full opacity with a top rule so the way-back links keep
  their contrast and do not read as backlinks on a phone, table-of-contents links at full opacity (in-view shown by
  colour), and the phone explorer panel pulled into the viewport.
- **`status.js`** loads in `<head>` and marks `<html class="lg-js">`, corrects for a wrong browser clock from the
  response `Date` header, and gives the fetch a 10 s timeout. `.lg-fresh` is `aria-live="off"` so the age tick is not
  announced.
- **CSS.** Contrast was measured: every text pair reaches 4.5:1 in both themes, so no token changed. Differences from
  the prototype: no `data-theme` rules, a long title wraps, the card reserves its badge column, and from 600px the
  time drops under the value when both do not fit.
- **Transport and ports** (`LISTEN`, `TS_HTTPS_PORT`) and **Node as a pinned tarball instead of fnm or nvm** are
  recorded in [SPEC.md](../SPEC.md), "Decisions made during the build".
- **Gallery.** `tests/ui/gallery.html` reads `tests/ui/fixtures.js`, a generated copy of the JSON fixtures, because a
  page opened from disk cannot fetch them; `tests/ui.sh` fails when the two drift.
