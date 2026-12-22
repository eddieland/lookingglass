# Collectors

Always-on checks. `../build.sh` runs every executable regular file in this directory in name order, skipping any name
that ends in `.md`, and gives each one `LG_COLLECTOR_TIMEOUT` seconds (default 10).

A collector is a `#!/bin/sh` script that prints one JSON object with `printf` and exits 0:

```json
{ "id": "disk", "group": "box", "label": "Disk", "state": "ok", "value": 81, "unit": "% free" }
```

| Key      | Required | Allowed                                                                      |
| -------- | -------- | ---------------------------------------------------------------------------- |
| `id`     | yes      | `^[a-z][a-z0-9_]{0,31}$`; the file name without its number, `-` as `_`       |
| `group`  | yes      | `box`, `services`, `portal` or `optional`                                                |
| `label`  | yes      | `^[A-Za-z][A-Za-z0-9 ]{0,31}$`                                               |
| `state`  | yes      | `ok`, `warn` or `fail`                                                       |
| `value`  | no       | a number, or one word from a fixed list in the script (`^[a-z][a-z_]{0,23}$`) |
| `unit`   | no       | `^[a-z%][a-z% ]{0,15}$`                                                      |
| `at`     | no       | the ISO-8601 UTC time the value refers to (`2026-12-18T14:00:00Z`)           |
| `reason` | no       | `^[a-z_]{1,24}$`                                                             |

A collector with a row for each of several things prints `{"rows": [...]}` instead, with up to 32 such objects or none.
A row that breaks a rule is left out and named in the build log.

`../aggregate.mjs` drops every other key and every value that does not match. A collector that exits non-zero, runs
out of time, prints more than 64 KB or prints anything but one object with the four required keys becomes one
`unknown` row with the reason `exit`, `timeout` or `bad_json`; the other rows are not affected.

States, timestamps and counts only. A collector never prints text it read from mail, a digest, a note or any other
file: it counts, or it picks a word from its own list.

The environment holds the config keys, `LG_ROOT` and `LG_STATE`. Source `$LG_ROOT/lib/util.sh` for `lg_iso`,
`lg_mtime`, `lg_disk` and the other helpers. Standard error goes to the build log, not to the page.
