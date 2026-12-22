#!/bin/sh
# The applied releases, as the launch shim sees them (design/rust.md, "Update without downtime"): which one to start,
# and going back from one that keeps crashing. src/releases.rs has the layout of releases/ and writes `current`.
# This half is shell because a binary that crashes at once cannot be asked to put itself right.

# How many starts within how many seconds of becoming current count as a crash loop.
LG_CRASH_STARTS=3
LG_CRASH_WINDOW=600

# _lg_release_number WORD: true for a build number.
_lg_release_number() {
  case $1 in
    '' | 0* | *[!0-9]*) return 1 ;;
  esac
}

# lg_release_current: print the build to start in place of the pinned one, or nothing. The pin is the floor: once a
# pull has moved it to the applied build or past it, the pinned release runs.
lg_release_current() {
  _rc_build=$(readlink "$LG_RELEASES/current" 2>/dev/null) || return 0
  _lg_release_number "$_rc_build" || return 0
  [ "$_rc_build" -gt "$LG_RELEASE_BUILD" ] || return 0
  [ -x "$LG_RELEASES/$_rc_build/lookingglass" ] || return 0
  printf '%s\n' "$_rc_build"
}

# _lg_release_back BUILD: mark BUILD rejected and point `current` at the newest release before it that has no mark
# and is newer than the pin, or at none.
_lg_release_back() {
  : >"$LG_RELEASES/$1.rejected"
  _rb_best=
  for _rb_dir in "$LG_RELEASES"/*/; do
    _rb_dir=${_rb_dir%/}
    _rb_n=${_rb_dir##*/}
    _lg_release_number "$_rb_n" || continue
    [ "$_rb_n" -lt "$1" ] && [ "$_rb_n" -gt "${_rb_best:-$LG_RELEASE_BUILD}" ] || continue
    [ ! -e "$_rb_dir.rejected" ] && [ ! -e "$_rb_dir.tried" ] && [ -x "$_rb_dir/lookingglass" ] || continue
    _rb_best=$_rb_n
  done
  if [ -n "$_rb_best" ]; then
    # -n: `current` is a symlink to a directory, and without it the new link would go inside.
    ln -sfn "$_rb_best" "$LG_RELEASES/current"
  else
    rm -f "$LG_RELEASES/current"
  fi
  rm -f "$LG_RELEASES/starts" "$LG_RELEASES/flipped"
  lg_log "build $1 was started $LG_CRASH_STARTS times soon after an update without a clean stop:" \
    "going back to build ${_rb_best:-$LG_RELEASE_BUILD}"
}

# lg_release_earlier: print the newest pinned release still in the cache, whichever build it is, or nothing.
lg_release_earlier() {
  _re_best='' _re_build=0
  for _re_bin in "$LG_CACHE"/release/lookingglass-*-"$(lg_release_target)"/lookingglass; do
    [ -x "$_re_bin" ] || continue
    _re_n=${_re_bin%/lookingglass}
    _re_n=${_re_n##*/lookingglass-}
    _re_n=${_re_n%%-*}
    _lg_release_number "$_re_n" && [ "$_re_n" -gt "$_re_build" ] || continue
    _re_best=$_re_bin _re_build=$_re_n
  done
  printf '%s\n' "$_re_best"
}

# lg_release_guard: called before each start of serve. Counts it while `current` is new, and goes back at the third.
# A clean stop clears the count (src/serve.rs), so restarting by hand is no crash loop.
lg_release_guard() {
  _rg_build=$(lg_release_current)
  [ -n "$_rg_build" ] || return 0
  _rg_flipped='' _rg_at=''
  read -r _rg_flipped _rg_at 2>/dev/null <"$LG_RELEASES/flipped" || return 0
  [ "$_rg_flipped" = "$_rg_build" ] && _lg_release_number "$_rg_at" || return 0
  [ $(($(date +%s) - _rg_at)) -lt "$LG_CRASH_WINDOW" ] || return 0
  echo start >>"$LG_RELEASES/starts" || return 0
  [ "$(wc -l <"$LG_RELEASES/starts")" -lt "$LG_CRASH_STARTS" ] || _lg_release_back "$_rg_build"
}

# lg_release_node BUILD: have the Node that applied BUILD pins, if it is gone from the cache. A failure is only
# logged: the last good pages can be served without it.
lg_release_node() (
  # shellcheck source=/dev/null
  if ! . "$LG_RELEASES/$1/share/lib/versions.sh" || ! lg_tools_node; then
    lg_log "build $1 has no Node, so its builds will fail"
  fi
)
