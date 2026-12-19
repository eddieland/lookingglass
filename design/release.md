# Releases and the signing key

How a lookingglass release is made, what is signed, and the steps that are Eddie's: making the key, storing it,
rotating it. [rust.md](rust.md) holds the reasons ("Distribution and trust"); this is the guide to what
`.github/workflows/release.yml` and `scripts/release-*.sh` do.

Nothing on the box uses a release yet. The pin and the verified fetch are the next pull request, and the updater
that compiles the public key in comes later (rust.md, PR 4 and PR 15).

## What a release is

A push to `main` that changes `Cargo.toml`, `Cargo.lock`, `build.rs`, `rust-toolchain.toml`, `.cargo/`, `src/` or
`share/` starts the workflow. Those are the paths `build.rs` counts as the binary's inputs, plus `share/`, which is
packed beside the binary once it exists. A merge that touches none of them publishes nothing.

The release is tagged `build-<N>`, where N is the count of commits on `main` at the commit it was built from: the
number `lookingglass version` prints. The tag has a prefix because a bare number can be read as the start of a commit
id. It holds:

| File                                    | What it is                                                            |
| --------------------------------------- | --------------------------------------------------------------------- |
| `lookingglass-<N>-<target>.tar.gz`      | One per target: a directory of the same name with the binary (and `share/`) |
| `SHA256SUMS`                            | The SHA-256 of each tarball                                           |
| `SHA256SUMS.minisig`                    | A minisign signature of `SHA256SUMS`, with the trusted comment `lookingglass build=<N> commit=<id>` |

The targets are `aarch64-apple-darwin` and `x86_64-unknown-linux-musl`. GitHub also stores a build-provenance
attestation for the tarballs and `SHA256SUMS`.

## The jobs

```text
plan ──> build (linux musl) ──┐
     └─> build (macOS arm64) ─┴─> sign ──> publish ──> verify (linux), verify (macOS)
```

| Job       | Does                                                                              | Can                          |
| --------- | --------------------------------------------------------------------------------- | ---------------------------- |
| `plan`    | Counts the commits; stops unless the run is on `main` and `build-<N>` does not exist | Read the repository       |
| `build`   | Builds the release profile and packs the tarball; refuses a binary that does not report build N from unmodified sources | Read the repository |
| `sign`    | Hashes the tarballs into `SHA256SUMS`, signs it, verifies the signature against `src/release-keys.pub` | Read the repository; read the `release` environment's secrets |
| `publish` | Verifies the signature and every tarball again, attests, creates the release and its tag | Write contents and attestations |
| `verify`  | Downloads the published files with `curl` and no token, verifies them, unpacks, runs `version` | Read the repository |

Each job needs the one before it. A target that does not build, a missing key, or a signature that does not verify
against the committed public key means `publish` never starts.

`sign` is the only job that sees the key. It runs no cargo build, since build scripts run arbitrary code, and no
action from outside GitHub's own `actions` organisation. It never unpacks or runs what it signs. The minisign it uses
is downloaded by `scripts/minisign.sh` at a pinned version, checked against a pinned SHA-256 and then against the
signature its author publishes.

## What is verified, and where

| Check                                                            | `sign` | `publish` | `verify` |
| ---------------------------------------------------------------- | ------ | --------- | -------- |
| The signature is by a key in `src/release-keys.pub`, and names build N | yes | yes    | yes      |
| Each tarball matches its line in `SHA256SUMS`                    | writes it | yes    | yes      |
| Every entry is a plain file or directory under the tarball's own directory | no | yes | yes     |
| The unpacked binary runs and reports build N, unmodified         | no (`build` did, before packing) | no | yes |

`verify` runs after the release is public, so a failure there does not take the release back. If it fails, delete
the release and its tag (`gh release delete build-<N> --cleanup-tag`) and read the job's log.

`scripts/release-verify.sh --fetch <N> <target> <dir>` runs the same checks from any checkout, against the key file
in that checkout. `make test-release` checks the scripts themselves, with throwaway keys and a stand-in binary.

## Eddie's steps, once

Until these are done, every release run stops at `sign` with one line that says so, and publishes nothing. That
includes the run started by merging the pull request that added the workflow.

**1. Make the key pair,** on your own machine, with a passphrase. The key must be Ed25519: minisign 2 makes another
kind unless `-E` is given, and minisign 0.x has no `-E` and needs none.

```sh
brew install minisign
mkdir -p ~/.minisign && chmod 700 ~/.minisign
minisign -G -E -p ~/.minisign/lookingglass-release.pub -s ~/.minisign/lookingglass-release.key
sed -n 2p ~/.minisign/lookingglass-release.pub   # the public key: 56 characters that start with RW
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
  <~/.minisign/lookingglass-release.key
gh secret set MINISIGN_PASSWORD --env release --repo eddieland/lookingglass   # asks for the passphrase
gh secret list --env release --repo eddieland/lookingglass
```

**4. Commit the public key,** by a pull request. Its merge changes `src/`, so it makes the first release.

```sh
git switch -c chore/release-key origin/main
sed -n 2p ~/.minisign/lookingglass-release.pub >>src/release-keys.pub
git commit -am "chore(release): add the release signing key"
git push -u origin chore/release-key && gh pr create --fill
```

**5. Check the first release** once the run is green. N is the number in the run's `plan` job and in the tag.

```sh
gh release view build-<N> --repo eddieland/lookingglass
scripts/release-verify.sh --fetch <N> aarch64-apple-darwin "$(mktemp -d)"
```

Optional, in the repository's rules: a tag ruleset for `build-*` that restricts updates and deletions, so a
published tag cannot be moved. Do not restrict creation: the workflow's own token creates the tag.

## When a run fails

| The run stops at | Because                                                       | Do                                         |
| ---------------- | ------------------------------------------------------------- | ------------------------------------------ |
| `plan`           | It is not on `main`, or `build-<N>` already exists            | Nothing: that commit is released, or never will be |
| `build`          | A target failed, or the binary did not report build N         | Fix it in a pull request; its merge releases |
| `sign`, "no signing key" | The secrets are missing                               | Steps 2 and 3, then run the workflow again |
| `sign`, "no public key"  | `src/release-keys.pub` holds no key                   | Step 4                                     |
| `sign`, "could not sign" | The passphrase or the key secret is wrong             | Step 3 again                               |
| `sign`, "are not a pair" | The secret is not the pair of a committed key         | Step 3 with the right key, or step 4       |
| `publish`        | The signature or a tarball failed the second check, or GitHub refused | Read the log; nothing was published |
| `verify`         | What was published does not check out                         | Delete the release and its tag; read the log |

To run the workflow again for the same commit: `gh workflow run release.yml --ref main`. It works only while `main`
is still at a commit with no release.

## Rotation

The key file holds two keys at most. The updater will accept a release signed by either, so a new key is brought in
by a release the old key signed.

1. Make a new pair (step 1, with new file names).
2. A pull request adds the new public key on a line under the old one. Its release is signed by the old key, and
   every binary from it on trusts both.
3. Once the box runs that build or a later one, replace both secrets with the new key and passphrase (step 3).
4. A pull request removes the old line. Its release is the first the new key signs, and `sign` checks it against the
   new key alone.

Out of order, nothing bad is published: if the old line goes before the secrets change, `sign` stops with "are not a
pair". A box that missed every release between steps 2 and 4 cannot follow, and is reinstalled from a pin.

## A lost or leaked key

There is no automatic path. Set `AUTO_UPDATE=off` on the box. Delete both secrets
(`gh secret delete MINISIGN_SECRET_KEY --env release --repo eddieland/lookingglass`, and the same for
`MINISIGN_PASSWORD`) and any release made after the leak. Then make a new pair, replace the line in
`src/release-keys.pub` by a pull request, and reinstall the box from the pin that follows (`install.sh`), since no
running binary trusts the new key.

The signature guards the download only. It says a release came from this repository's `main` through this workflow
and was not swapped afterwards; it says nothing about files changed on the box itself (rust.md, "The signing key").
