# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

The owner of the box, usually its only user, on a phone first and on a larger screen second. The jobs are a quick
glance at whether the always-on box is healthy, and opening a note from the Obsidian vault. The design should suit
anyone who runs a similar always-on box, since the repo is built to be portable. Access is limited to the Tailscale
logins in `ALLOWED_LOGINS`. Agents also read `/status.json` and run `doctor` against it.

## Product Purpose

A tailnet-only web front door for a small always-on box. One URL on the tailnet with a landing page and two features in
v1: `/notes`, the Obsidian vault built into a static site by Quartz, and `/status`, a read-only status page backed by
`/status.json`. Success is a glanceable, trustworthy answer to "is the box fine?" and fast access to notes, with no
maintenance burden.

## Positioning

Private by construction: it is reachable only over the tailnet (never Funnel, never a public interface), every route is
read-only, and auth is Tailscale identity. It is a portable drop-in that any agent can install with one command and
that needs no application server. Features are directories, so the core is not edited to add one.

## Operating Context

The `lookingglass` binary serves static files on a unix socket and `tailscale serve` puts them on the tailnet over
HTTPS. The status page is static HTML plus a `status.json` regenerated on an interval by collector scripts. Notes are
built by Quartz v4. Glue is plain POSIX shell, with no Docker and no sudo. A failing feature build keeps the last good
output and shows the failure on `/status`.

## Capabilities and Constraints

- Design work covers all three surfaces: the landing page at `/`, the status page at `/status`, and the Quartz theme for
  `/notes`.
- Every route is read-only. No endpoint may change state or trigger an action.
- The status page shows only states, timestamps and counts. It never shows content from messages, notes or any other
  file.
- Mobile-first and readable on a phone. No external CDN or font dependencies.
- No secrets, tokens or login links in the repo or in any output. The repo is public.
- The landing page is cards linking to each feature, and its title comes from `SITE_TITLE` (default `lookingglass`).
- The Quartz theme uses Quartz configuration, one custom stylesheet and a layout with little custom code: a wrapper
  around the built-in Head, the portal's bar, and the folder list of the home page (see
  [design/plan.md](design/plan.md), "Decisions made during the build").

## Brand Commitments

The name is `lookingglass`, in lowercase. There is no logo. The look is plain and conventional, with no visual metaphor
or theme: the palette, type and components are in [design/plan.md](design/plan.md).

## Evidence on Hand

The portal, the notes build and the status collectors are implemented. Fixtures live in `tests/fixtures/` and
`tests/fixture-vault/`. There are still no screenshots or real status data in the repo. Do not invent status values,
uptime figures or note content.

## Product Principles

- Glanceable first: the answer to "is it healthy?" is visible on a phone with no interaction.
- Read-only and honest: show real states, timestamps and counts, and degrade one card when a collector fails, never the
  whole page.
- Private by design: vault content appears only under `/notes`, and no page shows the content of messages or of other
  private files.
- Self-contained: no external fonts, CDNs or runtime services.
- Quiet and dependable: it is infrastructure, not a product to be marketed.

## Accessibility & Inclusion

None required beyond the spec: mobile-first and readable on a phone, with no external dependencies.
