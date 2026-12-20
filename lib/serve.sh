#!/bin/sh
# `lookingglass serve`: the one supervised process tree. Caddy is a direct background child; the scheduler is this
# shell's main loop, and each due build is one background child. Every feature has its own job slot: a feature
# never overlaps itself, but a slow or hung build of one does not hold up the others (status stays fresh while
# notes builds). A scheduler in a subshell of its own would orphan its sleep when killed, and a ps walk cannot
# find an orphan.
#
# Exit 1 as soon as Caddy dies on its own (launchd or systemd starts us again).
# Exit 0 on TERM, INT or HUP, after stopping the running builds and Caddy. No orphans either way.

# _lg_serve_is_serve PID: true when PID is a running `lookingglass serve` other than this one.
# The command line is checked because a pid file survives a reboot and the number gets reused, most likely by
# this very process, started by the same service in the same order.
_lg_serve_is_serve() {
  [ "$1" != "$$" ] || return 1
  lg_pid_alive "$1" || return 1
  _ss_args=$(ps -p "$1" -o args= 2>/dev/null) || return 1
  case $_ss_args in
    *"lookingglass serve"*) return 0 ;;
  esac
  return 1
}

# _lg_serve_lock: take $LG_STATE/serve.pid or return 1 with the holder's pid in _LG_SV_HOLDER.
# Caddy itself never refuses a second instance (in socket mode the second one steals the path), so this is
# the only thing between a hand-run `serve` and the service.
_lg_serve_lock() {
  _sl=$LG_STATE/serve.pid
  _sl_try=0
  while [ "$_sl_try" -lt 3 ]; do
    _sl_try=$((_sl_try + 1))
    # noclobber makes the create fail when the file exists, in one step.
    if (
      set -C
      printf '%s\n' "$$" >"$_sl"
    ) 2>/dev/null; then
      return 0
    fi
    _LG_SV_HOLDER=$(cat "$_sl" 2>/dev/null) || _LG_SV_HOLDER=
    if [ -z "$_LG_SV_HOLDER" ]; then
      sleep 1 # the holder may be between creating the file and writing to it
      _LG_SV_HOLDER=$(cat "$_sl" 2>/dev/null) || _LG_SV_HOLDER=
    fi
    _lg_serve_is_serve "$_LG_SV_HOLDER" && return 1
    # Stale. Move it aside in one rename and make sure it is the file that was judged, not a fresh one that
    # another starter wrote in between.
    mv -f "$_sl" "$_sl.stale.$$" 2>/dev/null || continue
    if [ "$(cat "$_sl.stale.$$" 2>/dev/null)" != "$_LG_SV_HOLDER" ]; then
      ln "$_sl.stale.$$" "$_sl" 2>/dev/null || :
      rm -f "$_sl.stale.$$"
      _LG_SV_HOLDER=$(cat "$_sl" 2>/dev/null) || _LG_SV_HOLDER=
      return 1
    fi
    rm -f "$_sl.stale.$$"
  done
  return 1
}

# _lg_serve_reap_caddy: stop a Caddy that outlived a supervisor which was killed with SIGKILL. In TCP mode it
# would keep sharing the port and answer with its old config.
_lg_serve_reap_caddy() {
  _rc_pid=$(cat "$LG_STATE/caddy.pid" 2>/dev/null) || _rc_pid=
  rm -f "$LG_STATE/caddy.pid"
  lg_pid_alive "$_rc_pid" || return 0
  _rc_args=$(ps -p "$_rc_pid" -o args= 2>/dev/null) || return 0
  case $_rc_args in
    *caddy*"$LG_STATE/Caddyfile"* | */lookingglass\ http)
      lg_log "stopping a server left over from an earlier run (pid $_rc_pid)"
      lg_stop_tree "$_rc_pid" 5
      ;;
  esac
  return 0
}

# _lg_serve_stop: stop the nap, the running builds and Caddy, in that order. Safe to call twice.
# A stopped build never reaches its own cleanup, so its lock, meta file and half-built directory are removed
# here, but only when the lock names the job: after a `busy` answer the lock belongs to a hand-run build.
_lg_serve_stop() {
  trap '' TERM INT HUP # a second signal must not re-enter the shutdown
  [ -z "$_LG_SV_NAP" ] || kill "$_LG_SV_NAP" 2>/dev/null || :
  _LG_SV_NAP=
  _ss_i=0
  while [ "$_ss_i" -lt "${_LG_SV_COUNT:-0}" ]; do
    _ss_i=$((_ss_i + 1))
    eval "_ss_job=\$_LG_SV_JOB_$_ss_i _ss_name=\$_LG_SV_NAME_$_ss_i"
    # shellcheck disable=SC2154  # set by the eval above
    [ -n "$_ss_job" ] || continue
    eval "_LG_SV_JOB_$_ss_i="
    # shellcheck disable=SC2154
    _ss_holder=$(cat "$LG_STATE/build/$_ss_name.lock/pid" 2>/dev/null) || _ss_holder=
    lg_stop_tree "$_ss_job" 5
    if [ -n "$_ss_name" ] && [ "$_ss_holder" = "$_ss_job" ]; then
      rm -rf "${LG_STATE:?}/www/$_ss_name"/tmp.* "$LG_STATE/build/$_ss_name.lock" "$LG_STATE/build/$_ss_name.meta"
    fi
  done
  if [ -n "$_LG_SV_CADDY" ]; then
    lg_stop_tree "$_LG_SV_CADDY" 10
    rm -f "$LG_STATE/caddy.pid"
  fi
  _LG_SV_CADDY=
}

# _lg_serve_exit: the EXIT trap. Whatever ended the supervisor, its children go with it and the lock is freed.
_lg_serve_exit() {
  _lg_serve_stop
  if [ "$(cat "$LG_STATE/serve.pid" 2>/dev/null)" = "$$" ]; then
    rm -f "$LG_STATE/serve.pid"
  fi
}

# _lg_serve_nap: sleep about a second, but return at once when a trapped signal arrives.
_lg_serve_nap() {
  sleep 1 &
  _LG_SV_NAP=$!
  wait "$_LG_SV_NAP" 2>/dev/null || :
}

# _lg_serve_schedule: read the manifests into _LG_SV_NAME_<i> / _LG_SV_EVERY_<i> / _LG_SV_NEXT_<i>, ordered by
# interval, smallest first (directory order breaks a tie), with an empty job slot _LG_SV_JOB_<i> each. Every
# feature is due at once.
_lg_serve_schedule() {
  _LG_SV_COUNT=0
  _sc_list=$(
    _sc_i=0
    for _sc_name in $(lg_features); do
      _sc_i=$((_sc_i + 1))
      _sc_every=$(lg_feature_get "$_sc_name" INTERVAL) || continue
      printf '%s %s %s\n' "$_sc_every" "$_sc_i" "$_sc_name"
    done | sort -k 1,1n -k 2,2n
  )
  while read -r _sc_every _sc_i _sc_name; do
    [ -n "$_sc_name" ] || continue
    _LG_SV_COUNT=$((_LG_SV_COUNT + 1))
    eval "_LG_SV_NAME_$_LG_SV_COUNT=\$_sc_name _LG_SV_EVERY_$_LG_SV_COUNT=\$_sc_every"
    eval "_LG_SV_NEXT_$_LG_SV_COUNT=0 _LG_SV_JOB_$_LG_SV_COUNT="
  done <<LIST
$_sc_list
LIST
}

# _lg_serve_due NOW INDEX: true when feature INDEX is due at NOW.
_lg_serve_due() {
  eval "_sd_next=\$_LG_SV_NEXT_$2 _sd_every=\$_LG_SV_EVERY_$2"
  # shellcheck disable=SC2154  # set by the eval above
  if [ "$((_sd_next - $1))" -gt "$_sd_every" ]; then
    # The clock went backwards: do not wait out the difference.
    _sd_next=$(($1 + _sd_every))
    eval "_LG_SV_NEXT_$2=\$_sd_next"
  fi
  [ "$1" -ge "$_sd_next" ]
}

# _lg_serve_job NAME: one scheduled build, run as a background child of the supervisor.
_lg_serve_job() {
  trap - EXIT # the supervisor's exit trap is not this child's to run
  lg_feature_build "$1"
}

# lg_cmd_serve: run Caddy and the rebuild scheduler in the foreground until told to stop.
lg_cmd_serve() {
  set +e # every failure below is handled where it happens
  LG_LOG_TS=1
  export LG_LOG_TS
  _LG_SV_CADDY='' _LG_SV_COUNT=0 _LG_SV_NAP='' _LG_SV_STOP='' _LG_SV_HOLDER=''

  mkdir -p "$LG_STATE" || lg_die "cannot create the state directory $LG_STATE"
  chmod 700 "$LG_STATE" 2>/dev/null || : # tightens a directory made before the umask was set
  _lg_serve_lock ||
    lg_die "serve is already running (pid ${_LG_SV_HOLDER:-unknown}, from $LG_STATE/serve.pid)"
  trap _lg_serve_exit EXIT
  trap '_LG_SV_STOP=TERM' TERM
  trap '_LG_SV_STOP=INT' INT
  trap '_LG_SV_STOP=HUP' HUP
  lg_now >"$LG_STATE/serve.started"

  lg_tools_ensure
  if command -v lg_site_build >/dev/null 2>&1; then
    lg_site_build || lg_log "the portal site could not be built; serving what is already there"
  fi
  # HTTP_BACKEND=rust: the binary's own server (design/http.md) takes Caddy's place, and its pid Caddy's file.
  # LG_HTTP_BIN names another binary: the tests' own build.
  _sv_server=Caddy
  _sv_backend=${HTTP_BACKEND:-rust}
  if [ "$_sv_backend" = rust ]; then
    _sv_http=${LG_HTTP_BIN:-${LG_RELEASE_BIN:-}}
    if [ -n "$_sv_http" ] && [ -x "$_sv_http" ]; then
      _sv_server='the HTTP server'
    else
      # While Caddy is still here (until PR 11), a box without the binary keeps serving through it.
      lg_log "HTTP_BACKEND=rust, but no lookingglass binary is installed: serving with Caddy instead"
      _sv_backend=caddy
    fi
  fi
  if [ "$_sv_backend" = caddy ] && ! lg_caddyfile_write; then
    lg_log "no usable Caddyfile, so there is nothing to serve"
    exit 1
  fi
  _lg_serve_reap_caddy
  _sv_mode=$(lg_listen_mode)
  if [ "$_sv_mode" = unix ]; then
    # Caddy does not create the socket's directory. Private, like the socket.
    [ -d "${SOCKET_PATH%/*}" ] || (umask 077 && mkdir -p "${SOCKET_PATH%/*}") ||
      lg_die "cannot create the socket directory ${SOCKET_PATH%/*}"
  fi
  [ -z "$_LG_SV_STOP" ] || exit 0

  if [ "$_sv_server" = Caddy ]; then
    XDG_DATA_HOME="$LG_STATE/caddy" XDG_CONFIG_HOME="$LG_STATE/caddy" \
      "$LG_CADDY" run --config "$LG_STATE/Caddyfile" --adapter caddyfile &
  else
    "$_sv_http" http &
  fi
  _LG_SV_CADDY=$!
  printf '%s\n' "$_LG_SV_CADDY" >"$LG_STATE/caddy.pid"

  # Ready means it answers: a socket file proves nothing. Any HTTP status will do (403 without a login).
  _sv_end=$(($(lg_now) + 30))
  while ! lg_curl_backend / -s -o /dev/null --max-time 2 2>/dev/null; do
    if [ -n "$_LG_SV_STOP" ]; then
      lg_log "got SIG$_LG_SV_STOP while starting, stopping"
      exit 0
    fi
    if ! kill -s 0 "$_LG_SV_CADDY" 2>/dev/null; then
      lg_log "$_sv_server exited while starting"
      _LG_SV_CADDY=
      exit 1
    fi
    if [ "$(lg_now)" -ge "$_sv_end" ]; then
      lg_log "$_sv_server did not answer within 30 s"
      exit 1
    fi
    sleep 0.2 2>/dev/null || sleep 1
  done
  if [ "$_sv_mode" = unix ]; then
    lg_log "serving on unix socket $SOCKET_PATH ($_sv_server pid $_LG_SV_CADDY)"
  else
    lg_log "serving on 127.0.0.1:$PORT ($_sv_server pid $_LG_SV_CADDY)"
  fi

  _lg_serve_schedule
  _sv_rc=0
  while :; do
    if [ -n "$_LG_SV_STOP" ]; then
      lg_log "got SIG$_LG_SV_STOP, stopping"
      break
    fi
    if ! kill -s 0 "$_LG_SV_CADDY" 2>/dev/null; then
      wait "$_LG_SV_CADDY" 2>/dev/null
      lg_log "$_sv_server exited on its own (status $?)"
      _LG_SV_CADDY=
      _sv_rc=1
      break
    fi
    _sv_now=$(lg_now)
    _sv_i=0
    while [ "$_sv_i" -lt "$_LG_SV_COUNT" ]; do
      _sv_i=$((_sv_i + 1))
      eval "_sv_job=\$_LG_SV_JOB_$_sv_i _sv_name=\$_LG_SV_NAME_$_sv_i _sv_every=\$_LG_SV_EVERY_$_sv_i"
      # shellcheck disable=SC2154  # set by the eval above
      if [ -n "$_sv_job" ]; then
        # Still building: this feature waits, the others do not.
        kill -s 0 "$_sv_job" 2>/dev/null && continue
        # lg_feature_build has logged the outcome; a failed build never stops the portal.
        wait "$_sv_job" 2>/dev/null
        eval "_LG_SV_JOB_$_sv_i="
      fi
      _lg_serve_due "$_sv_now" "$_sv_i" || continue
      # shellcheck disable=SC2154
      eval "_LG_SV_NEXT_$_sv_i=$((_sv_now + _sv_every))"
      # shellcheck disable=SC2154
      _lg_serve_job "$_sv_name" &
      eval "_LG_SV_JOB_$_sv_i=$!"
    done
    _lg_serve_nap
  done
  _lg_serve_stop
  lg_log "exit $_sv_rc"
  exit "$_sv_rc"
}
