#!/bin/sh
# install and uninstall. Both are idempotent and neither uses sudo: whatever needs root is printed as a manual
# step, and the install carries on to `doctor` so the gap is visible.

_lg_install_step() { printf '\n== %s\n' "$*"; }

# Checked before anything is fetched, so a bare box gets one complete list instead of one error per run.
_lg_install_prereqs() {
  _ip_missing=''
  for _ip_tool in curl tar git; do
    command -v "$_ip_tool" >/dev/null 2>&1 || _ip_missing="$_ip_missing $_ip_tool"
  done
  if ! command -v shasum >/dev/null 2>&1 &&
    ! { command -v sha256sum >/dev/null 2>&1 && command -v sha512sum >/dev/null 2>&1; }; then
    _ip_missing="$_ip_missing shasum"
  fi
  if [ -n "$_ip_missing" ]; then
    lg_log "missing prerequisites:$_ip_missing"
    case $(uname -s) in
      Darwin) lg_log "on macOS they come with the Command Line Tools: xcode-select --install" ;;
      *) lg_log "install them with the system package manager (for example: apt install curl tar git coreutils)" ;;
    esac
    return 1
  fi
  if [ "$(lg_service_kind)" = none ]; then
    lg_log "$(uname -s) is not supported: the service needs launchd (macOS) or systemd (Linux)"
    return 1
  fi
}

# _lg_install_conf: 0 = a config exists; 1 = it was just created and needs ALLOWED_LOGINS before anything can run.
_lg_install_conf() {
  LG_CONF=${LG_CONF:-$LG_ROOT/lookingglass.conf}
  [ -f "$LG_CONF" ] && return 0
  [ -f "$LG_ROOT/lookingglass.conf.example" ] || lg_die "no $LG_CONF and no lookingglass.conf.example to start from"
  # 0600 from the first byte: a later auth backend may keep a secret in this file.
  (umask 077 && cp "$LG_ROOT/lookingglass.conf.example" "$LG_CONF") || lg_die "cannot create $LG_CONF"
  lg_log "created $LG_CONF from the example."
  lg_log "Set ALLOWED_LOGINS in it to your Tailscale login, exactly as the admin console shows it"
  lg_log "(there is no default for who gets in), then run ./install.sh again."
  return 1
}

# _lg_install_wait SECONDS: until the backend answers HTTP at all. Without a header the right answer is a 403.
_lg_install_wait() {
  _iw_n=0
  while :; do
    lg_curl_backend / -s -o /dev/null 2>/dev/null && return 0
    [ "$_iw_n" -ge "$1" ] && return 1
    sleep 1
    _iw_n=$((_iw_n + 1))
  done
}

# Called by the dispatcher WITHOUT a loaded config: a fresh clone has none yet.
lg_cmd_install() {
  _in_rc=0

  _lg_install_step "prerequisites"
  _lg_install_prereqs || return 1
  echo "curl, tar, git and a checksum tool are present"

  _lg_install_step "config"
  _lg_install_conf || return 1
  lg_load_config
  echo "using $LG_CONF"
  [ -d "$VAULT_PATH" ] || lg_log "warning: VAULT_PATH $VAULT_PATH does not exist yet: the notes build will fail"

  _lg_install_step "tools (pinned, checksums verified)"
  lg_tools_ensure
  echo "lookingglass build $LG_RELEASE_BUILD at ${LG_RELEASE_BIN:-?}"
  echo "node $LG_NODE_VERSION at $LG_NODE"

  _lg_install_step "first build"
  # In a subshell: a failing feature must not end the install. The portal serves what did build, and the status
  # page and doctor show the rest.
  if ! (lg_cmd_build); then
    lg_log "warning: a build failed; carrying on (logs are in $LG_STATE/build/)"
    _in_rc=1
  fi

  _lg_install_step "service"
  if lg_service_install; then
    echo "installed $(lg_service_file)"
    if _lg_install_wait "${LG_INSTALL_WAIT:-60}"; then
      echo "the backend answers"
    else
      lg_log "warning: the backend did not answer within ${LG_INSTALL_WAIT:-60} s (see ./lookingglass logs)"
      _in_rc=1
    fi
  else
    lg_log "warning: the service was not installed"
    _in_rc=1
  fi

  _lg_install_step "tailscale serve"
  if lg_ts_serve_setup; then
    if [ "${LG_TS_TRANSPORT_CHANGED:-0}" = 1 ]; then
      # The restart removes the old listener first; give that a moment before asking the new one.
      sleep 2
      _lg_install_wait "${LG_INSTALL_WAIT:-60}" ||
        lg_log "warning: the backend did not come back on the new transport (see ./lookingglass logs)"
    fi
  else
    _in_rc=1
  fi

  _lg_install_step "doctor"
  lg_cmd_doctor || _in_rc=1
  if [ "$_in_rc" -eq 0 ]; then
    echo "lookingglass is installed."
  else
    echo "lookingglass is NOT fully installed: see the warnings and FAIL lines above."
  fi
  return "$_in_rc"
}

# Removes the service and our tailscale serve handler. The checkout, the config, the state and the logs stay.
# Called by the dispatcher WITHOUT a loaded config: a broken or missing one must not keep the service installed.
# The handler is only looked for with the real TS_HTTPS_PORT and SOCKET_PATH, never with guessed defaults.
lg_cmd_uninstall() {
  _un_rc=0
  LG_CONF=${LG_CONF:-$LG_ROOT/lookingglass.conf}
  if (lg_load_config) >/dev/null 2>&1; then
    lg_load_config
    lg_ts_serve_remove || _un_rc=1
  else
    lg_log "the config at $LG_CONF cannot be read, so the tailscale serve handler was not checked:"
    lg_log "fix the config and run uninstall again, or remove it with 'tailscale serve --https=<port> --set-path=/ off'"
    _un_rc=1
  fi
  if lg_service_remove; then
    echo "service: removed $(lg_service_file)"
  else
    _un_rc=1
  fi
  echo "kept: $LG_ROOT, $LG_CONF, $LG_STATE and the logs. Delete them yourself if you want them gone."
  return "$_un_rc"
}
