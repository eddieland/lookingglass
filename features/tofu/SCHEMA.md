# OpenTofu drop directory, schema 1

The contract between the exporter and the `/tofu` pages. The exporter runs in another account, at the end of each
plan, apply and drift run of an OpenTofu root, and writes summaries into a shared drop directory. The portal only
reads that directory. The design is in [design/visibility.md](../../design/visibility.md), "OpenTofu state and
plans".

The first exporter is `ci/export.sh` in the GitHub-settings repo, with the filters `ci/export-run.jq` and
`ci/export-state.jq`. Samples of everything below, written by that exporter, are in
[tests/fixtures/tofu](../../tests/fixtures/tofu).

Depth, on Eddie's word (2026-12-18, "Pretty deep. Access isn't my concern."): every attribute that changes is listed
with its value before and after. There is no allow-list. Two kinds of value are never written: those OpenTofu marks
sensitive, and those that match the exporter's own rules in "What the exporter removes". The files are readable by
every account on the box.

## Layout

```text
<drop>/                                     default: /Users/Shared/lookingglass/tofu
  <root>/                                   one directory per OpenTofu root
    state.json                              the latest state summary
    runs/
      <YYYYMMDD>T<HHMMSS>Z-<kind>-<commit>.json    one file per run
```

- `<root>` is a short name for the OpenTofu root, by default the repository's name: `^[a-z0-9][a-z0-9._-]{0,63}$`.
- A run file's name is its `id` plus `.json`: `^[0-9]{8}T[0-9]{6}Z-(plan|apply|drift)-[0-9a-f]{7}\.json$`. The time
  is UTC, so names sort by time. Newest first is the names sorted in reverse.
- The exporter keeps the newest 50 run files of a root and deletes older ones. It only deletes files whose names
  match the pattern.
- Every file is written to a temporary name in the same directory (`.tmp.*`) and renamed into place, so a reader
  sees a whole file or none. Names that start with a dot are not part of the contract: skip them.
- Files are mode 644 and directories 755, owned by the exporting account. A run file is at most 1 MiB (1 048 576
  bytes) and `state.json` at most 64 KiB. Each file is one JSON object on one line, UTF-8.
- An exporter that finds no drop directory, or cannot write to it, writes nothing. A missing `<root>`, a missing
  `state.json` and an empty `runs/` are all normal.
- An exporter writes only into a drop directory that is its own account's, that no other account can write to, and
  whose parent is root's (or its own) and equally closed. The default lives under `/Users/Shared`, which every
  account can write to: a directory somebody else made there first could hold links where the files go. Its
  temporary files get names nobody can guess, and a name that exists is never opened.

## What the portal must still do

The exporter is in another account, and nothing in the drop directory is trusted. The collector treats it as hostile
input (the design note's words):

- read regular files only: no links followed, for `<root>`, `runs/` or a file; check the size before reading;
- take a file only if its name matches the pattern, it parses, `schema` is `1`, and `root` and `id` agree with the
  directory and file name; drop it otherwise, without showing why;
- check every field against the "Allowed" column below and drop what does not match; ignore keys it does not know;
- treat every string as text to escape: `address`, `module`, `path`, `before` and `after` hold whatever a provider
  or a configuration put there, including quotes, angle brackets and control characters;
- **`run_url`: show it as text, or not at all. Never make it a link.** It names another host, and the portal's
  pages link nowhere outside themselves. The exporter only writes it when it matches the pattern below, but the
  portal checks again.

## Run file

`<drop>/<root>/runs/<id>.json`. All keys are always present.

| Key               | Type            | Allowed                                                                              |
| ----------------- | --------------- | ------------------------------------------------------------------------------------ |
| `schema`          | integer         | `1`                                                                                  |
| `root`            | string          | the directory name, `^[a-z0-9][a-z0-9._-]{0,63}$`                                    |
| `id`              | string          | the file name without `.json`                                                        |
| `kind`            | string          | `plan`, `apply` or `drift`                                                           |
| `result`          | string          | `ok`, `changes` or `failed`; see below                                               |
| `at`              | string          | when the export ran, ISO-8601 UTC to the second: `2026-12-18T09:10:00Z`              |
| `commit`          | string          | seven lower-case hex characters; `0000000` when the exporter did not know it         |
| `pr`              | integer or null | the pull request number, for a plan on a pull request                                |
| `run_url`         | string or null  | `^https://github\.com/[A-Za-z0-9._-]{1,100}/[A-Za-z0-9._-]{1,100}/actions/runs/[0-9]{1,20}$` |
| `tofu_version`    | string or null  | `^[0-9]+\.[0-9]+\.[0-9]+[-+.0-9A-Za-z]{0,40}$`                                       |
| `counts`          | object          | `add`, `change`, `destroy`, `import`, `forget`: non-negative integers                |
| `resources_total` | integer         | how many resources the run changes, before any cap                                   |
| `truncated`       | boolean         | true when anything in this file was cut: resources, attributes or a value            |
| `resources`       | array           | at most 500 entries, in OpenTofu's order (by address)                                |

`result`:

| `kind`  | `ok`                                  | `changes`                          | `failed`                         |
| ------- | ------------------------------------- | ---------------------------------- | -------------------------------- |
| `plan`  | the plan ran and changes nothing      | the plan ran and changes resources | the plan did not complete        |
| `drift` | GitHub matches the configuration      | it differs; `resources` says where | the plan did not complete        |
| `apply` | the apply finished; `resources` is what it applied | never                 | the plan or the apply did not complete |

A failed run has `"resources": []`, `"resources_total": 0` and every count `0`, whatever was planned: no plan text
and no error text is ever exported, so the page shows `failed` and nothing more. A failed apply may have changed some
resources before it stopped; the next drift run shows what is left.

`commit` is the commit the workflow checked out. For a plan on a pull request that is GitHub's merge commit for the
pull request, the same seven characters the plan comment on the pull request shows.

`counts` are over every resource of the run, capped or not, and match OpenTofu's own summary line: a replace counts
once under `add` and once under `destroy`; `import` counts resources that are imported, whether or not they also
change.

### `resources[]`

One entry per resource instance whose planned action is not `no-op`.

| Key               | Type           | Allowed                                                                              |
| ----------------- | -------------- | ------------------------------------------------------------------------------------ |
| `address`         | string         | OpenTofu's address, at most 300 characters: `github_repository.this`, `module.repo["a"].github_branch.x[0]` |
| `mode`            | string         | `managed` or `data`                                                                  |
| `type`            | string         | the resource type, at most 100 characters; expect `^[a-z][a-z0-9_]*$`                |
| `name`            | string         | the resource name, at most 100 characters; expect `^[A-Za-z_][A-Za-z0-9_-]*$`        |
| `module`          | string or null | the module's address (`module.repo["a"]`), or null in the root module                |
| `actions`         | array          | one or two of `create`, `update`, `delete`, `replace`, `read`, `import`, `forget`    |
| `replace_order`   | string or null | `delete_then_create` or `create_then_delete` when `actions` has `replace`, else null |
| `reason`          | string or null | OpenTofu's `action_reason`, `^[a-z_]{1,80}$`: `replace_because_cannot_update`, `delete_because_no_resource_config`, ... |
| `attrs_total`     | integer        | how many attributes change, before the cap                                           |
| `attrs_truncated` | boolean        | true when `attrs` holds fewer than `attrs_total`                                     |
| `attrs`           | array          | at most 200 entries, sorted by path within each object                               |

`actions` is OpenTofu's action list with two changes. OpenTofu's `["delete","create"]` and `["create","delete"]`
both become `["replace"]`, and `replace_order` keeps which came first. When the resource is being imported,
`import` comes first, followed by what else happens to it: `["import"]` alone for an import that changes nothing
(OpenTofu's `no-op` with `importing`), `["import","update"]` for one that also changes. `no-op` never appears.

Seen from a real OpenTofu 1.13 plan: `create`, `update`, `delete`, both replace orders, `forget` (a `removed` block
with `destroy = false`), and both import forms. `read` (a data source read during apply) is passed through but was
not produced in the spike.

### `attrs[]`

One entry per leaf value that differs between the resource before and after. Unchanged attributes are not listed.

| Key         | Type                             | Allowed                                                              |
| ----------- | -------------------------------- | -------------------------------------------------------------------- |
| `path`      | string                           | where the value is, at most 300 characters; see below                |
| `before`    | string, number, boolean or null  | the value now; a string is at most 2 000 characters                  |
| `after`     | string, number, boolean or null  | the value after the apply; a string is at most 2 000 characters      |
| `sensitive` | boolean                          | true: the exporter removed the value; `before` and `after` are null  |
| `unknown`   | boolean                          | true: the value after is not known until the apply; `after` is null  |
| `truncated` | boolean                          | true: `path`, `before` or `after` was cut at its limit               |
| `cut`       | array, only when `truncated`     | which were cut: any of `path`, `before`, `after`                     |
| `before_as` | string, only when it applies     | `number`, `object` or `list`: what the text in `before` stands for   |
| `after_as`  | string, only when it applies     | the same for `after`                                                 |

The first six keys are always present. The last three are there only when they say something, and a reader that does
not know them loses nothing but the wording: it shows the text as a string.

`path` is the attribute name, then one segment per level: `.name` for an object key or a nested block's attribute,
`[3]` for a position in a list, set or repeated block, and `["any text"]` (JSON string quoting) for a map key that is
not a plain name (`^[A-Za-z_][A-Za-z0-9_-]*$`). Examples: `visibility`, `topics[2]`, `pages[0].source.branch`,
`labels["needs: triage"]`.

How to read `before` and `after`:

- `null` on one side means the value is absent or null there. A create has `before` null on every entry; a delete or
  a forget has `after` null on every entry.
- A list, set or repeated block is compared by position. Adding one item in the middle of a list shows every later
  position as changed. A set is written in the order OpenTofu prints it.
- An empty list or object that replaces a value, or is replaced by one, is written as the text `[]` or `{}`, with
  `before_as` or `after_as` set to `list` or `object`, so that it cannot be taken for a string that reads `{}`. No
  other value is ever JSON text: lists and objects are always taken apart into their leaves.
- An integer past 2^53 is written as its digits in a string, with `before_as` or `after_as` set to `number`: a JSON
  reader that keeps numbers as doubles would round it, and two values that differ would read the same. This needs
  jq 1.7 in the exporter (macOS ships it); jq 1.6 has already rounded the number when the filter sees it.
- `unknown: true` is OpenTofu's "known after apply". In an apply's run, the exporter reads the state after the
  apply (`tofu show -json`) and compares each resource the plan left a value unknown in with what the state now
  holds, under the marks of both: the values are there, `unknown` is false, and a value that turned out the same
  is not listed. An apply keeps `unknown: true` only where the state could not be read or does not hold the
  resource; an exporter older than this one never reads it. When a whole object or list is unknown after, each leaf it had
  before is listed with its `before` value and `after` null; when there was nothing before, there is one entry for
  the attribute itself. An entry with `unknown: true` is listed even where the value may turn out the same.
- `sensitive: true` entries are listed only when the value changes (or is unknown after). The page shows the word
  "sensitive" in place of both values. `sensitive` and `unknown` can both be true.

## What the exporter removes

All of this happens in the exporting account, in the filter, before a file exists.

1. **Values OpenTofu marks sensitive.** `before_sensitive` and `after_sensitive` in the plan mirror the shape of the
   values. Where either says `true`, for a leaf or a whole subtree, the entry is one line at that path with both
   values null and `sensitive: true`.

2. **Values under a denied name or in a denied shape, marked or not.** Any object key in the path that contains,
   in any letter case, one of `secret`, `token`, `password`, `passphrase`, `credential`, `private_key`,
   `encrypted_value`, `plaintext_value`, `api_key`, `access_key`, `authorization`, `pem`, `dsn` or
   `connection_string` (with `-`, `_` or nothing between the words), or that is exactly `key` or `auth`, is treated
   as sensitive, with everything below it. So is any string that holds a PEM block (`-----BEGIN`) or a URL with a
   user name or a query string. This is belt and braces, and it over-matches on purpose: an attribute such as
   `secret_scanning` reads "sensitive" although its value is only `enabled`. Left off the list on purpose, because
   they would hide settings that matter here: `cert`, `signature` (`required_signatures`) and `key` or `auth` inside
   a longer name (`deploy_keys_enabled`, `commit_author_email_pattern`).

3. **Copies of values OpenTofu marks sensitive.** Every string, number and map key that rule 1 removed anywhere in
   the plan, and the value of every variable declared sensitive, is collected. A copy is then removed the same way
   wherever it turns up: in another value, as a map key in a `path` (the key reads `["(sensitive)"]`), or as an
   instance key in an `address` or a `module` (the same placeholder). The spike showed why: OpenTofu does not mark
   every copy (see below). How a copy is recognised:
   - a text of 6 characters or more: any string that contains it, as it is or as a JSON string escapes it (so a
     multi-line secret inside a `jsonencode()` value is caught), and any number equal to it;
   - a text of 4 or 5 characters: only a value equal to it. Looking for `main` inside other strings would hide
     half the plan;
   - shorter texts, `true`, `false` and `null` are not looked for at all.

   Values that rule 2 hid for their name alone are **not** collected: they are often plain words, and collecting
   them made `"disabled"` under `secret_scanning` hide a ruleset's `enforcement` going to `disabled`.

   Not caught: a copy that was changed on the way (another letter case, base64, a hash), and a copy shorter than
   4 characters. A sensitive block that holds an ordinary word of 4 characters or more (`json`, `enabled`) hides
   that word where it is a whole value elsewhere, and, from 6 characters, wherever it appears.

4. **Everything that is not a changed attribute.** The plan's `variables`, `configuration`, `prior_state`,
   `planned_values` and output changes, the state's attribute values, outputs and lineage, and every line OpenTofu
   printed, are never read into a file.

What the spike showed (OpenTofu 1.13.11, state and plan encrypted with `pbkdf2` and `aes_gcm`, `enforced = true`):

- `tofu show -json <planfile>` on an encrypted plan file prints the plan in clear. So does `tofu show -json` and
  `tofu state pull` for the state. Encryption protects the files, not what the commands print.
- That JSON holds every variable's value in clear under `variables`, sensitive ones included. For the
  GitHub-settings root that is the state passphrase itself. Hence rule 4.
- A value copied from a sensitive one can lose its mark: `terraform_data.output` held the sensitive input in clear,
  with nothing in `before_sensitive`, and `tofu plan` printed it in its own text output. Hence rule 3.
- `after_unknown`, `before_sensitive` and `after_sensitive` are sparse: `{}` where nothing is marked, `true` for a
  whole subtree, `false` where the value itself is null. An unknown key is missing from `after` altogether.
- A failed plan leaves no plan file, so there is nothing to summarise: hence a failed run with no resources.

## Caps

| What                                   | Limit                | What marks the cut                                   |
| -------------------------------------- | -------------------- | ---------------------------------------------------- |
| A string in `before` or `after`        | 2 000 characters     | `truncated: true` on the entry, and its name in `cut` |
| `path`, `address`, `module`            | 300 characters       | `truncated: true` and `cut` on the entry (`path` only) |
| Attributes of one resource             | 200                  | `attrs_truncated: true`, and `attrs_total`           |
| Resources of one run                   | 500                  | `truncated: true` on the run, and `resources_total`  |
| The run file                           | 1 000 000 bytes      | `truncated: true` on the run                         |

The top-level `truncated` is true when any of these cut anything. When a file would still be over the byte limit, the
exporter tightens the caps in steps until it fits: 50 attributes and 200 characters; then 200 resources, 20
attributes and 80 characters; then 100 resources with no attributes; then no resources at all. `counts`,
`resources_total` and `attrs_total` always tell the whole story.

## State file

`<drop>/<root>/state.json`. Rewritten after every run. All keys are always present.

| Key               | Type            | Allowed                                                                          |
| ----------------- | --------------- | -------------------------------------------------------------------------------- |
| `schema`          | integer         | `1`                                                                              |
| `root`            | string          | the directory name                                                               |
| `at`              | string          | when this file was written, ISO-8601 UTC                                         |
| `current`         | boolean         | false: this run could not read the state; the four keys below are from the last run that could |
| `serial`          | integer or null | the state's serial number                                                        |
| `serial_at`       | string or null  | when the exporter first saw this serial: close to when the state last changed    |
| `tofu_version`    | string or null  | the OpenTofu version that wrote the state                                        |
| `resources_total` | integer or null | managed resource instances in the state                                          |
| `by_type`         | object          | resource type (`^[a-z][a-z0-9_]{0,99}$`) to instance count; at most 200 types    |
| `last_apply`      | object or null  | `{at, result, id}` of the newest apply run                                       |
| `last_drift`      | object or null  | `{at, result, id, differing}` of the newest drift run                            |

`result` and `id` are as in a run file; `id` names the run file, which may already have been pruned. `differing` is
that run's `resources_total`: how many resources differed. `last_apply` and `last_drift` are carried from one
`state.json` to the next, so they survive pruning. Nulls are normal before the first run of a kind, and
`serial`, `tofu_version` and `resources_total` are null when no run has yet been able to read the state.

Not in the file, by rule: lineage, outputs, resource names or addresses, attribute values, raw text, error text.

## What the pages do with it

Not part of the contract, but what it was built for. The design note's section "`/tofu` as built" has the detail.

- `/tofu`: per root, the state panel (last drift check with `differing`, last apply, last plan, resource and type
  counts, serial and `serial_at`), then the runs, newest first (kind, pull request, commit, counts, time), then the
  resources by type from `state.json`.
- The feature's state, which is also what `/status` and the landing page show when the `tofu` status check is on:
  `fail` when the newest apply failed; `warn` when the newest drift run found differences or did not finish, when
  nothing has run for 48 hours, when no drift run has for 48 hours whatever else ran, or when the drop directory
  cannot be listed; `unknown` when nothing has been exported yet. A failed plan on a pull request is `fail` on its
  own row only. A root with no runs has no say while another root has some.
- A run's own badge: `fail` when it did not finish, `warn` for a drift run that found differences. A plan or an
  apply that finished reads "Changes" when it changes resources and "Destroys" or "Destroyed" when it removes any,
  in a badge with no state colour; only a run that changes nothing reads "OK".
- `/tofu/run?root=<root>&id=<id>`: one panel per entry of `resources`, with its address, actions and `attrs`, what
  is destroyed or replaced first. A run of more than 50 resources opens as an index, one line a resource. An entry
  with `sensitive` reads "sensitive"; with `unknown`, "known after apply" on a plan or a drift run and "set by the
  apply" on an apply, whose exporter could not read the value from the state. A string is shown in
  quotes with its line breaks; one that is compact JSON is laid out over lines. Where `truncated` or
  `attrs_truncated` is true the page says so beside the path and at the end of the value that was cut, with the
  totals.
- The portal checks every file again (the list under "What the portal must still do"), removes values again by the
  names and shapes of rule 2, and drops a run whose `at` is not the time in its `id`.
- `/tofu.json`: the page's data, like `/status.json`. The box's own check of this feature (the setup repo's R13.4)
  expects an object with `generated_at` (ISO-8601 UTC) and `interval` (seconds), generated within three intervals,
  that holds the newest run's `id` as a string somewhere in it.

## Changing this

A change that a reader of schema 1 would misread needs `"schema": 2` and a portal that reads both for a while. New
optional keys do not: the portal ignores keys it does not know. The filters, their test (`ci/test/export.sh` in the
exporter's repo), this file and the fixtures change together.
