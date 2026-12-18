#!/bin/sh
# Same as `./lookingglass install`. Idempotent, no sudo.
set -eu
exec "$(dirname -- "$0")/lookingglass" install "$@"
