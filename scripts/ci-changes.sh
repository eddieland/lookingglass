#!/bin/sh
# Decides which job families a pull request needs: CI's `changes` job gives this the changed paths, one per line.
# It prints `rust=true|false` and `shell=true|false`, the job outputs the other jobs' `if:` read.
#
#   rust   the Rust jobs (fmt, clippy, doc, test, cargo-deny): what the package and its checks are built from
#   shell  the smoke test: everything that is not Rust-only and not documentation
#
# A path nobody has listed runs the smoke test, so a new kind of file is tested until someone says otherwise.
# `make lint` is in neither family: it reads every file, so it always runs.
set -eu

rust=false
shell=false
while IFS= read -r path; do
  case $path in
    # Both families run these: the commands every job calls, the workflow, and this file.
    Makefile | .github/workflows/ci.yml | scripts/ci-changes.sh) rust=true shell=true ;;
    # Rust only. `tests/` is shared with the shell tests, and cargo reads only its .rs files.
    Cargo.toml | Cargo.lock | build.rs | src/* | tests/*.rs) rust=true ;;
    rust-toolchain.toml | rustfmt.toml | clippy.toml | deny.toml | .cargo/* | scripts/cargo-deny.sh) rust=true ;;
    # Neither: documents no test reads, agent instructions, and the configuration of the lint alone.
    README.md | AGENTS.md | CLAUDE.md | SPEC.md | PRODUCT.md | LICENSE* | design/* | .claude/*) ;;
    .github/dependabot.yml | .rumdl.toml | .editorconfig | .editorconfig-checker.json) ;;
    *) shell=true ;;
  esac
done

printf 'rust=%s\nshell=%s\n' "$rust" "$shell"
