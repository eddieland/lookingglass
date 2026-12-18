#!/bin/sh
# Tests for features/notes: a real Quartz build of tests/fixture-vault, what must never reach the output, and the
# fingerprint the scheduler uses to skip builds. The first run fetches Quartz and its packages (once per cache).
set -u

ROOT=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
LG_ROOT=$ROOT
export LG_ROOT
# shellcheck source=tests/lib.sh
. "$ROOT/tests/lib.sh"
# shellcheck source=lib/util.sh
. "$ROOT/lib/util.sh"
# shellcheck source=lib/config.sh
. "$ROOT/lib/config.sh"
# shellcheck source=lib/versions.sh
. "$ROOT/lib/versions.sh"

t_tmpdir
t_conf NOTES_INTERVAL=900
lg_load_config
LG_CACHE=${LG_CACHE:-$ROOT/.cache}
export LG_CACHE

feature=$ROOT/features/notes
fixture=$ROOT/tests/fixture-vault
marker=FIXTURE-EXCLUDED-MARKER
log=$T_TMP/build.log

# build VAULT OUTDIR: one build as the core runs it, from the feature dir, output kept in $log.
build() {
  : >"$T_TMP/meta"
  (
    cd "$feature" &&
      VAULT_PATH=$1 LG_FEATURE_NAME=notes LG_FEATURE_META=$T_TMP/meta ./build.sh "$2"
  ) >"$log" 2>&1
}
fingerprint() {
  (cd "$feature" && ./fingerprint.sh)
}
# Every host named with a scheme anywhere in a tree, except the SVG and MathML namespace strings.
hosts() {
  grep -rEoh '(https?|wss?|ftp)://[A-Za-z0-9.-]+' "$1" | grep -v '^http://www\.w3\.org$' | sort -u
}
# absent ERE TREE: no file under TREE matches.
absent() {
  ! grep -rEq -- "$1" "$2"
}
same() {
  [ "$1" = "$2" ]
}
differ() {
  [ -n "$1" ] && [ "$1" != "$2" ]
}
empty() {
  [ -z "$("$@" 2>&1)" ]
}

# --- manifest ---------------------------------------------------------------------------------------------------
manifest() {
  (
    # shellcheck source=/dev/null
    . "$feature/manifest"
    eval "printf '%s\n' \"\$$1\""
  )
}
check "manifest NAME is notes" same "$(manifest NAME)" notes
check "manifest TITLE is Notes" same "$(manifest TITLE)" Notes
check "manifest SUMMARY" same "$(manifest SUMMARY)" "The vault, built by Quartz"
check "manifest INTERVAL follows NOTES_INTERVAL" same "$(manifest INTERVAL)" "$NOTES_INTERVAL"
csp=$(manifest CSP)
case $csp in
  "default-src 'none'; "*"; base-uri 'none'; form-action 'none'") ok "manifest CSP starts from default-src 'none'" ;;
  *) fail "manifest CSP starts from default-src 'none'" ;;
esac
# The CSP goes into a quoted Caddyfile token and must name no host.
case $csp in
  *\"* | *\`* | *\{* | *\}* | *\\* | *http* | *\** | *//*) fail "manifest CSP is Caddyfile-safe and names no host" ;;
  *) ok "manifest CSP is Caddyfile-safe and names no host" ;;
esac
check "build.sh is executable" test -x "$feature/build.sh"
check "fingerprint.sh is executable" test -x "$feature/fingerprint.sh"

# --- palette ------------------------------------------------------------------------------------------------------
# The theme repeats the portal's colours (Quartz cannot read lg.css). Light is the first value of a token in
# lg.css and of a key in quartz.config.ts, dark the second; custom.scss holds the dark set once more.
nth_value() {
  awk -v k="$1" -v n="$2" '$1 == k && ++c == n { v = $2; gsub(/[",;]/, "", v); print toupper(v) }' "$3"
}
if [ -f "$ROOT/site/assets/lg.css" ]; then
  drift=
  for pair in light=surface lightgray=rule gray=mute darkgray=ink dark=ink secondary=accent tertiary=ink \
    textHighlight=warn-tint; do
    key=${pair%%=*}
    token=--lg-${pair#*=}:
    for n in 1 2; do
      want=$(nth_value "$token" "$n" "$ROOT/site/assets/lg.css")
      [ -n "$want" ] && [ "$(nth_value "$key:" "$n" "$feature/theme/quartz.config.ts")" = "$want" ] ||
        drift="$drift $key/$n"
    done
    [ "$(nth_value "--$key:" 1 "$feature/theme/custom.scss")" = "$want" ] || drift="$drift $key/scss"
  done
  check "the theme's colours equal the portal's tokens in site/assets/lg.css${drift:+ (differs:$drift)}" \
    same "$drift" ""
else
  t_skip "the theme's colours equal the portal's tokens (no site/assets/lg.css)"
fi

# --- failures that need no Node -----------------------------------------------------------------------------------
no_node() {
  (cd "$feature" && unset LG_NODE && ./build.sh "$T_TMP/out-nonode") >"$log" 2>&1
}
check_fails "build fails when LG_NODE is unset" no_node
check "  and says so" grep -q "LG_NODE is not set" "$log"
bad_node() {
  (cd "$feature" && LG_NODE=$T_TMP/no-such-node ./build.sh "$T_TMP/out-nonode") >"$log" 2>&1
}
check_fails "build fails when LG_NODE is not an executable" bad_node
check "  and neither wrote an output dir" test ! -e "$T_TMP/out-nonode"

# --- stage.sh -----------------------------------------------------------------------------------------------------
# A copy of the fixture with the ways an excluded note could slip through: a directory link and a file link into
# digests/, a link out of the vault, and a nested .git. Templates/ is spelled the way Obsidian does, against the
# default entry templates/: an exclude ignores case. (On a case-insensitive volume the two are one folder.)
vault=$T_TMP/vault
mkdir "$vault"
cp -R "$fixture/." "$vault/"
mkdir -p "$vault/.obsidian" "$vault/Templates" "$vault/projects/.git" "$T_TMP/outside" "$vault/dir with space"
echo "$marker in .obsidian" >"$vault/.obsidian/workspace.json"
echo "$marker in templates" >"$vault/Templates/daily.md"
echo "$marker in a folder with a space" >"$vault/dir with space/a note.md"
echo "$marker in .git" >"$vault/projects/.git/HEAD"
echo "$marker outside the vault" >"$T_TMP/outside/secret.md"
ln -s digests "$vault/sneaky"
ln -s ../digests/2026-01-01.md "$vault/projects/sneaky-file.md"
ln -s "$T_TMP/outside" "$vault/outside-link"
ln -s "$T_TMP/outside/secret.md" "$vault/outside-file.md"
touch -t 202601020304.05 "$vault/reading-list.md"

set -f
# shellcheck disable=SC2086
check "stage.sh stages the vault" sh "$feature/stage.sh" "$vault" "$T_TMP/stage" $EXCLUDE 'dir?with?space/'
set +f
staged=$(cd "$T_TMP/stage" && find . -type f | LC_ALL=C sort | tr '\n' ' ')
check "stage: exactly the three notes, each in its place" \
  same "$staged" "./index.md ./projects/garden.md ./reading-list.md "
check "stage: a note is copied whole" cmp -s "$vault/projects/garden.md" "$T_TMP/stage/projects/garden.md"
check "stage: no excluded content (Templates/ for templates/, a space written as ?)" absent "$marker" "$T_TMP/stage"
check "stage: regular files and directories only" empty find "$T_TMP/stage" ! -type f ! -type d
check "stage: no digests, no links, no .git" empty find "$T_TMP/stage" \
  \( -name 'digests' -o -name 'sneaky*' -o -name 'outside*' -o -name .git -o -name .obsidian -o -iname templates \)
check "stage: mtimes are kept" \
  same "$(lg_mtime "$T_TMP/stage/reading-list.md")" "$(lg_mtime "$vault/reading-list.md")"
echo stale >"$T_TMP/stage/left-over.md"
sh "$feature/stage.sh" "$vault" "$T_TMP/stage" >/dev/null 2>&1
check "stage: a second run starts from an empty stage" test ! -e "$T_TMP/stage/left-over.md"
check "stage: with no excludes digests/ is staged (the exclude is what removes it)" \
  test -f "$T_TMP/stage/digests/2026-01-01.md"
check_fails "stage: an exclude that leaves the vault is refused" sh "$feature/stage.sh" "$vault" "$T_TMP/stage" ../x
check_fails "stage: a stage dir inside the vault is refused" sh "$feature/stage.sh" "$vault" "$vault/.stage"
check_fails "stage: a missing vault fails" sh "$feature/stage.sh" "$T_TMP/no-such-vault" "$T_TMP/stage"
rm -rf "$vault/dir with space" # the builds below use the default EXCLUDE, which does not name it
# cp -p copies the macOS Locked flag into the stage, where the next run's rm would trip over it.
if command -v chflags >/dev/null 2>&1; then
  mkdir -p "$T_TMP/locked-vault"
  echo locked >"$T_TMP/locked-vault/locked.md"
  chflags uchg "$T_TMP/locked-vault/locked.md"
  sh "$feature/stage.sh" "$T_TMP/locked-vault" "$T_TMP/locked-stage" >/dev/null 2>&1
  check "stage: a second run copes with a locked (uchg) file" \
    sh "$feature/stage.sh" "$T_TMP/locked-vault" "$T_TMP/locked-stage"
  chflags -R nouchg "$T_TMP/locked-vault" "$T_TMP/locked-stage" # or the temp dir cannot be removed
else
  t_skip "stage: a second run copes with a locked (uchg) file (no chflags here)"
fi

# --- fingerprint --------------------------------------------------------------------------------------------------
VAULT_PATH=$vault
export VAULT_PATH
fp1=$(fingerprint)
case $fp1 in
  '' | *[!A-Za-z0-9._-]*) fail "fingerprint is one token" ;;
  *) ok "fingerprint is one token" ;;
esac
check "fingerprint is stable when nothing changes" same "$(fingerprint)" "$fp1"
echo "more $marker" >>"$vault/digests/2026-01-01.md"
echo "x" >"$vault/.obsidian/app.json"
check "fingerprint ignores a change inside an excluded folder" same "$(fingerprint)" "$fp1"
echo "One more line." >>"$vault/projects/garden.md"
fp2=$(fingerprint)
check "fingerprint changes when a note changes" differ "$fp2" "$fp1"
touch -t 202602030405.06 "$vault/projects/garden.md"
fp3=$(fingerprint)
check "fingerprint changes when only an mtime changes" differ "$fp3" "$fp2"
echo "new" >"$vault/projects/new-note.md"
fp4=$(fingerprint)
check "fingerprint changes when a note is added" differ "$fp4" "$fp3"
rm "$vault/projects/new-note.md"
check "fingerprint returns when the note is removed again" same "$(fingerprint)" "$fp3"
fp5=$(EXCLUDE="$EXCLUDE projects/" fingerprint)
check "fingerprint changes when EXCLUDE changes" differ "$fp5" "$fp3"
# EXCLUDE naming a folder that does not exist changes no file list, yet must still count as a change.
fp6=$(EXCLUDE="$EXCLUDE no-such-folder/" fingerprint)
check "fingerprint changes when EXCLUDE changes but the file list does not" differ "$fp6" "$fp3"
fp7=$(VAULT_PATH=$T_TMP/no-such-vault fingerprint)
check "fingerprint of a missing vault differs from any built one" differ "$fp7" "$fp3"
VAULT_PATH=$fixture
export VAULT_PATH

# --- Node ---------------------------------------------------------------------------------------------------------
# The core's lg_tools_ensure provides the pinned Node (and sets LG_NODE). Without the core, take LG_NODE as given.
if [ -f "$ROOT/lib/tools.sh" ]; then
  # shellcheck source=lib/tools.sh
  . "$ROOT/lib/tools.sh"
  lg_tools_ensure
fi
if [ -z "${LG_NODE:-}" ] || [ ! -x "$LG_NODE" ]; then
  fail "no Node to build with (lg_tools_ensure did not provide LG_NODE)"
  t_summary
  exit $?
fi
export LG_NODE

# --- failures that must not publish ---------------------------------------------------------------------------------
check_fails "build fails when the vault is missing" build "$T_TMP/no-such-vault" "$T_TMP/out-missing"
check "  and says so" grep -q "no vault at" "$log"
check "  and wrote no output dir" test ! -e "$T_TMP/out-missing"
offline_cold() {
  (cd "$feature" && LG_OFFLINE=1 LG_CACHE=$T_TMP/cold-cache ./build.sh "$T_TMP/out-offline") >"$log" 2>&1
}
check_fails "build fails offline when Quartz is not installed" offline_cold
check "  and says so" grep -q "LG_OFFLINE=1 forbids the download" "$log"
mkdir -p "$T_TMP/out-used"
echo keep >"$T_TMP/out-used/precious"
check_fails "build refuses an output dir that has something in it" build "$fixture" "$T_TMP/out-used"
check "  and leaves it alone" test -f "$T_TMP/out-used/precious"

# --- the fixture build ----------------------------------------------------------------------------------------------
out=$T_TMP/out
if build "$fixture" "$out"; then
  ok "the fixture vault builds"
else
  fail "the fixture vault builds"
  sed 's/^/    /' "$log"
  t_summary
  exit $?
fi
check "index.html is there" test -f "$out/index.html"
check "404.html is there" test -f "$out/404.html"
check "the excluded marker is nowhere in the output" absent "$marker" "$out"
check "no path in the output contains 'digest'" empty find "$out" -ipath '*digest*'
check "no page or index in the output mentions 'digest'" absent '[Dd][Ii][Gg][Ee][Ss][Tt]' "$out"
check "the search index lists the three notes" grep -q '"projects/garden"' "$out/static/contentIndex.json"
check "wikilink to reading-list resolves" grep -q 'href="./reading-list"' "$out/index.html"
check "aliased wikilink to projects/garden resolves" grep -q 'href="./projects/garden"' "$out/index.html"
check "the note pages are there" test -f "$out/projects/garden.html"
check "the callout renders as a callout" grep -q 'class="callout note"' "$out/reading-list.html"
check "the tag page is there" test -f "$out/tags/books.html"
check "no other host is named anywhere in the output" empty hosts "$out"
check "no protocol-relative link or script" absent '(href|src)="//' "$out"
check "no preconnect hint" absent preconnect "$out"
check "the placeholder base host is not printed" absent 'lookingglass\.invalid' "$out"
check "the giscus stylesheets are removed" test ! -e "$out/static/giscus"
check "404.html roots its assets at /notes" grep -q 'href="/notes/index.css"' "$out/404.html"
check "the footer links home, outside the SPA router" grep -Eq \
  '<a [^>]*href="/"[^>]*data-router-ignore|<a [^>]*data-router-ignore[^>]*href="/"' "$out/index.html"
check "no graph, dark-mode toggle or reader mode" absent 'class="(graph|darkmode|readermode)' "$out/index.html"
pages=$(find "$out" -type f -name '*.html' ! -name 404.html | wc -l | tr -d ' ')
check "the page count is reported" grep -qx "count=$pages" "$T_TMP/meta"
check "the count unit is pages" grep -qx "count_unit=pages" "$T_TMP/meta"
check "nothing else is reported" same "$(wc -l <"$T_TMP/meta" | tr -d ' ')" 2
check "the build log holds no excluded content" absent "$marker" "$log"
check "the cache, which holds the staged vault, is private to the user" \
  empty find "$LG_CACHE" -maxdepth 0 \( -perm -040 -o -perm -004 \)
# The theme's corrections to Quartz's own styles, in the minified bundle: a Quartz bump that renames a selector
# must not drop one unnoticed.
css=$(tr -d ' \n' <"$out/index.css")
has_css() {
  case $css in
    *"$1"*) return 0 ;;
  esac
  return 1
}
check "css: the footer has a top rule" has_css 'bodyfooter{opacity:1;border-top:1pxsolidvar(--lightgray)'
check "css: table-of-contents links are not faded" has_css 'ul.toc-content.overflow>li>a{opacity:1;'
check "css:   nor the ones in view" has_css 'ul.toc-content.overflow>li>a.in-view{opacity:1;'
check "css: callout titles are ink" has_css '.callout-title>.callout-title-inner>p{color:var(--dark)'
check "css: the phone explorer panel stays inside the viewport" \
  has_css '.explorer.explorer-content{padding-left:1rem;padding-right:1rem;left:-1rem}'

# --- the self-check that guards publishing ----------------------------------------------------------------------------
check "check-output.mjs passes the fixture build" "$LG_NODE" "$feature/check-output.mjs" "$out"
tampered() {
  rm -rf "$T_TMP/bad" && cp -R "$out" "$T_TMP/bad" && "$@" && ! "$LG_NODE" "$feature/check-output.mjs" "$T_TMP/bad"
}
inject() {
  sed "s|$1|$2|" "$T_TMP/bad/$3" >"$T_TMP/bad/$3.new" && mv "$T_TMP/bad/$3.new" "$T_TMP/bad/$3" &&
    grep -qF -- "$2" "$T_TMP/bad/$3"
}
check "check-output.mjs rejects a preconnect to a CDN" tampered inject '</head>' \
  '<link rel="preconnect" href="https://cdnjs.cloudflare.com"/></head>' reading-list.html
check "check-output.mjs rejects a protocol-relative script" tampered inject '</body>' \
  '<script src="//cdn.example.com/a.js"></script></body>' projects/garden.html
check "check-output.mjs rejects an absolute social-card tag" tampered inject '</head>' \
  '<meta property="og:url" content="https://lookingglass.invalid/notes/"/></head>' index.html
append_import() {
  echo '@import url("https://fonts.googleapis.com/css2?family=Inter");' >>"$T_TMP/bad/index.css"
}
check "check-output.mjs rejects a font import in the stylesheet" tampered append_import

# --- a vault that tries to leak, has no index.md, and links out -------------------------------------------------------
rm "$vault/index.md"
cat >"$vault/links-out.md" <<'NOTE'
---
title: Links out
---

A note may link to [another site](https://example.org/page) and embed ![a picture](https://example.org/x.png).
See also [[sneaky/2026-01-01]] and [[digests/2026-01-01]].
NOTE
# Quartz prints a note's description in og:image:alt. One that starts like a URL is still only text.
printf '%s\n' '```js' '// fetch the thing' 'fetch("/x")' '```' >"$vault/code-first.md"
printf '%s\n' '---' 'description: https://example.com/x' '---' '' 'A clipped article.' >"$vault/clipped.md"
out2=$T_TMP/out2
if build "$vault" "$out2"; then
  ok "a vault with links into digests/ and no index.md builds"
else
  fail "a vault with links into digests/ and no index.md builds"
  sed 's/^/    /' "$log"
fi
check "a home page is made when the vault has no index.md" test -f "$out2/index.html"
check "a note that starts with // or is described by a URL does not stop the build" \
  test -f "$out2/code-first.html" -a -f "$out2/clipped.html"
check "symlinks into digests/ and out of the vault do not leak" absent "$marker" "$out2"
check "no page comes from a symlink, .obsidian or templates" empty find "$out2" \
  \( -name 'sneaky*' -o -name 'outside*' -o -name '2026-01-01*' -o -name 'daily*' -o -name 'workspace*' \)
check "a note that links to another site is not what the self-check blocks" \
  grep -q 'href="https://example.org/page"' "$out2/links-out.html"

# --- nothing to publish -------------------------------------------------------------------------------------------
mkdir -p "$T_TMP/only-digests/digests"
echo "$marker" >"$T_TMP/only-digests/digests/a.md"
check_fails "build fails when nothing is left after EXCLUDE" build "$T_TMP/only-digests" "$T_TMP/out-empty"
check "  and says so" grep -q "no Markdown files to publish" "$log"
check "  and left no index.html" test ! -e "$T_TMP/out-empty/index.html"

t_summary
