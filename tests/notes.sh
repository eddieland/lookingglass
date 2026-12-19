#!/bin/sh
# Tests for features/notes: a real Quartz build of tests/fixture-vault, what must never reach the output, the
# portal bar and the home page the theme adds, and the fingerprint the scheduler uses to skip builds. The first
# run fetches Quartz and its packages (once per cache).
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

# --- the bar's links ------------------------------------------------------------------------------------------------
# bar.sh prints href, title and current (1 or 0) for each feature, in directory order. The same rules as the
# portal's own bar: ROUTE/ unless the feature serves both forms.
bar_lines() {
  (cd "$feature" && sh ./bar.sh | tr '\n' '|')
}
# Whatever other features exist: notes first and current, status after it (next to it or not), nothing else
# current, one line per feature.
bar_is() {
  case $1 in
    "/notes/|Notes|1|"*"$2|0|"*) ;;
    *) return 1 ;;
  esac
  same "$(printf '%s' "$1" | awk '{ print gsub(/[|]1[|]/, "") }')" 1 || return 1
  same "$(printf '%s' "$1" | tr -cd '\n|' | wc -c | tr -d ' ')" "$((3 * features))"
}
# Counted the way the portal lists them: a feature whose manifest says ENABLED=no has no link.
features=$(LG_ROOT=$ROOT sh -c '. "$LG_ROOT/lib/util.sh"; . "$LG_ROOT/lib/features.sh"; lg_features' | wc -l)
features=$((features))
check "bar.sh lists every feature, notes marked current" bar_is "$(bar_lines)" "/status|Status"
mkdir "$T_TMP/features"
cp -R "$ROOT/features/." "$T_TMP/features/"
sed 's/^TITLE=.*/TITLE="Health \& <checks>"/' "$ROOT/features/status/manifest" >"$T_TMP/features/status/manifest"
check "bar.sh follows the features directory in use" \
  bar_is "$(LG_FEATURES_DIR=$T_TMP/features bar_lines)" "/status|Health & <checks>"

# --- palette ------------------------------------------------------------------------------------------------------
# The theme repeats the portal's colours (Quartz cannot read lg.css). Light is the first value of a token in
# lg.css and of a key in quartz.config.ts, dark the second; custom.scss holds the dark set once more. Quartz's
# "light" is the page ground; the panels and the bar take --lg-surface and --lg-ink-2, which custom.scss defines
# itself, light first and dark second like lg.css.
nth_value() {
  awk -v k="$1" -v n="$2" '$1 == k && ++c == n { v = $2; gsub(/[",;]/, "", v); print toupper(v) }' "$3"
}
if [ -f "$ROOT/site/assets/lg.css" ]; then
  drift=
  for pair in light=ground lightgray=rule gray=mute darkgray=ink dark=ink secondary=accent tertiary=ink \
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
  for token in --lg-surface: --lg-ink-2:; do
    for n in 1 2; do
      want=$(nth_value "$token" "$n" "$ROOT/site/assets/lg.css")
      [ -n "$want" ] && [ "$(nth_value "$token" "$n" "$feature/theme/custom.scss")" = "$want" ] ||
        drift="$drift $token$n/scss"
    done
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
# The bar on every notes page shows SITE_TITLE and each feature's title, so either one changing is a rebuild.
fp8=$(SITE_TITLE="Another title" fingerprint)
check "fingerprint changes when SITE_TITLE changes" differ "$fp8" "$fp3"
fp9=$(LG_FEATURES_DIR=$T_TMP/features fingerprint)
check "fingerprint changes when another feature's title changes" differ "$fp9" "$fp3"
# A bar.sh that fails must fail the fingerprint: its status is not lost in a pipeline, and no token is printed.
mkdir "$T_TMP/badbar"
cp -R "$feature" "$T_TMP/badbar/notes"
printf '#!/bin/sh\necho /notes/\nexit 3\n' >"$T_TMP/badbar/notes/bar.sh"
bad_fingerprint() {
  (cd "$T_TMP/badbar/notes" && ./fingerprint.sh)
}
check_fails "fingerprint fails when bar.sh fails" bad_fingerprint
check "  and prints no token" same "$(bad_fingerprint 2>/dev/null)" ""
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
bad_bar() {
  (cd "$T_TMP/badbar/notes" && VAULT_PATH=$fixture ./build.sh "$T_TMP/out-badbar") >"$log" 2>&1
}
check_fails "build fails when bar.sh fails (a bar without its links is never published)" bad_bar
check "  and says so" grep -q "cannot list the features for the bar" "$log"
check "  and wrote no output dir" test ! -e "$T_TMP/out-badbar"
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
check "no graph, dark-mode toggle or reader mode" absent 'class="(graph|darkmode|readermode)' "$out/index.html"

# The portal bar, on every kind of page: the home page, a note in a folder, a folder page, a tag page and the 404.
# bar_of FILE: the bar's markup. bar_has FILE HREF TEXT [current]: one link, exactly as the layout writes it.
bar_of() {
  grep -o '<div class="lg-bar">.*</nav></div></div>' "$1"
}
bar_has() {
  bar_of "$1" | grep -qF -- "href=\"$2\"${4:+ aria-current=\"page\"} data-router-ignore=\"true\">$3</a>"
}
count() {
  grep -o -- "$1" | wc -l | tr -d ' '
}
for page in index.html projects/garden.html projects/index.html tags/books.html 404.html; do
  check "bar on $page: the site title links to /" bar_has "$out/$page" / lookingglass
  check "  Notes links to the notes home and is the current page" bar_has "$out/$page" /notes/ Notes current
  check "  Status links to /status" bar_has "$out/$page" /status Status
  check "  one link is current, and only one" same "$(bar_of "$out/$page" | count 'aria-current="page"')" 1
  check "  every link is kept away from Quartz's router (a full page load)" \
    same "$(bar_of "$out/$page" | count '<a ')/$(bar_of "$out/$page" | count '<a [^>]*data-router-ignore')" \
    "$((features + 1))/$((features + 1))"
  check "  the bar is in the page once" same "$(count 'class="lg-bar"' <"$out/$page")" 1
done
check "no footer and no second 'Notes' title: the bar replaces both" \
  absent '<footer|class="page-title"' "$out/index.html"
# The vault's own index.md is the home page: its text stays, and the recent notes follow it.
check "home page of a vault with an index.md: no generated folder list" absent 'class="lg-home"' "$out/index.html"
check "  the recent notes are listed under it" \
  grep -q 'class="recent-notes"><h3>Recently changed</h3>' "$out/index.html"
check "  and link to the notes" grep -q '<a href="./projects/garden" class="internal">Garden</a>' "$out/index.html"
check "  on no other page" absent 'class="recent-notes"' "$out/reading-list.html"
# The trail above a title stops at the folder; the title itself is the current page.
check "breadcrumbs on a note in a folder: Home and the folder, not the note again" same \
  "$(grep -o '<nav class="breadcrumb-container".*</nav>' "$out/projects/garden.html" | count 'breadcrumb-element')" 2
check "the portal's icon replaces Quartz's" cmp -s "$ROOT/site/assets/icon.png" "$out/static/icon.png"
check "  and every page links it" grep -q '<link rel="icon" href="./static/icon.png"/>' "$out/index.html"
# A note opened in a new tab must not start scrolled past the bar: the layout's script saves a position before
# Quartz's explorer looks for one. Quartz's own code for that key is in postscript.js.
check "prescript.js saves an explorer position on a tab's first page" \
  grep -q 'sessionStorage.setItem("explorerScrollTop","0")' "$out/prescript.js"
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
check "css: the bar is the first row of the page grid, edge to edge" \
  has_css '.page>#quartz-body>.center>.page-header>header{grid-area:1/1/auto/-1;'
check "css:   its two wrappers are taken out of the layout" \
  has_css '.page>#quartz-body>.center,.page>#quartz-body>.center>.page-header{display:contents}'
check "css:   and the page is not capped narrower than the bar" has_css '.page{max-width:none}'
check "css: the bar is a surface with a rule under it" \
  has_css '.lg-bar{background:var(--lg-surface);border-bottom:1pxsolidvar(--lightgray);'
check "css: the note is a bordered panel" has_css \
  '>.center>div.popover-hint{box-sizing:border-box;background:var(--lg-surface);border:1pxsolidvar(--lightgray);'
check "css: table-of-contents links are not faded" has_css 'ul.toc-content.overflow>li>a{opacity:1;'
check "css:   nor the ones in view" has_css 'ul.toc-content.overflow>li>a.in-view{opacity:1;'
check "css: callout titles are ink" has_css '.callout-title>.callout-title-inner>p{color:var(--dark)'
check "css: the phone explorer panel stays inside the viewport" \
  has_css '.explorer.explorer-content{left:calc(-1*var(--lg-gutter));'
check "css:   and has no height while it is closed (or every short page scrolls)" \
  has_css '.explorer.collapsed>.explorer-content{height:0;'
check "css: between phone and desktop width the bar stands over the notes column" \
  has_css '.lg-bar.lg-wrap{max-width:calc(992px+var(--lg-gutter));padding-left:288px;'
check "css: a row of a listing is one link, not only its title" \
  has_css 'li.section-li>.section>.desc>h3>a:after{content:"";position:absolute;inset:0}'
check "css:   and is not Quartz's three-column grid" \
  has_css 'li.section-li>.section,.popoverli.section-li>.section{grid-template-columns:none!important}'
check "css: a word found by search is readable" \
  has_css '.search.highlight{color:var(--dark);background:var(--textHighlight)!important}'
check "css: the heading of the generated home page is kept off the screen" has_css '.lg-sr{clip-path:inset(50%);'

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
# Folders for the generated home page: one whose name needs escaping, one with no Markdown in it, an empty one.
# (.obsidian, Templates and digests are there already, and the two links into digests.)
mkdir -p "$vault/R&D notes/deep" "$vault/attachments" "$vault/empty"
echo "Nested." >"$vault/R&D notes/deep/nested.md"
echo "Top." >"$vault/R&D notes/top.md"
echo "not a note" >"$vault/attachments/scan.txt"
# A folder Quartz gives the same slug as the one above, and one called "tags": Quartz builds no page for a note
# in it, because that path belongs to its tag pages.
mkdir -p "$vault/R-and-D notes" "$vault/tags"
echo "Other." >"$vault/R-and-D notes/other.md"
echo "In a folder called tags." >"$vault/tags/in-tags-folder.md"
# Notes that open with their own heading, as most do: with no title in the front matter, with the same one, and
# with a different one.
printf '%s\n' '# A heading & its <title>' '' 'Body of the first.' >"$vault/leading-heading.md"
printf '%s\n' '---' 'title: Same title' '---' '' '# Same title' '' 'Body of the second.' >"$vault/same-title.md"
printf '%s\n' '---' 'title: Front title' '---' '' '# Body heading' '' 'Body of the third.' >"$vault/two-titles.md"
out2=$T_TMP/out2
# A title with markup in it: the bar must print it as text.
titled_build() {
  (
    SITE_TITLE='Eddie <b>box</b> & co'
    export SITE_TITLE
    build "$@"
  )
}
if titled_build "$vault" "$out2"; then
  ok "a vault with links into digests/ and no index.md builds"
else
  fail "a vault with links into digests/ and no index.md builds"
  sed 's/^/    /' "$log"
fi
check "a home page is made when the vault has no index.md" test -f "$out2/index.html"
# The generated home page: the folders Quartz parsed a note from, by name, each linking to its folder page.
home_folders() {
  grep -o '<section class="lg-home">.*</section>' "$out2/index.html" |
    grep -o '<a href="[^"]*"><span class="n">[^<]*</span><span class="m">[^<]*</span>' |
    sed -e 's/<a href="//' -e 's/"><span class="n">/ = /' -e 's/<\/span><span class="m">/ = /' -e 's/<\/span>$//' |
    tr '\n' '|'
}
# The two folders that share a slug each keep a row and their own count.
want="./projects/ = projects = 1 note|./R-and-D-notes/ = R-and-D notes = 1 note|"
want="$want./R-and-D-notes/ = R&amp;D notes = 2 notes|"
check "  it lists the vault's folders with their note counts, and nothing that is excluded, hidden or empty" \
  same "$(home_folders)" "$want"
check "  a folder called tags is not listed, nor its notes: Quartz builds no page for them" \
  absent 'in-tags-folder|href="\./tags/"' "$out2/index.html"
check "  each folder link leads to a page that exists" test -f "$out2/projects/index.html" -a \
  -f "$out2/R-and-D-notes/index.html"
check "  it lists the notes changed last" grep -q 'class="recent-notes"><h3>Recently changed</h3>' "$out2/index.html"
check "  among them a note in a folder" \
  grep -q '<a href="./R-and-D-notes/deep/nested" class="internal">nested</a>' "$out2/index.html"
check "  but not the home page itself" absent '<li class="recent-li">.*href="\./?" class="internal"' "$out2/index.html"
check "  it starts at the lists: the bar says Notes, so the heading is for the outline only, with no date" \
  grep -q '<div class="popover-hint"><h1 class="lg-sr">Notes</h1></div>' "$out2/index.html"
check "  and has no visible title" absent 'class="article-title"' "$out2/index.html"
# A note's own first heading is its title, once.
h1s() {
  grep -o '<h1[ >]' "$1" | wc -l | tr -d ' '
}
check "a note that opens with a heading: the heading is the title" grep -qF \
  '<h1 class="article-title">A heading &amp; its &lt;title></h1>' "$out2/leading-heading.html"
check "  and is not printed again in the note" same "$(h1s "$out2/leading-heading.html")" 1
check "  the text under it stays" grep -q 'Body of the first\.' "$out2/leading-heading.html"
check "  search and the explorer know the note by it" \
  grep -qF '"title":"A heading & its <title>"' "$out2/static/contentIndex.json"
check "a heading that repeats the front matter title is dropped" same "$(h1s "$out2/same-title.html")" 1
check "a heading that differs from the front matter title is kept" \
  grep -q '<h1 class="article-title">Front title</h1>.*<h1 id="body-heading">Body heading' "$out2/two-titles.html"
check "  no excluded name is anywhere on it" \
  absent '[Dd]igest|[Tt]emplates|obsidian|sneaky|outside|attachments|empty' "$out2/index.html"
check "the bar prints SITE_TITLE as text" grep -qF \
  '<a class="lg-title" href="/" data-router-ignore="true">Eddie &lt;b>box&lt;/b> &amp; co</a>' \
  "$out2/index.html"
check "  and never as markup" absent '<b>box</b>' "$out2"
check "a note that starts with // or is described by a URL does not stop the build" \
  test -f "$out2/code-first.html" -a -f "$out2/clipped.html"
check "symlinks into digests/ and out of the vault do not leak" absent "$marker" "$out2"
check "no page comes from a symlink, .obsidian or templates" empty find "$out2" \
  \( -name 'sneaky*' -o -name 'outside*' -o -name '2026-01-01*' -o -name 'daily*' -o -name 'workspace*' \)
check "a note that links to another site is not what the self-check blocks" \
  grep -q 'href="https://example.org/page"' "$out2/links-out.html"

# --- a vault with nothing but its own home page -----------------------------------------------------------------------
mkdir -p "$T_TMP/only-index"
printf '%s\n' '---' 'title: Alone' '---' '' 'The only note.' >"$T_TMP/only-index/index.md"
check "a vault whose only note is index.md builds" build "$T_TMP/only-index" "$T_TMP/out-only-index"
check "  with no empty 'Recently changed' panel" absent 'class="recent-notes"' "$T_TMP/out-only-index/index.html"

# --- nothing to publish -------------------------------------------------------------------------------------------
mkdir -p "$T_TMP/only-digests/digests"
echo "$marker" >"$T_TMP/only-digests/digests/a.md"
check_fails "build fails when nothing is left after EXCLUDE" build "$T_TMP/only-digests" "$T_TMP/out-empty"
check "  and says so" grep -q "no Markdown files to publish" "$log"
check "  and left no index.html" test ! -e "$T_TMP/out-empty/index.html"

t_summary
