# Visibility: sessions, and what else the box can show

The goal after version 1 is more visibility: a deep dive into active Claude sessions and their subprocesses, and
whatever else is worth seeing. This note proposes one new feature, `/sessions` (a list and a per-session process
tree), built in four small pull requests after a one-hour spike. It ranks what else is worth seeing and starts that
track with one power row on `/status`. Every route stays read-only, and nothing here needs root. The choices that are
the owner's are in "Decisions for the owner".

Accounts are named by role throughout: the **portal account** (runs lookingglass and the sessions it can describe in
full) and **other accounts** (any other local account: the portal sees their processes, never their files).

## What the box can tell us

What shapes the design, from a read-only look at a machine that runs Claude Code sessions:

| Signal                                                        | Who can read it      | Sensitivity                                      |
| ------------------------------------------------------------- | -------------------- | ------------------------------------------------ |
| Process skeleton: pid, parent, user, start, CPU, memory, tty, executable name | Any account, for every account | Low                              |
| Full command line (`ps args`)                                 | Any account          | High: it can carry prompts and whole scripts      |
| Environment, working directory, open files                    | The owning account   | Secret or private                                |
| Session registry: one small file per live session (pid, `busy` or `idle`, kind, version, working directory, a session name) | The owning account | Low, except the name and directory |
| Transcripts: model, tool names, row counts, subagent files, last write time | The owning account | Low for those keys; everything else in them is content |

- **A session is one process.** Its root is a process named `claude` with no `claude` ancestor. Each tool call is a
  shell child; a keep-awake helper appears while it works. One `ps` call and a parent map give the whole tree in
  about 0.07 s.
- **Subagents are not processes.** They run inside the session, so they have no CPU or memory of their own and show
  only as counts from files on disk.
- **The portal sees every account's tree and only its own account's detail.** Sessions of any other account get a
  tree and nothing else, unless that account runs an exporter (see "Not in this round").
- **Command lines are the hazard.** Any local account can read them, and they can carry prompts and scripts. The
  design never asks `ps` for them.
- **The registry's session name is derived from the conversation,** so it is content. Next to each registry file sits
  a key file that must never be opened.
- **Detached children cannot be traced back** to the session that started them.
- **Not verified:** the registry's shape under the portal account, and whether headless runs or runs started by
  another program write a registry file at all. Nothing seen then separated "idle, done" from "idle, waiting for an
  answer".

## The recommended design

One feature directory, `features/sessions/`, built by the existing scheduler as the portal account. No new daemon, no
core edit for the first pull request, and the default policy (`default-src 'self'`) unchanged.

### Pages and routes

| Route                           | What it is                                                              |
| ------------------------------- | ----------------------------------------------------------------------- |
| `/sessions`, `/sessions/`       | The list. One static shell, drawn by `sessions.js`                      |
| `/sessions/session?id=<8 hex>`  | One session. A second static shell; the id is read from the query       |
| `/sessions/sessions.json`       | The data, for the two pages and for agents. No copy at the root         |

The bar link, the landing card ("3 sessions") and the feature row on `/status` come from `feature.toml`. The id is
checked against `^[a-f0-9]{8}$` in the browser and is never a file name or a selector.

**List, on a phone, top to bottom:**

1. **Bar**, with Sessions marked current.
2. **Verdict.** The sentence is a count: "3 sessions, 1 working". The badge is the health of the data, not of the
   sessions.
3. **Freshness.** "Updated 6 s ago · 14:02".
4. **One group per account,** in the order the config lists them, never re-sorted. Each session is a link row, 44px
   at least, the whole row the link:
   - "Interactive session" or "Headless run", the id in the code face, and a neutral tag: `working`, `waiting` or `idle`.
   - "5 processes · 412 MB · 7 % CPU", then "started 2 h ago".
   - With names on (pull request 4) the project name replaces the first line's wording.
5. **Notice** under a group the portal cannot read: "Processes only. Status is not available for this account."
6. **Finished in the last 24 h** (pull request 2): rows of "headless · ran 3 min · ended about 14:02", ten shown,
   then "+n more".
7. **Meta line** with a link to the JSON.

**Session, top to bottom:**

1. Bar, then a link back to the list.
2. **Title:** "Session a1b2c3d4" (or the project name), the tag, and one sentence: "Working for 4 min" or "Idle for
   2 h 10 min".
3. **Facts,** a stacked `<dl>`: account, kind, started, running for, pid, version, last activity, model, permission
   mode. Rows the portal cannot fill are absent.
4. **Right now** (pull request 3): current tool and since when; subagents running and in total; turns and tool calls.
5. **Process tree.** A totals line, then a nested list with the root first. Each row is the executable name in the
   code face with age, CPU and memory right-aligned. Indent is 12px a level, four levels on a phone, then "+n
   deeper". A line says so when the tree was cut.
6. Meta line.

States to build: empty ("No Claude sessions are running", badge OK), one, many, a deep tree, registry missing,
process table unreadable, stale, fetch failed, session ended (a valid id that is no longer listed), a malformed id
(treated as ended, never echoed) and JavaScript off. New components, each with a gallery entry: link row, tag, facts,
tree, figure.

### Session states

Activity is its own closed list, shown as a grey tag with no state colour. The five status words keep meaning
"health of the data".

| Word      | Exact meaning                                                                                              |
| --------- | ---------------------------------------------------------------------------------------------------------- |
| `working` | The registry file for this pid says `busy`, and its recorded process start equals the start `ps` reports    |
| `idle`    | The same file says `idle`. Shown with "idle for …" from the file's status time                              |
| `unknown` | The process exists but no registry file is readable or it failed the start check. Shown as no tag           |
| `ended`   | The (account, pid, start) key was in the last build and is not in this one. Kept 24 h, newest 50            |
| `waiting` | The same file says `waiting`: the session waits for an answer. Only that exact word counts                  |

- Activity is never guessed from child processes. A session the portal cannot read has no tag, not a clever one.
- There is no "stuck" verdict. From pull request 3 the page states the facts ("working · last write 23 min ago") and
  leaves the judgement to the reader: a long build looks the same as a hang.
- An ended entry records "last seen" and "first missing", so its end time is known to within one interval. The exit
  code cannot be known, and a run shorter than one interval can be missed altogether.

| Page badge | When                                                                                |
| ---------- | ----------------------------------------------------------------------------------- |
| `ok`       | `ps` was read, and the registry was read or is absent                               |
| `unknown`  | `ps` failed or timed out, or a registry file was rejected                           |
| `stale`    | The browser's copy is older than three intervals, by the rule `/status` already has |

`warn` and `fail` are not used by `/sessions`. No session state changes the whole-box verdict: the feature's row on
`/status` reports that the build ran, plus the count.

### The data

```json
{ "schema": 1, "generated_at": "2026-12-18T14:03:00Z", "interval": 15,
  "sources": { "ps": "ok", "registry": "ok" },
  "counts": { "sessions": 3, "working": 1, "waiting": 0, "idle": 1, "unknown": 1 },
  "groups": [ { "account": "<account>", "own": true, "sessions": [ {
    "id": "a1b2c3d4", "source": "registry", "headless": false, "kind": "interactive",
    "activity": "working", "activity_since": "<ISO>", "started": "<ISO>", "pid": 4242, "version": "1.2.3",
    "totals": { "procs": 4, "rss_kb": 400000, "cpu_pct": 7.5 }, "truncated": false,
    "tree": { "exe": "claude", "elapsed_s": 20000, "cpu_pct": 7.5, "rss_kb": 390000, "children": [] } } ] } ],
  "ended": [ { "id": "0f9e8d7c", "account": "<account>", "headless": true,
               "started": "<ISO>", "last_seen": "<ISO>", "first_missing": "<ISO>" } ] }
```

| Field                                               | Policy                                                                                   |
| --------------------------------------------------- | ---------------------------------------------------------------------------------------- |
| `schema`, `interval`, `counts.*`, `totals.*`        | Count: integers and finite numbers, range-checked                                        |
| `generated_at`, `started`, `activity_since`, `last_seen`, `first_missing`, `last_activity` | Timestamp: ISO UTC or `null` |
| `sources.*`                                         | Enumeration: `ok`, `missing`, `rejected`, `failed`. Never an error string                |
| `account`                                           | Allow-listed: a name from `SESSIONS_USERS` in the gitignored config; any other is dropped |
| `own`, `headless`, `truncated`                      | Boolean. `headless` is "the root has no tty"                                             |
| `id`                                                | Redacted identifier: 8 hex of a salted hash of account, pid and process start            |
| `pid`                                               | The root's only, if decision 3 is yes; children never carry one                          |
| `source`, `kind`, `activity`                        | Enumeration: `registry` or `ps`; `interactive`, `background`, `other`; the list above    |
| `version`                                           | Three dotted numbers, else `null`                                                        |
| `exe`                                               | Allow-listed basename (`claude`, `zsh`, `git`, `node`, …), else `other`                  |
| `elapsed_s`, `cpu_pct`, `rss_kb`                    | Count, range-checked                                                                     |
| `model`, `permission_mode`, `current_tool.name` (PR 3) | Enumeration from a list in the sanitiser, else `other`; every `mcp__*` tool is `mcp`  |
| `counts.turns`, `tool_calls`, `subagents_total`, `subagents_running` (PR 3) | Count                                            |
| `project_hash` (PR 3)                               | Redacted identifier: 6 hex, salted, so two sessions in one folder can be told apart      |
| `project` (PR 4)                                    | Pattern-checked folder name (see "As built"), own account only, off by default |
| `branch_class` (PR 4)                               | Enumeration: `default` or `other`. The branch name itself is never emitted               |

Never read: command lines, environments, key files, sockets, prompt history, any other account's home. Read and
never copied out: child pids, the tty name, the registry's start time, working directory and session id, and the
full path of an executable. Never emitted: session names, titles, descriptions, tool inputs and results, paths, file
names, URLs, token counts, account or organisation ids, and error text.

Caps: 32 sessions, 128 processes a session, depth 8, 50 ended entries. The salt is a random value made once and kept
in the portal's private state directory.

### Collection, refresh and trust

- **Who runs what.** Everything runs as the portal account inside the feature's build: `collect-ps.sh` (one `ps`
  call), then `sanitize.mjs`, the only writer of output. No other account runs anything.
- **The process table.** `ps -A` with one `-o` for each of `pid=`, `ppid=`, `uid=`, `lstart=`, `etime=`, `pcpu=`,
  `rss=`, `tty=` and `comm=`, run under `TZ=UTC0`. It never asks for `args` or the environment. `lstart` gives a
  start time that does not drift between builds, which keeps ids and detail links stable. (`uid`, not `user`, and
  what `comm` holds on macOS: see "As built".)
- **The registry,** in the portal account's own home only. File names must match `^[0-9]{1,7}\.json$`. Each is
  opened without following links, then checked on the open descriptor: a regular file, owned by the portal, one
  link, at most 16 KB, in a directory nobody else can write. The sanitiser reads eight keys and nothing else (see
  "As built" for which).
- **Other accounts are processes-only by construction.** The portal cannot read their files, and no exporter exists
  in this round. For every other account the content rule therefore holds without a filter.
- **Refresh.** `INTERVAL=${SESSIONS_INTERVAL:-15}`. The page polls every 15 s while the tab is visible and is stale
  after 45 s. A build costs about 5% of one core at most. No ticker and no interval under 10 s.
- **Failure.** A collector that fails or times out gives valid JSON with one `failed` source, and the build exits 0,
  so a sessions fault never turns the whole box red. Only a crash in the sanitiser fails the build; the last good
  page then stays and goes stale.
- **Trust.** The reader is an allowed login, who can already read the vault at `/notes`. What is defended is the
  JSON, which agents read too, and anything that should not leave its account. Every input is treated as hostile and
  the sanitiser drops any key or value outside the table above.
- **Cross-user drop directory: not used.** If an exporter is ever wanted, the rules are in "Not in this round".

## Rules this keeps and rules it changes

| AGENTS.md hard rule                    | Inside it? | Why                                                                              |
| -------------------------------------- | ---------- | -------------------------------------------------------------------------------- |
| Never commit secrets or vault content  | Yes        | Account names and paths stay in the gitignored config; fixtures are synthetic    |
| No funnel; the server never public     | Yes        | No listener, host or route kind is added                                         |
| Every route is read-only               | Yes        | Three GET routes of static files. No control, so no auth review is triggered     |
| The status page shows only states, timestamps and counts | Yes, for `/status` | It gains one automatic row with a count. `/sessions` goes further: see below |
| No content from messages, notes or files | Yes      | Another account is a process skeleton; its command line is never requested       |
| No sudo in scripts                     | Yes        | Nothing in pull requests 1 to 4 needs root                                       |
| Never push to `main`                   | Yes        | Each phase is a pull request                                                     |
| POSIX shell glue, pinned tools         | Yes        | `sh` and `awk` for collection; the sanitiser uses the Node already pinned        |
| `ci-passed` needs every job            | Yes        | The new test joins `make test`, so no job is added                               |

**Where `/sessions` goes beyond "states, timestamps and counts".** The rule as written binds the status page, so the
design does not break it. In spirit it does go further, and that should be a decision, not a reading:

- From pull request 1: local account names, allow-listed executable names, a version number and, if agreed, the
  root's pid.
- From pull request 3: a model name and a tool name, each from a fixed list.
- From pull request 4, off by default: a project folder's basename.

Proposed addition to AGENTS.md, after the status-page rule (accepted on 2026-12-18 in a wider form that also covers
`/tofu`; see "Decided" below and AGENTS.md):

> `/sessions` follows `design/visibility.md`: fixed words, times, counts and allow-listed names only. Never a command
> line, a prompt, a path, or anything read from a transcript's text.

## What else is worth seeing

| # | Surface                          | What it answers                                             | Where                      |
| - | -------------------------------- | ----------------------------------------------------------- | -------------------------- |
| 1 | Power and sleep                  | Is it on the charger? Did it sleep? | more rows on `/status` |
| 2 | Service health per launchd service  | Is everything that should run running? Did a scheduled one fail? | rows on `/status`: built |
| 3 | Requirement checks               | Is the box still set up as intended? Counts and an age only | later                      |
| 4 | "Needs attention" and a timeline | What changed since I last looked?                           | later                      |

Row 2 is `features/status/collectors/45-services`: a row for each launchd label in `SERVICES`, with the label's last
part as its name, a state, one word (`running`, `idle`, `waiting`, `stopped`, `failed`, `killed`, `missing`). Never a
path, an argument, an exit code or a log line. Row 3 waits for something to run the check on a schedule. Vault sync is
already shipped as an optional collector and only needs turning on.

A box may run a separate health watch that keeps its own state in a small JSON file (`WATCH_FILE`). The portal does
not repeat its checks. `features/status/collectors/46-watch` shows the one thing such a watch cannot report, itself:
when it last ran, how many problems it sees, and whether it can send alerts. Never which problems.

**Left out: backups and late scheduled jobs.** Any box has them (is the newest backup recent, did a job miss its
run), but where another tool already reports them the portal does not repeat it (decided 2026-12-22). The portal shows
the vault, the box, services under launchd, Claude Code sessions and OpenTofu. A scheduled job that launchd runs, a
backup for example, can still be a service row.

## OpenTofu state and plans

Added after the first draft of this note: OpenTofu state and recent plans in depth. It is a second page, built
after `/sessions`, and it is the first feature that needs a file written by another account.

**What it assumes.** An OpenTofu root is planned and applied by automation that runs as another local account: a plan
on every pull request, an apply on every push to the default branch, and a scheduled drift plan. Its state and plan
files stay in that account's home, which the portal cannot read, and they may be encrypted. The portal must never hold
the passphrase.

**How the data gets out.** That account exports; the portal only reads. After each plan, apply and drift run, one
step runs `tofu show -json` on the plan just made and passes it through a small filter, which writes one summary
file into a shared drop directory. The portal's collector treats that directory as hostile input: regular files
only, no links followed, a size cap, every field checked against the policy below, and anything else dropped. The
filter runs where the secrets are, so a secret is removed before the file exists, not after.

**Pages.** `/tofu` is the list: one panel for the state (resources by type as counts, the state serial, when it last
changed, and the last drift run with how many resources differed), then recent runs, newest first, one row each:
kind (plan, apply, drift), time, short commit, the pull request number, and the add, change and destroy counts. A
drift run that finds differences is `warn`; a failed plan or apply is `fail`. `/tofu/run?id=<id>` is the deep dive:
one row per resource that changes, with its address, the action and the names of the attributes that change. (This
is the proposal. The state rule, the run page's address and the depth changed in the building: see "`/tofu` as
built" below.)

| Field                         | Policy                                                                             |
| ----------------------------- | ---------------------------------------------------------------------------------- |
| Run kind, result              | Enumerations: `plan`, `apply`, `drift`; `ok`, `changes`, `failed`                  |
| Times, counts, state serial   | Timestamps and non-negative integers                                               |
| Commit, pull request          | Seven hex characters; an integer                                                   |
| Resource address              | `type.name` and an index, each from a strict character set and length-capped       |
| Action                        | Enumeration: `create`, `update`, `delete`, `replace`, `import`, `read`             |
| Changed attribute names       | Names only, from the provider's schema character set                               |
| Attribute values, before/after | Shown for every attribute that changes, length-capped, unless OpenTofu marks the value sensitive or not yet known; those read "sensitive" or "known after apply" (on an apply, the exporter reads them from the state after it, and only those it could not read say "set by the apply") |
| Raw plan text, error text     | Never exported. A failed run shows `failed` and links nowhere                      |

Resource addresses carry the names of the managed resources. That is the same step beyond "states, timestamps and
counts" as the project name on `/sessions`, and the same sentence in AGENTS.md would cover it.

**What needs whom.** The exporter step is a change to the automation of the root it exports, in that root's own
repository. Creating the drop directory with the right owner and mode is a root step, done by hand. The portal side
(collector, sanitiser, two pages) is an ordinary feature directory and needs neither.

**Not verified.** Nothing here was run: the shape of `tofu show -json` for an encrypted plan file, and whether the
exporting job can write outside its work directory, both need a spike as the account that runs OpenTofu.

### `/tofu` as built

The contract with the exporter is [features/tofu/SCHEMA.md](../features/tofu/SCHEMA.md); the feature is
`features/tofu/`. Where it differs from the text above and from the "Allowed" tables of the schema:

- **Depth** is the decision of 2026-12-18: every changed attribute with its value before and after. The field table
  above still describes the first proposal (names only, an allow-list).
- **Two kinds of data file.** `/tofu.json` holds the roots, each state summary and each run's row. A run's
  resources and attributes are in a file of its own, `/tofu/runs/<root>/<id>.json`, which only the run page reads.
  One document with everything could reach 50 MiB a root, and the list refetches every minute on a phone. A run's
  file holds only what is set (no null value, no false flag), and a build links the file from the build before
  when its bytes are the same, so a build every minute does not rewrite every run.
- **`/tofu` with more than one root is an overview.** Each root has its name, the last drift check, apply and plan,
  and one link to its own page, `/tofu?root=<root>`; a root that is not `ok` also has its state and the reason beside
  its name. Stacked in full, a second root started several screens down on a phone. The verdict speaks of every
  root when all are well, and names the worst one otherwise. A root's page has the state panel, the 10 newest runs
  with a link to all of them (`&runs=all`), and the resources by type. With one root `/tofu` is that page. A name
  that is malformed or unknown reads "This root is not listed" without being echoed.
- **The run page is `/tofu/run?root=<root>&id=<id>`.** Without `root` it looks the id up in `/tofu.json`. Both
  values are checked against the schema's patterns in the browser before they are used in a path, and a bad or
  unknown one reads "This run is not listed" without being echoed. Resources are in groups by what happens to them,
  what is destroyed or replaced first. In a group, addresses are a tree: the steps two or more resources share (a
  module call such as `module.site["a"]`, a resource with several keys) are written once, with the resources under
  them, each named by the rest of its address. A switch above the groups, two links, shows the addresses in full
  instead (`&view=flat`, kept by every link of the run); it is there only when the tree has a branch. A run of more
  than 50 resources opens as an index: a list of what happens with counts, linking down to its group; in a group,
  one panel for each block of configuration (the address without the keys that differ between its resources, such as
  `module.site.example_thing.this`), in the same tree, and in it the resources by what they change. When they all
  change the same few attributes to the same short values, the panel says so once ("All 120 change: `x` 1 → 2");
  else it names the attributes. Each resource is a link, its key as the text, to its own page (`&r=<n>`), which has
  "Previous" and "Next" in the order the run's page draws them and goes back to the same place in the index. Nothing
  is hidden.
- **`run_url` is never served,** not even in the JSON: only the workflow run's number, as text. Nothing the portal
  serves names another host.
- **The collector removes sensitive values again.** A path that contains one of the schema's denied names (any
  letter case, `-` and `_` alike, map keys included), and a value that is a PEM block or a URL with a user name or
  a query string, reads "sensitive" whatever the file says. This over-matches a little more than the exporter does.
- **What is dropped, and how it shows.** A file that is not a regular file, is over its size limit, does not parse
  or disagrees with its own name is left out and counted; the page gives the count and no reason. So is a run dated
  more than ten minutes in the future, one whose `at` is not the time in its id, and an apply with the result
  `changes`. A resource or attribute entry that does not fit is dropped and the run is marked as cut. Control
  characters and bidi overrides in addresses, paths and values are replaced with U+FFFD (a tab or a line break in a
  value is kept).
- **Limits of one build:** 8 roots, the newest 50 runs a root (200 files tried), 64 MiB read in all.
- **Feature state.** `fail`: the newest apply failed. `warn`: the newest drift run found differences or did not
  finish; nothing has run for 48 hours (the schema's first draft said 26); no drift run has for 48 hours, whatever
  else ran, so a dead scheduled job cannot hide behind pull-request plans; or the drop directory cannot be listed.
  `unknown`: nothing has been exported yet. A root with no runs has no say while another has some. A failed plan on
  a pull request is `fail` on its own row only, and the verdict sentence speaks of the last drift check and the
  last apply, nothing else. The newest apply and drift are taken from the run files and from `state.json`,
  whichever is later, so they survive pruning.
- **Two badges that are not states.** A plan or an apply that finished and changes resources reads "Changes", and
  one that destroys or replaces any reads "Destroys" or "Destroyed", in a badge with no state colour (grey outline;
  filled in the ink colour). A green "OK" on a plan that deletes resources was the wrong glance. The five
  states and their colours are untouched; the destroy count is also first and bold in the row.
- **Values.** A string is shown in quotes with its line breaks and inner quotes as they are. One that is exactly
  compact JSON is laid out over lines and says so. In long values the part that differs from the other side is
  marked. A cut value ends in an ellipsis and "cut after n characters", and the path line says which side.
- **On `/status` and `/`.** The core knows a feature's build as `ok` or `fail` only, so the verdict above reaches
  `/status` through an optional check: `OPTIONAL_COLLECTORS=tofu` adds an "OpenTofu" row (a state, a count, a time
  and a reason from a fixed list; no address and no value). The landing card follows that check (a check whose id
  is a feature's name is that feature's verdict: the one hook in `site/assets/status.js`). While the check is not
  turned on, `/tofu` says so in a notice.
- **Not set up.** With `TOFU_DROP_DIR` empty `enabled_if` in its `feature.toml` leaves the feature off: no link in the
  bar, no card, no route, no build, no row on `/status`.
- **Config keys.** `TOFU_DROP_DIR` and `TOFU_INTERVAL` are keys of `lookingglass.conf`, which `serve` hands to the
  feature's build.

## Build plan

| Step | Pull request | Done when |
| ---- | ------------ | --------- |
| 0. Spike | None. A read-only hour as the portal account, recording shapes only | Known: the registry's shape there; whether headless and program-started runs register; whether `pmset` and `launchctl print` answer for that account |
| 1. Page | `feat(sessions)`: trees for every listed account, `working` and `idle` for the portal's own | `make check` and `doctor` pass; on a phone, a session is seen to go from working to idle within 30 s |
| 1b. Power | `feat(status)`: one `power` collector in the Box group, in parallel | Unplugging the charger shows a warning on `/` within two minutes |
| 2. Finished | `feat(sessions)`: the ended list, from a small history file in the state directory | A headless run appears under "Finished in the last 24 h"; entries age out; a reused pid is a new session |
| 3. Depth | `feat(sessions)`: model, last activity, counts, current tool and subagents from the portal account's transcripts | The detail page shows them; the build stays under 1 s with a warm cache |
| 4. Names | `feat(sessions)`: `project` and `branch_class`, behind a key that is off by default | Names are absent unless the key is on; reverting this one pull request removes them |

**Pull request 1 is the smallest first step:** about 600 lines with tests and no core edit. It carries its own copy
of the page helpers from `status.js`; they move to a shared script when a third page needs them. `build.sh` reads
`SESSIONS_USERS` from `$LG_CONF` itself and validates it, since the core exports a fixed key list. Log growth at a
15 s interval is measured for a week before the core's logging is touched.

Tests, in `tests/sessions.sh`, run from `make test`:

- **Parser.** Canned `ps` output in the macOS and the Linux dialect (CI is Linux: names are cut to 15 characters, and
  the tty column differs), a name with spaces, a parent cycle, and the caps.
- **Sanitiser.** Markup in every registry field, an oversized file, a symlink, a wrong owner, a start time that does
  not match (falls back to `ps`), an unknown executable (`other`), an unlisted account (dropped).
- **Leak.** A real binary copied to the name `claude`, with a child whose arguments and directory hold a canary; the
  whole output directory is searched for it.
- **Degradation.** A failing or slow collector still gives valid JSON and exit 0.
- **Smoke.** Both routes return 200 with the portal policy, POST returns 405, no identity header gives 403, no inline
  script or style, and `status.json` gains a `sessions` entry.
- **Pull request 3 adds** synthetic transcripts with a canary in every content field, checked against the JSON and
  the cache; a broken first line; a 400 KB line; and proof that key files are never opened.

**Root:** nothing in steps 0 to 4. Root is needed only for things outside this round: an exporter for another account
and a schedule for the requirement check.

After the sessions feature: `/tofu`, in three steps. A spike as the account that runs OpenTofu (the two unverified
points above); the exporter and the drop directory (one workflow pull request and one root script); then the portal
feature with fixtures for a plan, an apply, a drift run with differences and a failed run.

## Decisions for the owner

1. **Accept that `/sessions` shows more than states, times and counts,** and add the sentence above to AGENTS.md.
   Recommended: yes. Cost: the rule now has a second, looser page that every later change must be held to.
2. **Show the project folder name** (pull request 4). Recommended: yes for the portal account's sessions, basename
   only, branch as `default` or `other`, off by default. Cost: private project names appear in a JSON document that
   every allowed login can read. Without it rows read "Session a1b2c3d4".
3. **Show the root pid on the session page.** Recommended: yes; with no stop button it is what an operator needs to
   act from a shell. Cost: one more identifier on the page, though any local account can already list it.
4. **Keep a "finished in the last 24 h" list** (pull request 2). Recommended: yes, holding only id, account, kind and
   times. Cost: a small history file, and runs shorter than 15 s can be missed. Without it the page is often empty
   between headless runs.
5. **Which accounts are listed, and how much for the others.** Recommended: every account in `SESSIONS_USERS`; all
   but the portal's own show processes only, with no exporter. Cost: their sessions show a tree and no status.
6. **Should a session ever colour the verdict?** Recommended: no. Cost: a session that has hung is visible only on
   `/sessions`, not on the landing page.
7. **Start the "what else" track now with the power row,** warning whenever the box is on battery. Recommended: yes.
   Cost: the landing verdict is amber for as long as the box stays unplugged.
8. **How deep the OpenTofu deep dive goes.** Recommended: addresses, actions and attribute names for every change,
   with before and after values only for allow-listed, non-sensitive attributes. Cost: an allow-list to maintain,
   and the first exporter in another account. Stricter is names only; looser risks a secret on the page.

### Decided, 2026-12-18

The two that shape the rest:

- **Names may be shown on pages beyond `/status`** (decisions 1 and 2): yes. AGENTS.md gains a rule for these
  pages in the same change as this note, and project names are shown for the portal account's sessions.
- **The OpenTofu deep dive** (decision 8): every changed attribute shows its before and after values, and there is no
  allow-list. Values OpenTofu marks sensitive are the exception: the exporter removes them before the file is written.
  The drop directory is readable by other local accounts, by design.

Decisions 3 to 7 stand as recommended.

### As built, 2026-12-18

Pull requests 1 to 4 were built together as `features/sessions/`. A read-only spike came first, on macOS, as a second
account whose own sessions stood in for "the account the collector runs as". Where the spike or the build differ from
the text above, this list wins.

**What the spike found.**

- **The registry** is `~/.claude/sessions/<pid>.json`, one file per live session, in a directory only its owner can
  enter. Next to it sits `<pid>.<64 hex>.key`, which the file-name rule already excludes and nothing opens.
- **The start time in it is text,** `procStart`, written the way `ps -o lstart` prints a start in UTC ("Fri Dec 18
  12:00:00 2026"). So the collector runs `ps` under `TZ=UTC0`, and the join is: same pid, and both texts parse to
  the same second. A file whose start is missing, unreadable or different is not used.
- **Eight keys are read.** `pid` and `procStart` for the join. `status` (`busy` is `working`, `waiting` and `idle`
  are themselves, any other word is no tag), `statusUpdatedAt`, `kind` and `version` go through the policy. `cwd`
  and `sessionId` are read and never copied: they locate the transcript, and `cwd` gives the folder's basename and
  the project hash.
- **Transcripts** are `~/.claude/projects/<the working directory, every character outside A-Z a-z 0-9 as "-">/`
  `<session id>.jsonl`. Subagent transcripts are `agent-*.jsonl` files under `<session id>/subagents/`, some of
  them nested in workflow folders, so they are counted down to four levels.
- **Rows can be large:** several hundred KB. The reader takes rows up to 4 MB, skips a longer one unread, reads only
  what was appended since the last build and stops after 32 MB of one transcript in one build; the rest waits for
  the next build, and until then the counts are those of the part read. A small cache in the state directory
  holds counts, offsets and a hash of each pending tool call's id: no text from a transcript.
- **A turn is a row somebody typed.** A session also writes user rows nobody typed: the echo of a slash command
  and its output (they carry `rowSource`) and a background task's notice (`promptSource` is `system`). They are
  told apart by those keys, never by their text; they are not counted and do not end a running tool.
- **A working session often has no running tool.** A tool that starts background work returns at once, so the
  session is `busy` with nothing pending. The page then says "Tool running: None".

**Where the build differs.**

- **`uid`, not `user`.** `ps` cuts a long account name short, differently on macOS and Linux. `build.sh` turns each
  name in `SESSIONS_USERS` into a uid with `id -u` and the sanitiser matches on that. A name that is not an account
  is left out and named in the build log.
- **Ids survive a start that moves by a second.** Linux derives `lstart` from the boot time, and it can differ by
  a second between two calls. The history file remembers the start a session was first seen with (within 2 s).
- **`model` is a pattern, not a list:** `claude-`, a family from a fixed list, and version digits, with the date
  dropped. A fixed list of ids would be stale with the next model. Anything else is `other`.
- **`subagents_running`** means "its transcript was written in the last 60 s". Nothing on disk says more.
- **`branch_class`** comes from the branch the transcript records (`main` or `master` is `default`). No `git` runs.
- **`current_tool`** is the last tool call with no result yet, and only while the session is `working`. A new
  turn clears it, so a tool that was interrupted does not stay "running" for ever.
- **Names are off unless the config says `SESSIONS_NAMES=on`** (decision 2: off by default). `yes`, `1` and `true`
  also count, in any case; unset, misspelt or an unreadable config is off.
- **`project` is checked for shape, not against a list.** It is the last part of the session's working
  directory: at most 32 characters of `A-Z a-z 0-9 . _ -`, with at most one dot (a host name has more), no part
  over 16 characters or that reads as a hash (a token), and not the name of a listed account (a home directory).
  Anything else shows as "Interactive session" with its id. The check cannot tell a private folder name from a
  public one, and a session started in a subfolder shows that subfolder's name: `SESSIONS_NAMES` is the switch.
- **`comm` on macOS is `argv[0]`,** not the kernel's name for the process: a path as a rule, and whatever text a
  program that renames itself puts there. `collect-ps.sh` therefore cuts the name in the pipe, before the listing
  is written to the state directory: the part after the last `/`, kept when it is one word of at most 32
  characters from `A-Z a-z 0-9 . _ + -`, else `other`. The sanitiser's list of names is the second check. A
  session is still "a process whose name is `claude`", which on macOS a program could claim for itself.
- **`procps` wants one `-o` a column.** It reads `-o pid=,ppid=` as a single column headed `,ppid=`.
- **What `ps` prints on failure is not logged.** The build log gets the status and the size of the error text.
- **The registry join allows the same 2 s as the id,** so a start read a second off does not lose the tag.
- **A clock that steps back hides the finished list and does not erase it.** Entries up to 24 h ahead of the
  clock stay in the history file and return when the clock is right.
- **The salt is written whole and linked into place.** An empty salt file is made again; a damaged one fails the
  build, and the log says to delete `sessions/salt` in the state directory (ids then change).
- **The document has three more fields:** `names` (whether names are on), a top-level `truncated` (more than 32
  sessions) and `kind` on an ended entry. The facts of pull request 3 sit on the session: `model`,
  `permission_mode`, `last_activity`, `current_tool`, and `counts` with `turns`, `tool_calls`, `subagents_total`
  and `subagents_running`. Every key is always present; one that cannot be filled is `null`.
- **The policy runs twice over.** `sanitize.mjs` assembles a candidate, then rebuilds it field by field. A session
  of another account is cut down to its processes there too, whatever the candidate says.
- **The session page leads with what the session is doing:** "Right now" (the running tool, subagents active in
  the last minute, the last write), "So far" (turns, tool calls, subagents), the processes, and the facts that do
  not change last. With no status time in the registry the sentence is "Working" or "Idle" with no length.
- **Stale data is worded as the past.** Lengths of time stop at the time of the data: "Was working for 4 min as
  of 16:33", a tag that reads "was working", "up 7 h as of 16:33" on a list row, and "As of 16:33" in place of
  "Right now".
- **The pages.** A list row says "up 2 h", not "started 2 h ago", which did not fit beside the figures. "+n more"
  is a link (`/sessions?ended=all`), since the page has no buttons. A finished session's row links to its page,
  which shows when it was last seen. The session page shows a badge only when the data is stale or unknown; a
  green "OK" beside a session's name would read as the session's health.
- **The gallery** is its own static file, `tests/ui/sessions.html`, so `tests/ui/gallery.html` is not edited.
- **Shared files touched:** `tests/smoke.sh` (the new routes, and the test in its list), `tests/notes.sh` (three
  checks listed the features by name and now count them), `README.md`, `lookingglass.conf.example` and this note.
  No file under `lib/` or `site/` changed.

**Added since: `waiting`, and the counts on the status page.** Claude Code documents three words for a session's
status, `busy`, `waiting` and `idle`, in the output of `claude agents --json`. That the registry file uses the same
word is assumed, not confirmed; if it does not, such a session has no tag, as before. The file's note of what it waits
for is not read. Each build also writes `sessions/summary.json` in the private state directory: the document's
`counts`, how many sessions ended in the last 24 h (50 at most, as in the list), and two times. It is what `agents` in
`/status.json` is made of ([plan.md](plan.md)). A build that could not read the process table leaves it alone.

**Tests that differ.** The "wrong owner" case needs a second account, so it is not tested; the owner check shares
its code path with the link-count check, which is. The leak test copies the pinned Node to the name `claude`
(macOS kills a copy of one of its own tools) and starts it with no parent, because under a real session it would
be that session's child and not a session.

**Still not verified.** The code path as the real portal account; whether headless runs and runs started by
another program write a registry file (if not, they show a tree and no tag); what `procStart` holds on Linux (if it
is not the `lstart` text, sessions there show no tag); that a session's `status` reads `waiting` while it waits for
an answer; and the size of the scheduler's log at one line per 15 s build.

## `/api/v1` and the access log

What the Rust server (design/http.md) adds, behind the same auth as every page:

| Route or record                  | What it may hold                                                                 |
| -------------------------------- | -------------------------------------------------------------------------------- |
| `/api/v1/portal.json`            | The version (package, build, commit), `unix` or `tcp`, `AUTO_UPDATE`'s word and, unless it is off, what the update timer last found (a fixed word, two times and a build number), and per feature its name, state, the times of its last good build and last attempt, a count with its unit, and a failure reason as one of `timeout`, `exit`, `no_output`, `publish` or `unknown`. Never a path, a URL or error text: a unit that is not a short lowercase word is dropped |
| `/api/v1/<name>.json`            | Feature `<name>`'s own `<name>.json` from its build, unchanged (`status`, `tofu`, `sessions`), under that feature's rules above |
| `/api/v1/events`                 | Server-sent events (design/live.md): per feature its name, state and the times of its last good build and last attempt, when the state file or `current` changes, and the same for every feature on connect. Less than `portal.json`: no count, unit or reason. Its access log line is written when the stream opens, with size 0 |
| `/status`'s Version and Updates rows | The build that serves; a fixed word for what the update timer last found, and when it looked. Why a look failed is in the service log alone |
| The access log's `login`         | The `Tailscale-User-Login` header as received, allowed or not, JSON-escaped and bounded by the 16 KB header limit: what tells a wrong allow list from an attack. No other header is logged |

## Not in this round

- **Actions (stop, kill).** A state-changing route needs its own design note and an auth review first.
- **A reverse proxy in front of other apps.** A proxy route fronts endpoints that change state, so it falls under
  the same rule; plain links to other apps cost nothing meanwhile.
- **History charts.** The plan rules out charts, and nothing yet keeps the samples; a text timeline is row 4.
- **A sessions exporter for other accounts.** (The OpenTofu page does need an exporter, and is where that pattern
  gets built first.) For sessions it needs a root step and a private drop directory nobody has tested. If built:
  it decorates only sessions the portal itself sees in `ps` as owned by the file's owner; figures always come from
  the portal's own `ps`; the file is opened without following links and checked for owner, link count and size; the
  exporter runs from a root-owned copy the portal account cannot write; an account whose data is private never gets one.
- **Reading command lines** for subcommand words or flags, a "detached processes" list, token sums and cost: small
  gains that each open a leak or a guess.
