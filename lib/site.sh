#!/bin/sh
# The portal's own pages: the landing page and the error pages, generated from site/templates and the feature
# manifests into $LG_STATE/site. Needs lg_features and lg_feature_get (lib/features.sh) and a loaded config.

# Prints its argument with the five characters HTML cares about escaped. SITE_TITLE and the manifest texts are
# user text, so everything that reaches a page goes through here.
lg_html_escape() {
  printf '%s\n' "$1" |
    sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g' -e 's/"/\&quot;/g' -e "s/'/\&#39;/g"
}

# Where a feature's links point: ROUTE for SLASH=both, ROUTE/ otherwise (Caddy would redirect the bare route).
_lg_site_href() {
  if [ "$(lg_feature_get "$1" SLASH)" = both ]; then
    lg_feature_get "$1" ROUTE
  else
    printf '%s/\n' "$(lg_feature_get "$1" ROUTE)"
  fi
}

_lg_site_feature_title() {
  _lg_site_t=$(lg_feature_get "$1" TITLE)
  lg_html_escape "${_lg_site_t:-$1}"
}

# The bar: the site title linking home and one link per feature, the one at current_route marked as current.
_lg_site_bar() {
  printf '<header class="lg-bar">\n      <div class="lg-wrap">\n'
  printf '        <a class="lg-title" href="/">%s</a>\n' "$(lg_html_escape "${SITE_TITLE:-lookingglass}")"
  printf '        <nav aria-label="Features">\n'
  for _lg_site_f in $(lg_features); do
    _lg_site_cur=
    [ "$(lg_feature_get "$_lg_site_f" ROUTE)" = "$1" ] && _lg_site_cur=' aria-current="page"'
    printf '          <a href="%s"%s>%s</a>\n' "$(lg_html_escape "$(_lg_site_href "$_lg_site_f")")" \
      "$_lg_site_cur" "$(_lg_site_feature_title "$_lg_site_f")"
  done
  printf '        </nav>\n      </div>\n    </header>\n'
}

# One card per feature, in directory order. The whole card is the link; status.js adds the badge and the facts.
_lg_site_cards() {
  for _lg_site_f in $(lg_features); do
    printf '<a class="lg-card" data-feature="%s" href="%s">' "$(lg_html_escape "$_lg_site_f")" \
      "$(lg_html_escape "$(_lg_site_href "$_lg_site_f")")"
    printf '<span class="n">%s</span><span class="s">%s</span><span class="f"></span></a>\n' \
      "$(_lg_site_feature_title "$_lg_site_f")" "$(lg_html_escape "$(lg_feature_get "$_lg_site_f" SUMMARY)")"
  done
}

# lg_site_render <template> <outfile> [current_route]
# Copies the template with @LG_BAR@, @LG_SITE_TITLE@, @LG_STATUS_INTERVAL@ and @LG_CARDS@ filled in.
# The values travel through the environment and are spliced with index/substr in one left-to-right pass: no
# regex, no sed replacement string, and a value is never scanned again. So a title holding &, \, |, / or even
# the name of a token comes out as it went in.
lg_site_render() {
  [ -f "$1" ] || {
    printf 'lookingglass: no template at %s\n' "$1" >&2
    return 1
  }
  case ${STATUS_INTERVAL:-} in
    '' | *[!0-9]*) _lg_site_interval=60 ;;
    *) _lg_site_interval=$STATUS_INTERVAL ;;
  esac
  _LG_T_BAR=$(_lg_site_bar "${3:-}") \
    _LG_T_TITLE=$(lg_html_escape "${SITE_TITLE:-lookingglass}") \
    _LG_T_INTERVAL=$_lg_site_interval \
    _LG_T_CARDS=$(_lg_site_cards) \
    _LG_T_CSS=${_LG_SITE_INLINE_CSS:-} \
    awk '
      BEGIN {
        n = 4
        tok[1] = "@LG_BAR@"; val[1] = ENVIRON["_LG_T_BAR"]
        tok[2] = "@LG_SITE_TITLE@"; val[2] = ENVIRON["_LG_T_TITLE"]
        tok[3] = "@LG_STATUS_INTERVAL@"; val[3] = ENVIRON["_LG_T_INTERVAL"]
        tok[4] = "@LG_CARDS@"; val[4] = ENVIRON["_LG_T_CARDS"]
        # Only lg_site_build sets this one, for the 403 page: the stylesheet itself, inside a <style> element.
        css = ENVIRON["_LG_T_CSS"]
        if (css != "") {
          n = 5
          tok[5] = "@LG_INLINE_STYLE@"; val[5] = "<style>"
          while ((getline line < css) > 0) val[5] = val[5] "\n" line
          close(css)
          val[5] = val[5] "\n    </style>"
        }
      }
      {
        s = $0
        out = ""
        for (;;) {
          at = 0
          for (i = 1; i <= n; i++) {
            p = index(s, tok[i])
            if (p && (!at || p < at)) { at = p; hit = i }
          }
          if (!at) break
          out = out substr(s, 1, at - 1) val[hit]
          s = substr(s, at + length(tok[hit]))
        }
        print out s
      }
    ' "$1" >"$2"
}

# (Re)generates $LG_STATE/site. Everything is rendered into a scratch directory first, then each file is renamed
# into place, so Caddy never serves a half-written page and no file is ever missing in between.
lg_site_build() {
  _lg_site_src=$LG_ROOT/site
  _lg_site_out=$LG_STATE/site
  _lg_site_tmp=$LG_STATE/site.tmp.$$
  rm -rf "$_lg_site_tmp"
  mkdir -p "$_lg_site_tmp/assets" "$_lg_site_tmp/errors" "$_lg_site_out/assets" "$_lg_site_out/errors" || return 1

  _lg_site_rc=0
  cp "$_lg_site_src/assets/lg.css" "$_lg_site_src/assets/status.js" "$_lg_site_src/assets/icon.png" \
    "$_lg_site_tmp/assets/" || _lg_site_rc=1
  lg_site_render "$_lg_site_src/templates/index.html" "$_lg_site_tmp/index.html" / || _lg_site_rc=1
  lg_site_render "$_lg_site_src/templates/404.html" "$_lg_site_tmp/errors/404.html" || _lg_site_rc=1
  lg_site_render "$_lg_site_src/templates/503.html" "$_lg_site_tmp/errors/503.html" || _lg_site_rc=1
  # A denied visitor is refused /assets/lg.css as well, so the 403 page carries its stylesheet inline.
  _LG_SITE_INLINE_CSS=$_lg_site_src/assets/lg.css
  lg_site_render "$_lg_site_src/templates/403.html" "$_lg_site_tmp/errors/403.html" || _lg_site_rc=1
  unset _LG_SITE_INLINE_CSS

  if [ "$_lg_site_rc" -eq 0 ]; then
    for _lg_site_f in assets/lg.css assets/status.js assets/icon.png errors/403.html errors/404.html \
      errors/503.html index.html; do
      if [ -s "$_lg_site_tmp/$_lg_site_f" ]; then
        mv -f "$_lg_site_tmp/$_lg_site_f" "$_lg_site_out/$_lg_site_f" || _lg_site_rc=1
      else
        _lg_site_rc=1
      fi
    done
  fi
  rm -rf "$_lg_site_tmp"
  [ "$_lg_site_rc" -eq 0 ] || printf 'lookingglass: could not generate the portal pages in %s\n' "$_lg_site_out" >&2
  return "$_lg_site_rc"
}
