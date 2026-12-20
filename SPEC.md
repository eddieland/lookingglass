# lookingglass v1 spec

Eddie's personal "agentbox portal": a tailnet-only web front door for a small always-on Mac (and any box it moves to).
Version 1 has two features: a notes viewer for the Obsidian vault at `/notes`, and a read-only status page at
`/status`. It must be portable: an agent on any Mac or Linux box clones it, runs one command, and has the daemon
running. The repo is private and personal, so documentation stays lean; install and test quality stay high.

## Stack (decided)

- **Caddy** (single Go binary) is the portal core. It serves a landing page, mounts features by path, and enforces
  auth. A pinned release is installed into the repo-local `./.bin/` (or `~/.local/bin`), verifying the published
  checksum. No sudo and no Homebrew requirement. *Since then: the `lookingglass` binary's own server replaced Caddy
  ([design/http.md](design/http.md)); every rule below that names Caddy now holds for it.*
- **Quartz v4** (<https://github.com/jackyzha0/quartz>), pinned to a release tag or commit, builds the vault into
  static files for `/notes`. Node LTS pinned via `.nvmrc`, with a user-level Node (fnm or nvm) installed if needed.
- **Status page**: static HTML plus a `status.json` regenerated on an interval by small collector scripts. No
  application server.
- Rust for the CLI and the service, replacing the shell core step by step ([design/rust.md](design/rust.md)); POSIX
  shell for feature build scripts. No Docker requirement.

## Architecture

- Caddy listens on a unix socket (mode 0600), or on `127.0.0.1:PORT` as a fallback. It never listens on `0.0.0.0`.
- `tailscale serve --bg` exposes it on the tailnet over HTTPS. Prefer the `unix:` proxy target; if the installed
  Tailscale CLI doesn't support it, fall back to `127.0.0.1:PORT`. Never use `tailscale funnel`, and `doctor` fails
  loudly if Funnel is enabled for this port.
- Routes: `/` is the landing page (cards linking to each feature), `/notes/*` is the Quartz build, `/status` plus
  `/status.json` is the status page.
- Each feature lives in `features/<name>/` with a small manifest (name, route, build command, interval), and a
  `feature.toml` that says the same for the Rust core until the manifests go (design/rust.md). Adding a
  feature means adding a directory; the core is not edited. A failing feature build must not take down the portal or
  the other features: keep the last good build and show the failure on the status page.

## Auth (swappable middleware)

- v1: Tailscale identity headers. `tailscale serve` injects `Tailscale-User-Login`. Caddy rejects with 403 any request
  whose header does not exactly equal one of `ALLOWED_LOGINS` (comma-separated, in config). A missing header is also
  a 403.
- The header can be forged by local processes that reach the backend directly, so the unix socket (0600) is the
  preferred transport, and the README states this trust model in a short paragraph.
- Auth lives in one Caddy snippet (`auth/tailscale.caddy`) that the Caddyfile imports. Also ship
  `auth/github-oauth.md`: a documented upgrade path using oauth2-proxy with a GitHub OAuth App (callback
  `https://<host>.<tailnet>.ts.net/oauth2/callback`, restricted to a named user). Document it only; don't build it.
  Client ID and secret belong in the gitignored conf or an env file, never in the repo.
- All routes are read-only. No endpoint may mutate state or trigger actions in v1 (rule in AGENTS.md, plus: any future
  action endpoint requires an explicit design note and auth review first).

## Config

- Committed `lookingglass.conf.example`; the real `lookingglass.conf` is gitignored.
- Keys: `ALLOWED_LOGINS` (required, no default), `VAULT_PATH` (default `~/vault`), `EXCLUDE` (default `digests/`,
  `.obsidian/`, `.trash/`, `templates/`), `SOCKET_PATH`, `PORT` (fallback, default 8484), `NOTES_INTERVAL` (default
  900), `STATUS_INTERVAL` (default 60), `SITE_TITLE`.
- Vault content is never committed. It is read from `VAULT_PATH` at runtime.

## Status page

- Collectors are executable scripts in `features/status/collectors/`, each printing a JSON object. The aggregator
  merges them into `status.json` with a per-collector timeout, so one slow or broken collector degrades one card, not
  the page.
- Generic collectors: host uptime, disk free, the lookingglass service state, last successful notes build time and
  result, and Tailscale connection state.
- Optional collectors under `collectors-optional/`, enabled via config: last-sync time of the vault git repo (from git,
  no content), and a parser of a `STATUS.md`-style file at a configured path, showing a summary. Status and counts
  only.
- Hard rule (AGENTS.md): the status page never displays content from mail, news digests or notes. Only states,
  timestamps and counts.
- Mobile-first, readable on a phone, no external CDN or font dependencies.

## CLI

`./lookingglass` with subcommands: `install` (also `./install.sh`), `build [feature]`, `serve`, `start`, `stop`,
`restart`, `status`, `logs`, `doctor`, `uninstall`.

- `install` is idempotent and uses no sudo. It checks prerequisites, fetches Caddy and Node, installs deps, creates the
  conf from the example (and stops with a clear message if `ALLOWED_LOGINS` is unset), does a first build, installs and
  starts the service, and configures `tailscale serve`.
- Service: macOS user LaunchAgent in `~/Library/LaunchAgents/` (label `dev.eddie.lookingglass`, KeepAlive, logs in
  `~/Library/Logs/lookingglass/`); Linux systemd user unit. The macOS LaunchDaemon variant that needs sudo, for
  headless boxes, is documented as a manual step only.
- One supervised process tree: Caddy plus a scheduler loop that rebuilds features on their intervals, and only when
  inputs changed. Output directories are swapped atomically, so nothing serves a half-built site.
- `doctor` checks: node, caddy, tailscale CLI and login state, vault path, socket permissions, service state, Funnel
  disabled, `/` returns 200 with a valid identity header and 403 without it, `/notes/` and `/status.json` respond, and
  prints the tailnet URL.

## Repo

- Short README: what it is, quickstart (clone, copy conf, `./install.sh`), config reference, the auth trust model, how
  to add a feature, uninstall.
- `AGENTS.md`: how an agent installs, updates and verifies this, plus the hard rules.
- `.gitignore` for conf, node_modules, build output, `.bin/`, content dirs. No license file (private repo).
- CI (GitHub Actions): shellcheck, then a smoke test that builds against `tests/fixture-vault/` (a few notes with
  wikilinks, a callout, and an excluded `digests/` folder), starts Caddy on a temp port, and asserts: the excluded
  folder is absent from the output, a request with the right `Tailscale-User-Login` gets 200, a wrong or missing header
  gets 403, and `status.json` is valid JSON. `tests/smoke.sh` runs the same locally.
- Small conventional commits.

## Constraints

- No secrets, tokens or login links in the repo or in any output.
- No sudo. Anything that needs it is a documented manual step for Eddie.
- No employer or work material in this repo or on the box.

## Done means

Run it on the box against the real vault path and show: `./lookingglass doctor` output, the 200 and 403 checks against
the real socket, `tailscale serve status`, and a passing `tests/smoke.sh`. Report what was verified and what could not
be (for example the phone test, which Eddie does). If `tailscale serve` with a unix target doesn't work as the `agent`
user, say exactly what failed and which fallback was used.

## Notes

- `ALLOWED_LOGINS` needs Eddie's Tailscale login (the email-style name in the Tailscale admin console); the installer
  stops and asks for it.
- Header auth is only as strong as the transport: that is why the unix socket is preferred and `doctor` tests the 403
  path.
- Mail and news digests on the box belong to another user (`digest`). Their content stays off the status page: counts
  and states only.
- The repo is `eddieland/lookingglass` (private). `eddie-agentbox` has Write and its token covers it; `main` requires a
  pull request with one approval, and only admins may create `v*` tags.

## Decisions made during the build

Where these differ from the text above, these are what shipped.

- **`LISTEN` and the fallback.** A new key, `LISTEN=auto|unix|tcp` (default `auto`). From Tailscale 1.106 only root
  may set a `unix:` serve target, so "the CLI doesn't support it" became "the CLI refuses it". In `auto` the installer
  tries the socket, then `127.0.0.1:PORT`; if the TCP target is accepted it writes `tcp` to `.run/listen` and
  restarts the service onto it. If both are refused it prints the one-time `sudo tailscale serve …` command, prefers
  the socket in it, and carries on to `doctor`.
- **`TS_HTTPS_PORT`** (default 443) is the tailnet port `tailscale serve` uses. The installer never replaces a
  handler it did not create, so a box whose 443 is taken sets 8443 or 10000.
- **More config keys:** `DISK_WARN_PERCENT` (15), `DISK_FAIL_PERCENT` (5), `VAULT_SYNC_WARN_HOURS` (24),
  `OPTIONAL_COLLECTORS` and `STATUS_FILE`. `lookingglass.conf.example` documents each.
- **The 403 page inlines its stylesheet.** A denied visitor is refused `/assets/lg.css` too, so the page carries its
  CSS in a `<style>` element and the 403 response has its own policy: `default-src 'none'; style-src
  'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`. Every other portal page keeps
  `default-src 'self'`.
- **Notes need a looser policy.** Quartz v4.5.2 does not run under `default-src 'self'`: its pages have an inline
  script, the explorer uses `new Function()`, and syntax highlighting and MathJax write `style` attributes. The notes
  manifest therefore sets `script-src 'self' 'unsafe-inline' 'unsafe-eval'` and `style-src 'self' 'unsafe-inline'`,
  still with no other host allowed. A manifest `CSP` key carries this; `X-Frame-Options` follows the policy's
  `frame-ancestors`.
- **Notes carry the portal's bar and never have an empty home page.** The Quartz layout adds the same bar as `/` and
  `/status` to every notes page (`SITE_TITLE` and one link per feature, passed in by the build), and the notes sit
  on the portal's grey ground in bordered panels. A vault with no `index.md` gets a home page listing its top-level
  folders and the ten notes changed last; a vault with one keeps it and gets the recent notes under it. A note that
  opens with its own `# Heading` takes it as its title, printed once. The notes rebuild when `SITE_TITLE` or a
  feature's title or route changes. `design/plan.md` has the details.
- **Node comes as a pinned tarball,** not through fnm or nvm: `lib/tools.sh` downloads it from nodejs.org into
  `.cache/node/` and checks it against `lib/versions.sh` and the published `SHASUMS256.txt`, the same way as Caddy.
  `.nvmrc` carries the same version. Quartz is pinned by tag and commit and installed with `npm ci --ignore-scripts`.
- **`status.json` as shipped** is schema 1 as written in `design/plan.md`, with these points settled: `features[]`
  lists every feature but status itself, each with `name, route, title, state, built_at, attempted_at, count,
  count_unit, reason`; feature states count toward `counts` and the roll-up; a feature never built is `unknown` with
  reason `not_built`; a build failure reason is `exit`, `timeout`, `no_output` or `publish`.
- **Manifest keys** grew to `NAME ROUTE BUILD INTERVAL TITLE SUMMARY` plus the optional `FINGERPRINT TIMEOUT CSP
  SLASH ROOT_FILES` (README, "Add a feature").
- **Runtime state** lives in `.run/` (`LG_STATE`), downloads in `.bin/` and `.cache/`. Builds go to
  `.run/www/<name>/versions/<id>/` behind a `current` symlink that is swapped with one rename; two versions are kept.
- **The scheduler** gives every feature its own build slot: a feature never overlaps itself, but different features
  build side by side, so a slow or hung notes build does not make `/status` stale. Stopping the service mid-build
  removes that build's lock and half-built directory.
- **An invalid manifest is fatal by design.** A missing key, or a route or root file claimed twice, stops `serve` and a
  full `build` (a failing build does not). `restart` checks the manifests first and leaves a running service alone.
- **State is private.** The CLI runs with umask 077 and keeps `.run/` and `.cache/` at mode 0700: they hold
  note text, and the box has other local accounts.
- **`EXCLUDE` entries are globs** matched from the vault root, ignoring case on every filesystem, so `digests/` also
  leaves out `Digests/`.
- **Doctor checks more than listed:** POST is 405, every feature route answers, Funnel on another port warns,
  `status.json` is not stale, and the tailnet URL is probed from the box.
- **CI** runs the full lint (`make lint`) and `tests/smoke.sh`, which runs the five package tests and then the
  end-to-end assertions on a TCP port and on a unix socket.
