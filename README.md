# lookingglass

A tailnet-only web front door for a small always-on box (today: agentbox). One URL on the tailnet, with a landing page
and these features:

- `/notes`: the Obsidian vault, built into a static site by Quartz.
- `/sessions`: the Claude sessions running on the box and their process trees, backed by `/sessions/sessions.json`
  ([design/visibility.md](design/visibility.md)).
- `/status`: a read-only status page, backed by `/status.json`.
- `/tofu`: OpenTofu state, plans and drift, read from summaries another account exports
  ([features/tofu/SCHEMA.md](features/tofu/SCHEMA.md)); backed by `/tofu.json`. It is off, with no link and no
  route, until `TOFU_DROP_DIR` is set.

The `lookingglass` binary serves everything on a unix socket (or `127.0.0.1` as a fallback) and checks who is asking.
`tailscale serve` puts it on the tailnet over HTTPS. Nothing listens on a public interface, and nothing is ever exposed
with Funnel.

[SPEC.md](SPEC.md) is the v1 design, [design/plan.md](design/plan.md) the look, and [AGENTS.md](AGENTS.md) the rules.

## Quickstart

```sh
git clone https://github.com/eddieland/lookingglass.git && cd lookingglass
cp lookingglass.conf.example lookingglass.conf   # set ALLOWED_LOGINS
./install.sh
./lookingglass doctor
```

`install` needs no sudo and is safe to re-run. It needs `curl`, `tar`, `git` and a checksum tool, and it:

1. fetches the pinned `lookingglass` release and the pinned Node into `.cache/`, checking each against the checksum
   in `lib/versions.sh` and the one the project publishes;
2. builds the portal pages and every feature (the first notes build clones the pinned Quartz and runs `npm ci`);
3. installs and starts the service: a LaunchAgent on macOS, a systemd user unit on Linux;
4. points `tailscale serve` at it;
5. runs `doctor`, which prints the tailnet URL.

Where a step needs root it prints the one command to run and carries on. [service/README.md](service/README.md) covers
a Mac with nobody logged in (automatic login, or the manual LaunchDaemon), the folders macOS protects, and lingering on
Linux.

Day to day: `./lookingglass status`, `logs [-f]`, `restart`, `build [feature]`, `doctor`. To update:
`git pull && ./lookingglass restart`. Runtime state and build output live in `.run/`.

`git pull && ./lookingglass reload` updates without downtime: the running service checks the newly pinned release
with `selfcheck`, then hands its open socket over to it (design/rust.md, "Update without downtime"). It needs no
root, so it works under the LaunchDaemon, where `restart` refuses. It is expected to drop no request, and that is not
yet proven on the box: until the supervised trial in design/rust.md has passed, `restart` stays the documented way.

`./lookingglass update check` says whether a newer signed release exists. `update apply` downloads it, checks its
signature and hands over to it, with no pull and no pin. After a minute of running well it is what a restart starts;
if it then keeps crashing, the box goes back by itself, and `update rollback` goes back by hand. An applied release
brings its own features and pages, so a later `git pull` changes nothing until its pin is newer. Like `reload`, this is
not yet proven on the box.

## Config

`lookingglass.conf` is a shell file of `KEY=value` lines. It is gitignored;
[`lookingglass.conf.example`](lookingglass.conf.example) is the reference. A change takes effect on `restart`.

| Key | Default | Meaning |
| :-- | :-- | :-- |
| `ALLOWED_LOGINS` | none (required) | Comma-separated Tailscale logins allowed in, exactly as the admin console shows them |
| `VAULT_PATH` | `~/vault` | The Obsidian vault `/notes` is built from |
| `EXCLUDE` | `digests/ .obsidian/ .trash/ templates/` | Vault paths never built into `/notes`: space-separated globs from the vault root, case ignored (a space is `?`) |
| `LISTEN` | `auto` | `auto`, `unix` or `tcp`. `auto` uses the socket unless the installer had to fall back |
| `SOCKET_PATH` | `~/.local/state/lookingglass/caddy.sock` | Unix socket the server listens on (mode 0600) |
| `PORT` | `8484` | The `127.0.0.1` port used in `tcp` mode |
| `TS_HTTPS_PORT` | `443` | The tailnet HTTPS port `tailscale serve` uses. Pick 8443 or 10000 if 443 is taken |
| `NOTES_INTERVAL` | `900` | Seconds between checks for vault changes |
| `STATUS_INTERVAL` | `60` | Seconds between `status.json` refreshes |
| `SITE_TITLE` | `lookingglass` | Title in the bar of every page, the notes included |
| `DISK_WARN_PERCENT` | `15` | The disk check warns below this much free space |
| `DISK_FAIL_PERCENT` | `5` | The disk check fails below this much free space |
| `OPTIONAL_COLLECTORS` | empty | Extra status checks, space-separated: `vault-git`, `status-file`, `tofu`. Add `tofu` whenever `TOFU_DROP_DIR` is set: it puts the `/tofu` verdict on `/status` and on the landing page |
| `VAULT_SYNC_WARN_HOURS` | `24` | `vault-git` warns when the vault's last fetch or commit is older |
| `STATUS_FILE` | empty | For `status-file`: a Markdown file whose open `- [ ]` items are counted |
| `SESSIONS_USERS` | the service's own account | Local accounts whose Claude sessions `/sessions` lists, space-separated, in page order. Only the service's own account shows working or idle and the facts below; any other shows processes only |
| `SESSIONS_NAMES` | `off` | `on` titles the service account's sessions with their project folder's name and shows the branch class; otherwise rows read "Interactive session" |
| `SESSIONS_INTERVAL` | `15` | Seconds between `sessions.json` refreshes, 10 at least |
| `TOFU_DROP_DIR` | empty | The directory an exporter writes OpenTofu summaries into, one subdirectory per root. Empty: there is no `/tofu`. Restart after setting it |
| `TOFU_INTERVAL` | `60` | Seconds between rebuilds of `/tofu` (never under 10) |
| `AUTO_UPDATE` | `off` | `notify` looks for a newer signed release every five minutes and shows it on `/status`; `apply` also installs it. Leave `apply` off until the supervised trial in design/rust.md has passed |

The Rust core will read this file as data, never as shell: one `KEY=value` a line, the value one word, `"double
quoted"` (no `$`, backtick or backslash) or `'single quoted'`, a leading `~/` for the home directory, and comments
on their own line or after a blank. `lookingglass config check` (in the binary: `LG_IMPL=rust ./lookingglass config
check`) lists every line it would refuse and every value that fails a check, and exits 1 if there is one. Run it on
the live file before a command is routed to Rust.

## Trust model

Auth is the `Tailscale-User-Login` header that `tailscale serve` adds to each request from the tailnet. The server
answers 403 unless the header exactly matches one of `ALLOWED_LOGINS`. Anything that can reach the server directly can
send that header itself, so the transport is the boundary: the unix socket is mode 0600, which leaves only the service's
own user and root (tailscaled) able to connect. The `127.0.0.1` fallback is weaker: any local process could connect and
claim any login. On a single-user box that is acceptable, and `doctor` says which transport is in use.

The built notes in `.run/` and the staged vault copy in `.cache/` are private to the service's user (the CLI runs with
umask 077 and both directories are mode 0700), so another local account cannot read them from disk either.

From Tailscale 1.106 only root may set a `unix:` serve target. With `LISTEN=auto` the installer tries the socket, then
the TCP target; when both are refused it prints the one-time `sudo tailscale serve …` command to run by hand. It never
touches a serve handler it did not create, and `doctor` fails loudly if Funnel is on for the portal's port.

Every route is read-only: anything but GET and HEAD gets 405. A stronger login, oauth2-proxy with a GitHub OAuth App, is
described in [auth/github-oauth.md](auth/github-oauth.md) and not built.

## Add a feature

Add a directory `features/<name>/` with a `manifest`; the core is not edited. The feature gets a route, a link in the
bar, a card on the landing page and a row on `/status`. A failing build keeps the last good output online and shows the
failure on `/status`. The manifest is `KEY=value` lines, sourced after the config.

A feature reads its keys of `lookingglass.conf` from the environment, which the core sets from the file (its
defaults first, so a value already in the environment never stands in for the file); a new key is added to
`lg_load_config` in `lib/config.sh`. Beside the manifest goes a `feature.toml` that says the same for the Rust core
(design/rust.md); `features/notes/feature.toml` describes its keys, and `make test` fails when the two disagree.

The service reads the manifests when it starts, so run `./lookingglass restart` after adding a feature or editing a
manifest. An invalid manifest (a missing key, a route or root file claimed twice) stops the whole portal from starting,
so check with `./lookingglass build <name>` or `./lookingglass doctor` first; `restart` refuses to act on one.

The keys:

| Key | Required | Meaning |
| :-- | :-- | :-- |
| `NAME` | yes | The directory name: lower-case letters, digits and `-` |
| `ROUTE` | yes | `/` and one segment, such as `/notes` |
| `BUILD` | yes | Run from the feature directory as `$BUILD <outdir>`; must write `<outdir>/index.html` and exit 0 |
| `INTERVAL` | yes | Seconds between scheduler checks |
| `TITLE` | yes | The bar link and the card title |
| `SUMMARY` | yes | The card's one line |
| `FINGERPRINT` | no | A command printing one token for the inputs; the build is skipped while it is unchanged |
| `TIMEOUT` | no | Build timeout in seconds (default 900) |
| `CSP` | no | Content-Security-Policy for the feature's pages (default `default-src 'self'` and no framing) |
| `SLASH` | no | `redirect` (default) sends `/name` to `/name/`; `both` serves a single page at either |
| `ROOT_FILES` | no | Files of the build also served at the site root (status uses `status.json`) |
| `ENABLED` | no | `no` turns the feature off: no link, card, route, build or status row. For a feature that needs a config key which is empty (`tofu` reads its own from `$LG_CONF`) |

The build may write `count=<n>` and `count_unit=<word>` to the file named by `LG_FEATURE_META`; `/status` shows them.
A status check whose `id` is the feature's name is the feature's own verdict: while the build is good and that check
is not, the landing card shows the check's state.
`features/status/collectors/README.md` describes how to add a status check.

## Test

```sh
make check   # the lint, then tests/smoke.sh: needs make, uv, and the network on the first run
```

## Develop the Rust binary

The CLI and the service are moving to one Rust binary, a step at a time ([design/rust.md](design/rust.md)).
`./lookingglass status`, `logs` and `doctor` run the pinned release of it; every other command, `install.sh`, the
service and `make check` are still the shell code. `LG_IMPL=sh ./lookingglass doctor` runs the shell's version of a
ported command, and `LG_IMPL=rust` any command through the binary (`config check` exists only there).

It needs [rustup](https://rustup.rs) and nothing else. `rust-toolchain.toml` pins the toolchain, and rustup installs
it the first time `cargo` runs here.

```sh
make rust-check    # fmt, clippy, doc, test and stamp, every warning an error: what CI's Rust jobs run
make rust-stamp    # only the last: builds throwaway checkouts and checks the version line each reports
make rust-format   # reformat in place
make rust-deny     # advisories, licenses and crate sources, with a pinned cargo-deny it downloads into .bin/
make rust-ops      # tests/ops.sh with the binary's doctor, each run compared whole with the shell's
make rust-build    # the release binary: target/release/lookingglass
make test-release  # the release scripts: package, sign and verify, with throwaway keys
cargo run -- version --json
```

`lookingglass version` prints the package version, a build number and the commit, such as
`lookingglass 0.1.0 build 15 (abc1234 2026-12-18)`. The build number is the count of commits behind the commit it
was built from; it is 0 when the build cannot count them (no git, or a shallow clone). A build from sources that
differ from the commit is also build 0, and says so: `build 0 (abc1234-dirty 2026-12-18)`. `--json` prints the same
as one document. Output is coloured only on a terminal with `NO_COLOR` unset, or with `--color always`; `--color
never` keeps the help and the errors plain too. When the reader closes the pipe (`| head -1`) the command says
nothing and exits 141, which is what a shell reports for the shell CLI there.

A tree with no `.git` builds as `build 0 (unknown commit)` unless `LG_BUILD_NUMBER`, `LG_BUILD_COMMIT` and
`LG_BUILD_DATE` say otherwise; a malformed value fails the build. If a `.git` is there and git cannot read it (the
checkout belongs to another account, say), the build warns and carries on as if there were none.

Building on the box is for testing. The service there will run only a released binary, downloaded and verified;
never one built in a checkout.

A merge to `main` that changes what the binary is built from makes a release, tagged `build-<N>` with the build
number: a tarball per target, `SHA256SUMS` and its minisign signature. Nothing is published until Eddie has made the
signing key and its public half is in `src/release-keys.pub`. [design/release.md](design/release.md) has his steps,
the rotation, and what each job of `.github/workflows/release.yml` checks.

`lib/versions.sh` pins one release, and `install` (or `serve`, as it starts) downloads it into
`.cache/release/` and checks it against the pin and against `SHA256SUMS`; `doctor` fails if it is missing or another
build. After each release the workflow pushes a branch `release/pin-build-<N>` that moves the pin. A pull request
from it is opened only when the box needs that build. `./lookingglass` sends the commands listed in its `LG_PORTED`
(`status`, `logs`, `doctor`, `serve`, `reload`, `selfcheck` and `update`) to the binary and the rest to the shell.
`LG_IMPL=sh` sends everything to the shell, and `LG_IMPL=rust` everything to the binary
(`LG_IMPL=rust ./lookingglass version`).

CI skips the Rust jobs only when every path a pull request changes is listed as shell-only or as documentation, and
the smoke test only when every path is listed as Rust-only or as documentation. `scripts/ci-changes.sh` holds the
lists, a path on none of them runs both, and `make test-changes` checks the answers. The package was started from
[eddieland/rust-template](https://github.com/eddieland/rust-template) at commit `f0d95b7`: its lints, `clippy.toml`,
`deny.toml`, `rustfmt.toml` and pinned toolchain.

## Uninstall

```sh
./lookingglass uninstall   # removes the service and lookingglass's own tailscale serve handler
```

The checkout, `lookingglass.conf`, `.run/`, the downloads in `.bin/` and `.cache/`, and the logs stay. Delete the
directory to remove them.
