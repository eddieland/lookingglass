# AGENTS.md

Rules for any agent (or person) working on lookingglass, a read-only web front door for an always-on box, served on
its tailnet alone. [PRODUCT.md](PRODUCT.md) says why it exists, for whom, and what good looks like.
[README.md](README.md) says what it does. [SPEC.md](SPEC.md) is the v1 design; read it before changing behaviour.

## Commands

To work on the code, with make, [uv](https://docs.astral.sh/uv/) and rustup installed:

```sh
make check        # the lint, then every shell suite against this checkout's binary
make rust-check   # Rust: fmt, clippy, doc, test and the build-stamp check, every warning an error
make rust-deny    # crate advisories, licences and sources
make fmt          # reformat the shell scripts and the Markdown; `make rust-format` does the Rust code
make lint         # check the shell, the Markdown, the workflows and .editorconfig without changing a file
cargo build && sh tests/status.sh   # one shell suite
cargo test <part of a name>         # one Rust test
```

`make` alone lists the targets. `make test-changes` checks CI's path classifier (`scripts/ci-changes.sh`), and
`make test-release` the release scripts: run them when you change those.

To install, update and verify it on a box:

```sh
cp lookingglass.conf.example lookingglass.conf   # first time only; ALLOWED_LOGINS is required
./install.sh                                     # idempotent, no sudo
git pull && ./lookingglass reload                # update from a checkout, without downtime
./lookingglass doctor                            # verify: must pass before you report success
```

## How to work

- Work on a branch and open a pull request; never push to `main`. One concern per pull request, kept small.
- Pull requests are squash-merged, and the title (or a single commit's subject) becomes the commit on `main`: give
  both the same words, ones a person can read, with a conventional commit prefix (`feat(status):`, `fix:`,
  `docs:`).
- Before you open one, run `make check`, and `make rust-check` and `make rust-deny` too when you changed anything Rust.
  Say in it what changed and what the checks printed (`doctor` too, on a box), and say plainly what you could not check
  (for example a test from a phone).
- Open it as a draft. A fresh reviewer (an agent that did not write it) reads the diff, and its findings are settled,
  before it merges. Leave merging to the maintainer unless told otherwise.
- A merge can be a release: one that changes what the binary is built from, `features/`, `site/` or most of `lib/`
  publishes a signed build, which a box with `AUTO_UPDATE=apply` installs by itself
  ([design/release.md](design/release.md)).
- Record in the repository what a future session needs (a decision, a trap, a measurement): nothing else is kept.

## Hard rules

- This repository is public. No host name, network address, path, account name, other service or real data of any
  installation goes into a file, a commit, a branch name, a pull request or a log. Sample data is invented:
  `examplebox`, `example.com`, `com.example.*`. Docs describe the product, never one deployment or person.
- Never commit secrets (tokens, OAuth client secrets, login links) or vault content. `lookingglass.conf`, env files and
  build output are gitignored; keep it that way.
- Never enable `tailscale funnel`. The HTTP server never listens on `0.0.0.0` or a public interface.
- Every route is read-only. No endpoint may change state or trigger an action. A future action endpoint needs a design
  note in this repo and an auth review before any code.
- The service may replace itself with a verified release, on a timer or a signal. No route may trigger or influence
  an update.
- The status page never shows content from messages, notes or any other file: only states, timestamps and counts.
- Pages beyond the status page may show names, and each follows [design/visibility.md](design/visibility.md).
  `/sessions`: fixed words, times, counts, allow-listed names and, when `SESSIONS_NAMES` is on, a shape-checked
  project folder name; never a command line, a prompt, a path or anything from a transcript's text. `/tofu`: resource
  addresses, actions and changed values from plans; never a value OpenTofu marks sensitive, raw plan or error text,
  or the state file itself.
- No sudo in scripts. Anything that needs root (such as the macOS LaunchDaemon for a headless box) is a documented
  manual step for the maintainer.
- Rust for the CLI and the service, following the Rust template's lints ([design/rust.md](design/rust.md)). POSIX
  shell only for `install.sh`, the launch shim and feature build scripts. No Docker requirement. Pin every downloaded
  tool and verify its published checksum. Each new crate has its reason in the pull request that adds it.
- CI's `ci-passed` job is the one check the rulesets require. Add each new job to its `needs`, and a job with an `if:`
  to its list of jobs that may be skipped. `scripts/ci-changes.sh` decides which jobs a pull request may skip: a path
  is skipped only by being listed there, and when Rust starts to read a path listed as shell-only, the same pull
  request moves it.
- The release signing key is the maintainer's. Never generate one, never ask for it or its passphrase, and never put
  either in the repo, a pull request or a log. Only the public half is committed, in `src/release-keys.pub`, by a
  pull request. The `sign` job of `release.yml` runs no cargo build and no action from outside the `actions`
  organisation.

## Where to look

- [design/rust.md](design/rust.md): before you change the binary, the CLI or how it updates.
  [design/http.md](design/http.md): the server and its auth. [design/live.md](design/live.md): live updates.
- [design/plan.md](design/plan.md): before you change how a page looks, or the shape of `status.json`.
- [design/visibility.md](design/visibility.md): before a page or a document shows anything new.
- [design/observability.md](design/observability.md): before you propose another monitoring tool or OpenTelemetry.
- [features/status/collectors/README.md](features/status/collectors/README.md): before you add a status check.
  README.md, "Add a feature", for a feature.
