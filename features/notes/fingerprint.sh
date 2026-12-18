#!/bin/sh
# usage: fingerprint.sh
# Prints one token for everything the notes build reads: the vault's file names, sizes and mtimes (never its
# content) with the EXCLUDE paths left out, EXCLUDE itself, what the bar on every page shows (SITE_TITLE and each
# feature's link), the pins, and the files of this feature. The core skips the build while the token equals the
# last good build's.
set -eu

here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
LG_ROOT=${LG_ROOT:-$(CDPATH='' cd -- "$here/../.." && pwd)}
vault=${VAULT_PATH:-}
exclude=${EXCLUDE-digests/ .obsidian/ .trash/ templates/}

# shellcheck source=lib/util.sh
. "$LG_ROOT/lib/util.sh"
# shellcheck source=lib/versions.sh
. "$LG_ROOT/lib/versions.sh"

# No vault: print a token no good build can have recorded, so the build runs and fails with the real message.
if [ -z "$vault" ] || [ ! -d "$vault" ]; then
  echo no-vault
  exit 0
fi

set -f # an EXCLUDE entry with a * in it must reach find as written
# shellcheck disable=SC2086
tree=$(lg_fingerprint "$vault" $exclude)
set +f

# On its own line, so a failing bar.sh fails this script. Inside the group below its status would be lost, and the
# token would be computed from a bar with no links.
bar=$(sh "$here/bar.sh")

rest=$(
  {
    printf 'exclude=%s\n' "$exclude"
    printf 'site_title=%s\n' "${SITE_TITLE:-lookingglass}"
    printf '%s\n' "$bar"
    printf 'node=%s quartz=%s %s\n' "$LG_NODE_VERSION" "$LG_QUARTZ_TAG" "$LG_QUARTZ_SHA"
    for f in build.sh stage.sh bar.sh check-output.mjs theme/quartz.config.ts theme/quartz.layout.ts \
      theme/custom.scss; do
      printf '%s %s\n' "$f" "$(cksum <"$here/$f")"
    done
    # The icon build.sh copies over Quartz's own.
    [ ! -f "$LG_ROOT/site/assets/icon.png" ] || printf 'icon %s\n' "$(cksum <"$LG_ROOT/site/assets/icon.png")"
  } | cksum | awk '{ print $1 "-" $2 }'
)
printf '%s.%s\n' "$tree" "$rest"
