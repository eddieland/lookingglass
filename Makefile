# The checks CI runs, one target each. `make` alone lists them.
#
# CI calls these same targets, so the commands live in one place. The lint tools run through uvx at the versions
# pinned below: the only things to install are make and uv (https://docs.astral.sh/uv/).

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
	@awk 'BEGIN { FS = ":.*## " } /^[a-zA-Z_-]+:.*## / { printf "  %-8s %s\n", $$1, $$2 }' $(MAKEFILE_LIST)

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
