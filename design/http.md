# The Rust HTTP server, and the auth review

This is PR 8 of [design/rust.md](rust.md): the design of the server that replaces Caddy, and the review of its auth
check, before any of its code. It ships no code. Eddie's merge accepts it; PR 9 built it behind
`HTTP_BACKEND=caddy|rust`, PR 10 made `rust` the default, and PR 11 removed Caddy and the key: the binary's server is
the only one. The comparisons with Caddy below are kept as the record of what changed.

Every route is read-only and nothing is served before the auth check. Re-implementing that check is the worst
mistake available in the migration (design/rust.md, "Risks"), so this note fixes the contract first, and the code
is then held to it.

## What Caddy does today

`lib/caddyfile.sh` generates the Caddyfile at every start; `auth/tailscale.caddy` holds the check. The contract the
tests pin (about 110 HTTP assertions in `tests/core.sh`, `smoke.sh`, `tofu.sh` and the feature suites):

- **Listener.** A unix socket at `SOCKET_PATH`, mode 0600, or with `LISTEN=tcp` `127.0.0.1:PORT` and nothing on
  `::1`. Any `Host` is served. Limits: 10 s to read the headers, 2 min idle, 16 KB of headers.
- **Order, for every request:** append the login to the access log line, set the common headers, auth, the method
  gate, the routes. Nothing is served before auth: not a stylesheet, not a redirect, not an error page other than
  the 403 page.
- **Auth.** Every value of `Tailscale-User-Login` joined with `,` must equal one allowed login exactly,
  case-sensitively. So a missing or empty header, a prefix, a superset, another case, two headers (even two copies
  of the right one), two logins in one header, `*` and a placeholder are all 403. The header's name is
  case-insensitive. `POST` with no login is 403, not 405.
- **Methods.** GET and HEAD. Anything else, `OPTIONS` included, is 405 with `Allow: GET, HEAD`.
- **Routes,** in this order:
  - each feature's root files (`/status.json`, `/tofu.json`), from the feature's build, under the portal policy;
  - each feature's route: `SLASH=redirect` answers `/route` with 308 to `/route/`; `SLASH=both` serves `/route` as
    `/route/`; under the route, pretty URLs (`/r/x` is `x`, else `x.html`), a directory without its slash is a 308
    to the slash, and a miss is the feature's own `404.html` with status 404, else the portal's 404;
  - `/` is the generated `site/index.html`, `/assets/*` is `site/assets`, and anything else is 404
    (`/index.html` and `/errors/*` included).
- **Builds.** A feature is served from `<state>/www/<name>/current`, a symlink the builder swaps atomically. No
  symlink, or one that dangles, is 503.
- **Headers on every response:** the Content-Security-Policy (the portal's, a feature's own, or the 403 page's,
  which allows only inline styles), `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY` (`SAMEORIGIN` where the
  feature's policy allows same-origin frames), `Referrer-Policy: no-referrer`,
  `Cross-Origin-Resource-Policy: same-origin`, `Cache-Control: no-cache`; no `Server` header. ETag and Last-Modified,
  so a repeat visit is a 304.
- **Errors:** 403, 404 and 503 are pages from `site/errors/`, or `403 Forbidden` as plain text when the page is
  missing; `Cache-Control: no-store`; a `Range` header never cuts an error page; 405 and anything else is plain
  text.
- **Compression:** zstd or gzip.
- **Access log:** one JSON line per request on standard output, with the request's headers, TLS details, client
  port and address, response headers, user id and bytes read removed, and `login` appended after `status`.

## The server

One hidden subcommand, `lookingglass http`, run by the shell supervisor in Caddy's place while
`HTTP_BACKEND=rust`. It reads the config and the features once at start, as Caddy reads its generated file. The
supervisor restarts it exactly when it would restart Caddy, and reaps it the same way. From PR 13 it is a task
inside `lookingglass serve` and the subcommand goes.

### Crates

hyper's HTTP/1.1 server with hyper-util's tokio glue, tokio, `http` and `http-body-util`, `httpdate` for dates and
flate2 for gzip (its default backend is pure Rust). No axum and no tower-http: the router is a fixed table of a
dozen lines, so a framework would only add a layer to review, and the file serving below is ours because each of
its rules is part of this contract and the tests must be able to name them. `Login` keeps its guarantee without
extractors: the router takes one, and only an `Auth` makes one.

### Listener

- **Unix socket.** Bound under a private temporary name in the socket's directory with umask 077, chmod 0600, then
  renamed over `SOCKET_PATH`, so no client ever sees a socket with a wider mode. At start the server checks the
  directory is owned by its own user and not writable by others, and refuses to start otherwise.
- **TCP** `127.0.0.1:PORT`. The address type cannot hold another address. While the shell supervisor starts the
  server, the transport is the shell's (`LISTEN`, or for `auto` the installer's record in `.run/listen`), so the
  supervisor's readiness check asks where the server listens. `LISTEN=auto` stops falling back to TCP with the
  Rust supervisor (design/rust.md); `doctor` keeps warning about TCP.
- **HTTP/1.1 only.** `tailscale serve` speaks HTTP/1.1 to its backend. h2c is off, so there is no second parser to
  review.
- **Limits:** headers read within 10 s; at most 16 KB and 100 fields of headers (431 beyond); at most 256 open
  connections (new ones wait in the accept queue). hyper has no idle or write timeout of its own. The event
  stream (design/live.md) has its own: at most 32 streams, a write that waits 10 s ends one, and none lives past an
  hour. For every other response the header timeout is still the only clock, and `tailscale serve` is the only
  client that can hold a connection open.
- **Bodies are never read.** A GET or HEAD may carry one; hyper discards up to 64 KB of it and closes the
  connection after a larger one.

### The layers, outermost first

1. **Access log.** Records the request when the response is done.
2. **Common headers.** On every response, errors included; a later layer may replace the policy.
3. **Request form.** An origin-form target (`/…`), else 400. It is checked before auth because it is the
   parser's business: a 400 says nothing about who may come in, and no answer should come from outside the auth
   layer, as Go's 200 to `OPTIONS *` does.
4. **Auth.** Below.
5. **Method gate.** GET and HEAD pass; anything else is 405 with `Allow: GET, HEAD`.
6. **Path check.** Below.
7. **Router.** The routes above, from a table built at start: feature root files, feature routes, `/api/v1`, the
   portal.
8. **Fallback.** 404.

Errors from any layer are rendered by one function: the page from `site/errors/`, or plain text, with
`Cache-Control: no-store` and the right policy, and never a byte range.

### Auth

A trait with one implementation, so another backend, or a front proxy later, replaces it without touching a route:

```rust
pub trait Auth: Send + Sync + 'static {
    /// Some(login) to let the request in, None for a 403.
    fn check(&self, headers: &http::HeaderMap) -> Option<Login>;
}
```

`TailscaleHeader` holds the allowed logins, which the config check has already limited to
`A-Z a-z 0-9 @ . _ + -`. Its check:

1. `headers.get_all("tailscale-user-login")`: every field with that name, in any case.
2. Exactly one field, else deny. (Caddy joins several with `,` and compares the result; one field is the same
   rule, stated directly.)
3. Its value, as bytes: not empty and no comma, else deny.
4. Byte-for-byte equal to one allowed login, else deny. No case folding, no trimming beyond what the HTTP parser
   does to every field (leading and trailing spaces and tabs, as Go's parser does for Caddy), no pattern, no prefix.

`Login` has no public constructor: only an `Auth` makes one. Handlers that want the login take it as an
extractor, so a handler outside the auth layer cannot be written by mistake.

### Path check

Before routing, on the request target:

- origin-form only (`/…`); an absolute-form or `*` target is 400;
- percent-decoded once; a decoded NUL, `\`, or `/` (`%2F`) is 404;
- a segment that is `.` or `..`, or an empty segment (`//`), is 404. Caddy cleans such a path and serves the
  result; refusing it is a tightening (see "What changes" below);
- a segment that starts with `.` is 404, so a stray dotfile in a build is never served (also a tightening);
- the query string is kept for the pages' own scripts and ignored by the router.

### Files

For a feature: resolve `<state>/www/<name>/current` once per request (it is the atomic swap point); missing or
dangling is 503. Then, under it:

- the candidates are the ones Caddy tries: `path`, `path.html` under the route, `path/index.html` for a directory
  asked for with its slash;
- a directory without its slash is a 308 to the slash, query kept;
- each candidate is opened, then checked from the open file: a regular file, and its real path inside the real path
  of `current`. A symlink that leads out is 404 (a tightening: Caddy follows it). The response is written from that
  open file, so a swap in the middle of a response never mixes two builds;
- a miss is the build's own `404.html` with status 404 under the feature's policy, else the portal's 404 page.

The portal serves `site/index.html` at `/` and `site/assets/*`, by the same rules. Neither directory listing nor
content sniffing exists: the type comes from a fixed table of extensions (html, css, js, mjs, json, xml, txt, svg,
png, jpg, gif, webp, ico, woff2, pdf, map), each text type with `charset=utf-8` except json, and
`application/octet-stream` for anything else (`nosniff` makes the browser keep it).

### Caching, ranges, compression

- **ETag:** strong, from the file's inode, size and modification time. `If-None-Match` (weak comparison, `*`) and,
  without it, `If-Modified-Since` give 304. `If-Match` and `If-Unmodified-Since` give 412.
- **Range:** one `bytes=` range on a 200 file response gives 206, and `If-Range` is honoured. Several ranges give the
  whole file with 200 (allowed by RFC 9110). An unsatisfiable range is 416. Errors ignore `Range`.
- **Compression:** gzip, for text types of 512 bytes or more, when the request accepts it; never with a range. The
  ETag gains `-gzip` inside its quotes and `Vary: Accept-Encoding` is set. zstd is dropped, because its crate is C.

### Access log

The same line shape as today, so the logs read the same: `level`, `ts`, `logger`, `msg`, then `request` with only
`remote_ip`, `proto`, `method`, `host` and `uri`, then `duration`, `size`, `status`, `login`. The login is logged
as received (JSON-escaped), allowed or not: it is what tells a misconfigured allow list from an attack. Nothing
else from a header is logged.

### `/api/v1`

- `/api/v1/portal.json`, built per request from the state files: `schema`, the version (package, build, commit),
  the transport, the update state (`off` until PR 16), and per feature its name, state, last good build, last
  attempt, the reason as one of the core's fixed words (`timeout`, `exit`, `no_output`, `publish`, else
  `unknown`), the count and its unit. The same struct as `status --json` minus the service, which is running by
  definition. No path, URL or error text.
- `/api/v1/status.json`, `/api/v1/tofu.json` and `/api/v1/sessions.json`: the published files, unchanged.
- The old URLs stay, as routes to the same files.

`design/visibility.md` gains entries for these, and for the access log's `login` field.

## The auth review

### Who can reach the server

| Path in                                    | Can set `Tailscale-User-Login`?                            |
| ------------------------------------------ | ---------------------------------------------------------- |
| A tailnet device through `tailscale serve` | No: serve deletes any copy the client sent and sets its own for a user-owned device; a tagged device gets none, so 403 |
| The public internet                        | Nothing listens: Funnel is off and `doctor` fails if it is on |
| A process on the box, unix socket          | Only the portal account and root can connect (mode 0600 in a directory only the portal account can write). Both can read the vault anyway, so forging a login gains them nothing |
| A process on the box, TCP                  | Any account can connect and forge any login. Hence TCP only by explicit config, and `doctor` warns |

So the check is only as good as two facts outside this repo: serve strips a client's copy of the header, and the
socket stays 0600 in a private directory. The second is enforced at start and checked by `doctor`. The first was
relied on by `auth/tailscale.caddy` and is checked on the box before PR 10 flips the default (below).

### Attacks on the check itself

| Attempt                                         | Result                                   | Pinned by                       |
| ----------------------------------------------- | ---------------------------------------- | ------------------------------- |
| No header, an empty one                         | 403                                      | core.sh today                   |
| Prefix, superset, other case, regex-like value  | 403: byte equality                       | core.sh today                   |
| Two fields, in either order, or the same twice  | 403: exactly one field                   | core.sh today                   |
| Two logins in one field                         | 403: no comma                            | core.sh today                   |
| `*`, a placeholder                              | 403: never interpreted                   | core.sh today                   |
| A field split over lines (obs-fold)             | 400 from the parser (Caddy: joined, 200) | PR 9, new                       |
| `OPTIONS *`, with or without a login            | 400 (Caddy: 200 from Go, before auth)    | PR 9, new                       |
| A NUL, CR or non-ASCII byte in the value        | 400 from the parser, or 403              | PR 9, new                       |
| Spaces around the value                         | Trimmed by the parser, as for Caddy      | PR 9, new                       |
| A header block over 16 KB, or a slow one        | 431, or the connection closed after 10 s | PR 9, new                       |
| A method that is not GET or HEAD                | 403 without a login, 405 with one        | core.sh today                   |
| Path traversal, encoded or not                  | 404                                      | core.sh today, encoded in PR 9  |
| A symlink in a build that leads out of it       | 404                                      | PR 9, new                       |
| `Range` on an error page                        | The whole page                           | core.sh today                   |
| `If-None-Match` with the 403 page's ETag        | 403, whole page: errors carry no ETag    | PR 9, new                       |
| Request smuggling (`Content-Length` with `Transfer-Encoding`) | 200: the length is dropped, the chunks read, the connection closed (RFC 9112 6.1) | PR 9, new |

### What a refusal reveals

A 403 is the same page for every reason, with the same headers and no ETag. It never echoes the login, the allow
list, a path or an error. The access log has the login, JSON-escaped and bounded by the header limit.

### What cannot change state

- The router is built once from a fixed table. A unit test walks it and fails on a route outside the auth layer, on
  a method other than GET or HEAD, or on a path containing `update`, `reload` or `admin`.
- Handling a request writes nothing but its log line: no cookie, no file, no state file.
- Nothing in a request reaches a command: no handler starts a process.

### Checked on the box before PR 10

Eddie, as himself, from a phone or laptop on the tailnet, with `HTTP_BACKEND=rust` on a second instance (the
supervised-trial setup of design/rust.md, on its own port):

1. Open the portal: it loads.
2. `curl -H 'Tailscale-User-Login: someone-else@example.com' https://<host>:<port>/`: it loads as Eddie, because
   serve replaced the header. If it is 403, serve passed the forged copy on: stop, and keep Caddy.
3. From a tagged device, if there is one: 403.

**What was done instead (2026-12-20).** Eddie waived the check from a phone: no client reaches the box except over the
tailnet. On the box, two requests to the portal's tailnet address (`https://<host>:8443/`) carried a forged
`Tailscale-User-Login` with a made-up value, once in each case. Both got 403, and Caddy's access log shows the login
it received as empty for both: `tailscale serve` removed the forged header rather than passing it on, and the box, a
device with no user identity, got none set. So the server only ever sees the header serve writes, whichever server
it is. Not checked: a request from a user's device, where serve sets the header to that user's login.

## What changes from Caddy

Each is a tightening, has a test in PR 9, and is listed in the pull request:

- `.` or `..` segments, `//` and encoded `/` are 404 instead of being cleaned.
- Dotfiles in a build are 404.
- A symlink in a build that leads outside it is 404.
- HTTP/1.1 only; no h2c.
- `OPTIONS *` is 400. Today Go's server answers it with an empty 200 before any handler, so before Caddy's auth: the
  one response that bypasses the check. It serves nothing, but no answer should come from outside the auth layer.
- A folded header is 400; Go joins the lines, so a folded login gets in today. Only a local process on the socket can
  send one: `tailscale serve` rewrites the header.
- An unknown extension is `application/octet-stream`; Caddy sends no type, and which extensions it knows depends on
  the platform's MIME table (`.xyz` is `chemical/x-xyz` on macOS).
- gzip only; no zstd.
- Several ranges give the whole file instead of a multipart response.
- Error pages carry no ETag or Last-Modified, so a conditional request can never turn a 403 into a 304. (Caddy
  serves them through `file_server`, which adds both; PR 9's first test records what Caddy answers.)
- `LISTEN=auto` never falls back to TCP.

Two copies of the right login stay 403, as today, now by counting fields rather than by joining them. What stays
exactly as today: every status code and header the existing assertions check, the order of the
layers, the error pages, the log line's fields and their order.

## PR 9, in order

1. The new negative tests, run against Caddy first, so each records today's answer (some will show where Caddy
   differs from the list above, and those become marked expectations). Done in #31.
2. The server, behind `HTTP_BACKEND`, started by the supervisor in Caddy's place.
3. Every HTTP assertion of `tests/core.sh` and `tests/smoke.sh`, run against both backends on both transports
   (`make rust-http`, CI's `http server` job), the smoke test with the real features and the supervisor.
4. `/api/v1`, its visibility entries (design/visibility.md, "`/api/v1` and the access log"), and the
   router-walking test (`src/web/tests.rs`, `the_router_walk`). `/api/v1` is routed first, so no feature's route
   can shadow it.

## Not in this round

- A front proxy for several apps (Eddie's later goal). The `Auth` trait and a router that can sit under a prefix
  keep it open; its own note and review come first.
- GitHub sign-in ([auth/github-oauth.md](../auth/github-oauth.md)): it would be a second `Auth`, and its `/oauth2/*`
  routes change state, so it needs its own note.
- HTTP/2, TLS on the box, or any listener beyond the socket and `127.0.0.1`.
