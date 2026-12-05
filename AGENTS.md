# AGENTS.md

Rules for any agent (or person) working on lookingglass. [SPEC.md](SPEC.md) is the v1 design; read it before changing
behaviour.

## Install, update, verify

```sh
cp lookingglass.conf.example lookingglass.conf   # first time only; ALLOWED_LOGINS is required
./install.sh                                      # idempotent, no sudo
git pull && ./lookingglass restart                # update
./lookingglass doctor                             # verify: must pass before you report success
tests/smoke.sh                                    # the same smoke test CI runs
```

Report what `doctor` and `tests/smoke.sh` printed, and say plainly what you could not check (for example a test from a
phone).

## Hard rules

- Never commit secrets (tokens, OAuth client secrets, login links) or vault content. `lookingglass.conf`, env files and
  build output are gitignored; keep it that way.
- Never enable `tailscale funnel`. Caddy never listens on `0.0.0.0` or a public interface.
- Every route is read-only. No endpoint may change state or trigger an action. A future action endpoint needs a design
  note in this repo and an auth review before any code.
- The status page never shows content from mail, news digests or notes: only states, timestamps and counts.
- No sudo in scripts. Anything that needs root (such as the macOS LaunchDaemon for a headless box) is a documented
  manual step for Eddie.
- After the initial commit, never push to `main`: every change is a pull request.
- Plain POSIX shell for glue; no Docker requirement. Pin every downloaded tool and verify its published checksum.
- Small conventional commits.
