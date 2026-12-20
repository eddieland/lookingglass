# The checks CI runs, one target each. `make` alone lists them.
#
# CI calls these same targets, so the commands live in one place. The lint tools run through uvx at the versions
# pinned below: the only things to install are make and uv (https://docs.astral.sh/uv/).
#
# The rust-* targets are the Rust side (design/rust.md). They need rustup, which installs the toolchain that
# rust-toolchain.toml pins on first use. `make check` does not run them yet: nothing in the portal uses the binary.

SHELLCHECK := uvx --from shellcheck-py==0.12.0.1 shellcheck
SHFMT := uvx --from shfmt-py==4.3.0 shfmt
RUMDL := uvx rumdl==0.4.2
EC := uvx --from editorconfig-checker==3.11.1 ec
ACTIONLINT := uvx --from actionlint-py==1.7.12.25 actionlint
ZIZMOR := uvx zizmor==1.33.1

# Every shell script: any file with a `#!/bin/sh` line, which covers ./lookingglass, the files in lib/ and the
# collectors. --untracked takes in a new file before its first `git add` (ignored files stay out).
# .claude/skills is vendored third-party content, so it is left out.
SH_FILES = $(shell git grep -l --untracked '^\#!/bin/sh' -- . ':!*.md' ':!.claude/skills' ':!.claude/agents')

.DEFAULT_GOAL := help

.PHONY: help
help: ## List the targets
	@awk 'BEGIN { FS = ":.*## " } /^[a-zA-Z_-]+:.*## / { printf "  %-12s %s\n", $$1, $$2 }' $(MAKEFILE_LIST)

.PHONY: check
check: lint test ## Everything CI runs: lint, then test

.PHONY: fmt
fmt: ## Reformat the shell scripts and the Markdown in place
	$(SHFMT) -w $(SH_FILES)
	$(RUMDL) fmt .

# shfmt and editorconfig-checker read .editorconfig. zizmor runs offline, so the lint needs no GitHub token and
# gives the same answer on every machine.
.PHONY: lint
lint: ## Lint without changing a file: shfmt, shellcheck, rumdl, ec, actionlint, zizmor
	$(SHFMT) -d $(SH_FILES)
	$(SHELLCHECK) $(SH_FILES)
	$(RUMDL) check .
	$(EC)
	$(ACTIONLINT)
	$(ZIZMOR) --offline --quiet .

.PHONY: test
test: ## Run the smoke test (the first run downloads the pinned tools into .bin/ and .cache/)
	tests/smoke.sh

.PHONY: test-changes
test-changes: ## Check CI's path classifier (scripts/ci-changes.sh) against its expected answers
	scripts/ci-changes-test.sh

.PHONY: test-release
test-release: ## Check the release scripts (package, sign, verify) with throwaway keys and a pinned minisign
	scripts/release-test.sh

# ---- Rust --------------------------------------------------------------------------------------------------------

# Every warning is an error, here as in CI. Only the rust-* targets see these.
rust-%: export RUSTFLAGS := -D warnings
rust-%: export RUSTDOCFLAGS := -D warnings

# RUST_TARGET=<triple> builds and tests for that target, as CI does for the two release targets. Empty: the host.
RUST_TARGET ?=
CARGO_TARGET := $(if $(RUST_TARGET),--target $(RUST_TARGET))

.PHONY: rust-check
rust-check: rust-fmt rust-clippy rust-doc rust-test rust-stamp ## The Rust checks: fmt, clippy, doc, test and stamp

.PHONY: rust-fmt
rust-fmt: ## Check the Rust formatting, without changing a file
	cargo fmt --all --check

.PHONY: rust-format
rust-format: ## Reformat the Rust code in place
	cargo fmt --all

.PHONY: rust-clippy
rust-clippy: ## Lint every Rust target with the strict set in Cargo.toml
	cargo clippy --workspace --all-targets --all-features --locked $(CARGO_TARGET)

.PHONY: rust-doc
rust-doc: ## Build the Rust docs, private items included
	cargo doc --workspace --all-features --no-deps --document-private-items --locked $(CARGO_TARGET)

.PHONY: rust-test
rust-test: ## Run the Rust tests
	cargo test --workspace --all-features --locked $(CARGO_TARGET)

.PHONY: rust-stamp
rust-stamp: ## Build throwaway checkouts and check the build number, commit and dirty mark each one reports
	scripts/stamp-test.sh

# The debug binary the suites below run in place of the shell or the pinned release.
RUST_DEBUG_BIN = $(CURDIR)/target/$(if $(RUST_TARGET),$(RUST_TARGET)/)debug/lookingglass

.PHONY: rust-http
rust-http: ## Run tests/core.sh and tests/smoke.sh with the checkout's HTTP server in place of the pinned one
	cargo build --locked $(CARGO_TARGET)
	LG_SITE_BIN="$(RUST_DEBUG_BIN)" LG_HTTP_BIN="$(RUST_DEBUG_BIN)" sh tests/core.sh
	LG_SITE_BIN="$(RUST_DEBUG_BIN)" LG_HTTP_BIN="$(RUST_DEBUG_BIN)" sh tests/smoke.sh

.PHONY: rust-ops
rust-ops: ## Run tests/ops.sh with the binary's doctor in place of the shell's, each run compared whole with the shell's
	cargo build --locked $(CARGO_TARGET)
	LG_OPS_BIN="$(CURDIR)/target/$(if $(RUST_TARGET),$(RUST_TARGET)/)debug/lookingglass" tests/ops.sh

.PHONY: rust-build-parity
rust-build-parity: ## Run tests/core.sh with the binary building the features and running serve
	cargo build --locked $(CARGO_TARGET)
	LG_SITE_BIN="$(RUST_DEBUG_BIN)" LG_BUILD_BIN="$(RUST_DEBUG_BIN)" LG_SERVE_BIN="$(RUST_DEBUG_BIN)" \
		LG_HTTP_BIN="$(RUST_DEBUG_BIN)" sh tests/core.sh

.PHONY: rust-deny
rust-deny: ## Check advisories, licenses and crate sources with the pinned cargo-deny (downloaded into .bin/)
	scripts/cargo-deny.sh --locked check

.PHONY: rust-build
rust-build: ## Build the release binary into target/
	cargo build --release --locked $(CARGO_TARGET)
