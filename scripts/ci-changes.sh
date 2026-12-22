#!/bin/sh
# Decides which job families a pull request needs: CI's `changes` job gives this the changed paths, one per line.
# It prints `rust=true|false` and `shell=true|false`, the job outputs the other jobs' `if:` read.
#
#   rust   the Rust jobs (fmt, clippy, doc, test, cargo-deny): what the package and its checks are built from
#   shell  the shell suites: the shim, the features, the pages and the shell tests. They run the binary the pull
#          request builds, so CI runs them for `rust` too
#
# A family is skipped only for a path listed here as the other family's alone, or as documentation. A path nobody
# has listed runs both, so a new kind of file is tested until someone says otherwise. When a Rust test or the
# binary starts to read a file under a shell-only path (a feature script, a page, a template), move that path out of
# the shell-only list in the same pull request. scripts/ci-changes-test.sh holds the expected answers.
#
# `make lint` is in neither family: it reads every file, so it always runs.
set -eu

rust=false
shell=false
while IFS= read -r path; do
  case $path in
    # Rust only: the package, its configuration and the scripts only the Rust jobs call.
    Cargo.toml | Cargo.lock | build.rs | src/* | benches/* | examples/* | .cargo/*) rust=true ;;
    rust-toolchain.toml | rustfmt.toml | clippy.toml | deny.toml) rust=true ;;
    scripts/cargo-deny.sh | scripts/stamp-test.sh) rust=true ;;
    # `tests/` is shared. Anything in a directory under it (fixtures, fakes, the fixture vault) runs both: the shell
    # tests read them today, and the Rust tests do as each part is ported. This arm must stay above the next two.
    tests/*/*) rust=true shell=true ;;
    tests/*.rs) rust=true ;;
    tests/*.sh | tests/*.mjs) shell=true ;;
    # Both: what Rust tests or the package read beside the shell suites. These arms must stay above the shell-only ones.
    lookingglass.conf.example | features/*/feature.toml) rust=true shell=true ;;
    lib/* | site/*) rust=true shell=true ;;
    # The binary renders the feature pages, and tests/render.rs reads them.
    features/*/page/*) rust=true shell=true ;;
    # The binary compiles the unit files in (src/control.rs).
    service/*.in) rust=true shell=true ;;
    # Shell only: the shim, the features, the pages and what installs or configures them.
    lookingglass | install.sh | .nvmrc) shell=true ;;
    features/* | service/* | auth/*) shell=true ;;
    # Neither: documents no test reads, agent instructions, and the configuration of the lint alone.
    README.md | AGENTS.md | CLAUDE.md | SPEC.md | PRODUCT.md | LICENSE* | design/* | .claude/*) ;;
    .github/dependabot.yml | .rumdl.toml | .editorconfig | .editorconfig-checker.json) ;;
    # Neither: the release scripts. CI's release-scripts job checks them, and it always runs.
    scripts/minisign.sh | scripts/release-*.sh) ;;
    # Both: the Makefile, the workflows, this file, and anything not listed above.
    *) rust=true shell=true ;;
  esac
done

printf 'rust=%s\nshell=%s\n' "$rust" "$shell"
