#!/bin/sh
# Tailscale: read-only queries (status, serve config, Funnel) and the one change lookingglass ever makes, its own
# serve handler on TS_HTTPS_PORT. Never funnel, never `serve reset`, never touch a handler that is not ours.
#
# Every CLI call has stdin closed and a time limit: `tailscale serve` can sit waiting for an admin to enable HTTPS.
# The exit status of `serve` is not trusted either way; the serve config is read back instead.
#
# Test hooks (environment): LG_TAILSCALE names the CLI, LG_TS_PROBE names a command that answers for the tailnet URL.

# ---- the CLI and JSON --------------------------------------------------------------------------------------------

# Prints the CLI to use, or returns 1. lg_ts_cli (lib/util.sh) honours LG_TAILSCALE.
lg_ts_bin() { lg_ts_cli; }

# lg_ts ARGS…: run the CLI under the time limit (124 on timeout, 127 with no CLI).
lg_ts() {
  _ts_bin=$(lg_ts_bin) || return 127
  lg_timeout "${LG_TS_TIMEOUT:-20}" "$_ts_bin" "$@"
}

# The pinned Node parses the JSON: LG_NODE when a command has set it, else the one lg_tools_ensure left in the
# cache (uninstall and status set nothing, and the box may have no system Node). Before the tools are fetched any
# node on PATH will do.
_lg_ts_node() {
  if [ -n "${LG_NODE:-}" ] && [ -x "$LG_NODE" ]; then
    printf '%s\n' "$LG_NODE"
    return 0
  fi
  for _tn_f in "${LG_CACHE:-$LG_ROOT/.cache}/node/node-v${LG_NODE_VERSION:-}-"*/bin/node; do
    if [ -x "$_tn_f" ]; then
      printf '%s\n' "$_tn_f"
      return 0
    fi
  done
  command -v node 2>/dev/null
}

# lg_ts_status: prints one line of seven words read from `tailscale status --json`:
#   STATE     BackendState (Running, NeedsLogin, Stopped, …)
#   ONLINE    online | offline
#   HTTPS     https-ok | https-off      can this node get a certificate for its ts.net name
#   OWNER     tagged | user-owned       a tagged node's own requests carry no identity header
#   HOST      host.tailnet.ts.net, or "-"
#   VERSION   1.106.4, or "-"
#   AUTH      auth-pending | auth-none  (the login URL itself is never printed)
# Returns 1 when the CLI is missing or silent, 2 when its output cannot be parsed.
lg_ts_status() {
  _tq_node=$(_lg_ts_node) || return 2
  # A logged-out node may exit non-zero and still print the document, so judge by the output.
  _tq_json=$(lg_ts status --json 2>/dev/null) || :
  [ -n "$_tq_json" ] || return 1
  printf '%s' "$_tq_json" | "$_tq_node" -e '
let s = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (d) => { s += d; });
process.stdin.on("end", () => {
  let j;
  try { j = JSON.parse(s); } catch (e) { process.exit(2); }
  if (j === null || typeof j !== "object") process.exit(2);
  const S = j.Self || {};
  const word = (v, re) => (typeof v === "string" && re.test(v) ? v : "-");
  const caps = Object.keys(S.CapMap || {}).concat(S.Capabilities || []);
  const https = caps.includes("https") && (j.CertDomains || []).length > 0;
  console.log([
    word(j.BackendState, /^[A-Za-z]{1,32}$/),
    S.Online === true ? "online" : "offline",
    https ? "https-ok" : "https-off",
    (S.Tags || []).length > 0 ? "tagged" : "user-owned",
    word(String(S.DNSName || "").replace(/\.$/, "").toLowerCase(), /^[a-z0-9]([a-z0-9.-]{0,251}[a-z0-9])?$/),
    word(String(j.Version || "").replace(/[-+].*$/, ""), /^[0-9]+(\.[0-9]+){1,3}$/),
    typeof j.AuthURL === "string" && j.AuthURL !== "" ? "auth-pending" : "auth-none",
  ].join(" "));
});'
}

# lg_ts_serve_json: prints the serve config (`{}` when empty). Non-zero when the CLI failed: an empty answer from a
# failed call must never be read as "nothing is served".
lg_ts_serve_json() {
  _tj_out=$(lg_ts serve status --json 2>/dev/null) || return 1
  [ -n "$_tj_out" ] || _tj_out='{}'
  printf '%s\n' "$_tj_out"
}

# lg_ts_funnel (serve config on stdin): prints every "host:port" with Funnel on.
# Returns 0 = off everywhere, 1 = on somewhere, 2 = cannot tell.
lg_ts_funnel() {
  _tf_node=$(_lg_ts_node) || return 2
  "$_tf_node" -e '
let s = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (d) => { s += d; });
process.stdin.on("end", () => {
  let j;
  try { j = JSON.parse(s.trim() === "" ? "{}" : s); } catch (e) { process.exit(2); }
  if (j === null || typeof j !== "object") process.exit(2);
  const on = [];
  const scan = (c) => {
    if (!c || typeof c !== "object") return;
    for (const [hp, v] of Object.entries(c.AllowFunnel || {})) if (v === true) on.push(hp);
    for (const fg of Object.values(c.Foreground || {})) scan(fg);
  };
  scan(j);
  if (on.length) { console.log(on.join("\n").replace(/[^A-Za-z0-9.:\n-]/g, "?")); process.exit(1); }
  process.exit(0);
});'
}

# lg_ts_serve_match HTTPS_PORT WANT_PROXY (serve config on stdin): prints one word.
#   match    0   "/" on that port proxies to WANT_PROXY and is the only mount, tailnet only
#   absent   3   nothing is served on that port: safe to add ours
#   foreign  4   the port is in use by something else (another proxy, more mounts, a TCP forward, Funnel)
#   error    2   unreadable JSON
lg_ts_serve_match() {
  _tm_node=$(_lg_ts_node) || {
    echo error
    return 2
  }
  "$_tm_node" -e '
const [port, want] = process.argv.slice(1);
let s = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (d) => { s += d; });
process.stdin.on("end", () => {
  let j;
  try { j = JSON.parse(s.trim() === "" ? "{}" : s) || {}; } catch (e) { console.log("error"); process.exit(2); }
  if (typeof j !== "object") { console.log("error"); process.exit(2); }
  const onPort = (hp) => hp.endsWith(":" + port);
  const tcp = (j.TCP || {})[port];
  const webs = Object.entries(j.Web || {}).filter(([hp]) => onPort(hp));
  const funnel = Object.entries(j.AllowFunnel || {}).some(([hp, v]) => v === true && onPort(hp));
  const fg = Object.values(j.Foreground || {}).some((c) => c && ((c.TCP || {})[port] ||
    Object.keys(c.Web || {}).some(onPort) || Object.entries(c.AllowFunnel || {}).some(([hp, v]) => v && onPort(hp))));
  if (!tcp && webs.length === 0 && !fg && !funnel) { console.log("absent"); process.exit(3); }
  const norm = (p) => String(p || "").replace(/^http:\/\/localhost:/, "http://127.0.0.1:").replace(/\/$/, "");
  const ok = tcp && tcp.HTTPS === true && !tcp.TCPForward && !funnel && !fg && webs.length === 1 &&
    Object.keys(webs[0][1].Handlers || {}).length === 1 &&
    norm(((webs[0][1].Handlers || {})["/"] || {}).Proxy) === norm(want);
  if (ok) { console.log("match"); process.exit(0); }
  console.log("foreign"); process.exit(4);
});' "$1" "$2"
}

# lg_ts_serve_describe HTTPS_PORT (serve config on stdin): prints what holds that port, one line per mount, so a
# refusal can name it. Targets are local addresses and paths; control characters are dropped.
lg_ts_serve_describe() {
  _td_node=$(_lg_ts_node) || return 0
  "$_td_node" -e '
const port = process.argv[1];
let s = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (d) => { s += d; });
process.stdin.on("end", () => {
  let j;
  try { j = JSON.parse(s.trim() === "" ? "{}" : s) || {}; } catch (e) { return; }
  const clean = (v) => String(v).replace(/[^\x20-\x7e]/g, "?").slice(0, 200);
  const out = [];
  const scan = (c, where) => {
    if (!c || typeof c !== "object") return;
    const tcp = (c.TCP || {})[port];
    if (tcp && tcp.TCPForward) out.push("TCP forward to " + clean(tcp.TCPForward) + where);
    for (const [hp, web] of Object.entries(c.Web || {})) {
      if (!hp.endsWith(":" + port)) continue;
      for (const [mount, h] of Object.entries((web || {}).Handlers || {})) {
        const to = h && (h.Proxy ? "proxy " + h.Proxy : h.Path ? "files " + h.Path : h.Text ? "a text reply" : "?");
        out.push(clean(mount) + " -> " + clean(to) + where);
      }
    }
    for (const [hp, v] of Object.entries(c.AllowFunnel || {})) {
      if (v === true && hp.endsWith(":" + port)) out.push("Funnel is ON for this port" + where);
    }
    for (const fg of Object.values(c.Foreground || {})) scan(fg, " (a foreground tailscale serve session)");
  };
  scan(j, "");
  if (out.length) console.log(out.join("\n"));
});' "$1"
}

# lg_ts_target unix|tcp: the proxy target for that transport, spelled the way the serve config stores it.
lg_ts_target() {
  case $1 in
    unix) printf 'unix:%s\n' "$SOCKET_PATH" ;;
    *) printf 'http://127.0.0.1:%s\n' "$PORT" ;;
  esac
}

# lg_ts_url HOST: the address people open.
lg_ts_url() {
  if [ "$TS_HTTPS_PORT" = 443 ]; then
    printf 'https://%s/\n' "$1"
  else
    printf 'https://%s:%s/\n' "$1" "$TS_HTTPS_PORT"
  fi
}

# lg_ts_probe URL: prints the HTTP status the tailnet URL answers with from this box, "000" when it cannot be
# reached. 200 or 403 means serve reached the server; 502 means serve is up and the backend is unreachable.
lg_ts_probe() {
  if [ -n "${LG_TS_PROBE:-}" ]; then
    "$LG_TS_PROBE" "$1" || :
    return 0
  fi
  _tp_code=$(curl -q -sS -o /dev/null -w '%{http_code}' --max-time 10 "$1" 2>/dev/null) || :
  printf '%s\n' "${_tp_code:-000}"
}

# The unix: target exists from Tailscale 1.94 on.
_lg_ts_has_unix() {
  _tv=$1
  case $_tv in *.*) ;; *) return 0 ;; esac # unknown version: let the CLI answer
  _tv_major=${_tv%%.*}
  _tv_rest=${_tv#*.}
  _tv_minor=${_tv_rest%%.*}
  case $_tv_major$_tv_minor in *[!0-9]*) return 0 ;; esac
  [ "$_tv_major" -gt 1 ] || { [ "$_tv_major" -eq 1 ] && [ "$_tv_minor" -ge 94 ]; }
}

# ---- changing the serve config -----------------------------------------------------------------------------------

# _lg_ts_word JSON PORT TARGET: lg_ts_serve_match as a word only, for use under `set -e`.
_lg_ts_word() {
  printf '%s' "$1" | lg_ts_serve_match "$2" "$3" || :
}

# _lg_ts_serve_try unix|tcp: asks for our handler. 0 = it is in the serve config now, 3 = refused for lack of
# rights (root or operator), 4 = not accepted for another reason.
_lg_ts_serve_try() {
  _ty_target=$(lg_ts_target "$1")
  _ty_out=$(lg_ts serve --bg "--https=$TS_HTTPS_PORT" "$_ty_target" 2>&1) || :
  if printf '%s\n' "$_ty_out" | grep -Eq 'Access denied|serve config denied|must be root|requires root'; then
    return 3
  fi
  if _ty_json=$(lg_ts_serve_json) && [ "$(_lg_ts_word "$_ty_json" "$TS_HTTPS_PORT" "$_ty_target")" = match ]; then
    return 0
  fi
  lg_log "tailscale did not accept the $1 target $_ty_target"
  # Its own words help, but it can print a login or enablement link: those never reach our output.
  printf '%s\n' "$_ty_out" | sed -e 's#[a-z][a-z+]*://[^[:space:]]*#(link hidden)#g' -e '/^[[:space:]]*$/d' |
    sed -n '1,6p' | while IFS= read -r _ty_line; do lg_log "  tailscale: $_ty_line"; done
  return 4
}

# _lg_ts_serve_off: removes the "/" mount on our port and nothing else. Callers check it is ours first.
# 0 = gone, 3 = refused for lack of rights, 4 = still there.
_lg_ts_serve_off() {
  _to_out=$(lg_ts serve "--https=$TS_HTTPS_PORT" --set-path=/ off 2>&1) || :
  if printf '%s\n' "$_to_out" | grep -Eq 'Access denied|serve config denied|must be root|requires root'; then
    return 3
  fi
  if _to_json=$(lg_ts_serve_json) && [ "$(_lg_ts_word "$_to_json" "$TS_HTTPS_PORT" "unix:/")" = absent ]; then
    return 0
  fi
  return 4
}

# _lg_ts_adopt unix|tcp: make the backend listen where serve now points. Only LISTEN=auto can move; the choice is
# remembered in $LG_STATE/listen and a running service is restarted onto it.
_lg_ts_adopt() {
  [ "$LISTEN" = auto ] || return 0
  [ "$(lg_listen_mode)" = "$1" ] && return 0
  mkdir -p "$LG_STATE" || return 1
  printf '%s\n' "$1" >"$LG_STATE/listen.tmp.$$" && mv -f "$LG_STATE/listen.tmp.$$" "$LG_STATE/listen" || return 1
  # shellcheck disable=SC2034
  LG_TS_TRANSPORT_CHANGED=1
  lg_log "transport is now $1 (recorded in $LG_STATE/listen)"
  if lg_service_restart_if_up; then
    lg_log "restarted the service onto it (if it was running)"
  else
    lg_log "the service still listens on the old transport until it is restarted"
  fi
  return 0
}

_lg_ts_manual_steps() {
  _tn_bin=$(lg_ts_bin) || _tn_bin=tailscale
  echo
  echo "tailscale serve needs more rights than $(id -un) has on this box, so nothing was changed."
  echo "Run ONE of these yourself, then ./lookingglass install again:"
  echo
  if [ "$LISTEN" != tcp ]; then
    echo "  sudo $_tn_bin serve --bg --https=$TS_HTTPS_PORT $(lg_ts_target unix)"
    echo "      preferred: only this user can open the socket"
  fi
  if [ "$LISTEN" = tcp ]; then
    echo "  sudo $_tn_bin serve --bg --https=$TS_HTTPS_PORT $(lg_ts_target tcp)"
  fi
  if [ "$LISTEN" != unix ]; then
    echo "  sudo $_tn_bin set --operator=$(id -un)"
    echo "      lets the installer manage the 127.0.0.1:$PORT fallback itself; any local process can reach that port"
  fi
  echo
}

# lg_ts_serve_setup: point https://<this node>:TS_HTTPS_PORT/ at the backend. Idempotent.
#   0  serve points at our backend (already, or now)
#   1  cannot start: no CLI, not connected, no HTTPS for the tailnet, unreadable config
#   2  tailscale refused for lack of rights: the manual steps were printed
#   4  the port already serves something that is not ours: nothing was changed
lg_ts_serve_setup() {
  # shellcheck disable=SC2034  # read by the installer
  LG_TS_TRANSPORT_CHANGED=0
  lg_ts_bin >/dev/null || {
    lg_log "tailscale CLI not found: install Tailscale and log in, then run ./lookingglass install again"
    return 1
  }
  _tu_info=$(lg_ts_status) || {
    lg_log "cannot read 'tailscale status': is tailscaled running?"
    return 1
  }
  read -r _tu_state _tu_online _tu_https _tu_owner _tu_host _tu_version _tu_auth <<EOF
$_tu_info
EOF
  if [ "$_tu_state" != Running ]; then
    lg_log "tailscale is not connected (state $_tu_state): run 'tailscale up', then ./lookingglass install again"
    return 1
  fi
  if [ "$_tu_https" != https-ok ]; then
    lg_log "this tailnet has no HTTPS certificates: enable HTTPS on the DNS page of the Tailscale admin console,"
    lg_log "then run ./lookingglass install again"
    return 1
  fi
  _tu_json=$(lg_ts_serve_json) || {
    lg_log "cannot read 'tailscale serve status'"
    return 1
  }
  case $LISTEN in
    auto) _tu_try='unix tcp' ;;
    *) _tu_try=$LISTEN ;;
  esac

  # Already ours? Then follow it: it may be the handler Eddie added by hand with sudo.
  for _tu_mode in $_tu_try; do
    if [ "$(_lg_ts_word "$_tu_json" "$TS_HTTPS_PORT" "$(lg_ts_target "$_tu_mode")")" = match ]; then
      echo "tailscale serve: $(lg_ts_url "$_tu_host") already points at $(lg_ts_target "$_tu_mode")"
      _lg_ts_adopt "$_tu_mode"
      return 0
    fi
  done

  _tu_word=$(_lg_ts_word "$_tu_json" "$TS_HTTPS_PORT" "$(lg_ts_target unix)")
  if [ "$_tu_word" = foreign ]; then
    # With LISTEN forced, our own handler for the other transport is not foreign: replacing it is the request.
    for _tu_mode in unix tcp; do
      [ "$(_lg_ts_word "$_tu_json" "$TS_HTTPS_PORT" "$(lg_ts_target "$_tu_mode")")" = match ] && _tu_word=absent
    done
  fi
  case $_tu_word in
    absent) ;;
    foreign)
      lg_log "tailnet HTTPS port $TS_HTTPS_PORT on this node already serves something else; it was left alone:"
      printf '%s' "$_tu_json" | lg_ts_serve_describe "$TS_HTTPS_PORT" | while IFS= read -r _tu_line; do
        lg_log "  $_tu_line"
      done
      lg_log "Set TS_HTTPS_PORT in $LG_CONF to a free port (8443 or 10000), or remove that handler yourself."
      return 4
      ;;
    *)
      lg_log "cannot parse 'tailscale serve status --json'"
      return 1
      ;;
  esac

  _tu_denied=0
  for _tu_mode in $_tu_try; do
    if [ "$_tu_mode" = unix ] && ! _lg_ts_has_unix "$_tu_version"; then
      lg_log "Tailscale $_tu_version cannot proxy to a unix socket (needs 1.94 or later)"
      continue
    fi
    _tu_rc=0
    _lg_ts_serve_try "$_tu_mode" || _tu_rc=$?
    case $_tu_rc in
      0) ;;
      3)
        _tu_denied=1
        lg_log "tailscale refused the $_tu_mode target: $(id -un) may not set it"
        continue
        ;;
      *) continue ;;
    esac
    # A sandboxed tailscaled accepts a socket it cannot open. Only a 502 from a live backend proves that.
    if [ "$_tu_mode" = unix ] && [ "$_tu_try" != unix ] && lg_curl_backend / -s -o /dev/null 2>/dev/null &&
      [ "$(lg_ts_probe "$(lg_ts_url "$_tu_host")")" = 502 ]; then
      lg_log "tailscale accepted the socket but cannot open it (502): falling back to 127.0.0.1:$PORT"
      _tu_rc=0
      _lg_ts_serve_off || _tu_rc=$?
      if [ "$_tu_rc" -ne 0 ]; then
        lg_log "could not remove the socket handler again; it stays, and the portal answers 502 until it is fixed"
        return 1
      fi
      continue
    fi
    echo "tailscale serve: $(lg_ts_url "$_tu_host") now points at $(lg_ts_target "$_tu_mode")"
    _lg_ts_adopt "$_tu_mode"
    return 0
  done

  if [ "$_tu_denied" -eq 1 ]; then
    _lg_ts_manual_steps
    return 2
  fi
  lg_log "tailscale serve is not configured"
  return 1
}

# lg_ts_serve_remove: take our handler off the port. Anything that is not exactly ours stays.
#   0  removed, or there was nothing of ours;  1  cannot tell;  2  refused: the manual step was printed
lg_ts_serve_remove() {
  _tr_bin=$(lg_ts_bin) || {
    echo "tailscale serve: no tailscale CLI, nothing to remove"
    return 0
  }
  _tr_json=$(lg_ts_serve_json) || {
    lg_log "cannot read 'tailscale serve status'; the serve config was left as it is"
    return 1
  }
  for _tr_mode in unix tcp; do
    _tr_word=$(_lg_ts_word "$_tr_json" "$TS_HTTPS_PORT" "$(lg_ts_target "$_tr_mode")") || :
    case $_tr_word in
      match) ;;
      absent | foreign) continue ;;
      *)
        # "Cannot tell" must never read as "nothing of ours".
        lg_log "cannot parse 'tailscale serve status --json' (no node?); the serve config was left as it is"
        return 1
        ;;
    esac
    _tr_rc=0
    _lg_ts_serve_off || _tr_rc=$?
    case $_tr_rc in
      0)
        echo "tailscale serve: removed the handler on port $TS_HTTPS_PORT"
        return 0
        ;;
      3)
        echo "tailscale serve: removing the handler needs root. Manual step:"
        echo "  sudo $_tr_bin serve --https=$TS_HTTPS_PORT --set-path=/ off"
        return 2
        ;;
      *)
        lg_log "tailscale did not remove the handler on port $TS_HTTPS_PORT"
        return 1
        ;;
    esac
  done
  echo "tailscale serve: no lookingglass handler on port $TS_HTTPS_PORT (anything else there was left alone)"
  return 0
}
