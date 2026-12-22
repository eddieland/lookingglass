#!/bin/sh
# Checks scripts/ci-changes.sh against the answers below. CI's `changes` job runs this before it trusts the
# classifier, and `make test-changes` runs it here.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
failed=0

# expect <rust> <shell> <path>...: the paths, changed together, give these two answers.
expect() {
  want="rust=$1 shell=$2"
  shift 2
  got=$(printf '%s\n' "$@" | "$here/ci-changes.sh" | tr '\n' ' ')
  got=${got% }
  if [ "$got" != "$want" ]; then
    echo "FAIL  $*: got '$got', want '$want'" >&2
    failed=1
  fi
}

# Rust only.
for path in Cargo.toml Cargo.lock build.rs src/cli.rs src/a/b.rs tests/version.rs benches/x.rs examples/a.rs \
  .cargo/config.toml rust-toolchain.toml rustfmt.toml clippy.toml deny.toml scripts/cargo-deny.sh \
  scripts/stamp-test.sh src/release-keys.pub; do
  expect true false "$path"
done

# Shell only.
for path in install.sh .nvmrc features/tofu/build.sh features/notes/theme/x.scss \
  service/README.md auth/x tests/tofu.sh; do
  expect false true "$path"
done

# Neither.
for path in README.md AGENTS.md CLAUDE.md SPEC.md PRODUCT.md LICENSE design/rust.md .claude/settings.json \
  .github/dependabot.yml .rumdl.toml .editorconfig .editorconfig-checker.json scripts/minisign.sh \
  scripts/release-sign.sh scripts/release-lib.sh scripts/release-test.sh; do
  expect false false "$path"
done

# Both: what every job runs through, anything under a directory of tests/, and any path nobody has listed.
for path in Makefile .github/workflows/ci.yml .github/workflows/release.yml scripts/ci-changes.sh \
  scripts/ci-changes-test.sh tests/fixtures/rust/sample.json tests/fixtures/fake.sh tests/common/mod.rs \
  tests/fixture-vault/a.md share/x.js new-file .gitignore '::error::x' 'a b.rs' scripts/new.sh \
  lookingglass.conf.example features/tofu/manifest features/notes/feature.toml lookingglass lib/serve.sh \
  site/index.html service/lookingglass.service.in features/tofu/page/run.html \
  tests/ops.sh tests/lib.sh tests/core.sh tests/http-raw.mjs tests/smoke.sh; do
  expect true true "$path"
done

# Several paths: one that needs a family turns it on for the whole pull request.
expect true false README.md src/cli.rs
expect false true design/rust.md features/tofu/build.sh
expect true true src/cli.rs features/tofu/build.sh
expect true true README.md new-file

# No path at all, which only an empty pull request gives.
got=$("$here/ci-changes.sh" </dev/null | tr '\n' ' ')
if [ "$got" != "rust=false shell=false " ]; then
  echo "FAIL  no paths: got '$got'" >&2
  failed=1
fi

if [ "$failed" -ne 0 ]; then
  exit 1
fi
echo "ci-changes: every answer as expected"
