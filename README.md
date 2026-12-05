# lookingglass

A tailnet-only web front door for a small always-on box (today: agentbox). One URL on the tailnet, with a landing page
and two features in v1:

- `/notes`: the Obsidian vault, built into a static site by Quartz.
- `/status`: a read-only status page, backed by `/status.json`.

Caddy serves everything on a unix socket (or `127.0.0.1` as a fallback) and checks who is asking. `tailscale serve`
puts it on the tailnet over HTTPS. Nothing listens on a public interface, and nothing is ever exposed with Funnel.

> Status: scaffold. [SPEC.md](SPEC.md) is the v1 design; the code is being built against it.

## Quickstart

```sh
git clone https://github.com/eddieland/lookingglass.git && cd lookingglass
cp lookingglass.conf.example lookingglass.conf   # set ALLOWED_LOGINS
./install.sh
./lookingglass doctor
```

`install` needs no sudo and is safe to re-run. It fetches a pinned Caddy into `./.bin/`, a Node that matches `.nvmrc`
if one is missing, builds every feature, starts the service (a user LaunchAgent on macOS, a systemd user unit on Linux)
and configures `tailscale serve`.

## Config

`lookingglass.conf` is a shell file of `KEY=value` lines. It is gitignored; `lookingglass.conf.example` is the reference.

| Key | Default | Meaning |
| :-- | :-- | :-- |
| `ALLOWED_LOGINS` | none (required) | Comma-separated Tailscale logins allowed in, exactly as the admin console shows them |
| `VAULT_PATH` | `~/vault` | The Obsidian vault `/notes` is built from |
| `EXCLUDE` | `digests/ .obsidian/ .trash/ templates/` | Vault paths never built into `/notes` |
| `SOCKET_PATH` | `~/.local/state/lookingglass/caddy.sock` | Unix socket Caddy listens on (mode 0600) |
| `PORT` | `8484` | Fallback listener on `127.0.0.1` when `tailscale serve` cannot use the socket |
| `NOTES_INTERVAL` | `900` | Seconds between checks for vault changes |
| `STATUS_INTERVAL` | `60` | Seconds between `status.json` refreshes |
| `SITE_TITLE` | `lookingglass` | Title on the landing page |

## Trust model

Auth is the `Tailscale-User-Login` header that `tailscale serve` adds to each request from the tailnet. Caddy answers 403
unless the header exactly matches one of `ALLOWED_LOGINS`. Anything that can reach Caddy directly can send that header
itself, so the transport is the boundary: the unix socket is mode 0600, which leaves only the service's own user and
root (tailscaled) able to connect. The `127.0.0.1` fallback is weaker: any local process could connect and claim any
login. On a single-user box that is acceptable, and `doctor` says which transport is in use. A stronger option,
oauth2-proxy with a GitHub OAuth App, is described in `auth/github-oauth.md`.

## Add a feature

Add a directory `features/<name>/` with a manifest (name, route, build command, interval). The core is not edited. A
failing build keeps the last good output and shows the failure on `/status`.

## Uninstall

```sh
./lookingglass uninstall   # stops and removes the service and the tailscale serve config; keeps the repo and the conf
```
