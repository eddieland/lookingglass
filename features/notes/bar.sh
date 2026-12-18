#!/bin/sh
# usage: bar.sh
# Prints what the portal bar on a notes page links to: three lines per feature, in directory order: the href, the
# title, and 1 for this feature (the current page) or 0. The site title is not here; it is SITE_TITLE.
# build.sh hands the list to the Quartz layout and fingerprint.sh hashes it, so a new feature or a changed TITLE
# rebuilds the notes. Same rules as _lg_site_bar in lib/site.sh, which writes the bar of the portal's own pages.
set -eu

here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
LG_ROOT=${LG_ROOT:-$(CDPATH='' cd -- "$here/../.." && pwd)}
self=${here##*/}

# shellcheck source=lib/util.sh
. "$LG_ROOT/lib/util.sh"
# shellcheck source=lib/features.sh
. "$LG_ROOT/lib/features.sh"

for f in $(lg_features); do
  # Another feature's broken manifest must not stop the notes from building: it is left out of the bar.
  route=$(lg_feature_get "$f" ROUTE 2>/dev/null) || continue
  title=$(lg_feature_get "$f" TITLE 2>/dev/null) || continue
  slash=$(lg_feature_get "$f" SLASH 2>/dev/null) || continue
  [ "$slash" = both ] || route=$route/
  current=0
  [ "$f" != "$self" ] || current=1
  # One line each: a title with a line break in it would shift every line after it.
  printf '%s\n%s\n%s\n' "$route" "$(printf '%s' "${title:-$f}" | tr '\n\r' '  ')" "$current"
done
