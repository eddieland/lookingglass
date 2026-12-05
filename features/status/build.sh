#!/bin/sh
# Runs each executable in collectors/ (and the enabled ones in collectors-optional/) with a timeout, merges
# their JSON objects into <outdir>/status.json and copies the static page next to it.
# States, timestamps and counts only: never content from mail, digests or notes.
set -eu
echo "status: build is not implemented yet (see SPEC.md)" >&2
exit 1
