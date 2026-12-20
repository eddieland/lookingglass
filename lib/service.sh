#!/bin/sh
# The service: a LaunchAgent on macOS, a systemd user unit on Linux. Both run `lookingglass serve` and restart it
# when it exits. Nothing here needs root; the LaunchDaemon variant for a headless Mac is a manual step, described in
# service/README.md.
#
# Test hooks (environment): LG_SERVICE_KIND (launchd|systemd) picks the platform, LG_SERVICE_DIR and LG_LOG_DIR move
# the unit file and the log, LG_LAUNCHCTL / LG_SYSTEMCTL / LG_LOGINCTL / LG_JOURNALCTL name the tools.

# ---- names and paths ---------------------------------------------------------------------------------------------

lg_service_label() { echo dev.eddie.lookingglass; }

# Prints launchd, systemd or none.
lg_service_kind() {
  case ${LG_SERVICE_KIND:-$(uname -s)} in
    launchd | Darwin) echo launchd ;;
    systemd | Linux) echo systemd ;;
    *) echo none ;;
  esac
}

lg_service_dir() {
  if [ -n "${LG_SERVICE_DIR:-}" ]; then
    printf '%s\n' "$LG_SERVICE_DIR"
  elif [ "$(lg_service_kind)" = launchd ]; then
    printf '%s\n' "$HOME/Library/LaunchAgents"
  else
    printf '%s\n' "${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
  fi
}

lg_service_file() {
  if [ "$(lg_service_kind)" = launchd ]; then
    printf '%s/%s.plist\n' "$(lg_service_dir)" "$(lg_service_label)"
  else
    printf '%s/lookingglass.service\n' "$(lg_service_dir)"
  fi
}

lg_log_dir() { printf '%s\n' "${LG_LOG_DIR:-$HOME/Library/Logs/lookingglass}"; }
lg_log_file() { printf '%s/lookingglass.log\n' "$(lg_log_dir)"; }

_lg_service_unsupported() {
  lg_log "no service manager for $(uname -s): run '$LG_ROOT/lookingglass serve' under a supervisor of your own"
}

# ---- rendering ---------------------------------------------------------------------------------------------------

_lg_xml_escape() { printf '%s' "$1" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'; }
_lg_sed_escape() { printf '%s' "$1" | sed -e 's/[\\&|]/\\&/g'; }

# lg_service_render OUTFILE [launchd|systemd|daemon]: writes the unit file for this checkout. Loads nothing, so it
# is safe anywhere. `daemon` is the LaunchDaemon variant, which only service/README.md uses.
lg_service_render() {
  _sr_out=$1
  _sr_kind=${2:-$(lg_service_kind)}
  _sr_repo=$LG_ROOT
  _sr_home=$HOME
  _sr_logs=$(lg_log_dir)
  _sr_user=$(id -un)
  case "$_sr_repo$_sr_home$_sr_logs" in
    *'
'*)
      lg_log "cannot write a service file for a path with a newline in it"
      return 1
      ;;
  esac
  case $_sr_kind in
    launchd | daemon)
      _sr_tpl=$LG_ROOT/service/$(lg_service_label).plist.in
      [ "$_sr_kind" = daemon ] && _sr_tpl=$LG_ROOT/service/$(lg_service_label).daemon.plist.in
      _sr_repo=$(_lg_xml_escape "$_sr_repo")
      _sr_home=$(_lg_xml_escape "$_sr_home")
      _sr_logs=$(_lg_xml_escape "$_sr_logs")
      _sr_user=$(_lg_xml_escape "$_sr_user")
      ;;
    systemd)
      _sr_tpl=$LG_ROOT/service/lookingglass.service.in
      # systemd expands $ and \ and ends the word at " in ExecStart; a checkout there is not worth the quoting rules.
      case $_sr_repo in
        *[\"\\\$]*)
          lg_log "cannot write a systemd unit for a checkout path containing \" \\ or \$: move $LG_ROOT"
          return 1
          ;;
      esac
      _sr_repo=$(printf '%s' "$_sr_repo" | sed -e 's/%/%%/g')
      ;;
    *)
      _lg_service_unsupported
      return 1
      ;;
  esac
  [ -f "$_sr_tpl" ] || {
    lg_log "missing template $_sr_tpl"
    return 1
  }
  sed -e "s|@REPO@|$(_lg_sed_escape "$_sr_repo")|g" \
    -e "s|@HOME@|$(_lg_sed_escape "$_sr_home")|g" \
    -e "s|@LOGDIR@|$(_lg_sed_escape "$_sr_logs")|g" \
    -e "s|@USER@|$(_lg_sed_escape "$_sr_user")|g" \
    "$_sr_tpl" >"$_sr_out"
}

# ---- launchd -----------------------------------------------------------------------------------------------------

_lg_launchctl() { "${LG_LAUNCHCTL:-launchctl}" "$@"; }
_lg_launchd_domain() { printf 'gui/%s\n' "$(id -u)"; }
_lg_launchd_target() { printf '%s/%s\n' "$(_lg_launchd_domain)" "$(lg_service_label)"; }

# `print` is the only reliable test: bootstrap answers rc 5 both for "already loaded" and for "disabled".
_lg_launchd_loaded() { _lg_launchctl print "$(_lg_launchd_target)" >/dev/null 2>&1; }

# The manual LaunchDaemon variant (service/README.md) lives in the system domain. Reading it needs no root.
_lg_launchd_daemon() { _lg_launchctl print "system/$(lg_service_label)" >/dev/null 2>&1; }

# _lg_launchd_wait loaded|unloaded SECONDS
_lg_launchd_wait() {
  _lw_n=0
  while [ "$_lw_n" -lt "$2" ]; do
    if _lg_launchd_loaded; then
      [ "$1" = loaded ] && return 0
    else
      [ "$1" = unloaded ] && return 0
    fi
    sleep 1
    _lw_n=$((_lw_n + 1))
  done
  if _lg_launchd_loaded; then [ "$1" = loaded ]; else [ "$1" = unloaded ]; fi
}

# launchd never rotates the log, and it holds the file open while the job is loaded, so the one safe moment to
# move it aside is just before a bootstrap.
_lg_log_rotate() {
  _lr_f=$(lg_log_file)
  [ -f "$_lr_f" ] || return 0
  _lr_size=$(wc -c <"$_lr_f" | tr -d ' ')
  if [ "${_lr_size:-0}" -gt 5242880 ]; then mv -f "$_lr_f" "$_lr_f.1"; fi
  return 0
}

_lg_launchd_bootstrap() {
  if ! _lg_launchctl print "$(_lg_launchd_domain)" >/dev/null 2>&1; then
    lg_log "no GUI login session for $(id -un), so a LaunchAgent cannot run: log in at the console (or enable"
    lg_log "automatic login), or install the LaunchDaemon variant by hand: see service/README.md"
    return 1
  fi
  mkdir -p "$(lg_log_dir)" || return 1
  _lg_log_rotate
  # A label left disabled by an earlier `launchctl disable` would make bootstrap fail.
  _lg_launchctl enable "$(_lg_launchd_target)" >/dev/null 2>&1 || :
  _lb_out=$(_lg_launchctl bootstrap "$(_lg_launchd_domain)" "$(lg_service_file)" 2>&1) || :
  if _lg_launchd_wait loaded 10; then return 0; fi
  lg_log "launchd did not load $(lg_service_file)${_lb_out:+: $_lb_out}"
  return 1
}

_lg_launchd_bootout() {
  _lg_launchd_loaded || return 0
  _lg_launchctl bootout "$(_lg_launchd_target)" >/dev/null 2>&1 || :
  # ExitTimeOut is 20 s: the supervisor may take that long to stop the server and a running build.
  if _lg_launchd_wait unloaded 25; then return 0; fi
  lg_log "launchd still has $(lg_service_label) loaded after 25 s"
  return 1
}

# ---- systemd -----------------------------------------------------------------------------------------------------

_lg_systemctl() { "${LG_SYSTEMCTL:-systemctl}" --user "$@"; }
_lg_loginctl() { "${LG_LOGINCTL:-loginctl}" "$@"; }

# The user manager is only reachable with a session bus (not from su, cron or some containers).
_lg_systemd_reachable() {
  if ! command -v "${LG_SYSTEMCTL:-systemctl}" >/dev/null 2>&1; then
    lg_log "systemctl not found: run '$LG_ROOT/lookingglass serve' under a supervisor of your own"
    return 1
  fi
  if ! _lg_systemctl show-environment >/dev/null 2>&1; then
    lg_log "cannot reach the systemd user manager (no session bus). Log in as $(id -un) over SSH or at the console,"
    lg_log "or export XDG_RUNTIME_DIR=/run/user/$(id -u), then run this again"
    return 1
  fi
}

# lg_service_linger: 0 = the user manager outlives the login session, 1 = it does not, 2 = cannot tell.
lg_service_linger() {
  _sl_user=$(id -un)
  [ -e "${LG_LINGER_DIR:-/var/lib/systemd/linger}/$_sl_user" ] && return 0
  _sl_out=$(lg_timeout 10 _lg_loginctl show-user "$_sl_user" -p Linger 2>/dev/null) || :
  case $_sl_out in
    *Linger=yes*) return 0 ;;
    *Linger=no*) return 1 ;;
    *) return 2 ;;
  esac
}

# Without lingering the unit stops at the last logout and does not start at boot. Whether a user may switch it on
# for themselves is up to polkit, so try, check again, and otherwise print the one manual step.
_lg_systemd_linger_ensure() {
  _le_rc=0
  lg_service_linger || _le_rc=$?
  [ "$_le_rc" -eq 0 ] && return 0
  lg_timeout 15 _lg_loginctl enable-linger "$(id -un)" >/dev/null 2>&1 || :
  if lg_service_linger; then
    lg_log "lingering enabled for $(id -un): the service starts at boot"
    return 0
  fi
  lg_log "lingering is off, so the service stops when $(id -un) logs out and does not start at boot."
  lg_log "Manual step (needs root):  sudo loginctl enable-linger $(id -un)"
  return 0
}

# ---- install, remove, state --------------------------------------------------------------------------------------

# lg_service_install: writes the unit file and (re)starts the service. Idempotent.
lg_service_install() {
  _si_kind=$(lg_service_kind)
  if [ "$_si_kind" = none ]; then
    _lg_service_unsupported
    return 1
  fi
  _si_file=$(lg_service_file)
  mkdir -p "$(lg_service_dir)" || return 1
  lg_service_render "$_si_file.tmp.$$" || {
    rm -f "$_si_file.tmp.$$"
    return 1
  }
  _si_changed=1
  if cmp -s "$_si_file.tmp.$$" "$_si_file"; then
    _si_changed=0
    rm -f "$_si_file.tmp.$$"
  else
    mv -f "$_si_file.tmp.$$" "$_si_file" || return 1
  fi
  case $_si_kind in
    launchd)
      if _lg_launchd_daemon; then
        # Two copies would fight over the socket. The daemon is root's to restart.
        rm -f "$_si_file"
        lg_log "the LaunchDaemon variant is loaded, so no LaunchAgent was installed. To restart it:"
        lg_log "  sudo launchctl kickstart -k system/$(lg_service_label)"
        return 0
      fi
      if _lg_launchd_loaded; then
        if [ "$_si_changed" -eq 1 ]; then
          # launchd keeps the definition it loaded: a changed plist needs a reload, not a restart.
          _lg_launchd_bootout || return 1
          _lg_launchd_bootstrap || return 1
        else
          _lg_launchctl kickstart -k "$(_lg_launchd_target)" >/dev/null 2>&1 || :
        fi
      else
        _lg_launchd_bootstrap || return 1
      fi
      ;;
    systemd)
      _lg_systemd_reachable || return 1
      _lg_systemctl daemon-reload || return 1
      _lg_systemctl enable lookingglass.service >/dev/null 2>&1 || {
        lg_log "systemctl --user enable lookingglass.service failed"
        return 1
      }
      _lg_systemctl restart lookingglass.service || {
        lg_log "systemctl --user restart lookingglass.service failed"
        return 1
      }
      _lg_systemd_linger_ensure
      ;;
  esac
  return 0
}

# lg_service_remove: stops the service and deletes the unit file. Logs, state and the checkout stay.
lg_service_remove() {
  _sx_file=$(lg_service_file)
  case $(lg_service_kind) in
    launchd)
      _lg_launchd_bootout || return 1
      rm -f "$_sx_file"
      if _lg_launchd_daemon; then
        lg_log "the LaunchDaemon variant is still loaded; removing it needs root:"
        lg_log "  sudo launchctl bootout system/$(lg_service_label)"
        lg_log "  sudo rm /Library/LaunchDaemons/$(lg_service_label).plist"
        return 1
      fi
      ;;
    systemd)
      if [ -f "$_sx_file" ] && _lg_systemd_reachable; then
        _lg_systemctl disable --now lookingglass.service >/dev/null 2>&1 || :
      fi
      rm -f "$_sx_file"
      _lg_systemctl daemon-reload >/dev/null 2>&1 || :
      ;;
    *)
      _lg_service_unsupported
      return 1
      ;;
  esac
}

# lg_service_state: prints "STATE PID". STATE is running, not-running (known to the service manager but down, for
# example between restarts), not-loaded (unit file present, not started), not-installed or unsupported. PID is "-"
# unless running.
lg_service_state() {
  _ss_state=not-installed
  _ss_pid=-
  case $(lg_service_kind) in
    launchd)
      if _ss_out=$(_lg_launchctl print "$(_lg_launchd_target)" 2>/dev/null) ||
        _ss_out=$(_lg_launchctl print "system/$(lg_service_label)" 2>/dev/null); then
        _ss_state=not-running
        _ss_line=$(printf '%s\n' "$_ss_out" | awk '
          $1 == "state" && s == "" { s = $3 }
          $1 == "pid" && p == "" { p = $3 }
          END { print (s == "" ? "-" : s), (p == "" ? "-" : p) }')
        case $_ss_line in
          'running '*[0-9])
            _ss_state=running
            _ss_pid=${_ss_line#running }
            ;;
        esac
      elif [ -f "$(lg_service_file)" ]; then
        _ss_state=not-loaded
      fi
      ;;
    systemd)
      if [ -f "$(lg_service_file)" ]; then
        _ss_state=not-loaded
        _ss_out=$(_lg_systemctl is-active lookingglass.service 2>/dev/null) || :
        case $_ss_out in
          active)
            _ss_state=running
            _ss_pid=$(_lg_systemctl show -p MainPID lookingglass.service 2>/dev/null | sed -n 's/^MainPID=//p')
            case $_ss_pid in '' | 0 | *[!0-9]*) _ss_pid=- ;; esac
            ;;
          activating | deactivating | failed) _ss_state=not-running ;;
        esac
      fi
      ;;
    *) _ss_state=unsupported ;;
  esac
  printf '%s %s\n' "$_ss_state" "$_ss_pid"
}

# lg_service_restart_if_up: restarts the service when the service manager has it; quiet no-op when it is not
# loaded. Under the LaunchDaemon variant only root can restart it: the manual step is printed and the result is 1.
# Used when the transport changes under a running service.
lg_service_restart_if_up() {
  case $(lg_service_kind) in
    launchd)
      if _lg_launchd_loaded; then
        _lg_launchctl kickstart -k "$(_lg_launchd_target)" >/dev/null 2>&1
      elif _lg_launchd_daemon; then
        lg_log "the LaunchDaemon variant is loaded and only root can restart it:"
        lg_log "  sudo launchctl kickstart -k system/$(lg_service_label)"
        return 1
      else
        return 0
      fi
      ;;
    systemd)
      [ -f "$(lg_service_file)" ] || return 0
      _lg_systemctl is-active lookingglass.service >/dev/null 2>&1 || return 0
      _lg_systemctl restart lookingglass.service
      ;;
    *) return 0 ;;
  esac
}

# ---- commands ----------------------------------------------------------------------------------------------------

_lg_service_need_file() {
  if [ "$(lg_service_kind)" = none ]; then
    _lg_service_unsupported
    return 1
  fi
  if [ "$(lg_service_kind)" = launchd ] && _lg_launchd_daemon; then
    lg_log "the service runs as a LaunchDaemon, which only root controls: see service/README.md"
    return 1
  fi
  [ -f "$(lg_service_file)" ] || {
    lg_log "the service is not installed (no $(lg_service_file)): run ./lookingglass install"
    return 1
  }
}

_lg_service_report() {
  _sp_line=$(lg_service_state)
  case $_sp_line in
    'running '*) echo "lookingglass: running (pid ${_sp_line#running })" ;;
    *) echo "lookingglass: ${_sp_line% *}" ;;
  esac
}

lg_cmd_start() {
  _lg_service_need_file || return 1
  case $(lg_service_kind) in
    launchd)
      if _lg_launchd_loaded; then
        # Loaded already: this is a no-op when it runs and skips the restart throttle when it does not.
        _lg_launchctl kickstart "$(_lg_launchd_target)" >/dev/null 2>&1 || :
      else
        _lg_launchd_bootstrap || return 1
      fi
      ;;
    systemd)
      _lg_systemd_reachable || return 1
      _lg_systemctl start lookingglass.service || return 1
      ;;
  esac
  _lg_service_report
}

lg_cmd_stop() {
  case $(lg_service_kind) in
    launchd)
      _lg_service_need_file || return 1
      # KeepAlive would bring it straight back after a kill, so stop means unload.
      _lg_launchd_bootout || return 1
      echo "lookingglass: stopped (launchd loads it again at the next login; 'uninstall' removes it)"
      ;;
    systemd)
      _lg_service_need_file || return 1
      _lg_systemd_reachable || return 1
      _lg_systemctl stop lookingglass.service || return 1
      echo "lookingglass: stopped (it starts again at the next boot or login; 'uninstall' removes it)"
      ;;
    *)
      _lg_service_unsupported
      return 1
      ;;
  esac
}

lg_cmd_restart() {
  _lg_service_need_file || return 1
  # serve refuses to start on an invalid manifest, so a restart would take a healthy portal down.
  lg_features_check || {
    lg_log "a feature manifest is invalid, so the running service was left alone"
    return 1
  }
  case $(lg_service_kind) in
    launchd)
      if _lg_launchd_loaded; then
        _lg_launchctl kickstart -k "$(_lg_launchd_target)" >/dev/null 2>&1 || {
          lg_log "launchctl kickstart failed"
          return 1
        }
      else
        _lg_launchd_bootstrap || return 1
      fi
      ;;
    systemd)
      _lg_systemd_reachable || return 1
      _lg_systemctl restart lookingglass.service || return 1
      ;;
  esac
  _lg_service_report
}

# _lg_state_get FILE KEY: one value from a build state file. The file is read, never sourced.
_lg_state_get() { sed -n "s/^$2=//p" "$1" 2>/dev/null | sed -n 1p; }

# Service state, pid, transport and the last build of each feature. Exit 0 only when the service runs.
lg_cmd_status() {
  _cs_line=$(lg_service_state)
  _cs_state=${_cs_line% *}
  _cs_pid=${_cs_line#* }
  if [ "$_cs_state" = running ]; then
    printf '%-10s running (pid %s)\n' service "$_cs_pid"
  else
    printf '%-10s %s\n' service "$_cs_state"
  fi
  if [ "$(lg_listen_mode)" = unix ]; then
    printf '%-10s unix socket %s\n' transport "$SOCKET_PATH"
  else
    printf '%-10s tcp 127.0.0.1:%s\n' transport "$PORT"
  fi
  for _cs_name in $(lg_features); do
    _cs_f=$LG_STATE/build/$_cs_name.state
    if [ ! -f "$_cs_f" ]; then
      printf '%-10s not built yet\n' "$_cs_name"
      continue
    fi
    _cs_built=$(_lg_state_get "$_cs_f" built_at)
    _cs_count=$(_lg_state_get "$_cs_f" count)
    _cs_text="$(_lg_state_get "$_cs_f" state)"
    case $_cs_text in
      ok) ;;
      fail) _cs_text="FAIL ($(_lg_state_get "$_cs_f" reason)) at $(_lg_state_get "$_cs_f" attempted_at)," ;;
      *) _cs_text=unknown ;;
    esac
    printf '%-10s %s last good build %s%s\n' "$_cs_name" "$_cs_text" "${_cs_built:-never}" \
      "${_cs_count:+, $_cs_count $(_lg_state_get "$_cs_f" count_unit)}"
  done
  [ "$_cs_state" = running ]
}

# logs [-f]: the last 100 lines, and with -f whatever comes next.
lg_cmd_logs() {
  _cl_follow=''
  case ${1:-} in
    '') ;;
    -f | --follow) _cl_follow=-f ;;
    *)
      lg_log "usage: lookingglass logs [-f]"
      return 64
      ;;
  esac
  case $(lg_service_kind) in
    launchd)
      _cl_file=$(lg_log_file)
      [ -f "$_cl_file" ] || {
        lg_log "no log yet at $_cl_file (the service has never started)"
        return 1
      }
      # shellcheck disable=SC2086  # empty when not following
      tail -n 100 $_cl_follow "$_cl_file"
      ;;
    systemd)
      # shellcheck disable=SC2086
      "${LG_JOURNALCTL:-journalctl}" --user -u lookingglass.service -n 100 --no-pager $_cl_follow
      ;;
    *)
      _lg_service_unsupported
      return 1
      ;;
  esac
}
