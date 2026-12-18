# Optional collectors

Checks that run only when named in `OPTIONAL_COLLECTORS` (space-separated, in that order), after the always-on ones.
Same contract as [`../collectors/`](../collectors/README.md), with `"group": "optional"`. A name that is listed but
has no executable file here shows as an `unknown` row with the reason `missing`.

| Name          | Reads                               | Reports                                                              |
| ------------- | ----------------------------------- | -------------------------------------------------------------------- |
| `vault-git`   | git metadata of `VAULT_PATH`        | time of the last successful fetch or commit; `warn` after `VAULT_SYNC_WARN_HOURS` |
| `status-file` | checkbox lines in `STATUS_FILE`     | the number of open items and the file's modification time            |

Neither reports a file name, a commit subject or a line of text.
