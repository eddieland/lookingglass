# Releases and the signing key

How a lookingglass release is made, what is signed, and the steps that are the maintainer's: making the key, storing it,
rotating it. [rust.md](rust.md) holds the reasons ("Distribution and trust"); this is the guide to what
`.github/workflows/release.yml` and `scripts/release-*.sh` do.

A box runs the build `lib/versions.sh` pins: `lookingglass install` (and `serve`, on its way up) downloads it and
checks it against the pin and against `SHA256SUMS`, as for Node, and `doctor` fails if it is missing or another
build. Each release pushes a branch that moves the pin ("The pin", below). Not every one is merged: a pull request
is opened for it when a deployment needs something in that release. The updater that compiles the public key in and
checks the signature on the box comes later (rust.md, PR 15).

## What a release is

A push to `main` that changes `Cargo.toml`, `Cargo.lock`, `build.rs`, `rust-toolchain.toml`, `.cargo/`, `src/` or a
`service/*.in` template starts the workflow: the paths `build.rs` counts as the binary's inputs. So does a change to
what is packed beside the binary as `share/`: `features/`, `site/` and the `lib/` files that feature scripts source
(`SHARE_PATHS` in `scripts/release-lib.sh`). A merge that touches none of them publishes nothing.

`lib/versions.sh` is packed and does not start the workflow, because every pin changes it. A new Node or
Quartz pin merged alone therefore ships with the next release; run the workflow by hand to ship it sooner.

The release is tagged `build-<N>`, where N is the count of commits on `main` at the commit it was built from: the
number `lookingglass version` prints. The tag has a prefix because a bare number can be read as the start of a commit
id. It holds:

| File                                    | What it is                                                            |
| --------------------------------------- | --------------------------------------------------------------------- |
| `lookingglass-<N>-<target>.tar.gz`      | One per target: a directory of the same name with the binary and `share/` |
| `SHA256SUMS`                            | The SHA-256 of each tarball                                           |
| `SHA256SUMS.minisig`                    | A minisign signature of `SHA256SUMS`, with the trusted comment `lookingglass build=<N> commit=<id>` |

The targets are `aarch64-apple-darwin` and `x86_64-unknown-linux-musl`. GitHub also stores a build-provenance
attestation for the tarballs and `SHA256SUMS`.

## The jobs

```text
plan ──> build (linux musl) ──┐
     └─> build (macOS arm64) ─┴─> sign ──> attest ──> publish ──> verify (linux), verify (macOS) ──> pin
                                                              └─> latest
```

| Job       | Does                                                                              | Can                          |
| --------- | --------------------------------------------------------------------------------- | ---------------------------- |
| `plan`    | Counts the commits; stops unless the run is on `main`, `build-<N>` does not exist and no later build is published | Read the repository |
| `build`   | Builds the release profile, with no cache, and packs the tarball; refuses a binary that does not report build N from unmodified sources | Read the repository |
| `sign`    | Hashes the tarballs into `SHA256SUMS`, signs it, verifies the signature against `src/release-keys.pub` | Read the repository; read the `release` environment's secrets |
| `attest`  | Verifies the signature and every tarball again, then attests them                 | Read the repository; write attestations |
| `publish` | Verifies once more, creates the release and its tag, then checks the tag is at the commit that was built | Write contents |
| `latest`  | Marks the release with the greatest build number as the latest; runs nothing from the repository | Write contents |
| `verify`  | Downloads the published files with `curl` and no token, verifies them, unpacks, runs `version` | Read the repository |
| `pin`     | If this is the newest release, pushes `release/pin-build-<N>`: one commit that pins it in `lib/versions.sh` | Write contents |

Each job needs the one before it; `latest` and `verify` both follow `publish`, and `pin` follows both `verify`
jobs. A target that does not build, a missing key, or a signature that does not verify against the committed public
key means `publish` never starts.

`build` is the only job anywhere that builds the release profile, and it restores no cache and saves none. Any job
of any run on `main` can write the repository's caches, and cargo trusts what a cache holds, so a cache would be a
way round review. Cargo downloads each crate and checks it against `Cargo.lock`.

Runs for two merges can publish out of order. `plan` refuses a build older than one already published, and `latest`
marks the greatest build number whoever finishes last. Nothing in lookingglass reads "latest": the updater will
compare build numbers.

`sign` is the only job that sees the key. It runs no cargo build, since build scripts run arbitrary code, and no
action from outside GitHub's own `actions` organisation. It never unpacks or runs what it signs. The minisign it uses
is downloaded by `scripts/minisign.sh` at a pinned version, checked against a pinned SHA-256 and then against the
signature its author publishes.

## What is verified, and where

| Check                                                            | `sign` | `publish` | `verify` |
| ---------------------------------------------------------------- | ------ | --------- | -------- |
| The signature is by a key in `src/release-keys.pub`, and names build N and the run's commit | yes | yes | yes |
| Each tarball matches its line in `SHA256SUMS`                    | writes it | yes    | yes      |
| Every entry is a plain file or directory under the tarball's own directory | no | yes | yes     |
| The unpacked binary runs and reports build N, unmodified         | no (`build` did, before packing) | no | yes |

The `publish` column is `attest` and `publish` alike: both run `scripts/release-verify.sh --no-run --commit <id>`.

`verify` runs after the release is public, so a failure there does not take the release back. If it fails, delete
the release and its tag (`gh release delete build-<N> --cleanup-tag`) and read the job's log.

`scripts/release-verify.sh --fetch <N> <target> <dir>` runs the same checks from any checkout, against the key file
in that checkout, so the checkout must hold the key's line (`git pull` on `main` first). Add `--commit <full id>` to
check the commit the signature names as well. `make test-release` checks the scripts themselves, with throwaway
keys and a stand-in binary.

## The maintainer's steps, once

Until these are done, every release run stops at `sign` with one line that says so, and publishes nothing. That
includes the run started by merging the pull request that added the workflow.

**1. Make the key pair,** on your own machine, with a passphrase. The key must be Ed25519: minisign 2 makes another
kind unless `-E` is given, and minisign 0.x has no `-E` and needs none.

```sh
# install minisign from your package manager, then, with <keys> a private directory (mode 700) outside any checkout:
minisign -G -E -p '<keys>/lookingglass-release.pub' -s '<keys>/lookingglass-release.key'
sed -n 2p '<keys>/lookingglass-release.pub'   # the public key: 56 characters that start with RW
```

Keep the passphrase in your password manager and a copy of the `.key` file somewhere that is not this machine.
Neither ever goes in the repository, a pull request, an issue or a chat with an agent.

**2. Make the `release` environment, for `main` only, with no reviewer.** GitHub creates an environment the first
time a workflow names one, with no rule at all, so this may be an update. Do it before step 3.

```sh
gh api -X PUT repos/eddieland/lookingglass/environments/release --input - <<'JSON'
{ "deployment_branch_policy": { "protected_branches": false, "custom_branch_policies": true } }
JSON
gh api -X POST repos/eddieland/lookingglass/environments/release/deployment-branch-policies \
  -f name=main -f type=branch
gh api repos/eddieland/lookingglass/environments/release/deployment-branch-policies \
  --jq '.branch_policies[] | "\(.type) \(.name)"'   # must print one line: branch main
```

**3. Store the key and its passphrase** as secrets of that environment. Environment secrets, not repository
secrets: a job on any other branch then cannot read them.

```sh
gh secret set MINISIGN_SECRET_KEY --env release --repo eddieland/lookingglass \
  <'<keys>/lookingglass-release.key'
gh secret set MINISIGN_PASSWORD --env release --repo eddieland/lookingglass   # asks for the passphrase
gh secret list --env release --repo eddieland/lookingglass
```

**4. Protect the `build-*` tags.** The tag is the only public link from a build number to a commit, and the
"Release tags" ruleset covers `v*` alone. This ruleset stops a tag being moved or deleted by anything but a
repository admin, who must still be able to delete a bad release's tag. It does not restrict creation: the
workflow's own token creates the tag.

```sh
gh api -X POST repos/eddieland/lookingglass/rulesets --input - <<'JSON'
{
  "name": "Build tags",
  "target": "tag",
  "enforcement": "active",
  "conditions": { "ref_name": { "include": ["refs/tags/build-*"], "exclude": [] } },
  "rules": [{ "type": "update" }, { "type": "deletion" }],
  "bypass_actors": [{ "actor_id": 5, "actor_type": "RepositoryRole", "bypass_mode": "always" }]
}
JSON
gh api repos/eddieland/lookingglass/rulesets --jq '.[] | "\(.name) \(.enforcement)"'   # lists: Build tags active
```

**5. Commit the public key,** by a pull request. Its merge changes `src/`, so it makes the first release. Fetch
first: `src/release-keys.pub` exists only once the pull request that added the workflow is on `main`. The lines are
chained, so a failure stops before anything is pushed.

```sh
git fetch origin &&
  git switch -c chore/release-key origin/main &&
  test -f src/release-keys.pub &&
  sed -n 2p '<keys>/lookingglass-release.pub' >>src/release-keys.pub &&
  git commit -am "chore(release): add the release signing key" &&
  git push -u origin chore/release-key &&
  gh pr create --fill
```

**6. Check the first release** once the run is green. N is the number in the run's `plan` job and in the tag. Run
this from a checkout that holds the key's line, so after `git switch main && git pull`.

```sh
gh release view build-<N> --repo eddieland/lookingglass
scripts/release-verify.sh --fetch <N> aarch64-apple-darwin "$(mktemp -d)"
```

To consider once a release has worked: GitHub's immutable releases (the repository's settings), which stop a
published release's files and tag from being changed by anyone. Nothing here has been tried with it on, and with
it a deleted release's tag name cannot be used again.

## When a run fails

| The run stops at | Because                                                       | Do                                         |
| ---------------- | ------------------------------------------------------------- | ------------------------------------------ |
| `plan`           | It is not on `main`, `build-<N>` already exists, or a later build is published | Nothing: that commit is released, or never will be |
| Any job, "never run again" | The run was started with "Re-run"                   | Run the workflow again as below            |
| `build`          | A target failed, or the binary did not report build N         | Fix it in a pull request; its merge releases |
| `sign`, "no signing key" | The secrets are missing                               | Steps 2 and 3, then run the workflow again |
| `sign`, "no public key"  | `src/release-keys.pub` holds no key                   | Step 5                                     |
| `sign`, "could not sign" | The passphrase or the key secret is wrong             | Step 3 again                               |
| `sign`, "are not a pair" | The secret is not the pair of a committed key         | Step 3 with the right key, or step 5       |
| `attest`         | The signature or a tarball failed the second check, or GitHub refused | Read the log; nothing was published |
| `publish`, before "Check where the tag points" | The third check failed, the tag appeared during the run, or GitHub refused | Read the log; if a release was half made, delete it and its tag |
| `publish`, "Check where the tag points" | The tag is not at the commit that was built | Delete the release and its tag; find out who made the tag |
| `latest`         | GitHub refused, or the list could not be read                 | `gh release edit build-<N> --latest` for the greatest N |
| `verify`         | What was published does not check out                         | Delete the release and its tag; read the log |
| `pin`            | The pin is already at or past N, the branch exists, or GitHub refused | Read the log; the branch can be pushed by hand ("The pin") |

To try again: `gh workflow run release.yml --ref main`. It builds `main` as it is now, and works only while that
commit has no release.

Never use "Re-run" on a release run, old or new. A re-run keeps the commit the run began with, and that commit's
workflow, scripts and key file, so re-running an old failed run (every run before the key was set up is one) would
publish a stale build. `plan`, `sign`, `attest`, `publish` and `pin` each stop on a second attempt.

## The pin

Until the updater exists, the box takes a build only from `lib/versions.sh` (rust.md, "Until the updater exists").
After `verify` has passed on both platforms, `pin` writes the build number, the commit and each tarball's SHA-256
into a copy of main's `lib/versions.sh` with `scripts/release-pin.sh`, and pushes it as the one commit of a branch
`release/pin-build-<N>` off main. The commit is made through GitHub's API, so it is signed by GitHub. Only the
newest build does this, and it deletes the pin branches of older builds, which closes their pull requests.

It does not open the pull request. One opened with the run's own token would start no workflow: neither CI nor
any required check would run, and the pull request could never merge. The run's summary gives the command for the
maintainer to run:

```sh
gh pr create -R eddieland/lookingglass --head release/pin-build-<N> --title 'chore(release): pin build <N>' --body '…'
```

The merge changes no input of the binary, so it publishes nothing. On a box, `git pull && ./lookingglass restart`
then fetches the new build. To push a branch by hand instead, run `scripts/release-pin.sh lib/versions.sh <N>
<commit> <SHA256SUMS> x86_64-unknown-linux-musl aarch64-apple-darwin` on a branch off main, with the `SHA256SUMS` of
that release, after `scripts/release-verify.sh --fetch` has passed for it.

## Rotation

The key file holds two keys at most. The updater will accept a release signed by either, so a new key is brought in
by a release the old key signed.

1. Make a new pair (step 1, with new file names).
2. A pull request adds the new public key on a line under the old one. Its release is signed by the old key, and
   every binary from it on trusts both.
3. Once every box runs that build or a later one, replace both secrets with the new key and passphrase (step 3).
4. A pull request removes the old line. Its release is the first the new key signs, and `sign` checks it against the
   new key alone.

Out of order, nothing bad is published: if the old line goes before the secrets change, `sign` stops with "are not a
pair". A box that missed every release between steps 2 and 4 cannot follow, and is reinstalled from a pin.

## A lost or leaked key

There is no automatic path. Set `AUTO_UPDATE=off` on every box. Delete both secrets
(`gh secret delete MINISIGN_SECRET_KEY --env release --repo eddieland/lookingglass`, and the same for
`MINISIGN_PASSWORD`) and any release made after the leak. Then make a new pair, replace the line in
`src/release-keys.pub` by a pull request, and reinstall each box from the pin that follows (`install.sh`), since no
running binary trusts the new key.

The signature guards the download only. It says a release came from this repository's `main` through this workflow
and was not swapped afterwards; it says nothing about files changed on the box itself (rust.md, "The signing key").
