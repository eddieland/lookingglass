#!/bin/sh
# Features: reading the manifests, and building one feature into $LG_STATE/www/<name>/.
# A feature is a directory under features/ with a manifest; the core is never edited to add one.
# LG_FEATURES_DIR overrides the directory, which is how the tests bring their own stub features.

# _lg_features_dir: print the directory that holds the features.
_lg_features_dir() {
  printf '%s\n' "${LG_FEATURES_DIR:-$LG_ROOT/features}"
}

# lg_features: print the feature names, one per line, in directory order.
# A manifest that sets ENABLED=no is a feature this box has not set up (it needs a config key that is empty). It is
# left out here, so it has no link, no card, no route, no build and no row on /status.
lg_features() {
  for _lf in "$(_lg_features_dir)"/*/; do
    [ -f "${_lf}manifest" ] || continue
    # shellcheck source=/dev/null
    [ "$(ENABLED='' && . "${_lf}manifest" >/dev/null 2>&1 && printf '%s' "$ENABLED")" != no ] || continue
    _lf=${_lf%/}
    printf '%s\n' "${_lf##*/}"
  done
}

# _lg_manifest_load NAME: source features/NAME/manifest into the current shell and validate it.
# ONLY call it inside a subshell: it sets the bare manifest keys (NAME, ROUTE, …) and may exit.
_lg_manifest_load() {
  case $1 in
    '' | [!a-z]* | *[!a-z0-9-]*)
      lg_log "'$1' is not a feature name (lower-case letters, digits and '-', starting with a letter)"
      return 1
      ;;
  esac
  _ml=$(_lg_features_dir)/$1/manifest
  if [ ! -f "$_ml" ]; then
    lg_log "no feature '$1': $_ml does not exist"
    return 1
  fi
  # shellcheck disable=SC2034  # the keys are read back by name
  NAME='' ROUTE='' BUILD='' INTERVAL='' TITLE='' SUMMARY=''
  # shellcheck disable=SC2034
  CSP='' SLASH=redirect ROOT_FILES='' FINGERPRINT='' TIMEOUT=900
  # shellcheck source=/dev/null
  . "$_ml" >/dev/null || {
    lg_log "$_ml: could not be read"
    return 1
  }

  _ml_nl='
'
  for _ml_key in NAME ROUTE BUILD INTERVAL TITLE SUMMARY; do
    eval "_ml_val=\$$_ml_key"
    # shellcheck disable=SC2154  # _ml_val is set by the eval above
    if [ -z "$_ml_val" ]; then
      lg_log "$_ml: $_ml_key is required"
      return 1
    fi
  done
  if [ "$NAME" != "$1" ]; then
    lg_log "$_ml: NAME must equal the directory name '$1' (got '$NAME')"
    return 1
  fi
  _ml_seg=${ROUTE#/}
  case $_ml_seg in
    '' | *[!a-z0-9-]*)
      lg_log "$_ml: ROUTE must be / and one segment of a-z 0-9 - (got '$ROUTE')"
      return 1
      ;;
  esac
  if [ "$ROUTE" != "/$_ml_seg" ] || [ "$ROUTE" = /assets ]; then
    lg_log "$_ml: ROUTE must be / and one segment, and /assets belongs to the portal (got '$ROUTE')"
    return 1
  fi
  for _ml_key in INTERVAL TIMEOUT; do
    eval "_ml_val=\$$_ml_key"
    case $_ml_val in
      '' | *[!0-9]* | 0*)
        lg_log "$_ml: $_ml_key must be a positive whole number of seconds (got '$_ml_val')"
        return 1
        ;;
    esac
  done
  case $SLASH in
    redirect | both) ;;
    *)
      lg_log "$_ml: SLASH must be redirect or both (got '$SLASH')"
      return 1
      ;;
  esac
  # The policy goes into a header as it is: the same characters as a path are refused.
  case $CSP in
    *\"* | *\`* | *\{* | *\}* | *\\* | *"$_ml_nl"*)
      lg_log "$_ml: CSP contains a quote, backtick, brace, backslash or newline"
      return 1
      ;;
  esac
  set -f # a "*" here must be refused, not expanded
  for _ml_val in $ROOT_FILES; do
    case $_ml_val in
      .* | *[!A-Za-z0-9._-]*)
        lg_log "$_ml: ROOT_FILES entry '$_ml_val' is not a plain file name"
        return 1
        ;;
    esac
  done
  set +f
  return 0
}

# lg_feature_check NAME: true when the feature's manifest is valid; says why on stderr when it is not.
lg_feature_check() {
  (_lg_manifest_load "$1")
}

# lg_feature_get NAME KEY: print one manifest value. Empty when the key is unset, except that SLASH and TIMEOUT
# print their defaults (redirect, 900). Fails on an invalid manifest.
lg_feature_get() {
  case $2 in
    NAME | ROUTE | BUILD | INTERVAL | TITLE | SUMMARY | CSP | SLASH | ROOT_FILES | FINGERPRINT | TIMEOUT) ;;
    *)
      lg_log "lg_feature_get: '$2' is not a manifest key"
      return 1
      ;;
  esac
  (
    _lg_manifest_load "$1" || exit 1
    eval "printf '%s\n' \"\$$2\""
  )
}

# lg_features_check: every manifest is valid, and no two features claim the same route or root file.
lg_features_check() {
  _fc_seen=' /assets '
  for _fc_name in $(lg_features); do
    lg_feature_check "$_fc_name" || return 1
    _fc_route=$(lg_feature_get "$_fc_name" ROUTE) || return 1
    _fc_claims=$_fc_route
    for _fc_file in $(lg_feature_get "$_fc_name" ROOT_FILES); do
      _fc_claims="$_fc_claims /$_fc_file"
    done
    for _fc_claim in $_fc_claims; do
      case $_fc_seen in
        *" $_fc_claim "*)
          lg_log "feature '$_fc_name' claims $_fc_claim, which another feature or the portal already serves"
          return 1
          ;;
      esac
      _fc_seen="$_fc_seen$_fc_claim "
    done
  done
  return 0
}

# lg_feature_state NAME KEY: print one value from the feature's build state file (empty if there is none).
lg_feature_state() {
  sed -n "s/^$2=//p" "$LG_STATE/build/$1.state" 2>/dev/null | sed -n 1p
}

# _lg_feature_exec DIR COMMAND [ARG…]: from DIR, replace this shell with COMMAND, split into words the way the
# manifest wrote it, followed by ARGs. ONLY for lg_timeout, which runs it in a subshell of its own.
_lg_feature_exec() {
  cd "$1" || exit 126
  _fx=$2
  shift 2
  set -f
  # shellcheck disable=SC2086  # the manifest's command line is split on purpose
  exec $_fx "$@"
}

# _lg_feature_lock NAME MAXAGE: take $LG_STATE/build/NAME.lock, so two builds of one feature never overlap.
# The lock is a directory (mkdir is atomic) holding the builder's pid. It is stale when that process is gone, or
# when it is older than MAXAGE seconds, which no build can be: then it is removed and taken.
_lg_feature_lock() {
  _fl=$LG_STATE/build/$1.lock
  _fl_try=0
  while [ "$_fl_try" -lt 3 ]; do
    _fl_try=$((_fl_try + 1))
    if mkdir "$_fl" 2>/dev/null; then
      lg_self_pid >"$_fl/pid"
      return 0
    fi
    _fl_pid=$(cat "$_fl/pid" 2>/dev/null) || _fl_pid=
    if [ -z "$_fl_pid" ]; then
      # The holder may be between its mkdir and writing its pid.
      sleep 1
      _fl_pid=$(cat "$_fl/pid" 2>/dev/null) || _fl_pid=
    fi
    _fl_made=$(lg_mtime "$_fl" 2>/dev/null) || continue
    if lg_pid_alive "$_fl_pid" && [ "$(($(lg_now) - _fl_made))" -le "$2" ]; then
      return 1
    fi
    # Move it aside in one rename, then make sure it is the lock that was judged stale and not a fresh one
    # that another builder took in between.
    rm -rf "$_fl.stale.$$"
    mv "$_fl" "$_fl.stale.$$" 2>/dev/null || continue
    _fl_now=$(cat "$_fl.stale.$$/pid" 2>/dev/null) || _fl_now=
    if [ "$_fl_now" != "$_fl_pid" ]; then
      mv "$_fl.stale.$$" "$_fl" 2>/dev/null || rm -rf "$_fl.stale.$$"
      return 1
    fi
    rm -rf "$_fl.stale.$$"
    lg_log "$1: removed a stale build lock"
  done
  return 1
}

# _lg_state_write FILE STATE ATTEMPTED_AT BUILT_AT COUNT COUNT_UNIT REASON: replace the state file in one rename.
_lg_state_write() {
  printf 'state=%s\nattempted_at=%s\nbuilt_at=%s\ncount=%s\ncount_unit=%s\nreason=%s\n' \
    "$2" "$3" "$4" "$5" "$6" "$7" >"$1.tmp.$$" && mv -f "$1.tmp.$$" "$1"
}

# lg_feature_build NAME [--force]
# Build one feature and publish it. Returns 0 when it built or when there was nothing to do, 1 when the build
# failed (the last good build stays live), 2 when another build of the same feature is running.
# LG_BUILD_RESULT says which: built, skipped, failed, busy or invalid.
#
# Without --force the build is skipped when the manifest has a FINGERPRINT command, its token equals the one
# recorded by the last good build, and the last attempt was good. So a failed build is retried on every call.
# Needs the config loaded and the tools on PATH (lg_tools_ensure).
lg_feature_build() {
  _fb_name=$1
  _fb_force=${2:-}
  LG_BUILD_RESULT=invalid
  lg_feature_check "$_fb_name" || return 1
  _fb_dir=$(_lg_features_dir)/$_fb_name
  _fb_build=$(lg_feature_get "$_fb_name" BUILD) || return 1
  _fb_fpcmd=$(lg_feature_get "$_fb_name" FINGERPRINT) || return 1
  _fb_timeout=$(lg_feature_get "$_fb_name" TIMEOUT) || return 1
  _fb_www=$LG_STATE/www/$_fb_name
  _fb_base=$LG_STATE/build/$_fb_name
  mkdir -p "$_fb_www" "$LG_STATE/build" || return 1
  chmod 700 "$LG_STATE" 2>/dev/null || : # tightens a directory made before the umask was set

  LG_FEATURE_NAME=$_fb_name
  LG_FEATURE_META=$_fb_base.meta
  export LG_FEATURE_NAME LG_FEATURE_META

  # The token is taken before the build: an input that changes while it runs gives a new token next time.
  _fb_fp=
  if [ -n "$_fb_fpcmd" ]; then
    # No pipe on the command: its own status decides. What a failed or timed-out command printed is not a token.
    _fb_fp=$(lg_timeout 120 _lg_feature_exec "$_fb_dir" "$_fb_fpcmd") || _fb_fp=
    _fb_fp=$(printf '%s' "$_fb_fp" | tr -d ' \t\r\n')
    [ -n "$_fb_fp" ] || lg_log "$_fb_name: the FINGERPRINT command gave no token, so the build runs"
  fi
  if [ "$_fb_force" != --force ] && [ -n "$_fb_fp" ] &&
    [ "$_fb_fp" = "$(cat "$_fb_base.fingerprint" 2>/dev/null)" ] &&
    [ "$(lg_feature_state "$_fb_name" state)" = ok ] && [ -f "$_fb_www/current/index.html" ]; then
    LG_BUILD_RESULT=skipped
    return 0
  fi

  if ! _lg_feature_lock "$_fb_name" "$((_fb_timeout + 300))"; then
    lg_log "$_fb_name: another build of this feature is running"
    LG_BUILD_RESULT=busy
    return 2
  fi
  _LG_BUILD_HELD=$_fb_name

  _fb_t0=$(lg_now)
  _fb_at=$(lg_now_iso)
  # Holding the lock, so any tmp dir here was left by a build that was killed.
  rm -rf "$_fb_www"/tmp.*
  _fb_out=$_fb_www/tmp.$(date -u +%Y%m%dT%H%M%SZ)-$$
  : >"$LG_FEATURE_META"
  _fb_rc=0
  lg_timeout "$_fb_timeout" _lg_feature_exec "$_fb_dir" "$_fb_build" "$_fb_out" >"$_fb_base.log" 2>&1 ||
    _fb_rc=$?

  _fb_reason=
  if [ "$_fb_rc" -eq 124 ]; then
    _fb_reason='timeout'
  elif [ "$_fb_rc" -ne 0 ]; then
    _fb_reason='exit'
  elif [ ! -d "$_fb_out" ] || [ ! -f "$_fb_out/index.html" ]; then
    _fb_reason=no_output
  fi
  _fb_count=
  _fb_unit=
  if [ -z "$_fb_reason" ]; then
    _fb_count=$(sed -n 's/^count=\([0-9][0-9]*\)$/\1/p' "$LG_FEATURE_META" | sed -n '$p')
    _fb_unit=$(sed -n 's/^count_unit=\([a-z]\{1,12\}\)$/\1/p' "$LG_FEATURE_META" | sed -n '$p')
    lg_publish "$_fb_www" "$_fb_out" 2 || _fb_reason=publish
  fi

  if [ -z "$_fb_reason" ]; then
    _lg_state_write "$_fb_base.state" ok "$_fb_at" "$(lg_now_iso)" "$_fb_count" "$_fb_unit" ''
    if [ -n "$_fb_fp" ]; then
      printf '%s\n' "$_fb_fp" >"$_fb_base.fingerprint.tmp.$$" &&
        mv -f "$_fb_base.fingerprint.tmp.$$" "$_fb_base.fingerprint"
    else
      rm -f "$_fb_base.fingerprint"
    fi
    lg_log "$_fb_name: built in $(($(lg_now) - _fb_t0))s${_fb_count:+ ($_fb_count ${_fb_unit:-items})}"
    LG_BUILD_RESULT=built
    _fb_rc=0
  else
    # built_at, count and the fingerprint keep describing the last good build, which is still the live one.
    _lg_state_write "$_fb_base.state" fail "$_fb_at" "$(lg_feature_state "$_fb_name" built_at)" \
      "$(lg_feature_state "$_fb_name" count)" "$(lg_feature_state "$_fb_name" count_unit)" "$_fb_reason"
    rm -rf "$_fb_out"
    lg_log "$_fb_name: build failed ($_fb_reason, status $_fb_rc) after $(($(lg_now) - _fb_t0))s;" \
      "the last good build stays live; log: $_fb_base.log"
    LG_BUILD_RESULT=failed
    _fb_rc=1
  fi
  rm -f "$LG_FEATURE_META"
  rm -rf "$LG_STATE/build/$_fb_name.lock"
  _LG_BUILD_HELD=
  return "$_fb_rc"
}

# _lg_build_abort: a signal arrived during `lookingglass build`. Stop the build's whole process tree and leave
# no lock or half-built directory behind. Only a lock this process took is removed (_LG_BUILD_HELD): before
# that point, and after a `busy` answer, the lock and the tmp dir belong to another build.
_lg_build_abort() {
  trap '' INT TERM HUP
  for _ba in $(lg_descendants "$$"); do
    [ "$_ba" = "$$" ] || kill -s TERM "$_ba" 2>/dev/null || :
  done
  if [ -n "${_LG_BUILD_HELD:-}" ]; then
    rm -rf "${LG_STATE:?}/www/$_LG_BUILD_HELD"/tmp.* "$LG_STATE/build/$_LG_BUILD_HELD.lock" \
      "$LG_STATE/build/$_LG_BUILD_HELD.meta"
  fi
  lg_log "build interrupted"
  exit 130
}

# lg_cmd_build [FEATURE…]: build the portal site and every feature, or only the named features. Always a real
# build (no fingerprint skip). Prints one line per feature and returns 1 if any failed.
lg_cmd_build() {
  lg_tools_ensure
  _cb_fail=0
  if [ $# -eq 0 ]; then
    lg_features_check || return 1
    if command -v lg_site_build >/dev/null 2>&1; then
      if lg_site_build; then
        printf '%-5s %s\n' ok site
      else
        printf '%-5s %s\n' FAIL site
        _cb_fail=1
      fi
    fi
    # shellcheck disable=SC2046  # feature names have no blanks
    set -- $(lg_features)
  fi
  _LG_BUILD_HELD=
  trap _lg_build_abort INT TERM HUP
  for _cb_name in "$@"; do
    _cb_rc=0
    lg_feature_build "$_cb_name" --force || _cb_rc=$?
    case $LG_BUILD_RESULT in
      built)
        _cb_count=$(lg_feature_state "$_cb_name" count)
        _cb_unit=$(lg_feature_state "$_cb_name" count_unit)
        printf '%-5s %s%s\n' ok "$_cb_name" "${_cb_count:+  $_cb_count ${_cb_unit:-items}}"
        ;;
      failed)
        printf '%-5s %s  %s (log: %s)\n' FAIL "$_cb_name" "$(lg_feature_state "$_cb_name" reason)" \
          "$LG_STATE/build/$_cb_name.log"
        ;;
      busy) printf '%-5s %s  another build is running\n' FAIL "$_cb_name" ;;
      *) printf '%-5s %s  invalid or missing manifest\n' FAIL "$_cb_name" ;;
    esac
    [ "$_cb_rc" -eq 0 ] || _cb_fail=1
  done
  trap - INT TERM HUP
  return "$_cb_fail"
}
