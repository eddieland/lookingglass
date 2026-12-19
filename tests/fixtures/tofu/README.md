# OpenTofu fixtures

Input for the `/tofu` feature's tests. The format is [features/tofu/SCHEMA.md](../../../features/tofu/SCHEMA.md).
Every name here is invented: the root is `example-root`, its resources are `terraform_data` from a throwaway
OpenTofu 1.13.11 root with state and plan encryption on, and nothing comes from a real repository. Two documents
(`07` and `08`) are written by hand in the same shape, for cases that tofu cannot be made to produce at will.

## `drop/`: what the portal reads

A drop directory as the real exporter wrote it (`ci/test/fixtures.sh` in the GitHub-settings repo, which runs
`ci/export.sh` over the documents in `raw/` with fixed times). Point the collector at it.

| Run file in `drop/example-root/runs/` | What it is                                                                 |
| ------------------------------------- | -------------------------------------------------------------------------- |
| `20261216T091000Z-drift-1111111`      | a drift run with no differences: `ok`, no resources                        |
| `20261217T150000Z-plan-aaaaaaa`       | a plan on pull request 26 with every kind of action: create, update, delete, both replace orders, forget, an import, an import that also changes, a module, `count` and `for_each` addresses; sensitive and unknown values |
| `20261217T151500Z-apply-bbbbbbb`      | the apply of that plan: `ok`, the same resources, with the values the plan could not know read from the state after it (`raw/state.show.json`) |
| `20261217T160000Z-plan-ccccccc`       | a failed plan on pull request 27: `failed`, no resources                   |
| `20261217T170000Z-plan-ddddddd`       | sensitive and unknown values: a wholly sensitive attribute, a sensitive leaf beside plain ones, unknown leaves, an unknown list item |
| `20261217T180000Z-plan-eeeeeee`       | oversized: 522 resources (500 kept), one with 252 attributes (200 kept), one 3 000 character value (2 000 kept), a map key that needs quoting in its path; `truncated` is true |
| `20261217T190000Z-plan-fffffff`       | copies and names: unmarked copies of sensitive values (a string, a short one, a number, one inside JSON text, a map key, an instance key) and unmarked values under names such as `api_key`, all hidden; beside them a ruleset whose `enforcement` goes to `disabled`, shown |
| `20261217T193000Z-plan-abcabca`       | shapes: an integer past 2^53 (`before_as`/`after_as` `number`), an emptied object and an emptied list |
| `20261218T091000Z-drift-bbbbbbb`      | a drift run with 3 differences: `changes`                                  |

`drop/example-root/state.json` is the state summary after the last of them: 13 resources of one type, serial 2,
the last apply `ok`, the last drift `changes` with `differing` 3.

Not here, for the portal's own tests to make: hostile input (a link in place of a file or directory, a file that is
not JSON, one over the size limit, a `root` or `id` that disagrees with its path, values that carry markup).

## `raw/`: what the exporter read

The `tofu show -json <planfile>` document behind each run (`0N-*.plan.json`), and the state as `tofu state pull`
(`state.pull.json`, which the exporter reads for `state.json`) and as `tofu show -json` (`state.show.json`, which it
reads after an apply for the values the plan could not know) print it.
They are here so that a test can prove what must never reach a page. These strings are in `raw/` and in no file
under `drop/`:

| String                 | Where it is in `raw/`                                                              |
| ---------------------- | ---------------------------------------------------------------------------------- |
| `SENSITIVE-MARKER`     | a sensitive variable, a value built from it, and a `sensitive()` literal; also in `terraform_data.output`, where OpenTofu does not mark it |
| `UNMARKED-DENY-MARKER` | not marked sensitive, under keys named `client_secret` and `webhook_shared_secret` |
| `dummy-passphrase`     | the encryption passphrase, which OpenTofu writes in clear under `variables`        |
| `COPYMARK`, `CM41`, `99900001` | sensitive variables in `07` (a string, a 4-character string, a number) and their unmarked copies |
| `NAMEMARK`             | in `07`, not marked sensitive: under `api_key`, `authorization`, `pem`, `key` and the like, in a PEM block and in URLs with a user name or a query string |

All of them are dummies made for this purpose. A portal test should assert that none of them appears in anything it
builds from `drop/`, and may feed a `raw/` document to the collector as a file that is not a run summary.
