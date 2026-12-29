# Web showcase: factory timeline and public figures

Status: design for t-2884; not built or approved for publication. This ticket
ships this document and invented JSON only. No exporter, real figures or website
publication is included. The invented garden-journal day stays the default and
requires no exporter. Native apps do not change. The web build never connects to
a real Yard, including for sign-in, queries, images or telemetry.

## Ticket to factory

In the web showcase only, the ticket screen's Back control opens **Factory
timeline**, focused on that ticket, rather than returning directly to the place
that opened it as Back does today. Its accessible name is “Back to factory
timeline”. The timeline's Back returns to that original place with its scroll
position kept. Browser Back follows these same screen transitions; opening a
ticket directly uses Home as the original place. Native Back remains unchanged.
A ticket pressed on the timeline opens its ticket screen without adding another
copy of the timeline to navigation history.

The timeline shows questions, build, review, verification, checks and merge;
failed attempts remain beside their retries. A review pass/fail is explicit;
escalation is a separate marker from standard to stronger model tier, never a
provider or model identifier. Waiting and escalation have no prose explanation.
A public ticket screen uses only synthetic identity, fixed labels and public
issue/PR links: it must not hydrate a real ticket's title or description.

A 12-second replay moves a playhead across relative elapsed time and reveals
stage bars and retry arrows in order. Bars never change position. Play is opt-in,
once, not a looping animation. Pause, Resume, Restart and a keyboard-operable
slider are always available; leaving the view, hiding the tab or opening a link
pauses it. Scrubbing while paused never resumes. The complete ordered event list
is always available to assistive technology without announcing every frame.
Reduced motion starts and stays at the complete static view: no moving playhead,
fades, auto-scroll or reveal; slider selection highlights an event instantly.
Toggling reduced motion during replay stops it. No information depends on motion,
colour or hover. Buttons have text and a 44-point minimum target.

At 900 CSS pixels and wider, tickets and their stages are rows on a shared
relative-time axis, with a selected ticket's event list alongside. Below 900,
there is one vertical event list for the selected ticket; ticket selection is a
stack of buttons above it. No horizontal scrolling is needed. Both layouts show
rounded durations, attempt numbers, outcomes and model tiers. Focus stays on the
control used; playback never moves focus.

Desktop sketch (all words below are bundled UI labels, not exported prose):

```text
Back   Factory timeline    Invented day | Public figures
24 hours | 7 days     Last update: ... UTC     Invented data
Public work only: 30 lane-minutes (rounded; not factory utilisation)
Play  Restart  [------------slider------------]
Ticket 1  Questions--Build X--Build ✓--Review X--Stronger--Review ✓--Merge
Ticket 2  Build-----------Review ✓---Checks ✓---Merge    | Event details
                                                          attempt 2, stronger
```

Phone sketch:

```text
Back   Factory timeline
Invented data · Last update: ... UTC
[24 hours] [7 days]   [Curated demo]
Public work only: 30 lane-minutes
[Ticket 1] [Ticket 2]
[Play] [Restart] [slider]
  Questions ✓  5 min
  Build ×      attempt 1, standard
  Build ✓      attempt 2, standard
  Review ×     attempt 1, standard
  Escalation   standard → stronger
  Review ✓     attempt 2, stronger
  Merge ✓
```

Use a new showcase view, not `pages.md`'s Timeline part. That part is a static
list of at most 40 events in a role-authored page, with role metadata and optional
live queries. It has no replay, shared relative axis or snapshot fallback.
Sharing small drawing primitives later is fine; importing its page format,
query machinery or role attribution is not. No Pages contract changes here.

## Snapshots and privacy budget

Public figures are explicitly selected by a visitor; they never replace the
default invented day. Offer 24-hour and 7-day windows, ending at the same UTC
hour boundary, from one atomic bundle. Only completed tickets whose whole trace
fits within that window are included; a 7-day ticket may consequently be absent
from 24 hours. These are sampled public completions, not a statement of all work.
At most 20 tickets per window and 40 events per ticket, chosen by completion
order, newest first, before synthetic IDs are assigned. The curated trace is
separate and persists outside either window.

Always pin “Last update: <generated_at UTC>” above the scrolling content, together
with Invented data or Public figures. Show absolute UTC time and age, not age
alone. In invented mode show the fixture's shifted startup timestamp, explicitly
labelled invented, never a claimed successful export. Public snapshots expire
30 minutes after generation; the browser checks the lease every minute and on
visibility/focus return. Old, missing, unreadable, unsupported or invalid bundles
show the invented day, labelled “Invented data · public figures unavailable”,
not an error screen, stale public bars or a blank. If an old generation time is
known, show “Last public update: ... UTC (expired)” as a second line. The curated
trace follows the same lease and fallback rules despite its historical content.

Absolute ticket start/end times, lane identity, host capacity, idle time, queue
size, all-repo totals, costs, tokens and model names are omitted. Each ticket's
clock begins at zero; relative offsets and durations are rounded down to five
minutes (zero means less than five minutes). Timings are rounded independently,
so the UI must not present their sums as exact elapsed time. Counts are counts
of the included records only. Lane use means summed active job time for these
public traces, with overlapping jobs counted separately, rounded down to 30
lane-minutes. It is NOT a percentage, an occupancy chart, or total factory use.
No idle gaps or denominator expose private-repo work. No row is shown for omitted
work. The two overlapping windows are not added together.

Public links can correlate tickets with public commit times; relative timings
and counts still disclose coarse effort on those public tickets. Rounding does
not anonymise that. Only owner-approved public repos and completed tickets are
eligible; owner review accepts this residual disclosure. Do not compare these
figures with private totals, export scheduling delays or explain missing work.
Synthetic IDs are reassigned per bundle, not hashes of internal IDs; curated ID
is a fixed synthetic value. Internal mapping stays private.

## Exact export format (version 1)

Build new typed records from the fields below. Never serialise then redact a
ticket, event, post or log. Unknown properties are errors at every depth, not
silently ignored. Every field is required; no nulls, extensions or metadata.
Strings below are fixed enums, constrained IDs, timestamps or validated public
links, never arbitrary text. JSON is UTF-8 with finite integers only.

A publication bundle contains exactly `v`, `generated_at`, `expires_at`,
`snapshots` and `curated`. A snapshot or trace can be validated independently
against its object definition. The examples below are those two objects, not a
third wire format.

| Field (object) | Type and allowed values | Example |
|---|---|---|
| v (bundle) | integer, exactly 1 | 1 |
| generated_at (bundle) | UTC RFC3339 seconds, scheduled quarter-hour | `2026-12-28T12:00:00Z` |
| expires_at (bundle) | same timestamp type, exactly generated_at + 30 minutes | `2026-12-28T12:30:00Z` |
| snapshots (bundle) | array of exactly two snapshots, 24 then 168 hours | see below |
| curated (bundle) | array of zero or one trace, kind curated | see below |
| window_hours (snapshot) | integer enum 24, 168 | 24 |
| window_end (snapshot) | UTC RFC3339 seconds, hour boundary at/before generated_at, less than one hour old | `2026-12-28T12:00:00Z` |
| lane_minutes (snapshot) | integer 0–1000000, multiple of 30; sum of included active job minutes rounded down to 30 | 30 |
| tickets (snapshot) | array of 0–20 traces, kind rolling | see below |
| id (trace) | `s` followed by 3 decimal digits; unique within a window; curated always `s000` | `s001` |
| kind (trace) | enum rolling, curated | `rolling` |
| links (trace) | array of 1–2 public links; no duplicates; at most one issue and one PR | see below |
| lane_minutes (trace) | integer 0–1000000, multiple of 30, active job minutes rounded down to 30 | 30 |
| events (trace) | array of 1–40 events, chronological by rounded offset, ties retain source order | see below |
| kind (link) | enum issue, pull | `pull` |
| url (link) | canonical `https://github.com/<owner>/<repo>/issues/<n>` for issue or `/pull/<n>` for pull; positive decimal n, no query, fragment, credentials or port | `https://github.com/example/showcase-fiction/pull/12` |
| stage (event) | enum questions, build, review, verify, checks, merge, wait, escalation | `review` |
| outcome (event) | enum passed, failed, waiting, escalated | `failed` |
| attempt (event) | integer 1–99, attempt within its stage | 2 |
| tier (event) | enum standard, stronger | `stronger` |
| offset_minutes (event) | integer 0–10080, multiple of 5, relative to first event | 15 |
| duration_minutes (event) | integer 0–10080, multiple of 5 | 5 |

Link owner/repo components are canonical GitHub ASCII names returned by the
visibility lookup, not source text; reject anything outside GitHub's canonical
name grammar. Only the two linked public resource kinds above are permitted.
Every link in one trace must belong to the same repo, which must be an approved
repo confirmed public. Verify the issue/PR exists and is public; never follow a
redirect into a different repo without validating that repo anew. Reject, rather
than truncate, bounds violations. First offset is zero. Wait has outcome waiting;
escalation has outcome escalated and tier stronger, zero duration; other stages
have passed or failed. A retry increments that stage's attempt. Failed attempts
must not be overwritten by later passes. Stronger tier remains stronger after
escalation. Rolling traces end in a passed merge. Curated traces obey the same
completed-trace rules. Bundled UI labels, including the demo caption, are reviewed
source assets, not fields that an exporter can fill.

Never export conversations, titles, descriptions, explanations, machine names,
network details, credentials, paths, commands, source identifiers, or any free
text. Public issue/PR URLs are the sole constrained exception for a public
address. No URL to Yard or to a private media server is permitted.

### Made-up snapshot

These links and figures are invented examples, not a claim that those resources
exist. The exporter would require real public-link verification, not accept
these examples as approved repos. Sample validation uses a fake visibility service.

```json
{
  "window_hours": 24,
  "window_end": "2026-12-28T12:00:00Z",
  "lane_minutes": 30,
  "tickets": [
    {
      "id": "s001",
      "kind": "rolling",
      "links": [{"kind": "pull", "url": "https://github.com/example/showcase-fiction/pull/12"}],
      "lane_minutes": 30,
      "events": [
        {"stage": "build", "outcome": "passed", "attempt": 1, "tier": "standard", "offset_minutes": 0, "duration_minutes": 20},
        {"stage": "review", "outcome": "passed", "attempt": 1, "tier": "standard", "offset_minutes": 20, "duration_minutes": 10},
        {"stage": "merge", "outcome": "passed", "attempt": 1, "tier": "standard", "offset_minutes": 30, "duration_minutes": 0}
      ]
    }
  ]
}
```

### Made-up curated trace

The curated slot is one Fiber feature demonstration tied by its public PR link
to the ticket that built the feature. The demo itself is an invented, bundled
interactive illustration, with caption “Fiber feature demo · built by this
trace”; no recording of real conversations. The owner selects the actual public
PR and exact trace before publication. The example shows retry and escalation,
not real Fiber history. It is never removed merely for falling outside seven
days, but is removed on visibility failure, lease expiry or owner withdrawal.

```json
{
  "id": "s000",
  "kind": "curated",
  "links": [{"kind": "pull", "url": "https://github.com/example/fiber-fiction/pull/7"}],
  "lane_minutes": 30,
  "events": [
    {"stage": "questions", "outcome": "passed", "attempt": 1, "tier": "standard", "offset_minutes": 0, "duration_minutes": 5},
    {"stage": "build", "outcome": "failed", "attempt": 1, "tier": "standard", "offset_minutes": 5, "duration_minutes": 5},
    {"stage": "build", "outcome": "passed", "attempt": 2, "tier": "standard", "offset_minutes": 10, "duration_minutes": 10},
    {"stage": "review", "outcome": "failed", "attempt": 1, "tier": "standard", "offset_minutes": 20, "duration_minutes": 5},
    {"stage": "escalation", "outcome": "escalated", "attempt": 1, "tier": "stronger", "offset_minutes": 25, "duration_minutes": 0},
    {"stage": "review", "outcome": "passed", "attempt": 2, "tier": "stronger", "offset_minutes": 25, "duration_minutes": 5},
    {"stage": "verify", "outcome": "passed", "attempt": 1, "tier": "stronger", "offset_minutes": 30, "duration_minutes": 5},
    {"stage": "checks", "outcome": "passed", "attempt": 1, "tier": "stronger", "offset_minutes": 35, "duration_minutes": 0},
    {"stage": "merge", "outcome": "passed", "attempt": 1, "tier": "stronger", "offset_minutes": 35, "duration_minutes": 0}
  ]
}
```

## Export, publication and withdrawal

Run a single non-overlapping scheduled exporter on the owner's box, outside job
lanes, every 15 minutes. Use a dedicated read-only projection of structured ticket
events; no access to conversation/log bodies. Its GitHub credential is read-only
and private. No new rented machine or model call. Publication credentials can
replace/delete only showcase assets, not read Yard or administer the website.
A separate publisher receives the validated bundle in a private staging area;
it has no store access. It uploads outbound to the existing static website.
The browser fetches only same-origin static assets: no proxy, public listener,
webhook or tunnel back to Yard. No credentials, private source data or internal
mapping enters the website build, upload directory or CI artifacts.

For each run:

1. Read eligible structured records and build fresh allowlisted objects in
   memory. Batch/deduplicate repo lookups, including every repo in the currently
   published bundle and curated trace, not just newly eligible repos.
2. Ask GitHub for current visibility, without a cached public answer. Only an
   affirmative public result is eligible. Private, unknown, deleted, timeout,
   rate limit and failed lookup all drop that repo and all its traces. A failed
   visibility check aborts normal publication; do not publish a partial new
   bundle. A positively private repo is excluded from any later clean export.
3. Independently check the complete schema, ranges, link existence, provenance,
   rounded aggregates and approval version. A failed check writes no new
   snapshot or staging payload and leaves the last good bundle in place, subject
   to withdrawal below. Do not log rejected values; local diagnostics use fixed
   error codes and counts only.
4. Recheck visibility immediately before upload. Upload one atomic bundle only
   after all checks pass; publisher never serves a mixture of generations. It
   must refuse expired bundles and failed/absent approval. Staging is private,
   bounded and deleted after delivery. No public historical bundle archive.

**Withdrawal overrides last-good retention.** If any repo in the last published
bundle cannot now be confirmed public, remove the entire public bundle (both
windows and curated), purge its CDN cache and serve the invented-only site.
Do not salvage or republish unchanged real records until a clean complete check
passes. This includes a curated repo turning private. An expired lease cannot be
renewed on failure. Publisher failure triggers a private operator alert; existing
browser copies stop displaying at lease expiry. Static responses use no-store,
no service-worker persistence and no offline public snapshot; the website's
serving rule denies expired bundles independently of the browser. There is a
maximum 15-minute detection interval plus delivery time, bounded by the
30-minute lease if delivery fails. Immediate secrecy after changing GitHub
visibility is impossible; copies already downloaded cannot be recalled. The
owner must understand that limit before approving publication.

Expected incremental spend: no model tokens, no rented compute; 96 scheduled
runs/day. With R distinct repos, visibility is at most 2R requests/run plus link
checks for at most 41 distinct traces (two windows and curated), deduplicated by
URL. No unbounded retries; rate limits fail closed. Cap bundle at 256 KiB and
run at 10 seconds; upload at most about 24 MiB/day before compression. Existing
static hosting costs depend on visitors; do not promise it is free. Measure
runtime, API use and upload size locally before approval; over-budget runs
abort. This is a budget, not a measurement.

## Owner approvals and controls

Two separate owner yeses, recorded privately with exact artifact digests:

1. Before the first manual publish: approve version 1's entire field list,
   valid/invalid sample files, public repo set, exact curated trace and bundled
   Fiber demonstration, privacy correlation limits, hosting destination and
   withdrawal rehearsal. Produce an unpublished dry-run preview for this review.
2. After inspecting the first manual publication, before enabling automatic
   refresh: approve the scheduler, measured cost, lease enforcement, exact
   curated trace again, current sample bundle and successful takedown rehearsal.

A digest change invalidates the corresponding approval. Refresh may vary only
values within the approved schema, repo set and sampling rules. Adding a field,
repo, link kind, precision or changing the curated trace/demo requires renewed
first-publish review and a separate automation yes before refresh resumes.
Owner choices below are not permission to publish now.

One private operator switch disables export scheduling and publisher uploads;
turning refresh off does not implicitly keep real records public. Its default
action also withdraws all public assets, purges caches and leaves the invented
site. A separate take-down action works even if the exporter is broken: revoke
publisher credentials, remove the bundle and demo assets, invalidate caches and
check the public URL from a clean browser. Remove any retained website releases
containing the assets. The lease is the safety net, not a substitute for deletion.
No promise can retract third-party copies. Re-enabling requires visibility
checks and the still-valid approvals; a changed contract requires both yeses.

## Owner choices before publishing

These are publication selections, not unspecified implementation behaviour.
Until settled, stay invented-only with automation disabled.

| OPEN choice | Recommendation |
|---|---|
| Which public repos and completed tickets may be sampled? | Start with Fiber alone; approve its canonical public repo identity privately. |
| Which Fiber feature, exact public PR and trace? | Choose a small completed feature with a failed review, retry and stronger-tier escalation; approve a synthetic interactive demo, not a session recording. |
| Static destination and credentials | Use the owner's existing public website with a narrowly scoped upload/delete credential and expiry-capable serving rule; do not create new hosting. |
| Accept the disclosure/detection interval and measured cost? | Accept only after reviewing coarse public effort disclosure, 30-minute maximum lease and a measured dry run; otherwise keep invented data permanently. |

## Follow-up tickets, in order

1. **Invented timeline first, independent of exporter.** Add web-only navigation,
   layouts, replay and curated invented Fiber illustration using bundled
   fixtures; native unchanged. Test browser Back round trip, pause/scrub,
   reduced-motion switch, keyboard access and phone/desktop content. A fixture
   with failed build/review, retry and escalation must retain every attempt.
2. **Strict format and exporter, private dry run only.** Implement the typed
   allowlist and structured read projection, rounding and fake GitHub port.
   In-memory tests `reject_unlisted_field` (nested too), `drop_private_repo`,
   `drop_unknown_repo`, `failed_lookup_writes_nothing`, and
   `turned_private_withdraws_previous_and_curated` prove fail-closed behaviour.
   Assert no payload on a failed run, unchanged last-good on unrelated schema
   failure, withdrawal on uncertain old visibility, and no forbidden sentinel
   text reaches output. Golden samples test exact literals, quantisation and
   public-only lane totals; private work added to input must not alter output.
3. **Static publication, lease and off switch, still disabled.** Build bounded
   scheduler and separate atomic publisher. Fake-clock/fake-host tests prove
   pre-upload visibility recheck, expiry rejection, cache purge, no mixed
   generations, failure retention versus withdrawal, and take-down while the
   exporter is down. Browser tests prove old/missing/bad files and a revoked
   curated trace fall back to labelled invented data, with update time visible;
   capture requests to prove no Yard connection. Measure API/runtime/bytes.
4. **Owner review and manual publication.** Assemble exact samples, field list,
   curated demo and trace for the first yes. No real figures in this design PR.
   Test a dry-run publish/takedown rehearsal against the static host; clean
   browser sees only invented data after withdrawal and at lease expiry.
5. **Automatic refresh only after the second yes.** Present the manual site,
   measured cost and rehearsal to the owner. Test missing/mismatched approval
   refuses scheduling, approved refresh replaces atomically every 15 minutes,
   and off withdraws both rolling windows and curated assets. Record the owner's
   yes privately, never embed approval metadata or private identities in exports.
