# AGENTS.md

Rules for any agent (or person) working on lookingglass. [SPEC.md](SPEC.md) is the v1 design; read it before changing
behaviour.

## Install, update, verify

```sh
cp lookingglass.conf.example lookingglass.conf   # first time only; ALLOWED_LOGINS is required
./install.sh                                      # idempotent, no sudo
git pull && ./lookingglass restart                # update
./lookingglass doctor                             # verify: must pass before you report success
make check                                        # what CI runs: the lint, then tests/smoke.sh
```

`make` alone lists the targets. `make fmt` reformats the shell scripts and the Markdown; `make lint` checks them, the
workflows and `.editorconfig` without changing a file. The lint tools run through `uvx` at the versions the Makefile
pins, so the only things to install are make and [uv](https://docs.astral.sh/uv/).

The Rust package ([design/rust.md](design/rust.md)) has its own targets, which need rustup: `make rust-check` (fmt,
clippy, doc, test and the build-stamp check, every warning an error), `make rust-deny`, `make rust-ops` (`tests/ops.sh`
with the binary's `doctor`, each run compared with the shell's), `make rust-http` (`tests/core.sh` and
`tests/smoke.sh` against the checkout's HTTP server in place of the pinned release's) and `make rust-build-parity` (`tests/core.sh`
with the binary building the features and running `serve`). Run all five when you change anything Rust;
`make check` does not run them yet. `make test-changes` checks CI's path classifier, and `make test-release` the release
scripts ([design/release.md](design/release.md)).

Report what `doctor` and `make check` printed, and say plainly what you could not check (for example a test from a
phone).

## Hard rules

- Never commit secrets (tokens, OAuth client secrets, login links) or vault content. `lookingglass.conf`, env files and
  build output are gitignored; keep it that way.
- Never enable `tailscale funnel`. The HTTP server never listens on `0.0.0.0` or a public interface.
- Every route is read-only. No endpoint may change state or trigger an action. A future action endpoint needs a design
  note in this repo and an auth review before any code.
- The service may replace itself with a verified release, on a timer or a signal. No route may trigger or influence
  an update.
- The status page never shows content from mail, news digests or notes: only states, timestamps and counts.
- Pages beyond the status page may show names, and each follows [design/visibility.md](design/visibility.md).
  `/sessions`: fixed words, times, counts, allow-listed names and, when `SESSIONS_NAMES` is on, a shape-checked
  project folder name; never a command line, a prompt, a path or anything from a transcript's text. `/tofu`: resource
  addresses, actions and changed values from plans; never a value OpenTofu marks sensitive, raw plan or error text,
  or the state file itself.
- No sudo in scripts. Anything that needs root (such as the macOS LaunchDaemon for a headless box) is a documented
  manual step for Eddie.
- After the initial commit, never push to `main`: every change is a pull request.
- Rust for the CLI and the service, following the Rust template's lints ([design/rust.md](design/rust.md)). POSIX shell
  only for `install.sh`, the launch shim and feature build scripts. Until each part is ported, its shell stays. No
  Docker requirement. Pin every downloaded tool and verify its published checksum.
- CI's `ci-passed` job is the one check the rulesets require. Add each new job to its `needs`, and a job with an `if:`
  to its list of jobs that may be skipped. `scripts/ci-changes.sh` decides which jobs a pull request may skip: a path
  is skipped only by being listed there, and when Rust starts to read a path listed as shell-only, the same pull
  request moves it.
- The release signing key is Eddie's. Never generate one, never ask for it or its passphrase, and never put either
  in the repo, a pull request or a log. Only the public half is committed, in `src/release-keys.pub`, by a pull
  request. The `sign` job of `release.yml` runs no cargo build and no action from outside the `actions` organisation.
- Small conventional commits.
