#!/bin/sh
# usage: bar.sh
# Prints what the portal bar on a notes page links to: three lines per feature, in directory order: the href, the
# title, and 1 for this feature (the current page) or 0. The site title is not here; it is SITE_TITLE.
# build.sh hands the list to the Quartz layout and fingerprint.sh hashes it, so a new feature or a changed TITLE
# rebuilds the notes. Same rules as the bar of the portal's own pages (src/render.rs).
set -eu

here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
LG_ROOT=${LG_ROOT:-$(CDPATH='' cd -- "$here/../.." && pwd)}
self=${here##*/}

# shellcheck source=lib/util.sh
. "$LG_ROOT/lib/util.sh"
# shellcheck source=lib/features.sh
. "$LG_ROOT/lib/features.sh"

lg_features_load
for f in $(lg_features); do
  route=$(lg_feature_get "$f" ROUTE) || continue
  title=$(lg_feature_get "$f" TITLE) || continue
  slash=$(lg_feature_get "$f" SLASH) || continue
  [ "$slash" = both ] || route=$route/
  current=0
  [ "$f" != "$self" ] || current=1
  # One line each: a title with a line break in it would shift every line after it.
  printf '%s\n%s\n%s\n' "$route" "$(printf '%s' "${title:-$f}" | tr '\n\r' '  ')" "$current"
done
