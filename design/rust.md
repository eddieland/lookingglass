# Rust foundation: one service, a read-only API and a frontend

Eddie, on the shell CLI: "I wonder if we could switch to a better language for CLIs, like Rust + Clap ... Colored
output etc. is very helpful in my experience." Then: "Better foundation is my goal. I want to work towards this being
a service + frontend component. I like Rust and think it works well for LLMs." Earlier the same day, on updates: "I
would love to close this loop a bit. Should roll the newest as soon as it becomes available, ideally without
downtime."

This note proposes one Rust binary that is both the CLI and the service. It serves HTTP itself, so Caddy goes. It
offers a small versioned JSON API to the pages, and it replaces itself with a signed release without dropping a
request. The work is 18 small pull requests; the portal keeps working after each one. Every route stays read-only and
tailnet-only. The choices that are Eddie's are in "Decisions for Eddie".

Accounts are named by role: the **portal account** runs the service and the agent's sessions; the **admin account**
is Eddie's own. **The box** is the always-on Mac.

**Basis.** Three scouts read the repo, Eddie's Rust template and edlicense, and built a throwaway prototype on a
scratch socket. Three proposals were written from their reports and judged three times. This note takes the proposal
built around the service, with the migration safeguards and the restraint of the other two. I checked in the repo
that all three service templates run `@REPO@/lookingglass serve` with `ThrottleInterval` 10, that `ci-passed` needs
`[lint, test]`, and that the template pins toolchain 1.100.0. I built and ran nothing; every measurement is a
scout's, cited once, in "What was measured".

## What exists, and the contract

About 3,265 lines of POSIX shell (the CLI, `lib/*.sh`, `install.sh`) supervise a pinned Caddy and run each feature's
build script on a timer. Features add about 1,010 lines of shell and 2,205 lines of Node sanitisers; the pages are
about 3,590 lines of dependency-free HTML, CSS and JavaScript. Seven test files hold 1,377 checks.

| Kept exactly                                                                   | Why it is the contract                                    |
| ------------------------------------------------------------------------------ | --------------------------------------------------------- |
| Command names, exit codes (0, 1, 64 usage, 130 signal), and the plain output lines | Tests, habits and the agent's instructions rely on them |
| The auth table: exactly one `Tailscale-User-Login`, whole-string, case-sensitive, else 403 | The only access check there is                |
| GET and HEAD only, else 405; an unauthenticated POST is 403, not 405           | Read-only rule; the order hides the route table           |
| The header set on every response, the per-feature CSP, the error pages         | `design/plan.md` and the 403 page's "no request data"     |
| Feature mounts: pretty URLs, `SLASH`, `ROOT_FILES`, 503 on a missing `current` | Quartz output and the page scripts                        |
| The build protocol: `$BUILD <outdir>`, environment, exit code, `index.html`, meta file | Lets today's feature scripts run unchanged        |
| The `.run/` layout: versions, `current`, `.state` files, locks                 | Shell and Rust interoperate through it during the move    |
| The schema-1 documents (`status.json`, `sessions.json`, `tofu.json`, run files) | The data contract with the pages; `design/visibility.md` |
| `lookingglass.conf`: same file, same keys, mode 0600                           | No migration on the box; an older release can still read it |
| The `LG_*` test hooks and fake tools                                           | The ops code is ported against them                       |

Four facts shape the plan:

- **The config and the manifests are shell programs.** Both are sourced, and the manifests compute values. Rust cannot
  source shell, and must never run `sh` to evaluate config.
- **The 10 s of 502s on update is launchd's `ThrottleInterval`.** `serve` had no reload; HUP was a clean exit
  (until PR 14 made it the handover).
- **Under the LaunchDaemon, `restart` refuses,** because only root controls the job. "Roll the newest" needs a restart
  path that needs no root.
- **The box has no Rust toolchain today.** The service account runs only a verified download. A toolchain on the
  box is allowed for testing (see "Decided"), in a development checkout, never as how the live service is built.

## The end state

**One process.** launchd runs `lookingglass serve` as the portal account. It owns the listener, the router, the
scheduler and the update timer. Its children are short-lived: feature builds (Quartz on the pinned Node, the
collectors and sanitisers), `ps`, the `tailscale` CLI and `curl`.

**One package,** a library with a thin `main.rs`, started from Eddie's Rust template: edition 2024, the pinned stable
toolchain, the template's lint set with `unsafe_code = "forbid"`, cargo-deny, `Cargo.lock` committed, `--locked`
everywhere. Errors are `thiserror` enums; no `anyhow`, no `unwrap` outside tests, `#[expect]` with a reason and never
`#[allow]`. A second crate is added the day something needs one.

| Module    | Replaces                                             | Notes                                                        |
| --------- | ---------------------------------------------------- | ------------------------------------------------------------ |
| `config`  | `lib/config.sh`                                      | Strict `KEY=value` data; a `$`, backtick or command is an error |
| `feature` | `lib/features.sh`                                    | `feature.toml`, lock, timeout, fingerprint, atomic publish   |
| `sched`   | `lib/serve.sh`                                       | `flock` for single instance; `killpg` on a process group, no `ps` walk |
| `http`    | Caddy, `lib/caddyfile.sh`, `auth/tailscale.caddy`    | Below                                                        |
| `site`    | `lib/site.sh`                                        | Five placeholders and an escaper; no template engine         |
| `update`  | (new)                                                | "Update without downtime"                                    |
| `ops`     | `service.sh`, `tailscale.sh`, `doctor.sh`, `install.sh` | Decision tables, ported against the existing fakes        |

**Dependencies,** each with its reason in the pull request that adds it: clap, serde, serde_json, toml, tokio, axum,
tower-http, hyper-util, sha2, minisign-verify, thiserror, tracing, tracing-subscriber, rustix, listenfd and one time
crate. There is no HTTP client and so no TLS stack: downloads shell out to `curl`. There is no template engine, embed
crate or database. Colour comes from `anstream` and `anstyle`, which clap already brings. Compression is gzip only:
tower-http's zstd feature pulls in a C library, which the static Linux build should not carry. The tree must build
for both targets as pure Rust, and CI proves it.

**HTTP.** axum on hyper-util's connection builder, which is what allows the limits Caddy has today (10 s header read,
2 min idle, 16 KB of headers).

- **Listener.** A unix socket bound under a private name with umask 077, then renamed into place, mode 0600. Mode and
  owner are checked at start and by `doctor`. The TCP type can hold only `127.0.0.1`.
- **TCP is not equal to the socket.** Any local process can forge the login header on TCP. `LISTEN=auto` stops falling
  back to it; `LISTEN=tcp` must be written in the config, and `doctor` then warns as it does today.
- **Order.** Log the login, set headers, auth, method gate, routes: the order the Caddyfile has.
- **Auth** is a trait with one implementation, so a later backend or a front proxy can replace it without touching
  routes. It reads every value of the header (`get_all`): exactly one, no comma, equal to an allowed login.
- **Auth wraps everything:** static files, the API, error pages and the fallback. A test walks the router and fails on
  a route outside the auth layer, a method other than GET or HEAD, or a path containing `update`, `reload` or `admin`.
- **Access log.** The same filtered JSON line as today with the login appended: no other header value, no query
  string beyond what today's log keeps.

**The service and frontend seam** is a versioned read-only JSON contract. The frontend is today's pages, and it talks
to the service only through these documents.

| URL                                                  | Source                         | Carries                                       |
| ---------------------------------------------------- | ------------------------------ | --------------------------------------------- |
| `/api/v1/portal.json`                                | In-process                     | Version; update state; per-feature state, last good build, count |
| `/api/v1/status.json`, `sessions.json`, `tofu.json`  | The published schema-1 files   | Unchanged documents                           |
| `/status.json`, `/tofu.json`, the sessions data URLs | Aliases of the above           | So today's page scripts work untouched        |

`portal.json` is the same struct `lookingglass status --json` prints: fixed words, timestamps and counts, with no URL,
path or error text. Collectors stay scripts that publish files. One moves in-process only when a page needs data
fresher than a build interval can give, or when typed structs would make an unlisted field impossible (sessions is
the best case); each such move is its own later pull request with byte-equal output on the existing fixtures.

**The CLI** uses clap derive.

```text
lookingglass [--color auto|always|never] [--json] [-v|-q] <command>
  serve | build [feature…] | status | doctor | logs [-f] | version
  reload | update check|apply|rollback | selfcheck | config check
  install | uninstall | start | stop | restart | completions <shell>
  debug features|render          (hidden; for tests and feature scripts)
```

- **Colour:** `ok` green, `warn` yellow, `FAIL` red, detail dim; help styled with clap `Styles`. `NO_COLOR` is honoured.
- **Plain mode is the contract.** Without a terminal, or with `--color never`, every line is byte-identical to
  today's (`ok    name  N unit`, `doctor: N ok, N warn, N FAIL`), so the existing tests pass unedited.
- **`--json`** on `status`, `doctor`, `build`, `update check` and `version`: one document with a `schema` field. On any
  other command it is an error, never ignored. It replaces the five inline `node -e` parsers.
- **Version:** `lookingglass 0.1.0 build 15 (abc1234 2026-12-18)` from `build.rs`, as edlicense does: the package
  version, the build number, the commit and its date. A build from modified sources is `build 0 (abc1234-dirty …)`,
  so it can never pass for a release.
- **A closed pipe** (`… | head -1`) ends the command silently with exit 141, the code a shell reports when the shell
  CLI dies of `SIGPIPE` there. Any other write error is exit 1 with a message.
- **Unchanged:** `install`, `stop`, `logs` and `uninstall` run with a broken config. No command prints a login link.

## Update without downtime

**The handover.** On SIGHUP, or when the timer has a verified candidate, the service:

1. Runs `<candidate> selfcheck`: the candidate boots its whole router on a private socket with the live config and
   manifests, and asks itself the full auth table and each route. A refusal ends here with nothing changed.
2. Writes a `tried` marker for that version, before the exec, so the old version never retries it.
3. Starts no new builds and waits up to 30 s for running ones. A build still running is then cancelled by process
   group; its lock is removed, the last good version stays published, and the new process rebuilds it.
4. Stops accepting, finishes requests in flight (3 s deadline), and execs the candidate with the listener passed as
   an inherited descriptor. The new process uses that descriptor and never binds or unlinks the path. The pid launchd
   watches does not change, and nothing needs root. Connections that arrive meanwhile wait in the kernel backlog.
5. If the exec call fails, the old process resumes accepting and marks the version rejected.

Exec replaces the whole process, so other runtime threads simply end. Every descriptor Rust opens is close-on-exec,
and only the listener's copy has that flag cleared.

**After the exec, three guards.** `selfcheck` is the candidate judging itself, so it is a health check and counts for
nothing as a security control.

| Failure                             | Answer                                                                          | Gap        |
| ----------------------------------- | ------------------------------------------------------------------------------- | ---------- |
| The new version crashes at once     | launchd restarts `current`, still the old version; the marker stops a retry    | About 10 s |
| It runs but hangs, or answers 403 or 500 | It probes itself through the real socket (an allowed login gets 200 on `/` and each feature, no login 403, POST 405) and exits non-zero if that has not passed within 30 s | About 40 s |
| It passes, then crash-loops         | `current` flips 60 s after the probe passes. Three starts within 10 minutes of a flip make the launch shim point `current` back and mark the version rejected | About 30 s |

Every failed update costs at least launchd's 10 s throttle. That is the price of a bad release, and no worse than
every update today.

**The release layout.** `releases/<version>/` holds the binary and `share/` (feature scripts, sanitisers, templates,
assets, the Quartz theme), so the two cannot disagree; `selfcheck` confirms the stamp in `share/` matches the binary.
`current` is a symlink; the newest two releases are kept and nothing is overwritten in place. Node, Quartz and its
installed dependencies stay in `.cache/` beside the releases, keyed by their pins. An update that leaves the pins
alone triggers no cold install, and one that changes them serves the last good notes until the new build finishes.

**State an older release can read.** `.run/` gets a `layout` number. A release may add files, and may not change the
meaning of an existing one without raising the number; a release that raises it must still be readable by the release
before it. The config stays strict `KEY=value` for the same reason. `doctor` checks the binary supports the layout.

**`update rollback`** is local: it hands over to the kept previous release, is exempt from the no-downgrade rule, and
marks the release it left as rejected so the timer does not re-apply it.

**The timer.** `AUTO_UPDATE=off|notify|apply`, default `off`. Every 5 minutes it asks the releases API of this
repository, a fixed URL compiled in, with no token: 12 requests an hour against an unauthenticated limit of 60. A
failed poll means "no update", never an error that affects serving. SIGHUP and the timer are the only triggers; no
request path, parameter or header can reach the updater. `/status` shows version, last check and last update as fixed
words and timestamps.

**Who can signal the service.** Only the portal account and root.

| Command                              | Portal account      | Admin account                                                 |
| ------------------------------------ | ------------------- | ------------------------------------------------------------- |
| `status`, `doctor`, `logs`, `update check` | Works         | Works, as far as that account can read the state directory   |
| `reload`, `update apply`, `update rollback` | Works        | Refuses with one line naming the portal account; never suggests sudo |
| `start`, `stop`, `restart` under the LaunchDaemon | Refuse, as today | Refuse, as today; the manual step stays in `service/README.md` |

With `AUTO_UPDATE=apply` nobody types anything. Otherwise the manual path is a session as the portal account.

**"As soon as it becomes available"** means each merge: a merge to `main` that changes what the binary is built
from publishes a release, and the box applies it within one poll (the release build, minutes and unmeasured, plus at
most 5 minutes). See "Decided" for decision 4.

**Not proven.** The prototype's handover had no observed failures on a scratch socket. It was not run under launchd
or behind the real `tailscale serve`, and it leans on the tailscale proxy re-sending a GET when a pooled connection
has just closed (the scout read this in tailscale's source and did not test it). The delayed flip and the three
guards are not prototyped. So: `apply` is not selectable until Eddie has run a supervised trial on the box (PR 14),
and CI runs the handover test on macOS. launchd's own behaviour cannot be tested in CI.

**What PR 14 built.** HUP, `selfcheck`, `reload` and the post-exec probe, as above, with these limits:

- The candidate is the binary `reload` names in `<state>/reload.candidate` (the shim runs the pinned release, so
  after a pull that is the new pin), else the running binary itself. It must be owned by the account that owns the
  state directory and writable by no one else. `<state>/reload.result` says how it ended, and `reload` waits for it.
- The listener crosses the exec by the systemd protocol (`LISTEN_FDS`, with `LISTEN_FDS_FIRST_FD` naming its own
  descriptor), read with listenfd; rustix clears its close-on-exec flag. Neither needs `unsafe` in this crate.
- On stop, a connection that has had no request yet gets its first one answered before it closes, because a client
  resends a request only on a connection it had used before. Without that, the TCP hammer lost about one request
  per two handovers.
- The probe takes 503 from a feature with no good build yet, as `doctor` reads it.
- Not yet: the `tried` and `rejected` markers and the delayed flip of `current`, which need the release layout
  (PR 15). Until then a candidate that crashes is restarted by launchd as whatever the shim runs.
- `tests/handover.rs` is the hammer: five handovers on a unix socket and five on TCP, each under four clients (two
  with a connection per request, two kept alive), and no request may fail. Locally on macOS, ten runs: about 720,000
  requests, none failed; a kept-alive client resent up to eight a run after the server closed its idle connection.
  `tests/core.sh` adds a handover while a scheduled job is in its fingerprint command. "The supervised trial,
  2026-12-22" below has the box's results.

**What PR 15 has built so far.** PR 15 landed in four parts.

- `update check` reads the latest release without downloading it or changing anything. `releases/latest`
  redirects to `releases/tag/build-N`, which names the build without the JSON API. `SHA256SUMS` and its signature
  are then fetched for that build. The signature must verify against a key compiled in from
  `src/release-keys.pub`, its trusted comment must name that same build and a full commit, and `SHA256SUMS` must
  list this target's tarball once. It reads no config, so an admin account can run it, and it has `--json`.
- Downloads run `/usr/bin/curl` (HTTPS only including redirects, 60 s and 64 KiB limits, no `.curlrc`, no token),
  so the crate gains only `minisign-verify` (MIT, no dependencies). `LG_UPDATE_URL` points it at the tests'
  loopback server and accepts nothing but `http://127.0.0.1:<port>`; a signature is still required.
- `tests/update.rs` serves build 53's real signed `SHA256SUMS` from that loopback server: a good release, a changed
  checksum file, the same signature replayed as build 54, a missing signature, a page that names no build, and a
  replacement URL that is not loopback.
- `update apply` compares the latest release with the build the running service reports, not with the command's own:
  the shim runs the pinned release, which an applied one is ahead of. If the release is newer, its tarball is
  downloaded into a private directory under `releases/`, checked against the signed SHA-256, and unpacked with only
  plain files and directories under its own name allowed. The binary inside must report the signed build and
  commit, from unmodified sources. Only then is it renamed to `releases/<build>/`, and the service handed over to it
  as `reload` does.
- That adds `sha2` for the checksum and `tar` for an unpacker that sees each entry before it is written (both MIT or
  Apache-2.0). The tests sign made-up releases with a throwaway key made by the `minisign` crate, which no release
  binary contains, and pass that key to the library: the command accepts only the compiled-in keys.
- **`share/`** is packed from what is committed: `features/`, `site/` and the five `lib/` files that feature scripts
  source, with the binary's version line in `share/VERSION`. Nothing moved in the repository. Only an applied
  release, one that runs as `releases/<build>/lookingglass`, reads its own `share/`; the pinned one keeps reading the
  checkout that pins it. An applied release whose `share/` is missing or from another build refuses to serve, so
  its selfcheck fails and nothing changes. `update apply` also has the new release install the Node it pins before
  the handover, through `lg_tools_node` in its own `lib/tools.sh`.
- **`current`** is a symlink in `releases/`, whose layout is at the top of `src/releases.rs`. The shim starts that
  release only while its build is greater than the pin's, so a pull that moves the pin past it takes over. While it
  stands in, the shim also sends it `build` and `update`, since the shell's build would use the checkout's features.
- **Becoming current.** A release is marked tried just before the exec, and becomes current 60 s after its probe
  passes. That clears the mark and drops all older releases but the one to go back to. If it dies first, launchd
  starts the old one and the mark stays. A clean stop inside the 60 s clears the mark: it was not the release's fault.
- **The guard** is in `lib/release.sh`, since a binary that crashes cannot be asked to put itself right. The third start
  within 10 minutes of becoming current marks the release rejected and goes back to the newest unmarked release above
  the pin, else to the pin. A clean stop clears the count, so restarting by hand is no crash loop.
- **`update rollback`** marks the running release rejected and moves `current` before it hands over, so a restart
  starts the earlier release even if the handover is refused. `update apply` refuses a tried or rejected build unless
  given `--retry`.
- **The watch.** A release that freezes cannot say so, so the old version leaves a watcher behind before the exec
  (`src/watcher.rs`), which runs the old version's own code. If the live address gives no answer for 45 s before the
  release is current, it marks the release rejected and kills the service, and the service manager starts the release
  before it. A freeze after that first minute is not caught.
- **Known gap.** `.run/` has no `layout` number yet; the first change of a file's meaning must add it.

**As built in PR 16.** The timer is in `src/updater.rs`. It reads the releases page's redirect and not the API, so
there is no rate limit to count against. The first look comes one interval after a start. `notify` and `apply` differ
only in what they do with a newer release, and `apply` goes through the same handover as `reload`. A release whose
handover is refused is marked tried, so the timer does not offer it again every five minutes. While a release is on
trial, the timer waits. A development build (build 0) never replaces itself. `<state>/update.state` holds a fixed
word, two times and a build number, which is all that `/status` and `portal.json` can show. `apply` is on
for Eddie's box since 2026-12-22.

**As built in PR 17.** `install`, `uninstall`, `start`, `stop` and `restart` are ports of `lib/install.sh`,
`lib/service.sh` and the changing half of `lib/tailscale.sh`: `src/install.rs`, `src/control.rs` and `src/handler.rs`.
`make rust-ops` runs all of `tests/ops.sh` against them, on the same fakes. The unit templates are compiled in. The
binary needs no Node to read tailscale's JSON, so `uninstall` can always tell whether a handler is ours. `debug
service` exposes the parts the tests drive, and service/README.md's daemon step will use its `render`. The five
commands are routed from build 65.

**As built in PR 18.** The shell core and the manifests are gone. What is left of `lib/` is what the shim and the
feature scripts source: `util.sh`, `versions.sh`, `tools.sh`, `release.sh`, `features.sh` (which asks the binary) and
`site.sh`. `LG_IMPL` is gone with the code it chose; the way back is an earlier release, by `update rollback` or a
reverted pin. `make test` builds the checkout's binary and runs every shell suite against it, which replaces
`rust-ops`, `rust-http` and `rust-build-parity`. Comments in `src/` that name `lg_…` functions or other `lib/*.sh` files
mean the shell core as it was at commit `e8f1ae2`, whose behaviour they were ported from.

**The supervised trial, 2026-12-22.** Run on the box by an agent at Eddie's request, on a second copy of the service with
its own state and a loopback port, under eight clients:

| What                                            | Requests | Failed |
| ----------------------------------------------- | -------- | ------ |
| 25 reloads in a row                             | 760,574  | 0      |
| `update apply` from GitHub, build 62 to 65      | 921,837  | 0      |
| `update rollback`, 65 to 62                     | 154,772  | 0      |

Three `kill -9`s after an update put the next start back on the earlier release. On the live service, under launchd and
through the real `tailscale serve`, three reloads and one `update apply` (65 to 67) dropped none of about
12,700 requests.

**Not tested:** many handovers in a row under load through `tailscale serve`. Publishing the trial's port needs root on
this box, and Eddie chose to go on without it. If a page ever fails during an update, look there first.

## Distribution and trust

- **Build.** The template's `release.yml`, cut to `aarch64-apple-darwin` and `x86_64-unknown-linux-musl`, with
  `deny.toml`'s targets cut to match. One tarball per target named with build number and target
  (`lookingglass-15-aarch64-apple-darwin.tar.gz`), one `SHA256SUMS`, a build-provenance attestation. The release
  appears only when every target has built. Pull request CI builds both targets too, so a broken target is found
  before a release.
- **Cutting a release** is automatic: every push to `main` that touches `Cargo.toml`, `Cargo.lock`, `src/` or
  `share/` builds, signs and publishes one. Nothing else can: the workflow runs only on `main`, and `main` only moves
  by a pull request Eddie merges. The merge is the approval. An agent still cannot cut a release. As built in PR 3,
  the list also has `build.rs`, `rust-toolchain.toml` and `.cargo/`, which `build.rs` counts as inputs of the binary.
- **Versions are build numbers.** The binary carries the package version and a build number, which is the count of
  commits on `main` at the commit it was built from. The release is tagged with it, as `build-15`: a bare number can
  be read as the start of a commit id. "Newer" means a greater build number. No pull request bumps a version.
- **Until the updater exists, a committed pin is the only way in.** `lib/versions.sh` gains the version and one
  SHA-256 per target; `lg_tools_ensure` fetches the tarball into `.cache/release/` and checks it against the pin
  and against `SHA256SUMS`, exactly as for Caddy and Node. A pin cannot name its own release, so each release is
  followed by a pin-bump pull request. The release workflow pushes its branch, and Eddie opens and merges it: a pull
  request opened with the workflow's own token would start no workflow, so CI and the approval gate would never run
  on it ([release.md](release.md), "The pin"). It touches only `lib/versions.sh`, so its own merge publishes
  nothing. `doctor` fails if the binary is not the pinned version. This lasts from PR 4 to PR 15.
- **First install is always pinned.** `install.sh` fetches the committed version and checksum, never "latest".
- **Unattended updates need a signature.** A checksum file from the same release proves the download is intact, not
  who made it. Release assets can be replaced by anyone with write access, while `main` is protected by rulesets and
  today's `git pull` is typed by a person. So `apply` accepts a release only if `SHA256SUMS` carries a minisign
  signature that verifies against a public key compiled into the running binary.
- **As built in PR 3** ([release.md](release.md) is the guide): `SHA256SUMS.minisig` carries the trusted comment
  `lookingglass build=15 commit=<id>`, which the signature covers, so the checksum file of one build cannot be
  offered as another's. The signing job verifies its own signature against the committed keys, and the attesting
  and publishing jobs each verify it and every tarball again, for that build and that commit. A run is never run
  again, since a re-run would publish the commit the run began with. A job then downloads the release with `curl`
  on macOS and Linux and runs the checks below, apart from "strictly greater", through
  `scripts/release-verify.sh`.
- **What is checked:** the signature; the tarball's hash; that the file name has the expected version and target;
  that the binary inside reports that same version; and that it is strictly greater than the running one.
- **The download:** `/usr/bin/curl`, HTTPS only including redirects, size and time limits, verified before unpacking;
  the extractor refuses absolute paths, `..` and links that leave the release directory. No GitHub token is ever on
  the box.

**The signing key.**

| Question        | Answer                                                                                                  |
| --------------- | ------------------------------------------------------------------------------------------------------- |
| Made where      | By Eddie, on his own machine, with a passphrase                                                         |
| Kept where      | A secret of a release environment that only runs for `main`. No reviewer: the merge was the review     |
| Public half     | `src/release-keys.pub`, one key to a line: the file the updater compiles in. It holds no key until Eddie adds his, and until then no release is published |
| Kind            | Ed25519, which every minisign and the `minisign-verify` crate read. CI signs with minisign 0.12, pinned by SHA-256 in `scripts/minisign.sh` |
| Used where      | A separate signing job that runs no third-party action and no cargo build (build scripts run arbitrary code); every action pinned by commit |
| Rotation        | The binary holds up to two public keys. A release signed by the old key adds the new one; the next drops the old |
| Lost or leaked  | No automatic path. Eddie sets `AUTO_UPDATE=off`, and a pin-bump pull request plus `install.sh` reinstalls a build with a new key |
| What it guards  | The download only. `releases/`, the shim and `.bin/` are writable by the portal account, so any feature script or Node dependency could replace the binary, as it could edit the checkout today |

**The launch shim.** The root-installed plist fixes the program path (`<checkout>/lookingglass`), the working
directory and `<checkout>/.bin` on `PATH`, and changing it needs root. So that path stays: the script becomes a
shim of about 30 lines of POSIX shell. During the move it sends each ported command to the pinned binary and the rest
to today's shell, and `LG_IMPL=sh` sends everything back to shell. From PR 15 it execs `current`'s binary when one
exists and holds the crash-loop guard. After PR 18 nothing else in the checkout is used, so a `git pull` there
changes only the shim, if a pull request changed it. Moving the shim out of the checkout and repointing the plist is
a documented manual step for Eddie, whenever he likes; nothing waits on it.

## What happens to each piece

| Piece                                                            | Fate                                                           |
| ---------------------------------------------------------------- | -------------------------------------------------------------- |
| `./lookingglass`                                                 | Becomes the launch shim                                        |
| `install.sh`                                                     | Stays shell: fetch the pinned binary, verify, exec `lookingglass install` |
| `lib/config.sh`, `features.sh`, `serve.sh`, `site.sh`, `tools.sh` | Ported, then deleted at PR 18                                 |
| `lib/util.sh`                                                    | The helpers features call stay as `features/lib/util.sh`; the rest goes |
| `lib/doctor.sh`, `service.sh`, `tailscale.sh`, `install.sh`      | Ported against the fakes: `doctor` early, the rest last        |
| Caddy, `lib/caddyfile.sh`, `auth/tailscale.caddy`, the Caddy pins | Dropped at PR 11. The generator is never ported               |
| `lib/versions.sh`                                                | Kept while shell reads it; the Node and Quartz pins then move to a data file |
| Shell manifests                                                  | `feature.toml` beside each, with a parity test; the manifests go at PR 18 |
| `lookingglass.conf`                                              | Kept as it is                                                  |
| Feature build scripts, collectors, Node sanitisers, Quartz glue  | Not rebuilt; shipped in `share/`                               |
| Pages, assets and templates                                      | Not rebuilt; shipped in `share/`                               |
| `service/*.in`                                                   | Kept and rendered by Rust; which ones is decision 5            |
| The tofu exporter, `SCHEMA.md`, `design/visibility.md`           | Unchanged, apart from the new entries below                    |
| Shell tests                                                      | Kept as the parity suite; invocations move to the CLI, assertions do not change |

`feature.toml` replaces the logic in manifests with two declarative fields: `interval = { key = "TOFU_INTERVAL",
default = 60, min = 10 }` and `enabled_if = "TOFU_DROP_DIR"`.

## The migration

Each pull request ships alone and leaves a working portal. A command is routed to Rust only after a release, a pin
and the verified fetch exist (PR 4). Until PR 18, CI runs the suite once per implementation (`LG_IMPL=sh` and
`rust`), and each step that changes the server or supervisor keeps a one-variable way back for at least one release.

| PR | What                                                                                          | Proof                                                                 |
| -- | --------------------------------------------------------------------------------------------- | --------------------------------------------------------------------- |
| 1  | This note; the AGENTS.md and SPEC.md wording below. No code                                   | Eddie's merge is the acceptance                                       |
| 2  | The package from the template; `version` only. Jobs for fmt, clippy, doc, test, deny, a macOS test job and a build of both release targets, all in `ci-passed`'s `needs` | Rust CI green; nothing uses the binary |
| 3  | `release.yml` on every qualifying push to `main`, with its signing job; `scripts/release-*.sh`; the key file, empty. Eddie makes the key, and the merge that adds its public half is the first release | `make test-release` in CI; on `main`, a macOS and a Linux job download the tarball with `curl`, verify it, unpack it and run `version` |
| 4  | The pin, the fetch, the shim with an empty ported list and `LG_IMPL`; the pin-bump workflow    | Tools tests: a good fetch, a tampered tarball refused; `LG_OFFLINE=1` passes |
| 5  | Shell only: the core exports every config key, features stop sourcing the config, `feature.toml` beside each manifest | Every existing check passes; both manifest forms resolve to the same values |
| 6  | The config and manifest loaders; `config check`, `debug features`; `status` and `logs` with colour and `--json`, not yet routed | Loader tests (hostile lines, a login of `*`, the 103-byte socket limit); no ANSI under `--color never` |
| 7  | `doctor`. Route `status`, `logs` and `doctor`, once Eddie has run `config check` on the live file | The 78 doctor checks under both implementations, unedited         |
| 8  | [`design/http.md`](http.md) and the auth review. No code                                                | Eddie's merge                                                         |
| 9  | The Rust server behind `HTTP_BACKEND=caddy\|rust`, default `caddy`, started by the shell supervisor as its child in Caddy's place; `/api/v1` | Every route assertion against both backends on both transports, plus the new negative tests |
| 10 | Flip the default to `rust`; without the binary, serve falls back to Caddy until PR 11           | `doctor` on the box; the forged-header check below, done on the box     |
| 11 | Remove Caddy, its generator and its pins; the release is required (two PRs: doctor first)                                                      | The suite on Rust alone                                               |
| 12 | `build`: the feature runner, publish, state files; the site render stays shell until design/live.md | The core-internal build checks through the binary (`make rust-build-parity`); the four feature suites through the Rust builder |
| 13 | `serve`: the scheduler and the server in one process                                          | The 39 black-box serve checks; no orphans after SIGKILL; the backwards-clock guard |
| 14 | The handover: SIGHUP, `selfcheck`, `reload`, the post-exec probe                              | The hammer as a CI test on Linux and macOS; then Eddie's supervised trial |
| 15 | The release layout, `share/`, `current`, the shim's guard; `update check\|apply\|rollback` by hand, signature required | A loopback release server: bad signature, bad checksum, replayed old release, failed selfcheck, hang, crash before and after the flip, rollback |
| 16 | The timer and `AUTO_UPDATE`, default `off`                                                    | The same server driven by the timer; no update route exists           |
| 17 | `install`, `uninstall`, `start`, `stop`, `restart` and tailscale, in two or three pull requests | The remaining ops checks against the fakes                          |
| 18 | Delete the shell core, the manifests and `LG_IMPL`; final wording in the docs                 | `make check` with no core `lib/*.sh` left                             |

- **New negative tests at PR 9,** written before the routes: a doubled login header, a comma-joined value, path
  traversal, Range, ETag and 304, an oversized header and a slow header.
- **Tests move to the CLI as their code is ported,** not in a preparatory sweep: about 555 checks call shell
  functions today, and each port repoints its own. No assertion is weakened to make a port pass.
- **The supervised trial (PR 14)** never touches the live portal. Eddie starts a second instance as the portal account
  with its own state directory and socket, publishes it by hand on a second tailnet-only HTTPS port, and runs the
  hammer through the real proxy while reloading. He then removes the handler. Until it passes, the docs keep saying
  "expected, not proven".
- **Order of `AUTO_UPDATE`:** `off` at PR 16; `apply` as soon as the supervised trial has passed and one release has
  been applied by hand on the box, by Eddie's edit to the config. `notify` stays as a setting, not as a stage.
- **CI budget:** 10 minutes of wall time for a pull request with a warm cache. This is a target: nobody has measured
  the Rust jobs or the dual run, and PR 2 records the real figures here.
- **Caching,** since Rust builds are slow and the runners start empty:
  - One cargo cache per job and target (registry, git sources and `target/`), keyed on the toolchain and
    `Cargo.lock`. Only runs on `main` save it; pull requests restore it, so they cannot poison it or evict it.
    The smoke test's tools cache follows the same rule.
  - Lint, test and doc share one debug profile. Only the release job builds the release profile, and only on
    `main`. As built in PR 2: clippy and rustdoc share one cache, since both only type-check the dependencies. The
    tests need them compiled, which a type-check does not give, so each target's test job has its own cache.
    A pull request proves both release targets build by running the tests for them. As built in PR 3: the release
    workflow's `build` job is that one release job, and CI has none. It builds cold, with no cache restored or
    saved. Any job of any run on `main` can write the repository's caches, and cargo trusts the sources and
    artifacts a cache holds, so a cache would let bytes nobody reviewed into a signed tarball. A change to the
    `Makefile` or a workflow alone is therefore not tried against the release profile until the next release.
  - Rust jobs are skipped when a pull request touches nothing they build from (docs, pages, feature scripts), and
    shell jobs likewise. `ci-passed` still needs every job, and counts a skipped one as passed by name. As built in
    PR 2: a family is skipped only for paths `scripts/ci-changes.sh` lists as the other family's or as documents; a
    path it does not list runs both.
  - A new push to a pull request cancels the run before it. Runs on `main` each have their own concurrency group, so
    none is cancelled or left waiting behind another.
  - Few and plain dependencies are the cheapest cache: no TLS stack, no C libraries to compile, default features
    off where they pull in more. A new crate's build cost is part of its stated reason.
  - The release profile stays quick to build (no fat LTO) until binary size or speed is shown to matter.

### What was measured

| Figure                                             | Source and limits                                                     |
| -------------------------------------------------- | --------------------------------------------------------------------- |
| 1,377 checks pass in about 3 minutes               | Contract scout, macOS, `LG_OFFLINE=1`. `tests/smoke.sh` (about 230 more) and Linux were not run |
| About 110 HTTP assertions need new setup; about 555 checks call shell functions; ops is 291, of which doctor is 78 | Same run; counted from log headings, approximate to a few |
| Handover: 0 failed of 4,010 requests over six handovers; about 7,500 across all runs | Architecture scout, a 400-line prototype on a scratch socket |
| Prototype 1.9 MB and 3.4 MB resident; Caddy 49 MB and 55 MB | Same scout. The real binary will be larger                   |
| A release binary from Eddie's pipeline is ad-hoc signed and runs after a `curl` download | Conventions scout, on edlicense's bare binary. A tarball is untested until PR 3 |
| Toolchain 1.100.0                                  | The template's `rust-toolchain.toml`. PR 2 copied the template at commit `f0d95b7243ff7ea58b47476b0a35bd7df912d7c2`, and PR 3 started `release.yml` from the same commit |
| A key made by minisign 2.0.1 with `-G -E` and a passphrase signs under minisign 0.12, and both verify the result | PR 3, on a development Mac, with a throwaway key. The release workflow itself has not run: its first run is on `main` |
| `version`-only release binary: 766,272 bytes       | PR 2, `aarch64-apple-darwin`, built on a development Mac with toolchain 1.100.0, stripped, no LTO. The musl binary is unmeasured |
| CI timings for the Rust jobs, cold and warm        | Unmeasured until PR 2's first runs: one on a pull request and one on `main`, which is the first to save a cache |

## Rules kept and rules changed

Kept as written: no secrets or vault content in the repo; never Funnel; every route read-only; the status page shows
only states, timestamps and counts; pages follow `design/visibility.md`; no sudo in scripts; every change a pull
request; `ci-passed` needs every job; small conventional commits.

Proposed AGENTS.md wording, for PR 1:

| Rule today                                                  | Proposed                                                                 |
| ----------------------------------------------------------- | ------------------------------------------------------------------------ |
| "Plain POSIX shell for glue; no Docker requirement."        | "Rust for the CLI and the service, following the Rust template's lints. POSIX shell only for `install.sh`, the launch shim and feature build scripts. No Docker requirement." |
| "Pin every downloaded tool and verify its published checksum." | "Pin every downloaded tool and verify its published checksum. lookingglass's own binary is installed from a committed pin; after that the service accepts only a newer release signed by a key compiled into the running binary." |
| "Caddy never listens on `0.0.0.0` or a public interface."   | "The server binds only a 0600 unix socket or `127.0.0.1`, enforced in code and checked by doctor." (from PR 11) |
| (new)                                                       | "The service may replace itself with a verified release, on a timer or a signal. No route may trigger or influence an update." |
| (new)                                                       | "Crates come from crates.io only, each with a stated reason and a licence `deny.toml` allows; one that opens a network connection needs its reason reviewed. `Cargo.lock` is committed." |
| "git pull && ./lookingglass restart  # update"              | The same line with `reload` from PR 14; `lookingglass update apply` from PR 15 |

SPEC.md: rewrite "Stack (decided)"; the service serves HTTP itself; the LaunchDaemon is the documented default (the
text still says LaunchAgent); describe reload and update. `auth/github-oauth.md` becomes "implement the auth trait".

`design/visibility.md` gains four entries, each fixed words, timestamps and counts only: `/api/v1/portal.json`; the
version and update rows on `/status`; the aliases, which add no data; and the access log's `login` field.

## Risks

- **Auth is re-implemented.** A mistake here is the worst bug available. Hence a review with no code (PR 8), negative
  tests first, the same assertions on both backends, and Caddy one variable away until PR 11.
- **We own the server's hardening.** Slow clients and odd requests meet hyper's defaults plus our limits, not
  Caddy's. Exposure is one 0600 socket behind the tailnet proxy.
- **Self-update is a new privilege.** Whoever holds the signing key can run code as the portal account, which reads
  the vault. Today nothing arrives unless a person pulls it.
- **Two implementations for a while,** from PR 6 to PR 18, with a release and a pin-bump pull request behind every
  Rust change that the box needs. The dual run in CI is the control.
- **The strict config parser may refuse a line the shell accepted** (`~`, quoting). Hence `config check` on the live
  file before anything is routed.
- **The ops shell encodes many edge cases.** It goes last, table by table, and "cannot tell" must never read as
  "nothing of ours".
- **macOS differs from Linux** in socket path limits, `flock`, `ps` output and exec. The macOS job covers the unit
  tests and the hammer; launchd itself is covered only by Eddie's trial.

Refused throughout: an update, reload or admin route; a bind beyond the socket or `127.0.0.1`; config evaluated by
`sh`; a release cut by an agent; a shell file deleted before its checks pass on the replacement; a git dependency.

## Decisions for Eddie

The first three shape everything else.

1. **Accept the rule changes above, and Rust for the CLI and service.** Recommended: yes. Cost: 18 pull requests, two
   implementations for most of them, a second CI family, and about a hundred crates to keep audited.
2. **Drop Caddy for an in-process server.** Recommended: yes, at PR 11, as soon as PR 10's `doctor` passes on the
   box. Cost: this repo owns the auth check and the server's hardening. Keeping Caddy means no handover without a
   gap and no service to grow.
3. **Let the service update itself, trusted by a compiled-in signing key.** Recommended: yes, shipped `off`, then
   `notify`, then `apply` after the trial. Cost: a key to make, guard and rotate, and code that runs on the box with
   no person typing a command. Checksum-only is not offered for `apply`.
4. **Release cadence.** Recommended: keep the reviewed Tag run, so the box rolls within about 5 minutes of a release
   Eddie approves. Cost: "newest" means the newest release, not the newest merge. A release per merge would make a
   merge the only human step before code runs unattended, and would need a version bump in every pull request.
5. **Platforms.** Recommended: port the LaunchDaemon path only, and drop the LaunchAgent and the systemd user unit.
   Cost: no supported install on Linux or as a login-session agent; the Linux binary is still built and tested. It
   removes roughly a third of the ops port.

Defaults Eddie can veto: one package; the config stays `KEY=value`; `feature.toml`; gzip without zstd; TCP only when
the config says so; `/api/v1/portal.json` now; Eddie runs the first live reload and the first live update.

### Decided, 2026-12-18

Eddie answered three questions while this note was being written:

- **What serves HTTP** (decision 2): "I lean towards Rust serving but your discretion." So the in-process server is
  the plan, with the flag and the removal of Caddy as separate pull requests as above. No waiting period between them:
  "We certainly do not need a week of use to kill caddy. We can always revert commits." Decision 1 follows
  from it and from "Better foundation is my goal ... I like Rust": the first AGENTS.md row above is applied in the
  same change as this note. The other rows wait for the pull requests they belong to.
- **The frontend:** today's dependency-free pages, fed by the API; "maybe the latter [a built frontend] later. idk."
  So `/api/v1` is shaped for a later frontend, and no frontend toolchain is added in this round.
- **How the binary reaches the box:** "CI-built, but the box can build if it needs for testing or whatever." So a
  release is the only thing the live service runs, and `cargo build` in a development checkout stays supported.

### Decided later the same day

Eddie asked for the three open decisions to be resolved, and added: "It's a public repo so building often is free and
probably fine. We need to use caching reasonably since Rust is so slow." Resolved as follows; where the text above
disagreed, it has been changed.

- **Decision 3, self-update:** yes, trusted by a signature against a key compiled into the binary. It ships `off` and
  goes to `apply` after the supervised trial.
- **Decision 4, cadence:** a release per merge, not per reviewed tag run. This reverses the recommendation above.
  What it costs: the merge is the only human step before code runs unattended on the box, which is what a `git pull`
  deployment already meant, and the signing key sits in an environment with no reviewer. The signature still
  proves a download came from this repo's `main` and was not swapped afterwards.
- **Decision 5, platforms:** the LaunchDaemon path only. The LaunchAgent and the systemd user unit are dropped when
  the ops commands are ported; the Linux binary is still built and tested in CI.
- **Caching:** the rules under "The migration" above.

All five decisions are now made.

## Not in this round

- **One reverse proxy for every app.** It needs its own design note and auth review. The auth trait and a router that
  can be mounted under a prefix keep the door open; nothing here builds toward it.
- **Sanitisers in Rust, in-process collectors, an in-memory document store.** Each is a later pull request on its
  own merits, behind the same JSON contract.
- **Embedded assets, a template engine, a frontend build step or framework.** Wait until a page outgrows hand-written
  JavaScript.
- **Live push (SSE).** Faster than the 10 s floor in `design/visibility.md` would be a rule change.
- **TOML for the config.** Not while any release that might be rolled back to reads `KEY=value`.
- **launchd socket activation.** It needs a root-installed plist change and macOS-only FFI.
- **Any route that changes state.** As before: a design note and an auth review first.
