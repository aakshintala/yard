# Models: a list per step, picked by quota

Status: proposal, 2026-12-03. Items marked UNVERIFIED are claims nobody has checked.

## The problem

| Fact | Where |
|---|---|
| Spec 4.4 says the conductor "picks each job's model from the model ladder and quota headroom at launch" | spec.md |
| Config names one model per step, and one per review tier. Nothing reads quota | `[models]`, `GET /api/system` returns `quota: []` |
| A job whose provider is out of quota fails at its first step and parks `job_failed` | contracts.md, Conductor |

Yard runs on subscriptions with weekly and hourly limits, across several providers. When one runs out, every ticket whose next step names a model of that provider parks, one park each, until a role notices and edits the config. parks.md calls that shape a wait: it clears with no change to the ticket.

The project that yard is sized for paces its lanes by quota today, by hand: the lowest-priced model that covers the job and still has headroom, read from a quota feed when the job is placed.

## What this design sets

1. Each step names an ordered list of models, not one (section 1).
2. `yardd` keeps a reading of each provider's quota, from a feed when there is one and from what jobs report when there is not (section 2).
3. A job takes the first model on its list that the rules allow (section 3).
4. When no model on the list is allowed, the ticket waits. Nothing parks (section 4).

## 1. A list per step

Every place config names a model takes a list. A single table, as today, is a list of one, so existing configs load unchanged.

```toml
[models]
build = [
  { model = "<model-a>", family = "a", provider = "p1" },
  { model = "<model-b>", family = "b", provider = "p2" },
]

[models.review]
normal = [
  { model = "<model-c>", family = "b", provider = "p2" },
  { model = "<model-d>", family = "c", provider = "p3" },
]
```

A step by tier. Today only the three review steps choose a model by the ticket's tier (`small`, `normal`, `deep`); a build or a fix runs on one model whatever the work. Any step may now be written either way:

```toml
[models.build]
small  = [{ model = "<small-model>",  family = "a", provider = "p1" }]
normal = [{ model = "<medium-model>", family = "a", provider = "p1" }, { model = "<model-b>", family = "b", provider = "p2" }]
deep   = [{ model = "<large-model>",  family = "a", provider = "p1" }]
```

| Rule | Detail |
|---|---|
| Form | A step's value is a list (one list for every tier, as above and as today) or a table with all three of `small`, `normal` and `deep`, each a list. A table missing a tier fails config load |
| Which tier | The ticket's tier when the job starts. A ticket is `normal` until a role sets its tier (`yard ticket tier`) or the conductor raises it to `deep` for a diff under a deep path, so a build can run at `normal` and its fixes at `deep` |
| Inside the tier | The list is walked by the rules of section 3, quota included. Quota never moves a job to another tier's list: with no entry of its tier able to run, the ticket waits (section 4) |
| The default config | `build` and `fix` by tier, a small, a medium and a large model of one family; `questions`, `diagnose`, `merge` and `check-repair` stay single lists |
| Reviews | The rule that a review list holds a family outside the author's is checked against the build and fix lists of every tier |
| The `summarise` step | Optional (ticket 17, console-api.md Summarise). A thread's summary job takes its `small` list, as a small job. With no `summarise` key it takes the `fix` step's, since the default config gives the review steps no tiers to take the lowest from |

Rejected: letting quota fall through to a cheaper tier. A deep ticket built on the small model fails review rounds that cost more than the wait. Rejected: a job choosing its own model by reading the ticket. The tier is already the record of how hard the work is, set by a role or by the diff.

| Key on an entry | Meaning |
|---|---|
| `model`, `effort`, `family` | As today |
| `provider` | The subscription the model draws on: the name the quota reading uses. Optional in every config. Two entries that draw on one subscription should name it, or each learns the limit separately. An entry with none gets the provider `model:<model>`, so a limit it hits is still marked, against that model alone, and later jobs on it wait rather than fail in turn |
| `quota_key` | Optional. A limit inside the provider that applies to this model alone, when the provider has one |
| `display` | Optional. The model's name as a reader should see it. Used by the console only |
| `harness` | Optional. The program the job's model runs in, where a ticket may need to avoid one (`not-harness:<name>`, move.md). Read by that mark only |

An entry is a model at an effort, so one model at two efforts is two entries, written `<model>:<effort>` wherever an entry is named. Two entries on one provider run out together, so quota never moves a job from one to the other; the second is there for a role to choose (section 3).

The order is the preference: the first entry is the model wanted when quota is no object. A role's `model` (roles.md section 1) takes the same list form.

Config load fails when a review, behaviour or verify list has no entry of a family other than every family on the build and fix lists: such a config could reach a review nobody may run.

## 2. The quota reading

`yardd` holds one reading per provider:

| Field | Meaning |
|---|---|
| `status` | `healthy`, `warning`, `critical`, `depleted`, or `unknown` |
| `left` | Percent left on the tightest limit, when known |
| `resets_at` | When that limit resets, when known |
| `at`, `source` | When the reading was taken, and `feed` or `job` |

Two sources:

| Source | How |
|---|---|
| A feed | `[quota] feed = "<url>"`: a local HTTP endpoint that returns, per provider, a status and its limits with percent left and reset time. The feed may take many seconds to answer, since it refreshes first, so `yardd` reads it in the background every `[quota] refresh_secs` (default 60, timeout 30) while any ticket is open, tickets waiting on quota included, and a pick uses the last reading; no job waits on the feed. So quota that comes back is seen within a minute, with no job needed to ask. Hosts that log in to the same subscriptions show the same numbers, so `yardd` reads the one feed on its own host and does not add readings up. The status is the feed's own: it knows the pace, so 40 percent left on the last day of a week is healthy and 40 percent left on the first is not |
| A job | A job that fails with a provider's limit message sets that provider to `depleted` until, in order: the reset time the message gives; else the feed's reset time for that provider's tightest limit; else `[quota] backoff_minutes` (default 30) from now. The messages are config: `[quota] limit_patterns`, tried for every provider, an entry with no `provider` included, and `[quota.providers.<name>] limit_patterns`, tried for that one as well. Each is a list of regular expressions matched against the failed job's output, which is its final text and the harness's own error output (a builtin harness writes its limit message to the second alone; a job output that cannot be read is an error of the pass, not a job that hit no limit), with an optional capture group named `reset` holding an epoch time. They are config and not code because harnesses change their wording and most of these messages have never been seen in a real run |

Rules for a reading:
- A feed reading older than `[quota] max_age_minutes` (default 30) is `unknown`. So is a provider the feed does not list, or lists as unavailable.
- `unknown` is not empty. An unknown provider may be used; it is tried after the ones known to have room.
- A `job` reading of `depleted` wins over a newer feed reading until its time passes: the provider refused a job, whatever the feed says.

Readings are stored, so `GET /api/system` `quota[]` is filled (console-api.md ticket 9) and a restart does not forget a provider that refused.

Without a feed the design still works, on the second source alone: the first job to hit a limit moves every later job to the next model.

## 3. Picking

When a job is about to start, `yardd` walks the step's list in order and takes the first entry that passes every row:

| Rule | Detail |
|---|---|
| Family, for a review, behaviour or verify job | Not a family recorded on the ticket's build and fix jobs (contracts.md, Reviews). Unchanged |
| Family, for a fix job | The family of the ticket's build job, when the list has a usable entry of it. A fix by a second family widens the set the reviews must avoid, so it is the last resort, not the second choice |
| Harness, by host | Not an entry served by a harness the job's host refuses: `worker.toml` `refuse_harness` (harness.md section 1), which the worker sends in its `capacity`. The host's refusals take entries out of the list first, and the other rows of this table then pick among what is left, so one list serves every host. The review worker is a host and is read the same way. With no entry left the pass waits as section 4 gives, and the wait names the refused harness |
| Quota | The provider's status, and the entry's `quota_key` when set, is `healthy` or `warning`. `critical` passes only for a ticket already in flight: finish what is started before starting more. `depleted` never passes. `unknown` passes |
| Floor | `[quota.providers.<name>] min_left` (default none): the entry is skipped while the reading's `left` is known and below it. For a provider someone wants kept in reserve |
| Order among those that pass | List order, with `unknown` entries after the known ones |

The pick is recorded on the job's row (`model`, `family`, `provider`, as today plus `provider`) and as `job.model_picked` with the entries passed over and why. A pick that is not the first entry is a fallback, and section 5 counts them.

A job that fails on a limit is started again by a fresh pick over the whole list: the first entry that passes and that this job has not yet tried, wherever it sits, since an `unknown` entry ranked behind the one that just failed may be earlier in the list. It is recorded as `job.retried` with `rule` `quota`, and is bounded by the list's length: an entry the pass has already started this job on is not taken again, whatever its reading says (with `backoff_minutes` at 0 it would be eligible at once). When every entry has been tried or is out, the pass waits on `quota:<step>`; the next pass starts over.

The retry that exists stays as it is: a job that failed without reaching a model for another reason, such as a hub that refused the prompt, is started once more on the same model (contracts.md). The two are counted apart, so a quota move does not use up that retry and that retry does not move the job along the list. That retry starts on the entry the failed job ran on, whatever the readings say since: if its provider has run out in between, the job fails on the limit and moves along by the quota rule. The entries a job's quota retries have tried are those of its own chain of retries; a job that ended with no retry starts the next one over.

A job that fails for any other reason parks `job_failed`, as today. Quota moves a job along the list by itself; failure never does (#2). Moving a failed ticket to a stronger model is a decision, and it is the role's that takes the park:

| Item | Rule |
|---|---|
| The command | `yard unpark <ticket> --model <model>[:<effort>]`, on a `job_failed`, `finding_stuck`, `round_limit` or `no_progress` park |
| Who | Any role (identities.md section 1: every role holds every role command) |
| What it may name | An entry on the list of the step the ticket parked at, by model and, when the list holds the model at more than one effort, by effort too. Raising the effort on the same model is the common move. Where the step is written by tier, an entry of any of its tiers may be named, which is how a role moves one ticket up from the medium model to the large one. A model or effort on none of the step's lists is refused, naming the list, so what can run is still what config says |
| What still applies | The family rules and the quota rules of this section. A named entry that fails them is refused, saying which rule |
| How long it lasts | For that step on that ticket until it merges or closes: later fix jobs do not drift back. A later `--model` replaces it |
| The record | `unparked` gains `model`; the job's `job.model_picked` carries `chosen_by` with the role |

Rejected: one rung up by itself after a failed job. The evidence behind #2 was that a stronger model seldom fixes what stopped a weaker one, and the automatic step hides the cause from the role that takes the park. With the move as a command, the role reads why the job failed first, and section 5 counts how often its choice merged.

The spend brake and a list. The brake stops a ticket whose cost is more than eight times the upper median of the cost of its repo's merged tickets (spec section 4.4, contracts.md). The multiple does not change here; only what is counted does. With one model per step a token meant one thing. With a list it does not: a ticket moved to a stronger entry uses fewer, dearer tokens, and one moved to a cheaper entry would trip a token brake on tokens that cost little. So the brake counts cost: each job's recorded cost, estimated by the runner or not, on both sides of the comparison. The price list's cost is what a token on an entry costs, so an entry carries no weight of its own. `spend.stopped` always has `measure` `cost` and carries `cost_usd` and `median_cost_usd` beside the raw token counts.

Jobs with no cost recorded. Some harnesses report no usage, and on one busy day about half the job records had none. The brake would see zero for them and never fire. So a started job with no cost is counted at the upper median cost of the repo's jobs of its step and of the tier it ran under, as recorded on the job's row, on both sides of the comparison. With no costed job of that step and tier, it is counted at the median of its step across tiers; with none of its step either, at $0. A later raise of the ticket's tier does not change an earlier job's estimate. `spend.stopped` carries `estimated_jobs`, how many of the ticket's jobs were counted at a median, and `jobs_at_zero`, how many were counted at $0, so an undercount is seen. `estimated_share` stays the part of the cost the runner itself estimated. `yard status` shows `jobs_without_cost` per step and runner (ended jobs with no cost, however counted; t-456) and `jobs_at_zero` per step (started jobs with no cost, running ones too, that the brake counts at $0).

Rejected: wall minutes or a job count as the fallback measure. Wall time is not spend (contracts.md), and the round limit already stops a ticket on job count.

The brake is a backstop. What stops a ticket day to day is the round limit and the quota wait.

Rejected: an allowance per PR, such as one review on a reserved model. It is a second budget to keep and explain; `min_left` on the provider does the same job with one number.

Rejected: picking by price across the whole list each time. The list's order already states the preference, and a config's author can see what will run.

## 4. When nothing on the list may run

| Case | What happens |
|---|---|
| No entry passes, for a ticket in flight | The pass ends as a wait on `quota:<step>` (parks.md section 1). No park, no `pass_failed` count, no lane held past the wait: the ticket keeps its claim but counts against no host's lane cap while it waits, and takes a lane again through admission when its pass starts |
| No entry passes for a ready ticket's first step (the first job its record puts next: its questions, its diagnosis or its build, not a later one), read by the rules of a pick: an entry the ticket's `not-harness` marks, or the harnesses its host refuses, pass over does not pass | The dispatcher does not launch it, and lanes stay free. No pass runs, so the dispatcher itself opens `quota:<step>` when it skips the first such ticket, counts the ready tickets it skips for that reason, and closes the condition on the tick where none is skipped and no ticket in flight waits on it |
| The alert | One `alert` to flywheel when a `quota:<step>` condition has been open `[waits] alert_after_minutes`, naming the providers, their status and reset times, and how many tickets wait. A clearing `note` when it ends |
| A review with no family left | The same wait. Its alert says which families the ticket's author jobs used, since the cure may be a list entry, not time. The condition names every holder's reasons, not the last pass's, and a holder takes its own away when it stops waiting |

Yard spends only what the configured subscriptions hold. It never turns on a provider's paid overage and never falls back to a pay-per-token key; a list entry that would do either is the config author's choice, made where the owner can read it.

## 5. What to measure

`GET /api/system` gains, per provider over 7 days:

| Field | Meaning |
|---|---|
| `quota[]` | The current reading: `name`, `status`, `left`, `reset`, `source`, `at` |
| `picks` | Jobs started, and how many were fallbacks |
| `tokens` | Tokens those jobs used |
| `model_moves` | `--model` unparks, and the share of those tickets that then merged with no further park |
| `limit_failures` | Jobs that failed on a limit: each is a reading the feed should have given |
| `waited_minutes` | Time `quota:<step>` conditions were open, per step |

`limit_failures` near zero with a feed, and `waited_minutes` near zero, mean the lists are long enough. Fallback picks that fail review more often than first picks mean a list's second entry is too weak for its step; the rounds report (review-rounds.md) gains the picked model per round so that can be read.

UNVERIFIED:
- The limit patterns. One harness reports a rejected rate limit with a reset time in its event stream; two report a plain error string with none; for the rest no limit message is known. None has been seen in about 12,000 recorded jobs, so every pattern starts as a guess from tests and stream formats. `limit_failures` (above) beside `job_failed` parks whose output names a limit is how a wrong pattern shows.
- That the job's output as yard stores it still holds the harness's limit event; the layer that runs the harness may drop it.

Checked: the lane hosts each serve a quota feed locally and log in to the same subscriptions, so one reading per provider fits both.

## Contract changes

| Where | Change |
|---|---|
| contracts.md Config | `[models]` entries are lists; `provider`, `quota_key`; `[quota]` `feed`, `refresh_secs`, `max_age_minutes`, `backoff_minutes`, `limit_patterns`; `[quota.providers.<name>] min_left`, `limit_patterns` |
| contracts.md Events | New `job.model_picked` (`job`, `model`, `provider`, `skipped[]` of `model` and `why`); `job.retried` `rule` gains `quota`; `unparked` gains `model`; `spend.stopped` gains `estimated_jobs` and `jobs_at_zero` |
| contracts.md Conductor | A job failed on a limit is started on the next entry; no entry is a wait, not a park |
| parks.md section 1 | Wait condition `quota:<step>`, alert to flywheel |
| spec.md 4.4 | "picks each job's model from the model ladder and quota headroom" becomes: from the step's list, by the rules of this document |
| console-api.md | `quota[]` gains `status`, `source`, `at`; the per-provider measures of section 5 |

## Tickets

Each is filed by the coordinator.

### M1. A list of models per step

Done when:
- [ ] Any `[models]` step loads as a list or as a table of the three tiers; a job takes the list of the ticket's tier at its start; a table missing a tier fails config load; the default config tiers `build` and `fix`.
- [ ] Tests: a `small` ticket builds on the small list and a `deep` one on the deep list; a ticket raised to `deep` after its build runs its fix on the deep list. (D-56-1: the depleted-tier test moved to M2, which has the readings it needs; in M1 a list the family rules leave empty is a wait that names the step and says no entry is usable.)
- [ ] Every `[models]` key and a role's `model` take a list or a single table; `provider` and `quota_key` load; a review list with no family outside the author lists fails config load.
- [ ] A job takes the first entry the family rules allow, and a fix prefers the build's family; `job.model_picked` is appended and the job's row records `provider`.
- [ ] The spend brake compares cost, and a job with no cost counts at the median of its step and tier, then of its step, then $0.
- [ ] Tests: a ticket whose jobs record no cost is stopped on the estimate of their step and tier, and `spend.stopped` gives `estimated_jobs` and `jobs_at_zero`. A single-table config behaves as today; a review skips an entry of the build's family and takes the next; a fix takes the build's family when it is second on the list.

### M2. Readings from jobs, and the quota wait

Depends on: M1; parks.md P2.

Done when:
- [ ] A job whose output matches one of `[quota] limit_patterns` or of its provider's `limit_patterns` sets the provider `depleted` until the captured reset or `backoff_minutes`; a pattern that does not compile fails config load; readings are stored and survive a restart.
- [ ] That job is started on the next passing entry as `job.retried` with `rule` `quota`, outside the one-retry count.
- [ ] With no passing entry the pass waits on `quota:<step>`; a ready ticket is not launched and the dispatcher opens and keeps the same condition; the alert and clearing note follow section 4.
- [ ] An entry with no `provider` is marked under `model:<model>`; a failure that never reached a model for another reason keeps its one retry on the same model.
- [ ] Tests on the fake runner and clock: with every entry of the ticket's tier depleted the ticket waits and no other tier's entry is used (moved from M1, D-56-1); a limit failure moves the next job to the second entry; with a list of an unknown entry then a healthy one, a limit on the healthy one retries on the unknown one; twenty ready tickets and no passing build entry give one alert with no pass run; a single-table config with no `provider` that hits a limit waits and does not fail a second job; a hub refusal is retried once on the same model; with one entry, twenty tickets give one alert and no park, and run again after the backoff.

### M3. Readings from a feed

Depends on: M2.

Done when:
- [ ] `[quota] feed` is read in the background every `refresh_secs` while a ticket is open, and no job start waits on it; stale or missing readings are `unknown`; a `depleted` reading from a job with no reset in its message takes the feed's reset time.
- [ ] Picking follows section 3's quota and floor rows; a `job` reading of `depleted` outlasts a newer feed reading until its time.
- [ ] Tests on a fake feed: `depleted` skips an entry; `critical` is used by a ticket in flight and not to launch one; `unknown` is tried after a known entry; an entry under `min_left` is skipped; a feed that takes 20 seconds to answer delays no job.

### M4. Quota on the System tab

Depends on: M2.

Done when:
- [ ] `GET /api/system` returns `quota[]` and the measures of section 5, and the System tab shows them; `GET /api/rounds` carries the picked model per round.
- [ ] Test: a store with known picks, fallbacks and limit failures gives the expected figures.

### M5. A role moves a parked ticket to another model

Depends on: M1; identities.md ticket 17.

Done when:
- [ ] `yard unpark <ticket> --model <model>` follows section 3's table: any role, an entry on any tier's list of the parked step, the family and quota rules, each refusal naming its rule and writing nothing.
- [ ] The choice holds for that step on that ticket until merge or close, and `job.model_picked` carries `chosen_by`.
- [ ] `GET /api/system` returns `model_moves`.
- [ ] Tests: a lane is refused; a model off the list is refused; with one model listed at two efforts, `--model <model>:<effort>` picks the second and the bare model name is refused as ambiguous; after `--model`, the next two fix jobs both run on it; a review is refused an entry of the build's family.

## Amendment 2026-12-09: a host that cannot run a ticket's steps

Section 3 takes a host's refused harnesses out of a step's list, and section 4 makes the pass wait when nothing is left. A wait is right for quota, which time cures. Time does not cure a refusal. On 2026-12-09 every review model was on one harness and one host refused that harness; each ticket built there reached its review and waited, and the host ran nothing for seven hours.

| Item | Rule |
|---|---|
| A host fits a ticket | When every step the ticket's pipeline can reach at its tier has at least one list entry that the host's `refuse_harness` and the ticket's `not-harness` marks leave in. Quota is not read: it changes by the hour, and section 4 already handles it |
| Placement | Offers a ticket only to a host that fits it. This replaces section 4's check of the first step alone for refusals and marks; the quota check of the first step stays |
| No host fits | The ticket stays ready and unplaced. The dispatcher opens the condition `fit:<step>` for the first step no host can run, and section 4's alert rule applies to it after one tick, not `alert_after_minutes`, naming the step, each host and the harness it refuses. The alert goes to the role `[alerts] host` names |
| A ticket in flight that stops fitting | A list or a `refuse_harness` changed under it, or it was placed before this rule. When a pass finds no entry and every entry was passed over for a refusal or a mark, the pass does not wait: the ticket parks, cause `host_fit`, taken by the role `[alerts] host` names, and its lane is free. The park names the step, the host and the harness |
| Ending that park | `yard ticket mark <ticket> host:<name>` to a host that fits moves it and unparks it (parks.md section 3). So does a config change after which the host fits: the dispatcher unparks it at the next tick |
| A mixed case | Some entries refused and at least one out of quota: section 4's wait, since time can cure it |
| The lane | A wait under section 4 holds no lane, as section 4 says. A `no_model` wait that keeps its lane is a defect against that row |
| Where fit reads | The candidate host's own `refuse_harness` and the ticket's marks, whatever review trust routes a review, behaviour or verify job to: fit never reads the review worker's refusals. Nothing about where a review runs changes |
| The diagnosis | Fit reads the `deep` list for the diagnosis of a ticket whose diagnosis a role ran again (`yard diagnose again`), as the pass does, and the ordinary list otherwise. A `host_fit` park at that step ends only when the list the pass will walk fits |
| Keeping the lane given up | A ticket whose wait held no lane keeps it given up until admission lets it in: a refusal that replaces the wait's row (`lane_cap`, `paused`) holds no lane either, so the ticket never runs over the cap |

The config this guards against is still wrong. A list whose every entry is on one harness leaves a host that refuses the harness with no work, and the cure is a list entry or the harness on that host. The alert says so.

Rejected: running the review on another host that accepts the harness. A review needs only the PR head, but a lane host runs a job in the ticket's worktree, which exists on one host. A second host needs a checkout, a token for the fetch and a place for the result, and the review worker is that mechanism already (worker.md section 3). A second copy of it on lane hosts doubles the trust rules for one config error. Rejected: leaving it a wait with a faster alert. The lane or the claim stays tied to a host that will never run the step, and the ticket cannot go elsewhere without a role noticing.

### M6. A host must fit a ticket's steps

Done when:
- [ ] Placement offers a ticket only to a host with a usable entry for every step its pipeline can reach at its tier, by `refuse_harness` and `not-harness` (tests: a host refusing the only review harness is offered nothing; a second host is offered the ticket).
- [ ] With no host fitting, the ticket stays ready, `fit:<step>` opens, and one alert naming the step, the hosts and the harnesses goes out within one tick; it closes when a host fits (test).
- [ ] A pass with no entry left, every entry passed over for a refusal or a mark, parks the ticket with cause `host_fit` and frees its lane; with one entry out of quota it waits instead (tests for both).
- [ ] A `host:` mark to a host that fits, or a config change that makes the host fit, ends the park (tests).
- [ ] A section 4 wait holds no lane: a ticket waiting `no_model` does not count against its host's lane cap (test).
- [ ] contracts.md names the condition, the park cause and the rule.

## Amendment 2026-12-11: a step that fails instantly on a host stops there (DECISION-pipeline-3, D-548-1)

The amendment above covers a host that refuses a harness by config. A host can also fail a step's jobs before any model runs for a cause no config names: a harness that does not start, a runner that refuses the job. Each job fails at once, the next takes its place, and the lane burns through them with nothing done.

| Item | Rule |
|---|---|
| Instant failure | A job that failed before any model turn started: the runner refused it, or its harness failed to start (a start the job runner refused, or a failed job that used no tokens and left an error, in its text or the harness's own error output, or whose text matches a never-reached-a-model rule). No time threshold. A job counts once in a run, however often and in whatever order other jobs are offered between: a refused start leaves the job for the next pass to start again, and its refusals are one failure. The job that makes the stop is ended |
| The same error | The same text, all of it, once every number and id (a run of digits, a hex id) is stripped. A word that only holds a digit, such as `fiber2`, keeps its letters |
| The step | The pipeline node and the model entry (`<node>:<model>[:<effort>]`), so only the failing combination stops. The node is the author's own (`build`, `fix`, `repair` for a check repair, `merge` for a merge repair, `diagnose`, `questions`) or the review's (`code_review`, `behaviour_review`, `second_review` for the review of a diff touching the named paths; a verify takes the node whose findings it closes) |
| The host | Where the job ran: for a review, behaviour or verify that review trust sends to the review worker, that worker, whichever host holds the ticket; else the ticket's host. The count, the stop, the alert and `yard host resume` all name it |
| The count | Consecutive, per host and step, each job once. A job of the step that goes past a model turn (one that ends `blocked` or `question`, or is stopped by `yard job stop` after it, included), succeeds, or fails with a different error starts it again |
| The stop | At `dispatch_stop_after` failures in a row (default 5, 2 to 50; settings.md), yardd stops dispatching the step on the host: a pick there passes the entry over. Event `dispatch.stopped`. The stop is kept in the store, so it outlives a restart, and `yard status` lists it. Nothing clears it on its own |
| The alert | One alert per stop, naming the step, the host and the error, to the role `[alerts] host` names, as the `fit:<step>` alert. A stop after a resume raises a new one |
| A ticket at a stopped step | When no other entry of the step may run on the host, its pass waits with reason `dispatch_stopped`, shown by `yard ticket show` and `yard waits`. It holds no lane. Placement offers a ready ticket only to a host where the stops leave an entry of every step; with none, the ticket waits `dispatch_stopped` and opens no `fit:` condition. A ticket already placed stays placed: a role moves it with a `host:` mark (parks.md section 3) or resumes the step |
| Resume | `yard host resume <host> <node>:<model>`, or `<node>` alone for every model of it, by any role or admin. Event `dispatch.resumed`, naming who |
