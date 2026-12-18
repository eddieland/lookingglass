#!/bin/sh
# usage: build.sh <outdir>
# Builds the vault at VAULT_PATH (minus EXCLUDE) into <outdir> with the pinned Quartz v4.
# Environment, all provided by ./lookingglass: LG_ROOT, LG_CACHE, LG_NODE, VAULT_PATH, EXCLUDE, and optionally
# LG_OFFLINE=1 (never download) and LG_FEATURE_META (a file that receives the page count for the status page).
set -eu

die() {
  printf 'notes: %s\n' "$*" >&2
  exit 1
}

[ $# -eq 1 ] || die "usage: build.sh <outdir>"
here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
LG_ROOT=${LG_ROOT:-$(CDPATH='' cd -- "$here/../.." && pwd)}
cache=${LG_CACHE:-$LG_ROOT/.cache}
vault=${VAULT_PATH:-}
exclude=${EXCLUDE-digests/ .obsidian/ .trash/ templates/}

# Quartz runs from its checkout, so every path it is given must be absolute.
out=$1
case $out in
  /*) ;;
  *) out=$PWD/$out ;;
esac
case $cache in
  /*) ;;
  *) cache=$PWD/$cache ;;
esac

# --- inputs ---------------------------------------------------------------------------------------------------
[ -f "$LG_ROOT/lib/versions.sh" ] || die "no pins at $LG_ROOT/lib/versions.sh"
# shellcheck source=lib/versions.sh
. "$LG_ROOT/lib/versions.sh"
: "${LG_QUARTZ_TAG:?}" "${LG_QUARTZ_SHA:?}"

[ -n "$vault" ] || die "VAULT_PATH is not set"
[ -d "$vault" ] || die "no vault at $vault (VAULT_PATH)"

# Node is the core's job (lg_tools_ensure downloads and verifies the pinned one). Never fetch it here, and never
# fall back to whatever node is on PATH.
[ -n "${LG_NODE:-}" ] || die "LG_NODE is not set: build through './lookingglass build notes', which provides Node"
[ -x "$LG_NODE" ] || die "LG_NODE is not an executable: $LG_NODE"
node_bin=$(CDPATH='' cd -- "$(dirname -- "$LG_NODE")" && pwd)
node_version=$("$LG_NODE" --version) || die "cannot run $LG_NODE"
# npm is a Node script that finds its interpreter on PATH.
PATH=$node_bin:$PATH
export PATH

# Quartz deletes <outdir> before it writes. Never let that reach a directory with something in it.
if [ -e "$out" ]; then
  [ -d "$out" ] && [ -z "$(ls -A "$out")" ] || die "refusing to build into $out: it exists and is not empty"
fi

# --- one build at a time --------------------------------------------------------------------------------------
# The checkout and the stage are shared by every build that uses this cache (the service and a test run, say).
mkdir -p "$cache"
chmod 700 "$cache" 2>/dev/null || : # it holds a copy of the vault; tightens a directory made under an open umask
lock=$cache/notes.lock
have_lock=0
unlock() {
  [ "$have_lock" -eq 0 ] || rm -rf "$lock"
}
trap unlock EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
waited=0
until mkdir "$lock" 2>/dev/null; do
  holder=$(cat "$lock/pid" 2>/dev/null || true)
  if [ -n "$holder" ] && ! kill -0 "$holder" 2>/dev/null; then
    # Its builder is gone (killed on a timeout, or a reboot). Take the lock over.
    rm -rf "$lock"
    continue
  fi
  [ "$waited" -lt 300 ] || die "another notes build holds $lock (remove it if none is running)"
  sleep 1
  waited=$((waited + 1))
done
have_lock=1
echo $$ >"$lock/pid"

# --- Quartz: the pinned checkout plus node_modules ------------------------------------------------------------
# It is complete only when the stamp matches. The stamp is written last, after the clone, the commit check and
# `npm ci` have all succeeded in a temp dir, so an interrupted install never leaves a stamped checkout behind.
# A new Quartz or Node pin changes the stamp and so forces a reinstall.
quartz=$cache/quartz-$LG_QUARTZ_TAG
quartz_repo=https://github.com/jackyzha0/quartz.git

stamp_for() {
  printf 'quartz=%s node=%s lock=%s\n' "$LG_QUARTZ_SHA" "$node_version" "$(cksum <"$1/package-lock.json")"
}

quartz_ready() {
  [ -f "$quartz/.lg-stamp" ] && [ -f "$quartz/package-lock.json" ] && [ -d "$quartz/node_modules" ] &&
    [ "$(cat "$quartz/.lg-stamp")" = "$(stamp_for "$quartz")" ]
}

quartz_install() {
  [ "${LG_OFFLINE:-0}" != 1 ] ||
    die "Quartz $LG_QUARTZ_TAG is not installed in $quartz and LG_OFFLINE=1 forbids the download"
  command -v git >/dev/null 2>&1 || die "git is needed to fetch Quartz"
  [ -f "$node_bin/npm" ] || die "no npm next to $LG_NODE"

  echo "notes: installing Quartz $LG_QUARTZ_TAG into $quartz"
  rm -rf "$quartz.tmp"
  # A tag can be moved; the commit it must point at is pinned too. HEAD is the peeled commit of an annotated tag.
  GIT_TERMINAL_PROMPT=0 git -c advice.detachedHead=false clone -q --depth 1 --branch "$LG_QUARTZ_TAG" \
    "$quartz_repo" "$quartz.tmp" || die "cannot clone $quartz_repo at $LG_QUARTZ_TAG"
  got=$(git -C "$quartz.tmp" rev-parse HEAD)
  if [ "$got" != "$LG_QUARTZ_SHA" ]; then
    rm -rf "$quartz.tmp"
    die "Quartz $LG_QUARTZ_TAG is commit $got, expected $LG_QUARTZ_SHA"
  fi
  # package-lock.json pins every package with an integrity hash, and `npm ci` enforces it. No package needs its
  # install script (the native binaries arrive as ordinary packages), so none is run. The cache stays in ours.
  (
    cd "$quartz.tmp"
    npm_config_cache=$cache/npm npm_config_update_notifier=false \
      "$node_bin/npm" ci --ignore-scripts --no-audit --no-fund --loglevel=error
  ) || die "npm ci failed in $quartz.tmp"
  rm -rf "$quartz"
  mv "$quartz.tmp" "$quartz"
  stamp_for "$quartz" >"$quartz/.lg-stamp"
}

quartz_ready || quartz_install

# --- theme ----------------------------------------------------------------------------------------------------
# Copied on every build: it is cheap, and a theme edit then needs no reinstall.
cp "$here/theme/quartz.config.ts" "$quartz/quartz.config.ts"
cp "$here/theme/quartz.layout.ts" "$quartz/quartz.layout.ts"
cp "$here/theme/custom.scss" "$quartz/quartz/styles/custom.scss"

# --- stage ----------------------------------------------------------------------------------------------------
stage=$cache/notes-stage
set -f # EXCLUDE is a space-separated list; an entry with a * in it must not expand against this directory
# shellcheck disable=SC2086
sh "$here/stage.sh" "$vault" "$stage" $exclude
set +f
notes=$(find "$stage" -type f -name '*.md' | wc -l | tr -d ' ')
[ "$notes" -gt 0 ] || die "no Markdown files to publish in $vault (VAULT_PATH), after EXCLUDE"
# Quartz builds no home page without a root index.md, and /notes/ would then be a 404.
[ -f "$stage/index.md" ] || printf -- '---\ntitle: Notes\n---\n' >"$stage/index.md"

# --- build ----------------------------------------------------------------------------------------------------
# Quartz exits 0 on an empty content dir and writes a site with no index.html, hence the checks on both sides.
# The config reads EXCLUDE again as ignorePatterns, so an excluded path is kept out twice.
# DEP0040 is Node's punycode deprecation, raised by a dependency on every run.
(
  cd "$quartz"
  LG_NOTES_EXCLUDE=$exclude LG_NOTES_BASE_URL=lookingglass.invalid/notes \
    "$LG_NODE" --disable-warning=DEP0040 ./quartz/bootstrap-cli.mjs build -d "$stage" -o "$out"
) || die "Quartz failed"
[ -f "$out/index.html" ] || die "Quartz wrote no index.html"
[ -f "$out/404.html" ] || die "Quartz wrote no 404.html"

# Quartz copies its whole static/ folder. The giscus stylesheets in it are unused here and name github.com.
rm -rf "$out/static/giscus"

# Nothing Quartz or the theme emits may name another host. A build that does is never published.
"$LG_NODE" "$here/check-output.mjs" "$out" || die "the build references another host; not publishing it"

# --- facts for the status page: a count, nothing else -----------------------------------------------------------
pages=$(find "$out" -type f -name '*.html' ! -name 404.html | wc -l | tr -d ' ')
if [ -n "${LG_FEATURE_META:-}" ]; then
  printf 'count=%s\ncount_unit=pages\n' "$pages" >"$LG_FEATURE_META"
fi
echo "notes: built $pages pages from $notes notes"
