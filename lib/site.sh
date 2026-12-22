#!/bin/sh
# A feature's pages carry the portal bar, so the lookingglass binary renders them from minijinja templates
# (design/live.md, "The pages"; src/render.rs): the shell builds no markup. Every build gets LG_RELEASE_BIN.

# lg_site_render <template> <outfile> [current_route]: one page, its bar link at current_route marked as current.
lg_site_render() {
  "${LG_RELEASE_BIN:?}" render "$1" "$2" --route "${3:-}"
}
