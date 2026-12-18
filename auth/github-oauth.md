# Upgrade path: GitHub sign-in with oauth2-proxy

This is a plan, not code. v1 ships one auth backend, the Tailscale identity header in `auth/tailscale.caddy`. Nothing
below is installed, fetched or tested by this repo; treat every snippet as a starting point to verify.

## Why v1 does not build it

- The tailnet already says who is asking. `tailscale serve` sets `Tailscale-User-Login` and Caddy checks it against
  `ALLOWED_LOGINS`. A second login on top adds little while the portal is tailnet-only.
- It adds a long-running daemon, three secrets, a session cookie and a dependency on github.com being reachable.
- `/oauth2/*` changes state (sign in, sign out, set a cookie). AGENTS.md says every route is read-only and that the
  first route that is not needs a design note and an auth review before any code. This file is not that note.

It becomes worth doing when a request can arrive without a Tailscale identity that should still get in: a tagged
device, a shared node, or a move off `tailscale serve`.

## What it would look like

Tailscale still carries the traffic and still terminates TLS; Funnel stays off. oauth2-proxy runs beside Caddy as a
second supervised child of `lookingglass serve`, and Caddy asks it about every request.

### 1. oauth2-proxy, pinned

Fetch it the way `lib/tools.sh` fetches Caddy: a version and a checksum in `lib/versions.sh`, compared with the
checksum file the project publishes, into `.bin/`. Release v7.15.6
(<https://github.com/oauth2-proxy/oauth2-proxy/releases/tag/v7.15.6>), SHA-256 of
`oauth2-proxy-v7.15.6.<platform>.tar.gz`:

| Platform | SHA-256 |
| --- | --- |
| `darwin-arm64` | `e41acbcd4a3f6bc4b50a1b0d25ff3c63074675ee24e60c68cfede20805aa7f17` |
| `darwin-amd64` | `70bf22f69a4ac4febb308339eb5fe02ffca5bd663a99fcd5b803255451881b8b` |
| `linux-arm64` | `3593e50daa517eaa8f8d0966b95786a61a4cdf491694dc9091b8cd32daa85d56` |
| `linux-amd64` | `91b3e86d9c2de679a516e6696704e3fd1acf67e8b8f7be77b618f086f72fb1f0` |

These are the digests GitHub listed for the release assets on 2026-12-18. Only the `darwin-arm64` one was also
compared with its published `…tar.gz-sha256sum.txt`. Check all four again when the pin is added.

### 2. A GitHub OAuth App

GitHub, Settings, Developer settings, OAuth Apps, New OAuth App:

- Homepage URL: `https://<host>.<tailnet>.ts.net/`
- Authorization callback URL: `https://<host>.<tailnet>.ts.net/oauth2/callback`

The callback is a redirect in the visitor's own browser, so the name only has to resolve on the tailnet. If
`TS_HTTPS_PORT` is not 443, both URLs carry the port.

### 3. Where the secrets live

Never in the repo. Three values: the app's client ID, its client secret, and a cookie secret
(`openssl rand -base64 32 | tr -- '+/' '-_'`). Put them in `lookingglass.env` next to `lookingglass.conf`, mode 0600.
`*.env` is already gitignored.

```sh
# lookingglass.env (chmod 600)
OAUTH2_PROXY_CLIENT_ID=...
OAUTH2_PROXY_CLIENT_SECRET=...
OAUTH2_PROXY_COOKIE_SECRET=...
```

The supervisor would export that file into the environment of the oauth2-proxy child only. `doctor` would fail if the
file is readable by group or others, and would never print a value from it.

### 4. Restricted to one named GitHub user

```sh
oauth2-proxy \
  --provider=github \
  --github-user=<github-user> \
  --email-domain='*' \
  --http-address=127.0.0.1:4180 \
  --redirect-url=https://<host>.<tailnet>.ts.net/oauth2/callback \
  --reverse-proxy=true \
  --cookie-secure=true \
  --cookie-samesite=lax \
  --upstream=static://202
```

- `--github-user` is the allow list: a comma-separated list of GitHub logins. `--email-domain='*'` only switches off
  the unrelated e-mail filter; without `--github-user` it would let every GitHub account in.
- `--redirect-url` is given in full because `tailscale serve` does not pass the `ts.net` name as `Host` when it
  proxies to a unix socket.
- The listener is loopback TCP here. A unix socket (`--http-address=unix://…`, mode 0600) would match the trust model
  of the Caddy socket; confirm the installed version supports it before relying on it.

### 5. The Caddy change

`lib/caddyfile.sh` writes one line that imports the auth backend:

```caddyfile
import "<repo>/auth/tailscale.caddy" <login> [<login>...]
```

The contract of that file is: answer `error 403` for a visitor who may not come in, do nothing for one who may. A
GitHub backend keeps the contract and replaces the import with something like this, as `auth/github-oauth.caddy`:

```caddyfile
# Sign-in, callback and sign-out go to oauth2-proxy itself.
handle /oauth2/* {
  reverse_proxy 127.0.0.1:4180 {
    header_up X-Real-IP {remote_host}
    header_up X-Forwarded-Uri {uri}
  }
}

# Everything else: ask oauth2-proxy. 202 lets the request through; 401 sends the browser to sign in.
forward_auth 127.0.0.1:4180 {
  uri /oauth2/auth
  header_up X-Real-IP {remote_host}
  @lg_signed_out status 401
  handle_response @lg_signed_out {
    redir * /oauth2/sign_in?rd={scheme}://{host}{uri}
  }
}
```

Things the real change must settle, none of which is done:

- The generated Caddyfile refuses every method except GET and HEAD. `/oauth2/sign_out` and the sign-in form use POST,
  so `/oauth2/*` needs an explicit, reviewed exception.
- The portal's Content-Security-Policy and the 403 page assume no redirects and no third-party origin.
- Keep the Tailscale header check as well (both backends, in order) unless there is a reason to drop it: it costs
  nothing and it is what `doctor` tests.
- `doctor` and `tests/smoke.sh` test 200 and 403 with a hand-set header. With this backend they need a signed
  session cookie instead.
