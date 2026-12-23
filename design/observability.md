# Observability: other tools and OpenTelemetry

**Recommendation: do not add OpenTelemetry or adopt another dashboard. Keep the shell collectors and `status.json`, and
add three small things: a bounded history file, a loud "late" state for scheduled jobs, and agent state read from
`claude agents --json`.** The last section says what would change this.

This is for one always-on Mac with a few services and agents. The research (2026-12-23) was cut short, and most blogs,
Reddit and Hacker News could not be reached. The evidence, mostly GitHub pages and official docs, shows what some people
did, not how common it is. "Read" means an undated page read on 2026-12-23.

## What people run at home

"Our test" is one idle run of about five minutes on 2026-12-23, in a Linux container. "Trackarr" is one project
that compared options at rest. The other figures here do not say. Nothing was measured on a Mac.

| Tool | What it is | Memory, and who measured it | Mac without Docker | Latest release | Verdict here |
| --- | --- | --- | --- | --- | --- |
| Homepage | Links and live widgets | [118 MiB, one user](https://github.com/gethomepage/homepage/discussions/6251) (2026-01-31) | [Yes, a Node build](https://raw.githubusercontent.com/gethomepage/homepage/dev/docs/installation/source.md) (read) | [2.11.0, 2026-12-22](https://github.com/gethomepage/homepage/releases.atom) | No: repeats the landing page |
| Glance | Start page, one Go binary | No measurement found | [Yes](https://github.com/glanceapp/glance) (read) | [0.8.8, 2026-11-07](https://github.com/glanceapp/glance/releases.atom) | No: [fetches only on page load](https://raw.githubusercontent.com/glanceapp/glance/main/README.md) (read) |
| Dashy | Links and status dots | None found for version 4 | [Yes, a Node build](https://raw.githubusercontent.com/Lissy93/dashy/master/README.md) (read) | [4.10.10, 2026-12-22](https://github.com/Lissy93/dashy/releases.atom) | No: same reason as Homepage |
| Beszel | Host history and alerts | 49 MiB, hub and agent, our test; [27 MB, trackarr](https://github.com/florianjs/trackarr/pull/82) (2026-10-19) | [Yes](https://raw.githubusercontent.com/Homebrew/homebrew-core/HEAD/Formula/b/beszel.rb) (read), but [no launchd jobs](https://github.com/henrygd/beszel/issues/1874) (open since 2026-04-02) | [0.21.2, 2026-11-12](https://github.com/henrygd/beszel/releases) | Best fit if one is ever wanted |
| Netdata | Per-second host metrics | [About 200 MB, its README](https://raw.githubusercontent.com/netdata/netdata/master/README.md) (read) | [Yes, fewer charts](https://github.com/netdata/netdata/blob/master/packaging/installer/methods/macos.md) (read) | [2.13.1, 2026-12-17](https://github.com/netdata/netdata/releases.atom) | No: [process view needs sign-in](https://github.com/netdata/netdata/blob/master/docs/netdata-oss-limitations.md) (read) |
| Uptime Kuma | Up/down checks and alerts | 168 MiB, five checks, our test | [Not on its platform list](https://raw.githubusercontent.com/louislam/uptime-kuma/master/README.md) (read) | [2.5.13, 2026-12-01](https://github.com/louislam/uptime-kuma/releases.atom) | No: better run from another machine |
| Grafana with Prometheus | Metrics store and charts | [163 MB, trackarr](https://github.com/florianjs/trackarr/pull/82) (2026-10-19); [823 MiB, another user](https://github.com/RyanLiu6/nexus/issues/154) (2026-11-27) | Yes, [two](https://raw.githubusercontent.com/Homebrew/homebrew-core/HEAD/Formula/g/grafana.rb) [services](https://raw.githubusercontent.com/Homebrew/homebrew-core/HEAD/Formula/p/prometheus.rb) (read) | [13.4.1, 2026-12-22](https://github.com/grafana/grafana/releases); [3.17.0, 2026-12-11](https://github.com/prometheus/prometheus/releases) | No: too much for one box |
| Grafana with VictoriaMetrics | The same, another store | [256 MB, trackarr](https://github.com/florianjs/trackarr/pull/82) (2026-10-19) | Yes, [two](https://raw.githubusercontent.com/Homebrew/homebrew-core/HEAD/Formula/g/grafana.rb) [services](https://raw.githubusercontent.com/Homebrew/homebrew-core/HEAD/Formula/v/victoriametrics.rb) (read) | [1.159.0, 2026-12-21](https://github.com/VictoriaMetrics/VictoriaMetrics/releases) | No: same reason |
| SigNoz | Full OpenTelemetry backend | [1.3 GiB, four containers added up, one user](https://github.com/amel-tech/medaris/pull/296) (2026-10-12, closed unmerged) | Not confirmed | [0.157.0, 2026-12-22](https://github.com/SigNoz/signoz/releases.atom) | No: heaviest here |

[Homer](https://raw.githubusercontent.com/bastienwirtz/homer/main/README.md) (read) is only static files
and would add nothing. [Homarr](https://github.com/homarr-labs/homarr/issues/3759) used about 600 MB for one user
(2025-08-03).

**What gets dropped.** In the cases found, big stacks and quiet projects:

- One owner [replaced six Prometheus and Grafana containers](https://github.com/RyanLiu6/nexus/pull/156) with Beszel
  and Uptime Kuma to save memory and alert upkeep (2026-11-27).
- Another [removed Grafana and its alerts as unused](https://github.com/MrMarble/home-ops/pull/1531) (2026-10-23).
  Prometheus had been down for about 67 days with a full disk.
- One user [left Glance when it went quiet](https://github.com/armanckeser/stard/issues/36) (2026-11-10).

**What stays.** Fewer moving parts, plus something that speaks up. One owner found faults that had gone unseen for days
although the data was already collected: ["Dashboards only help when someone
looks."](https://github.com/dcvdiego/homelab/pull/125) (2026-12-17). It is not all one way: another
[tried a single store and went back to Prometheus and Grafana](https://github.com/ColinCee/homelab/issues/1208)
(2026-11-11).

## How people watch always-on agents

The reported failures are silent ones. A background Claude Code session
[waited about 8.5 hours on a permission prompt](https://github.com/anthropics/claude-code/issues/97911) (2026-09-28).
Another user's scheduled task [hung for up to 73 hours](https://github.com/anthropics/claude-code/issues/85820)
(2026-08-11), also on a permission prompt. These habits need no telemetry:

- **Ask for the state.** [`claude agents --json --all`](https://code.claude.com/docs/en/agent-view.md) (read) is the
  supported way to read sessions from outside. `blocked` always means a person is needed. It is a research preview.
- **Expect a heartbeat.** A job that never ran [looks the same as one with nothing to
  do](https://github.com/anthropics/claude-code-action/discussions/1686) (2026-08-17), so record successes and
  flag late ones.
- **Read local logs for usage.** [ccusage](https://raw.githubusercontent.com/ryoppippi/ccusage/main/apps/ccusage/README.md)
  (20.1.4, 2026-12-20) does this with no server.

Agent tracing platforms are a poor fit. Langfuse [asks for 16 GiB of
memory](https://raw.githubusercontent.com/langfuse/langfuse-docs/main/content/self-hosting/deployment/docker-compose.mdx)
(2026-12-22).

## Should the portal use OpenTelemetry?

No, not now.

**What it would give.** Claude Code can send [tokens, estimated cost, active time, and events for tools and
errors](https://code.claude.com/docs/en/monitoring-usage.md) (read), without prompt text by default. That answers
"what did last month cost?", not "is anything wrong?" or "what needs me?".

**What stands in the way.** Claude Code has [no file exporter for metrics or
events](https://code.claude.com/docs/en/monitoring-usage.md) (read). Something must listen for them, and the portal's
rules allow no new listener and no route that writes. The data also has a hole where it matters: background sessions
[send only their start-up events](https://github.com/anthropics/claude-code/issues/64436), in a report open since
2026-06-01.

**What each version costs.**

| Version | New parts | Memory | Upkeep |
| --- | --- | --- | --- |
| Full backend | Containers, a database, a Linux VM on a Mac | SigNoz above, plus the VM ([2 GiB by default in Colima](https://raw.githubusercontent.com/abiosoft/colima/main/README.md), read) | Highest: [three SigNoz releases in a week, one switching off old APIs](https://github.com/SigNoz/signoz/releases) (2026-12-22) |
| OpenTelemetry Collector writing files | One Go service, one listener | [45 MiB custom build, 200 MiB standard, idle on Linux](https://raw.githubusercontent.com/The-DevOps-Daily/devops-daily/main/content/posts/opentelemetry-collector-custom-build-resource-detectors.md), DevOps Daily (2026-11-05) | A config, upgrades, file clean-up |
| [Otelite](https://github.com/planetf1/otelite) (read; 0.1.163, 2026-12-16) | One binary with SQLite, three ports | About 50 MB, its own claim | A one-person, best-effort project |
| Own receiver into SQLite | A SQLite library, OTLP parsing, one listener | Not measured | All ours: schema, retention, format changes |

**The lightest sensible version**, if it is ever wanted: a separate process, not the portal. It listens on `127.0.0.1`
only, takes OTLP as JSON over HTTP, and keeps daily totals in one SQLite file with a fixed retention. A collector then
prints the totals, so the portal stays read-only. JSON avoids a protobuf dependency; SQLite is the one real addition.
It still needs a design note and an exception to the listener rule.

**When not to bother:** one machine, few services, no request crossing several of them, and nobody asking for cost
trends. That is this portal today.

## What to do, and what would change it

1. Keep a fixed-size history of the states already collected, in a plain file. No database, no new dependency.
2. Give each scheduled job an expected interval, and turn its row red when a run is late.
3. Show counts of working, blocked and failed agent sessions, never their text.

Look again if:

- Claude Code gains a file exporter, or background sessions export fully and cost trends are wanted.
- A second machine needs watching. Try Beszel first.
- Slow requests cross several of our own services, which is what tracing is for.

One gap remains either way: a box cannot report its own death. That check must run elsewhere.
