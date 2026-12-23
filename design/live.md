# Live updates

The pages should update themselves the moment something changes, instead of on a timer (decided 2026-12-19). This
note fixes how, before any code: one read-only event stream, behind the same auth as every page, that says *what*
changed and never *what it changed to*. It also settles how the portal's own pages are generated, since live
updates move the drawing into the browser.

## What happens today

Each page polls its own JSON on a timer: the landing page and `/status` fetch `/status.json`, `/sessions` its
`sessions.json`, `/tofu` its `tofu.json`, each every few seconds and again when the tab becomes visible. The data
itself only changes when a feature's build publishes, every 15 s for sessions, 60 s for status and tofu, 900 s for
notes (`*_INTERVAL`). So a poll usually fetches what the page already has, and a page learns of a new build up to
one poll late.

Live updates fix both: the server says when a build has published, and the page fetches then. They do not make
the data fresher than the builds that make it. A faster `/sessions` is a matter of `SESSIONS_INTERVAL`, or of a
cheaper collector, not of this note.

## The stream

`GET /api/v1/events`, served by the Rust server (design/http.md). While Caddy was still an option it answered 404,
and the pages kept polling.

- **Behind every layer.** Auth first, as for any route: a visitor without a login gets the 403 page, never a
  stream. GET and HEAD only; HEAD gets the headers and no stream.

- **`text/event-stream`**, `Cache-Control: no-store`, the portal's policy and the common headers.

- **Events carry no content.** Each one names a feature and gives what `/api/v1/portal.json` already shows for it:

  ```text
  event: build
  id: 1734650000-3
  data: {"feature":"sessions","state":"ok","built_at":"2026-12-19T23:50:00Z","attempted_at":"2026-12-19T23:50:00Z"}
  ```

  `state` is `ok`, `fail`, `unknown` or `not-built`; the times are the state file's. Nothing else: no count, no
  reason text, no path. A page that wants the data fetches the JSON it reads today, under that feature's own
  rules (design/visibility.md). So the stream adds nothing a visitor could not already see, and nothing to
  review in each feature's visibility rules.

- **On connect**, one `hello` event with every feature's current line, so a page that missed events while
  disconnected catches up in one step. `Last-Event-ID` is ignored: the `hello` replaces any replay.

- **`retry: 5000`** in the first message, so a dropped stream is retried after 5 s, and a comment line every
  25 s, so neither `tailscale serve` nor a phone's network drops an idle stream.

### Where events come from

A watcher task in the server compares, once a second, each feature's state file (`<state>/build/<name>.state`:
size, modification time and the `state` and time keys) and the target of `www/<name>/current`. A difference is one
`build` event, sent to every open stream through a `tokio::sync::broadcast` channel. Polling one small directory
once a second costs nothing measurable and works the same on macOS and Linux; a file-notification crate would add
a dependency and two platforms' quirks for no visible gain. When PR 13 puts the scheduler in the same process, the
builder sends the event itself and the watcher goes.

### Limits

A stream holds a connection open, which the request limits of design/http.md were not written for:

- **At most 32 streams.** The 33rd gets 503, and that page falls back to polling. A person has a few tabs open;
  32 is far above that and far below the 256 connections the server takes.
- **A write that does not finish in 10 s drops the stream.** A client that stops reading cannot hold memory. The
  broadcast channel keeps 64 events; a stream that falls further behind is closed and reconnects to a `hello`.
- **A stream is closed after an hour**, and the browser reconnects: no connection lives forever, and a restarted
  allow list (design/http.md reads the config at start) reaches every visitor within the hour at the latest.
- **On stop,** every stream is closed at once, so the 3 s grace period is not spent waiting on them.

These are the server's first long-lived responses, so the idle and write timeouts design/http.md left for later
arrive with this route.

### `tailscale serve`

serve is Go's reverse proxy, which flushes a `text/event-stream` response as it is written. That is checked on a
deployed box before the pages rely on it: `curl -N` through the tailnet address must print the `hello` at once.

## The pages

- **The bar and the cards are drawn in the browser**, from `/api/v1/portal.json` and the stream. `status.js` already
  fills in the cards' badges and facts this way; it also draws the cards themselves. No HTML is built from strings in
  Rust.
- **Without JavaScript**, every page still has its title and a plain list of links to the features, rendered on the
  server from a template, so the portal stays usable when a script fails.
- **The server's templates** are minijinja, with auto-escaping on: the bar's links are a loop in
  `site/templates/*.html`, the values are the config's and the features', and no Rust code writes markup. The
  templates stay files, so a page changes without a release. `lib/site.sh` is replaced by the binary's render, which
  the shell supervisor calls until PR 13; the shell's token templates go with it.
- **Each page keeps its poll as the fallback.** With a stream open, a page fetches its JSON when an event names its
  feature (and every 5 minutes regardless); with none (Caddy, 503, an old browser, a proxy that buffers), it polls
  as it does today.

## The auth review

| Question                                | Answer                                                                                     |
| --------------------------------------- | ------------------------------------------------------------------------------------------ |
| Can it change state?                    | No. GET only; it reads state files and writes nothing but its log line                    |
| Can it be reached without a login?      | No. The auth layer answers before the route; a 403 is the same page as everywhere         |
| What does it reveal?                    | Feature names, fixed state words and times: what `/api/v1/portal.json` already shows      |
| Does any request input reach it?        | No. `Last-Event-ID` and the query string are ignored                                       |
| Can it exhaust the server?              | Bounded: 32 streams, 64 buffered events, a 10 s write timeout, one hour per stream         |
| Does a changed allow list take effect?  | At the next restart, as for every route; open streams end within the hour                  |

design/visibility.md gains a row for the stream in "`/api/v1` and the access log".

## In order

1. **The stream:** the route, the watcher, the limits and the timeouts, with tests that open a stream, publish a
   build, and read the event; that a 403 opens no stream; and that the 33rd stream is 503. Then on a deployed box,
   through `tailscale serve`.
2. **The landing page and `/status`** listen to it, polling as the fallback.
3. **`/sessions` and `/tofu`** the same.
4. **The render:** minijinja templates, the bar and cards drawn by `status.js`, `lib/site.sh` and its token
   templates removed.

## Not in this round

- Pushing the data itself, or a diff of it: every feature's visibility rules would then apply to the stream.
- WebSockets: nothing goes from the page to the server, so a one-way stream is enough, and it needs no new parser.
- Faster builds. A feature's interval sets how fresh its data is; this note only stops the pages lagging behind it.
