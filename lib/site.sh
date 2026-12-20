#!/bin/sh
# The portal's own pages, and every feature page with the portal bar, are rendered by the lookingglass binary from
# minijinja templates (design/live.md, "The pages"; src/render.rs): the shell builds no markup. Needs a loaded config
# and LG_RELEASE_BIN, which lg_tools_ensure sets and the Rust builder passes to the builds it runs. LG_SITE_BIN
# names another binary to render with, as LG_HTTP_BIN does for the server: the tests' way to run a build of the
# checkout (`make rust-http`, `make rust-build-parity`).

# _lg_site_bin: sets _LG_SITE_BIN to the binary to render with; says why on stderr when there is none.
_lg_site_bin() {
  _LG_SITE_BIN=${LG_SITE_BIN:-${LG_RELEASE_BIN:-}}
  [ -n "$_LG_SITE_BIN" ] && [ -x "$_LG_SITE_BIN" ] && return 0
  printf 'lookingglass: rendering pages needs lookingglass build %s, which is not installed: %s\n' \
    "${LG_RELEASE_BUILD:-?}" 'run ./lookingglass install' >&2
  return 1
}

# lg_site_render <template> <outfile> [current_route]: one page, its bar link at current_route marked as current.
lg_site_render() {
  _lg_site_bin || return 1
  "$_LG_SITE_BIN" render "$1" "$2" --route "${3:-}"
}

# lg_site_build: (re)generates $LG_STATE/site from site/, each file renamed into place.
lg_site_build() {
  _lg_site_bin || return 1
  "$_LG_SITE_BIN" site
}
