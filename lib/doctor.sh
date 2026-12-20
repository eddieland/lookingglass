#!/bin/sh
# doctor: verify the whole install. One line per check (ok / FAIL / warn), then a summary; exit 1 on any FAIL.
# A failed check never stops the run: the point is to see everything that is wrong at once.
# Read-only: it changes nothing, downloads nothing, and never prints a login link or the content of any page.

_lg_doc_ok() {
  printf 'ok    %s\n' "$*"
  _LG_DOC_OK=$((_LG_DOC_OK + 1))
}
_lg_doc_fail() {
  printf 'FAIL  %s\n' "$*"
  _LG_DOC_FAIL=$((_LG_DOC_FAIL + 1))
}
_lg_doc_warn() {
  printf 'warn  %s\n' "$*"
  _LG_DOC_WARN=$((_LG_DOC_WARN + 1))
}

# ---- tools -------------------------------------------------------------------------------------------------------

# Looks where lg_tools_ensure puts them, without fetching anything.
_lg_doctor_tools() {
  _dt_node=${LG_NODE:-}
  if [ -z "$_dt_node" ] || [ ! -x "$_dt_node" ]; then
    _dt_node=''
    for _dt_f in "${LG_CACHE:-$LG_ROOT/.cache}/node/node-v${LG_NODE_VERSION:-}-"*/bin/node; do
      [ -x "$_dt_f" ] && _dt_node=$_dt_f
    done
  fi
  if [ -z "$_dt_node" ]; then
    _lg_doc_fail "node ${LG_NODE_VERSION:-?} is not installed: run ./lookingglass install"
  else
    _dt_v=$("$_dt_node" --version 2>/dev/null) || _dt_v=''
    if [ "$_dt_v" = "v${LG_NODE_VERSION:-}" ]; then
      _lg_doc_ok "node $_dt_v (pinned)"
      LG_NODE=$_dt_node
    else
      _lg_doc_fail "node at $_dt_node says '${_dt_v:-nothing}', the pin is v${LG_NODE_VERSION:-?}"
    fi
  fi

  # Caddy only matters while it is the server: with HTTP_BACKEND=rust, the default, it is not checked.
  if [ "${HTTP_BACKEND:-rust}" = caddy ]; then
    _dt_caddy=${LG_CADDY:-${LG_BIN:-$LG_ROOT/.bin}/caddy}
    if [ ! -x "$_dt_caddy" ]; then
      _lg_doc_fail "caddy ${LG_CADDY_VERSION:-?} is not installed: run ./lookingglass install"
    else
      _dt_v=$("$_dt_caddy" version 2>/dev/null | sed -n '1s/[[:space:]].*//p') || _dt_v=''
      if [ "$_dt_v" = "v${LG_CADDY_VERSION:-}" ]; then
        _lg_doc_ok "caddy $_dt_v (pinned)"
      else
        _lg_doc_fail "caddy at $_dt_caddy says '${_dt_v:-nothing}', the pin is v${LG_CADDY_VERSION:-?}"
      fi
    fi
  fi

  _dt_rel=$(lg_release_bin)
  if [ -z "$_dt_rel" ]; then
    _lg_doc_warn "no lookingglass release is built for $(uname -s) $(uname -m): every command runs as shell here"
  elif [ ! -x "$_dt_rel" ]; then
    _lg_doc_fail "lookingglass build ${LG_RELEASE_BUILD:-?} is not installed: run ./lookingglass install"
  elif _lg_release_is_pinned "$_dt_rel"; then
    _lg_doc_ok "lookingglass build $LG_RELEASE_BUILD (pinned)"
  else
    _dt_v=$("$_dt_rel" version 2>/dev/null) || _dt_v=''
    _lg_doc_fail "lookingglass at $_dt_rel says '${_dt_v:-nothing}', the pin is build $LG_RELEASE_BUILD" \
      "from ${LG_RELEASE_COMMIT:-?}"
  fi
}

# ---- tailscale: CLI, login, HTTPS --------------------------------------------------------------------------------

# Sets _LG_DOC_TS (yes when connected), _LG_DOC_HOST, _LG_DOC_OWNER for the later checks.
_lg_doctor_tailscale() {
  _LG_DOC_TS=no
  _LG_DOC_HOST=-
  _LG_DOC_OWNER=-
  if ! _dq_bin=$(lg_ts_bin); then
    _lg_doc_fail "tailscale CLI not found"
    return 0
  fi
  _lg_doc_ok "tailscale CLI at $_dq_bin"
  _dq_rc=0
  _dq_info=$(lg_ts_status) || _dq_rc=$?
  if [ "$_dq_rc" -ne 0 ]; then
    if [ "$_dq_rc" -eq 2 ] && ! _lg_ts_node >/dev/null; then
      _lg_doc_fail "tailscale state unknown: no node to read 'tailscale status --json' with"
    else
      _lg_doc_fail "tailscale state unknown: 'tailscale status --json' gave nothing usable (is tailscaled running?)"
    fi
    return 0
  fi
  # shellcheck disable=SC2034  # the version is read by the installer, not here
  read -r _dq_state _dq_online _dq_https _LG_DOC_OWNER _LG_DOC_HOST _dq_version _dq_auth <<EOF
$_dq_info
EOF
  if [ "$_dq_state" != Running ]; then
    if [ "$_dq_auth" = auth-pending ]; then
      _lg_doc_fail "tailscale is logged out (state $_dq_state, a login is waiting): run 'tailscale up'"
    else
      _lg_doc_fail "tailscale is not connected (state $_dq_state): run 'tailscale up'"
    fi
    return 0
  fi
  _LG_DOC_TS=yes
  if [ "$_dq_online" = online ]; then
    _lg_doc_ok "tailscale is logged in and connected"
  else
    _lg_doc_warn "tailscale is logged in but the node reports offline"
  fi
  if [ "$_dq_https" = https-ok ]; then
    _lg_doc_ok "the tailnet issues HTTPS certificates for this node"
  else
    _lg_doc_fail "HTTPS is not enabled for this tailnet (admin console, DNS page): tailscale serve cannot work"
  fi
}

# ---- vault, transport, service, builds ---------------------------------------------------------------------------

_lg_doctor_vault() {
  if [ ! -d "$VAULT_PATH" ]; then
    _lg_doc_fail "vault path $VAULT_PATH is not a directory"
  elif ! ls "$VAULT_PATH" >/dev/null 2>&1; then
    _lg_doc_fail "vault path $VAULT_PATH is not readable by $(id -un)"
  else
    _lg_doc_ok "vault path $VAULT_PATH is readable"
  fi
}

_lg_file_mode() { stat -c '%a' "$1" 2>/dev/null || stat -f '%Lp' "$1" 2>/dev/null; }

_lg_doctor_transport() {
  if [ "$(lg_listen_mode)" = unix ]; then
    if [ ! -S "$SOCKET_PATH" ]; then
      _lg_doc_fail "transport unix: no socket at $SOCKET_PATH (is the service running?)"
      return 0
    fi
    _dx_mode=$(_lg_file_mode "$SOCKET_PATH") || _dx_mode='?'
    if [ "$_dx_mode" = 600 ]; then
      _lg_doc_ok "transport unix: socket $SOCKET_PATH has mode 0600"
    else
      _lg_doc_fail "transport unix: socket $SOCKET_PATH has mode $_dx_mode, not 0600: other users could forge a login"
    fi
    return 0
  fi
  _lg_doc_warn "transport tcp 127.0.0.1:$PORT: weaker than the unix socket, because any process on this box can" \
    "connect and set the identity header itself"
  # The Rust server binds 127.0.0.1 in its code; only Caddy's generated file can say otherwise.
  [ "${HTTP_BACKEND:-rust}" = caddy ] || return 0
  if grep -Eq '^[[:space:]]*bind[[:space:]]+127\.0\.0\.1[[:space:]]*$' "$LG_STATE/Caddyfile" 2>/dev/null; then
    _lg_doc_ok "transport tcp: Caddy binds 127.0.0.1 only"
  else
    _lg_doc_fail "transport tcp: $LG_STATE/Caddyfile has no 'bind 127.0.0.1' line"
  fi
}

_lg_doctor_service() {
  _dv_line=$(lg_service_state)
  case $_dv_line in
    'running '*) _lg_doc_ok "service $(lg_service_label) is running (pid ${_dv_line#running })" ;;
    'unsupported '*) _lg_doc_warn "no service manager on $(uname -s): nothing restarts 'lookingglass serve'" ;;
    'not-installed '*) _lg_doc_fail "service is not installed: run ./lookingglass install" ;;
    'not-loaded '*) _lg_doc_fail "service is installed but not started: run ./lookingglass start" ;;
    *) _lg_doc_fail "service is not running (see ./lookingglass logs)" ;;
  esac
  if [ "$(lg_service_kind)" = systemd ]; then
    _dv_rc=0
    lg_service_linger || _dv_rc=$?
    case $_dv_rc in
      0) _lg_doc_ok "lingering is on: the service starts at boot" ;;
      1) _lg_doc_warn "lingering is off: the service stops at logout (sudo loginctl enable-linger $(id -un))" ;;
      *) _lg_doc_warn "cannot tell whether lingering is on (loginctl show-user $(id -un) -p Linger)" ;;
    esac
  fi
}

# A failed build keeps the last good one online, so it is a warning here; a feature with no build at all shows up
# as a FAIL in the HTTP checks.
_lg_doctor_builds() {
  for _db_name in $(lg_features); do
    _db_f=$LG_STATE/build/$_db_name.state
    [ -f "$_db_f" ] || continue
    if [ "$(_lg_state_get "$_db_f" state)" = fail ]; then
      _db_built=$(_lg_state_get "$_db_f" built_at)
      _lg_doc_warn "the last $_db_name build failed ($(_lg_state_get "$_db_f" reason)) at" \
        "$(_lg_state_get "$_db_f" attempted_at); serving the build from ${_db_built:-never}:" \
        "see $LG_STATE/build/$_db_name.log"
    fi
  done
}

# ---- the backend, asked directly ---------------------------------------------------------------------------------

# _lg_doctor_code PATH [curl args…]: the HTTP status of one request to the backend, 000 when it does not answer.
_lg_doctor_code() {
  _dc_path=$1
  shift
  _dc_code=$(lg_curl_backend "$_dc_path" -s -o /dev/null -w '%{http_code}' "$@" 2>/dev/null) || :
  case $_dc_code in
    [0-9][0-9][0-9]) printf '%s\n' "$_dc_code" ;;
    *) echo 000 ;;
  esac
}

# _lg_doctor_expect WANT GOT TEXT
_lg_doctor_expect() {
  if [ "$2" = "$1" ]; then
    _lg_doc_ok "$3 ($2)"
  elif [ "$2" = 000 ]; then
    _lg_doc_fail "$3: the backend did not answer"
  else
    _lg_doc_fail "$3: got $2, want $1"
  fi
}

_lg_doctor_http() {
  _dh_login=${ALLOWED_LOGINS%%,*}
  _dh_login=$(printf '%s' "$_dh_login" | tr -d ' \t')
  _dh_ok="Tailscale-User-Login: $_dh_login"
  _lg_doctor_expect 200 "$(_lg_doctor_code / -H "$_dh_ok")" "/ answers $_dh_login"
  _lg_doctor_expect 403 "$(_lg_doctor_code /)" "/ refuses a request with no identity header"
  _lg_doctor_expect 403 "$(_lg_doctor_code / -H 'Tailscale-User-Login: lookingglass-doctor@invalid.example')" \
    "/ refuses a login that is not in ALLOWED_LOGINS"
  _lg_doctor_expect 405 "$(_lg_doctor_code / -X POST -H "$_dh_ok")" "/ refuses POST: every route is read-only"
  for _dh_name in $(lg_features); do
    _dh_route=$(lg_feature_get "$_dh_name" ROUTE)
    _lg_doctor_expect 200 "$(_lg_doctor_code "$_dh_route/" -H "$_dh_ok")" "$_dh_route/ responds"
  done

  _dh_body=$(lg_curl_backend /status.json -s -H "$_dh_ok" 2>/dev/null) || _dh_body=''
  if [ -z "$_dh_body" ]; then
    _lg_doc_fail "/status.json: the backend gave no body"
    return 0
  fi
  if ! _dh_node=$(_lg_ts_node); then
    _lg_doc_warn "/status.json responds, but there is no node to parse it with"
    return 0
  fi
  # Stale is the status page's own rule: older than three intervals.
  _dh_word=$(printf '%s' "$_dh_body" | "$_dh_node" -e '
let s = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (d) => { s += d; });
process.stdin.on("end", () => {
  let j;
  try { j = JSON.parse(s); } catch (e) { console.log("bad_json"); return; }
  if (j === null || typeof j !== "object" || Array.isArray(j)) { console.log("bad_json"); return; }
  const at = Date.parse(j.generated_at);
  const every = Number(j.interval) > 0 ? Number(j.interval) : Number(process.argv[1]) || 60;
  if (!Number.isFinite(at) || !Array.isArray(j.checks)) { console.log("bad_shape"); return; }
  const age = Math.round((Date.now() - at) / 1000);
  const state = /^[a-z]{1,12}$/.test(String(j.state)) ? j.state : "unknown";
  console.log((age > 3 * every ? "stale" : "fresh") + " " + age + " " + state);
});' "$STATUS_INTERVAL" 2>/dev/null) || _dh_word=bad_json
  case $_dh_word in
    'fresh '*)
      _dh_rest=${_dh_word#fresh }
      _lg_doc_ok "/status.json is valid JSON, generated ${_dh_rest% *} s ago (overall state: ${_dh_rest#* })"
      ;;
    'stale '*)
      _dh_rest=${_dh_word#stale }
      _lg_doc_fail "/status.json is stale: generated ${_dh_rest% *} s ago, the interval is $STATUS_INTERVAL s"
      ;;
    bad_shape) _lg_doc_fail "/status.json is JSON but has no generated_at or checks" ;;
    *) _lg_doc_fail "/status.json is not valid JSON" ;;
  esac
}

# ---- tailscale serve and Funnel ----------------------------------------------------------------------------------

_lg_doctor_serve() {
  if ! lg_ts_bin >/dev/null; then
    _lg_doc_fail "Funnel state unknown: no tailscale CLI"
    _lg_doc_fail "tailscale serve state unknown: no tailscale CLI"
    return 0
  fi
  if ! _dn_json=$(lg_ts_serve_json); then
    _lg_doc_fail "Funnel state unknown: 'tailscale serve status --json' failed"
    _lg_doc_fail "tailscale serve state unknown: 'tailscale serve status --json' failed"
    return 0
  fi

  # Funnel would put the portal on the public internet, where no identity header exists.
  _dn_rc=0
  _dn_funnel=$(printf '%s' "$_dn_json" | lg_ts_funnel) || _dn_rc=$?
  case $_dn_rc in
    0) _lg_doc_ok "Funnel is off" ;;
    1)
      _dn_ours=''
      _dn_other=''
      for _dn_hp in $_dn_funnel; do
        case $_dn_hp in
          *":$TS_HTTPS_PORT") _dn_ours="$_dn_ours $_dn_hp" ;;
          *) _dn_other="$_dn_other $_dn_hp" ;;
        esac
      done
      if [ -n "$_dn_ours" ]; then
        _lg_doc_fail "FUNNEL IS ON for$_dn_ours: THE PORTAL PORT IS OPEN TO THE PUBLIC INTERNET." \
          "Turn it off now: tailscale funnel --https=$TS_HTTPS_PORT off"
      else
        _lg_doc_ok "Funnel is off for port $TS_HTTPS_PORT"
      fi
      [ -z "$_dn_other" ] || _lg_doc_warn "Funnel is on for$_dn_other (not the lookingglass port)"
      ;;
    *) _lg_doc_fail "Funnel state unknown: cannot parse the serve config" ;;
  esac

  _dn_mode=$(lg_listen_mode)
  _dn_other=tcp
  [ "$_dn_mode" = tcp ] && _dn_other=unix
  _dn_word=$(_lg_ts_word "$_dn_json" "$TS_HTTPS_PORT" "$(lg_ts_target "$_dn_mode")")
  _dn_matched=no
  case $_dn_word in
    match)
      _dn_matched=yes
      _lg_doc_ok "tailscale serve: port $TS_HTTPS_PORT proxies / to $(lg_ts_target "$_dn_mode")"
      ;;
    absent) _lg_doc_fail "tailscale serve has nothing on port $TS_HTTPS_PORT: run ./lookingglass install" ;;
    foreign)
      if [ "$(_lg_ts_word "$_dn_json" "$TS_HTTPS_PORT" "$(lg_ts_target "$_dn_other")")" = match ]; then
        _lg_doc_fail "tailscale serve points at $(lg_ts_target "$_dn_other") but the backend listens on" \
          "$_dn_mode: run ./lookingglass install"
      else
        _lg_doc_fail "tailscale serve port $TS_HTTPS_PORT does not point at lookingglass:" \
          "$(printf '%s' "$_dn_json" | lg_ts_serve_describe "$TS_HTTPS_PORT" | tr '\n' ';')"
      fi
      ;;
    *) _lg_doc_fail "tailscale serve state unknown: cannot parse the serve config" ;;
  esac

  # From the box itself: enough to tell "serve reaches Caddy" from "serve cannot open the backend".
  if [ "$_dn_matched" = yes ] && [ "$_LG_DOC_TS" = yes ] && [ "$_LG_DOC_HOST" != - ]; then
    _dn_code=$(lg_ts_probe "$(lg_ts_url "$_LG_DOC_HOST")")
    case $_dn_code in
      200) _lg_doc_ok "the tailnet URL reaches the backend from this box (200)" ;;
      403)
        if [ "$_LG_DOC_OWNER" = tagged ]; then
          _lg_doc_ok "the tailnet URL reaches the backend from this box (403: a tagged node carries no identity)"
        else
          _lg_doc_ok "the tailnet URL reaches the backend from this box (403: this box's login is not allowed)"
        fi
        ;;
      502) _lg_doc_fail "the tailnet URL answers 502: tailscale serve cannot reach the backend" ;;
      *) _lg_doc_warn "could not check the tailnet URL from this box (HTTP $_dn_code): open it from another device" ;;
    esac
  fi
}

# ---- the command -------------------------------------------------------------------------------------------------

lg_cmd_doctor() {
  _LG_DOC_OK=0
  _LG_DOC_FAIL=0
  _LG_DOC_WARN=0
  _lg_doctor_tools
  _lg_doctor_tailscale
  _lg_doctor_vault
  _lg_doctor_transport
  _lg_doctor_service
  _lg_doctor_builds
  _lg_doctor_http
  _lg_doctor_serve
  if [ "$_LG_DOC_HOST" != - ]; then
    printf 'url   %s\n' "$(lg_ts_url "$_LG_DOC_HOST")"
  else
    printf 'url   unknown (tailscale is not connected)\n'
  fi
  printf 'doctor: %s ok, %s warn, %s FAIL\n' "$_LG_DOC_OK" "$_LG_DOC_WARN" "$_LG_DOC_FAIL"
  [ "$_LG_DOC_FAIL" -eq 0 ]
}
