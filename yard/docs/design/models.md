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

Every place config names a model takes a list. A single table is a list of one, so existing configs load unchanged.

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

A step by tier. Any step may choose its model by the ticket's tier (`small`, `normal`, `deep`), or name one list for every tier:

```toml
[models.build]
small  = [{ model = "<small-model>",  family = "a", provider = "p1" }]
normal = [{ model = "<medium-model>", family = "a", provider = "p1" }, { model = "<model-b>", family = "b", provider = "p2" }]
deep   = [{ model = "<large-model>",  family = "a", provider = "p1" }]
```

| Rule | Detail |
|---|---|
| Form | A step's value is a list (one list for every tier, as above) or a table with all three of `small`, `normal` and `deep`, each a list. A table missing a tier fails config load |
| Which tier | The tier a role set when the job starts, initially `normal`. A diff under a deep path raises the tier for `review` (including conflict-resolution review), `review-behaviour` and `verify` to the higher of the set tier and the raise. Every other model job uses the set tier; `yard ticket tier` applies to the next job |
| Inside the tier | The list is walked by the rules of section 3, quota included. Quota never moves a job to another tier's list: with no entry of its tier able to run, the ticket waits (section 4) |
| The default config | `build` and `fix` by tier, a small, a medium and a large model of one family; `questions`, `diagnose`, `merge` and `check-repair` stay single lists |
| Reviews | Under `review_family = "different"` (below), the rule that a review list holds a family outside the author's is checked against the build and fix lists of every tier |
| Changing a list | A PR that changes a step's list links a bench report (bench.md section 7), or says why none was run |

### When a role rates a ticket `deep`

A role rates a ticket `deep` only when one of these is true, and the ticket says which:
- it is a design;
- it must be right in several parts of the code at once, such as a migration with running jobs, or a change to the order of pipeline steps;
- a build at `normal` has already failed on it.

A long spec, app work or a file under `deep_paths` is not a reason.

Quota never falls through to a cheaper tier: a deep ticket built on the small model fails review rounds that cost more than the wait.

| Key on an entry | Meaning |
|---|---|
| `model`, `effort`, `family` | The model, its effort and its family |
| `provider` | The subscription the model draws on: the name the quota reading uses. Optional in every config. Two entries that draw on one subscription should name it, or each learns the limit separately. An entry with none gets the provider `model:<model>`, so a limit it hits is still marked, against that model alone, and later jobs on it wait rather than fail in turn |
| `quota_key` | Optional. A limit inside the provider that applies to this model alone, when the provider has one |
| `display` | Optional. The model's name as a reader should see it. Used by the console only |
| `equal` | Optional, default `false`. `true` says this entry is as good as the one before it for this kind of work, so a pick may take either by pace (section 3). Neighbours marked in a row are one group. It belongs to the entry's place on a list, not to the model: config load refuses it on a list's first entry and on a `[[models.pool]]` row, and a list set with `yard set` carries none, so it is in strict order (settings.md, "The pool"). A role's `model` list takes the key and does not read it: role sessions keep list order |
| `harness` | Optional legacy label, accepted but not used to select or exclude a harness. The model's serving `[harness.<name>]`, matched by model name or prefix, is what `not-harness:<name>` reads (move.md) |

An entry is a model at an effort, so one model at two efforts is two entries, written `<model>:<effort>` wherever an entry is named. Two entries on one provider run out together, so quota never moves a job from one to the other; the second is there for a role to choose (section 3).

The order is the preference: the first entry is the model wanted when quota is no object. A person marks as `equal` the neighbours they would take in either order, and yard then spreads work across those subscriptions; nobody reorders a list to save quota:

```toml
build = [
  { model = "<model-a>", family = "a", provider = "p1" },
  { model = "<model-b>", family = "b", provider = "p2", equal = true },
  { model = "<model-c>", family = "c", provider = "p3" },
]
```

Here a build takes `<model-a>` or `<model-b>`, whichever subscription has more to spare, and `<model-c>` only when neither may run.

A role's `model` (roles.md section 1) takes the same list form.

### The review family setting

`[models] review_family` says whether a review must come from a model family other than the one that wrote what it reads. It takes `"different"`, the default, or `"prefer_different"`; any other value is a config error naming both.

| Value | What it does |
|---|---|
| `"different"` | A review, behaviour, verify or plan verify job never runs on an author's family (section 3), and config load refuses lists that could leave one with no entry to run |
| `"prefer_different"` | The family is a preference. Such a job takes the first usable entry of another family, and an author's when none is usable. Config load checks no family rule, so lists holding one family load: someone with one subscription can run yard |

Under either value a review is a fresh session: it never resumes the session of a build or fix job.

A repo's own `[repos."<owner>/<name>"] review` (repo-policy.md section 1) answers first for its tickets, with the same two values or `"off"`, no review. A repo that sets none follows `review_family`, and so does what still runs under `"off"`: a second review for named paths and the review of a plan. Wherever this page says `review_family` of a ticket's job, it means that answer. Config load checks the lists for a second family when the shared setting or any repo asks for `"different"`.

Under `"different"`, config load fails when a review, behaviour or verify list has no entry of a family other than every family on the build and fix lists: such a config could reach a review nobody may run.

A pipeline's `plan` and `plan_verify` nodes (pipeline.md section 1) take the `build` and `verify` steps' lists, or the step a node's `models` names. Beside the build and fix rule, config load checks the plan's under `"different"`: it fails when, at some tier of the `plan_verify` list, there is a family the `plan` node's list can pick (at any of its tiers) for which that tier holds no entry of another family, and it names the pipeline, the node, the tier and that family (D-1431-1). The two lists may otherwise share families in any order, since the pick passes over the family that wrote the ticket's plan (section 3). The list's last entry is its fallback (D-1198-1), the only one that may run on the planner's family: a repo that wants the plan verified when no other family has quota puts one of the planner's family there, and no other marker names it.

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
| A feed | `[quota] feed = "<url>"`: a local HTTP endpoint that returns, per provider, a status and its limits with percent left and reset time. The feed may take many seconds to answer, since it refreshes first, so `yardd` reads it in the background every `[quota] refresh_secs` (default 60, timeout 30) while any ticket is open, tickets waiting on quota included, and a pick uses the last reading; no job waits on the feed. So quota that comes back is seen within a minute, with no job needed to ask. Hosts that log in to the same subscriptions show the same numbers, so `yardd` reads the one feed on its own host and does not add readings up. The status is the feed's own: it knows the pace, so 40 percent left on the last day of a week is healthy and 40 percent left on the first is not. What the feed returns, and how each field is read, is fixed below the table (D-183-1) |
| A job | A job that fails with a provider's limit message sets that provider to `depleted` until, in order: the reset time the message gives; else the feed's reset time for that provider's tightest limit; else `[quota] backoff_minutes` (default 30) from now. The messages are config: `[quota] limit_patterns`, tried for every provider, an entry with no `provider` included, and `[quota.providers.<name>] limit_patterns`, tried for that one as well. Each is a list of regular expressions, and one that does not compile fails config load. They are matched against the failed job's output, which is its final text and the harness's own error output (a builtin harness writes its limit message to the second alone; a job output that cannot be read is an error of the pass, not a job that hit no limit), with an optional capture group named `reset` holding an epoch time. The observed Cursor error `Increase limits for faster responses: You're out of usage. Switch to Auto, or increase your limit to continue.` also counts as a limit without a configured pattern; a matching configured pattern takes precedence for its reset. Other messages are config because harnesses change their wording and most have never been seen in a real run |


The feed (D-183-1, as amended by t-1380). `GET <[quota] feed>` returns JSON of this shape, the one the local quota service already serves, so the real feed needs no adapter and the tests' fake serves the same:

```
{"generatedAt": "<RFC 3339>",
 "providers": [{"id": "claude", "name": "Claude", "status": "healthy|warning|critical|depleted",
                "capturedAt": "<RFC 3339>",
                "quotas": [{"key": "weekly", "label": "Weekly", "percentRemaining": 37,
                            "resetsAt": "<RFC 3339>", "periodMinutes": 10080,
                            "status": "healthy|..."}]}],
 "disabledProviderIds": ["..."]}
```

- A provider's `id` is matched to an entry's `provider`; a quota's `key` to an entry's `quota_key`.
- Names for a reader: a provider's `name` and a quota's `label` are optional. One that is missing, empty or not text never makes the entry unreadable. The name shown is then made from the id or key: drop everything up to the last ":", split on "-", "_" and spaces, capitalise each word (`opencode-go` is "Opencode Go", `time:Monthly` is "Monthly"). There is no table of names and no setting. Ids and keys stay the identity for readings, history and `quota_key`.
- `periodMinutes`, the length of the quota's period, is optional. One that is not a whole number from 1 to 527040 (366 days) is as if absent, and never makes the entry unreadable. When it is absent, the length is read from the word `daily`, `weekly` or `monthly` (30 days) in the quota's `key`, else in its `label`. A quota with neither, such as a session limit, has no known period and so no pace.
- Status: the provider's `status`; when the entry has a `quota_key`, that quota's own `status` instead. A `quota_key` the feed does not list is `unknown`.
- Percent left (for `min_left`): the matched quota's `percentRemaining`, else the lowest across the provider's quotas. Reset time (for a job's `depleted` with no reset in its message): `resetsAt` of the same quota, else of the quota with the lowest `percentRemaining`.
- `at` is the provider's `capturedAt`, the feed's own time for when it read that provider, not `yardd`'s fetch time. Staleness against `max_age_minutes` is now minus `capturedAt`, so a feed serving an old cached reading reads as stale.
- A provider in `disabledProviderIds`, or absent, is `unknown`, and a provider in `disabledProviderIds` is not read at all, so an entry for it is no failure whatever it holds. Fields not named here are ignored, and an unknown status string is `unknown`.
- A failed read is a body that is not JSON, or whose top level lacks `generatedAt`, `providers` or `disabledProviderIds`, or whose `generatedAt` is not RFC 3339, or one of whose provider entries has no `id`: the last readings stand and age out.
- One bad provider entry does not fail the feed for the others (t-1380, D-1380-1). An entry cannot be read when its `status`, `capturedAt` or `quotas` is missing or of the wrong type, its `capturedAt` is not RFC 3339, a quota has no `key` or `status`, or a quota's `percentRemaining` or `resetsAt`, when present, is not a number or an RFC 3339 time. Its last stored readings, its own and its quotas', stand and age out under `max_age_minutes`, as after a failed read; the other providers are stored. It is not set to `unknown` at once, because `unknown` passes the picker: one bad Claude entry would switch the Claude reserve off. A provider never read has no reading, so it is `unknown`. The entry and its reason are logged once per change, not on every read.
- A quota with no `resetsAt` keeps its percent and has no reset time. A quota with no `percentRemaining` keeps its status, has no percent, and is left out when the provider's lowest percent is picked. Absent means the field is not there: an explicit `null` is present but bad, so the entry cannot be read.
- `percentRemaining` is compared as the feed gives it, fractions included: 9.6 is under a `min_left` of 10, and the lowest quota is chosen on the unrounded value. A reading with a status yard does not know is `unknown` but keeps its percent, so its `min_left` still applies.

`yardd` stores one reading per provider and one per quota, the second keyed `<id>#<key>`, so an entry with a `quota_key` reads its own quota. A quota's reading also stores the feed's names, `service` (the provider's `name`) and `label`, each null when the feed gave none that is usable, and `period_minutes`, the feed's `periodMinutes`, null the same way.

Pace. The pace of a quota is its percent left divided by the percent of its period still to run, read at the moment of the pick. Over 1 it has some to spare; under 1 it runs out before its reset. A provider's pace is the lowest of its quotas' that have one; an entry with a `quota_key` reads that quota's own. For example, 69% left with 74% of the week to go is 0.93. A second provider with 47% of its week left and 30% to go (1.57), and 67% of its month left and 60% to go (1.12), counts as 1.12, so it is the one to use. A quota with no percent, no reset time, a reset already past or no known period has no pace, and neither has a stale reading. A pace reads `percentRemaining` with its fraction, to two decimal places, not the whole percent a floor reads. Paces are kept in hundredths.

OPEN: free resets with an end date, which some providers give. The feed has no field for them yet. Once it has, yard shows them; using one stays a person's choice.

Rules for a reading:
- A feed reading older than `[quota] max_age_minutes` (default 30) is `unknown`. So is a provider the feed does not list, or lists as unavailable.
- `unknown` is not empty. An unknown provider may be used; it is tried after the ones known to have room.
- A `job` reading of `depleted` wins over a newer feed reading until its time passes: the provider refused a job, whatever the feed says. The feed's newest reading is kept under it, so when the job's time passes the provider reads as the feed last said (`depleted` or under its floor stays out), not `unknown`.
- The entry a job ran on, for its `quota_key` and so its reset, is found in the list its pipeline node picked from (the node's `models`, else the step's own list).

Readings are stored, so `GET /api/system` `quota[]` is filled (console-api.md (Fuel)) and a restart does not forget a provider that refused.

Without a feed the design still works, on the second source alone: the first job to hit a limit moves every later job to the next model.

## 3. Picking

When a job is about to start, `yardd` walks the step's list in order and takes the first entry that passes every row:

| Rule | Detail |
|---|---|
| Family, for a review, behaviour or verify job | Under `review_family = "different"`, not a family recorded on the ticket's build and fix jobs (contracts.md, Reviews). Under `"prefer_different"`, an entry of such a family is taken only when no entry of another family passes the other rows |
| Family, for a plan verify job | Under `"different"`, not a family recorded on the ticket's `plan` jobs, unless the walk reaches the list's last entry, its fallback. Under `"prefer_different"`, an entry of a planner's family is taken only when no other passes, wherever it sits on the list. The build and fix families do not bar it: no code is written yet |
| Family, for a fix job | The family of the ticket's build job, when the list has a usable entry of it. A fix by a second family widens the set the reviews must avoid, so it is the last resort, not the second choice |
| Harness, by host | Not an entry served by a harness the job's host refuses: `worker.toml` `refuse_harness` (harness.md section 1), which the worker sends in its `capacity`. The host's refusals take entries out of the list first, and the other rows of this table then pick among what is left, so one list serves every host. The review worker is a host and is read the same way. With no entry left the pass waits as section 4 gives, and the wait names the refused harness |
| Quota | The provider's status, and the entry's `quota_key` when set, is `healthy` or `warning`. `critical` passes only for a ticket already in flight: finish what is started before starting more. `depleted` never passes. `unknown` passes |
| Floor | `[quota.providers.<name>] min_left` (default none): the entry is skipped while the reading's `left` is known and below it. For a provider someone wants kept in reserve |
| Order among those that pass | List order, with `unknown` entries after the known ones. Under `"prefer_different"` the family preference comes first: an `unknown` entry of another family is taken before a known one of an author's. A second review ranks a first reviewer's family between the two (move.md section 10) |
| Pace among equals | Last, and only when the entry the rows above give has neighbours marked `equal`: the pick may move to one of them ("Equal entries", below). With no entry marked, nothing changes |

Equal entries. The walk above finds an entry. Of it and the entries of its `equal` group that also pass every row, the pick takes the one with the highest pace (section 2), the earlier on a tie, but it leaves the first only for a pace more than 0.1 higher, so picks do not flip on every reading. What that does not change:

- The family rules, `min_left`, a host's refusals, dispatch stops, `not-harness` marks and entries already tried take an entry out before paces are read. When a refusal takes out the first of a group, the next one is first; it does not join the group before.
- A fix stays on its build's family, and under `"prefer_different"` a pick moves only between entries the family preference ranks alike.
- A plan verify's last entry, when it is of the planner's family, stays a last resort: no pace moves the pick to it.
- A pin, the retry of a job that never reached a model, and a lane's running session keep their entry.
- An `unknown` entry stays behind the known ones, whatever its mark.
- An entry with a known status and no pace cannot be compared. If it is the first, it is taken; if not, it is passed over for no pace.

The pick is recorded on the job's row (`model`, `family`, `provider`) and as `job.model_picked` with the entries passed over and why. When two or more equals were compared, `paces` lists each, the one taken included, with its pace in hundredths (`pace_pct`). A pick that passed over an entry for any reason but its pace is a fallback, and section 5 counts them; an equal passed over on pace could have run. Under `"prefer_different"`, a review, behaviour, verify, plan verify or second review job that ran on an author's family (the planner's, for a plan verify) has `author_family` on its `job.model_picked`, which the page and `yard ticket show` show (console-api.md, `phases[].steps[]`).

A job that fails on a limit is started again by a fresh pick over the whole list: the first entry that passes and that this job has not yet tried, wherever it sits, since an `unknown` entry ranked behind the one that just failed may be earlier in the list. It is recorded as `job.retried` with `rule` `quota`, and is bounded by the list's length: an entry the pass has already started this job on is not taken again, whatever its reading says (with `backoff_minutes` at 0 it would be eligible at once). When every entry has been tried or is out, the pass waits on `quota:<step>`; the next pass starts over.

A second retry stands apart: a job that failed without reaching a model for another reason, such as a hub that refused the prompt, is started once more on the same model (contracts.md). The two are counted apart, so a quota move does not use up that retry and that retry does not move the job along the list. That retry starts on the entry the failed job ran on, whatever the readings say since: if its provider has run out in between, the job fails on the limit and moves along by the quota rule. The entries a job's quota retries have tried are those of its own chain of retries; a job that ended with no retry starts the next one over.

A job that fails for any other reason parks `job_failed`. Quota moves a job along the list by itself; failure never does (#2), with one exception, the build that gives up (below). Moving a failed ticket to a stronger model is a decision, and it is the role's that takes the park:

| Item | Rule |
|---|---|
| The command | `yard unpark <ticket> --model <model>[:<effort>]`, on a `job_failed`, `finding_stuck`, `round_limit` or `no_progress` park |
| Who | Any role (identities.md section 1: every role holds every role command). A lane is refused |
| What it may name | An entry on the list of the step the ticket parked at, by model and, when the list holds the model at more than one effort, by effort too: there a bare model name is refused as ambiguous. Raising the effort on the same model is the common move. Where the step is written by tier, an entry of any of its tiers may be named, which is how a role moves one ticket up from the medium model to the large one. A model or effort on none of the step's lists is refused, naming the list, so what can run is still what config says |
| What still applies | The family rules and the quota rules of this section. A named entry that fails them is refused, saying which rule. Under `review_family = "prefer_different"` the family of a review, behaviour, verify or plan verify step is a preference and a pin is a role's explicit choice: it may name an entry of an author's family even while another is usable. The quota rules and the fix step's family rule still apply |
| How long it lasts | For that step on that ticket until it merges or closes: later fix jobs do not drift back. A later `--model` replaces it. The choice is a pin (D-185-1): later jobs at that step run only on the chosen entry; when its provider is out, or critical for a ticket not in flight, the job waits on `quota:<step>` with a wait that names the pinned model, and a job that fails on a limit starts again on the same entry once its provider has room, so the fresh pick over the whole list applies only to a step with no pin. A pin whose entry no tier's list holds now (config was reloaded) waits and names it; a ticket closed and opened again starts with no pin |
| The record | `unparked` gains `model`; the job's `job.model_picked` carries `chosen_by` with the role |

A failed job never moves up a rung by itself: a stronger model seldom fixes what stopped a weaker one, and the role that takes the park reads why the job failed first. Section 5 counts how often its choice merged. The one exception is a build that gives up.

A build that quits with no edit moves to the next model by itself:

| Item | Rule |
|---|---|
| Which jobs | A build step's build job only. A fix, repair, diagnosis or question job that ends the same way parks |
| When | It ends `blocked` with kind `other`, and nothing changed: nothing uncommitted (untracked files too) when it started, nothing when it ended, and the same branch head. Commits of an earlier part or job are no change. The start is recorded as `build.start_state` before the job starts; a start that was dirty, or a state that cannot be read, parks |
| How often | Once per ticket and step. When the next model ends `blocked` too, the ticket parks `job_failed`, and the park names both jobs and what each said |
| Which model is next | The first entry of the same tier's list, other than the one that quit, that the picking rules above allow, wherever it sits, in a fresh session. When the others are only out of quota or stopped, the ticket waits as for any pick (`quota:build`). When no other entry exists or can run on the host, it parks |
| It sticks | Later build jobs of the ticket skip the entry that quit. This is no role's pin: `yard unpark --model` still works and replaces it |
| A pinned model | When a role chose the model and it quits, the ticket parks: the role's choice is not overridden |
| Reviews | The job that quit wrote nothing, so its family does not count as an author's |
| Other limits | The quota retry and the no-model retry are counted apart. The job that quit keeps its cost on the ticket |
| The record | `job.retried` with `rule` `gave_up`: the job, its `model`, its `text`, and `next`, the entry it moved to, absent when the ticket is to wait for one. `yard ticket show` prints a line with the job, its model, the next entry and the text |

A build or fix job may instead end `blocked` with kind `unfinished` when work is going well and more remains; its `details` say what is done and what is left. If that job changed the branch by a new commit or saved uncommitted work, yard starts the same step again on the saved branch, carrying those details. It records `job.retried` with `rule` `unfinished`, and `yard ticket show` prints it. It does so at most twice per ticket and step; the third, or a job that made no branch change, parks `job_failed` with what each job said. The record supplies the count across restarts; a role's unpark or placement resets it. Spend, quota, holds, pauses and model pins still apply, and the resulting work takes the usual checks and reviews. A failing test the job could not fix, a missing decision, and a refused command are not `unfinished`.

The spend brake and a list. The brake stops a ticket whose cost is more than eight times the upper median of the cost of its repo's merged tickets (spec section 4.4, contracts.md). It counts cost, not tokens: with a list, a ticket moved to a stronger entry uses fewer, dearer tokens, and one moved to a cheaper entry would trip a token brake on tokens that cost little. The brake counts each job's recorded cost, estimated by the runner or not, on both sides of the comparison. The price list's cost is what a token on an entry costs, so an entry carries no weight of its own. `spend.stopped` always has `measure` `cost` and carries `cost_usd` and `median_cost_usd` beside the raw token counts.

Jobs with no cost recorded. Some harnesses report no usage, and on one busy day about half the job records had none. The brake would see zero for them and never fire. So a started job with no cost is counted at the upper median cost of the repo's jobs of its step and of the tier it ran under, as recorded on the job's row, on both sides of the comparison. With no costed job of that step and tier, it is counted at the median of its step across tiers; with none of its step either, at $0. A later raise of the ticket's tier does not change an earlier job's estimate. `spend.stopped` carries `estimated_jobs`, how many of the ticket's jobs were counted at a median, and `jobs_at_zero`, how many were counted at $0, so an undercount is seen. `estimated_share` stays the part of the cost the runner itself estimated. `yard status` shows `jobs_without_cost` per step and runner (ended model jobs with no cost except those explicitly marked not started; an unknown start is counted; t-1335) and `jobs_at_zero` per step (started jobs with no cost, running ones too, that the brake counts at $0).

The brake is a backstop. What stops a ticket day to day is the round limit and the quota wait.

## 4. When nothing on the list may run

| Case | What happens |
|---|---|
| No entry passes, for a ticket in flight | The pass ends as a wait on `quota:<step>` (parks.md section 1). No park, no `pass_failed` count, no lane held past the wait: the ticket keeps its claim but counts against no host's lane cap while it waits, and takes a lane again through admission when its pass starts |
| No entry passes the quota rules for a ready ticket's first step (the first job its record puts next: its questions, its diagnosis or its build, not a later one). Refusals and marks are read by placement (below, "A host that cannot run a ticket's steps") | The dispatcher does not launch it, and lanes stay free. No pass runs, so the dispatcher itself opens `quota:<step>` when it skips the first such ticket, counts the ready tickets it skips for that reason, and closes the condition on the tick where none is skipped and no ticket in flight waits on it |
| The alert | One `alert` to the role `[alerts] quota` names (the chief of staff, which paces quota across repos) when a `quota:<step>` condition has been open `[waits] alert_after_minutes`, naming the providers, their status and reset times, and how many tickets wait. A clearing `note` when it ends |
| A review with no family left | The same wait. Its alert says which families the ticket's author jobs used, since the cure may be a list entry, not time. Under `"prefer_different"` no family is left out, so a review waits only when no entry at all passes. The condition names every holder's reasons, not the last pass's, and a holder takes its own away when it stops waiting |

Yard spends only what the configured subscriptions hold. It never turns on a provider's paid overage and never falls back to a pay-per-token key; a list entry that would do either is the config author's choice, made where the owner can read it.

### A host that cannot run a ticket's steps

A wait is right for quota, which time cures. Time does not cure a refusal: a host that refuses the only harness of a step would hold its tickets at that step and run nothing.

| Item | Rule |
|---|---|
| A host fits a ticket | When every step the ticket's pipeline can reach at its tier has at least one list entry that the host's `refuse_harness` and the ticket's `not-harness` marks leave in. Quota is not read: it changes by the hour, and the rows above handle it |
| Placement | Offers a ticket only to a host that fits it. The quota check of the first step stays, as the table above gives it |
| No host fits | The ticket stays ready and unplaced. The dispatcher opens the condition `fit:<step>` for the first step no host can run, and the alert rule above applies to it after one tick, not `alert_after_minutes`, naming the step, each host and the harness it refuses. The alert goes to the role `[alerts] host` names |
| A ticket in flight that stops fitting | A list or a `refuse_harness` changed under it. When a pass finds no entry and every entry was passed over for a refusal or a mark, the pass does not wait: the ticket parks, cause `host_fit`, taken by the role `[alerts] host` names, and its lane is free. The park names the step, the host and the harness |
| Ending that park | `yard ticket mark <ticket> host:<name>` to a host that fits moves it and unparks it (parks.md section 3). So does a config change after which the host fits: the dispatcher unparks it at the next tick |
| A mixed case | Some entries refused and at least one out of quota: the wait above, since time can cure it |
| The lane | A wait under this section holds no lane, as the table above says. A `no_model` wait that keeps its lane is a defect against that row |
| Where fit reads | The candidate host's own `refuse_harness` and the ticket's marks, whatever review trust routes a review, behaviour or verify job to: fit never reads the review worker's refusals. Nothing about where a review runs changes |
| The diagnosis | Fit reads the `deep` list for the diagnosis of a ticket whose diagnosis a role ran again (`yard diagnose again`), as the pass does, and the ordinary list otherwise. A `host_fit` park at that step ends only when the list the pass will walk fits |
| Keeping the lane given up | A ticket whose wait held no lane keeps it given up until admission lets it in: a refusal that takes the wait's place (`lane_cap`, `paused`) holds no lane either, so the ticket never runs over the cap |

The config this guards against is still wrong. A list whose every entry is on one harness leaves a host that refuses the harness with no work, and the cure is a list entry or the harness on that host. The alert says so.

## 5. What to measure

`GET /api/system` gains, per provider over 7 days:

| Field | Meaning |
|---|---|
| `quota[]` | The current reading: `name`, `status`, `left`, `reset`, `source`, `at` |
| `picks` | Jobs started, and how many were fallbacks (section 3: a move between equals on pace is none) |
| `tokens` | Tokens those jobs used |
| `model_moves` | `--model` unparks, and the share of those tickets that then merged with no further park |
| `limit_failures` | Jobs that failed on a limit: each is a reading the feed should have given |
| `waited_minutes` | Time `quota:<step>` conditions were open, per step |

`limit_failures` near zero with a feed, and `waited_minutes` near zero, mean the lists are long enough. Fallback picks that fail review more often than first picks mean a list's second entry is too weak for its step; the rounds report (review-rounds.md) gains the picked model per round so that can be read.

UNVERIFIED:
- The limit patterns. One harness reports a rejected rate limit with a reset time in its event stream; two report a plain error string with none; for the rest no limit message is known. None has been seen in about 12,000 recorded jobs, so every pattern starts as a guess from tests and stream formats. `limit_failures` (above) beside `job_failed` parks whose output names a limit is how a wrong pattern shows.
- That the job's output as yard stores it still holds the harness's limit event; the layer that runs the harness may drop it.

Checked: the lane hosts each serve a quota feed locally and log in to the same subscriptions, so one reading per provider fits both.

## Where this shows elsewhere

| Where | What it says |
|---|---|
| contracts.md Config | `[models]` entries are lists; `review_family`; `provider`, `quota_key`, `equal`; `[quota]` `feed`, `refresh_secs`, `max_age_minutes`, `backoff_minutes`, `limit_patterns`; `[quota.providers.<name>] min_left`, `limit_patterns` |
| `src/conductor/event.rs` | New `job.model_picked` (`job`, `model`, `provider`, `skipped[]` of `model` and `why`, `paces[]` of `model` and `pace_pct`); `job.retried` `rule` gains `quota`; `job.model_picked` also gains `author_family`; `unparked` gains `model`; `spend.stopped` gains `estimated_jobs` and `jobs_at_zero` |
| contracts.md Conductor | A job failed on a limit is started on the next entry; no entry is a wait, not a park. A host fits a ticket before it is placed; the condition `fit:<step>` and the park cause `host_fit` (section 4) |
| parks.md section 1 | Wait condition `quota:<step>`, alert to `[alerts] quota` |
| pipeline.md section 1 | A `plan_verify` node walks its list barring the planner's families but at its last entry; load refuses a list with no entry of another family than one the planner's list can pick (section 1) |
| spec.md 4.4 | Each job's model is picked from the step's list, by the rules of this document |
| console-api.md | `quota[]` gains `status`, `source`, `at`; the per-provider measures of section 5; the step line for a job on an author's family; no `family` limit in settings under `prefer_different` |
| settings.md "The pool" | A set list carries no `equal` mark |
| move.md section 10 | The second review follows `review_family` |

## Old amendment numbers

| Old amendment | Now in |
|---|---|
| Amendment 2026-12-09: a host that cannot run a ticket's steps | Section 4, "A host that cannot run a ticket's steps", and its first-step row; "Where this shows elsewhere", contracts.md Conductor |

## Amendment 2026-12-11: a step that fails instantly on a host stops there (DECISION-pipeline-3, D-548-1)

Section 4, "A host that cannot run a ticket's steps", covers a host that refuses a harness by config. A host can also fail a step's jobs before any model runs for a cause no config names: a harness that does not start, a runner that refuses the job. Each job fails at once, the next takes its place, and the lane burns through them with nothing done.

| Item | Rule |
|---|---|
| Instant failure | A job that failed before any model turn started: the runner refused it, or its harness failed to start (a start the job runner refused, or a failed job that used no tokens and left an error, in its text or the harness's own error output, or whose text matches a never-reached-a-model rule). No time threshold. A job counts once in a run, however often and in whatever order other jobs are offered between: a refused start leaves the job for the next pass to start again, and its refusals are one failure. The job that makes the stop is ended |
| The same error | The same text, all of it, once every number and id (a run of digits, a hex id) is stripped. A word that only holds a digit, such as `fiber2`, keeps its letters |
| The step | The pipeline node and the model entry (`<node>:<model>[:<effort>]`), so only the failing combination stops. The node is the author's own (`build`, `fix`, `repair` for a check repair, `merge` for a merge repair, `diagnose`, `questions`) or the review's (`code_review`, `behaviour_review`, `second_review` for the review of a diff touching the named paths, each under the name the ticket's pipeline gives its node; a verify takes the node whose findings it closes) |
| The host | Where the job ran: for a review, behaviour or verify that review trust sends to the review worker, that worker, whichever host holds the ticket; else the ticket's host. The count, the stop, the alert and `yard host resume` all name it |
| The count | Consecutive, per host and step, each job once. A job of the step that goes past a model turn (one that ends `blocked` or `question`, or is stopped by `yard job stop` after it, included), succeeds, or fails with a different error starts it again; a job cut before any model turn (a restart, a kill) leaves it as it was |
| The stop | At `dispatch_stop_after` failures in a row (default 5, 2 to 50; settings.md), yardd stops dispatching the step on the host: a pick there passes the entry over. Event `dispatch.stopped`. The stop is kept in the store, so it outlives a restart, and `yard status` lists it. Nothing clears it on its own |
| The alert | One alert per stop, naming the step, the host and the error, to the role `[alerts] host` names, as the `fit:<step>` alert. A stop after a resume raises a new one |
| A ticket at a stopped step | When no other entry of the step may run on the host, its pass waits with reason `dispatch_stopped`, shown by `yard ticket show` and `yard waits`. It holds no lane. Placement offers a ready ticket only to a host where the stops leave an entry of the step it is at, under that step's node in its pipeline; with none, the ticket waits `dispatch_stopped` and opens no `fit:` condition. A ticket already placed stays placed: a role moves it with a `host:` mark (parks.md section 3) or resumes the step |
| Resume | `yard host resume <host> <node>:<model>`, or `<node>` alone for every model of it, by any role or admin. Event `dispatch.resumed`, naming who |
