#!/bin/sh
# The features that are on, for the feature builds: /status lists them and the notes bar links to them. The
# lookingglass binary reads the feature.toml files; this only takes its answer apart. Needs LG_RELEASE_BIN and LG_CONF,
# which every build gets.

# lg_features_load: ask the binary once, for all the calls below. Each asks for itself otherwise.
lg_features_load() {
  _LG_FEATURES=$("${LG_RELEASE_BIN:?}" debug features)
}

# _lg_features_all: each feature that is on, as KEY=value lines with an empty line between two.
_lg_features_all() {
  [ -n "${_LG_FEATURES:-}" ] || lg_features_load || return 1
  printf '%s\n' "$_LG_FEATURES"
}

# lg_features: print the names, one per line, in directory order.
lg_features() {
  _lg_features_all | sed -n 's/^NAME=//p'
}

# lg_feature_get NAME KEY: print one value (ROUTE, TITLE, SLASH, ...). Fails when there is no such feature.
lg_feature_get() {
  _lg_features_all | awk -v name="$1" -v key="$2=" '
    /^NAME=/ { on = ($0 == "NAME=" name); found = found || on }
    on && index($0, key) == 1 { print substr($0, length(key) + 1) }
    END { exit !found }'
}
