# Design: a standing benchmark of model picks on yard's own tickets

Status: proposal, 2026-12-10.
Items marked UNVERIFIED are claims nobody has checked.

## 1. Why

`[models]` names an ordered list of models for each step and tier (models.md, section 1).
Nothing measures whether an entry is good enough for its step.
A model is added, moved up or dropped on judgement, and the only evidence afterwards is the live board, where the tickets differ from week to week.
models.md section 5 counts fallbacks and limit failures; it does not say whether the fallback model's work was worse.

A benchmark answers one question at a time: for this step and tier, does model B do the work as well as model A, and at what cost?
It runs the same tickets, from the same commit, through yard with only that one model changed.

eval.md already builds what this needs: mirrors pinned at a commit (eval.md section 3), the collection script and the blind strip (eval.md section 7), the draw and the frozen text (eval.md section 4), and a second `yardd` for the run (eval.md section 8.2).
The benchmark reuses them.
What differs:

| | eval.md | This design |
|---|---|---|
| Compares | Yard against the old tools | One model against another, inside yard |
| Repo | The product repo | Yard's own repo |
| Runs | Once, before the switch | Whenever a role wants to change `[models]` |
| Varies | The whole system | One step and tier's model |

eval.md rejected yard's own repo because yard's briefs were tuned there and the old tools would edit the system under test.
Neither applies when both sides are yard.

Rejected: an LLM judge scoring a sample of live runs, with no replay.
Live runs differ in their tickets, so a difference in scores reads as a difference in models when it is a difference in work.
Rejected: a public coding benchmark.
It has none of what makes yard's tickets hard (its briefs, its review rounds, its CI), and it says nothing about yard's own steps.

## 2. Two kinds of suite

| Kind | For steps | What runs | Mirrors |
|---|---|---|---|
| `run` | `build`, `fix`, `questions`, `diagnose` | Each ticket from its pinned commit to merge or stop, once per configuration | One per ticket per configuration |
| `review` | The review steps of a tier | One review job per frozen diff, once per configuration | One per diff per configuration, made, named and archived as a `run` suite's (D-569-2) |

A `run` suite measures the whole ticket, because a weaker build model shows up as extra fix rounds and a weaker fix model as extra verifies.
A `review` suite measures one job against findings already known, which needs no PR and no merge and costs a fraction of a `run` suite.

## 3. A suite

A suite is a directory `bench/<suite>/` in yard's repo:

| File | Holds |
|---|---|
| `suite.toml` | `kind`, `step`, `tier`, `host`, `seed`, `configurations` and `quota_cap` |
| `tasks/<ticket>.md` | Each drawn ticket's frozen text (section 4), with its pinned commit on the first line |
| `results/<run>.md` | Each run's report (section 7) |

```toml
kind = "run"
step = "build"
tier = "normal"
host = "box"
seed = 20261210
quota_cap = "40%"   # of the week's quota per provider, summed over the run

[[configurations]]
name = "incumbent"
model = { model = "<model-a>", family = "a", provider = "p1" }

[[configurations]]
name = "candidate"
model = { model = "<model-b>", family = "b", provider = "p2" }
```

| Rule | Detail |
|---|---|
| Configurations | Two or three. Each is a list of one model for `step` at `tier`. Every other step and tier runs on the first entry of the live `[models]` list at the recorded commit, the same for every configuration. No fallback runs, as eval.md section 5 sets |
| The incumbent | The first configuration is the live first entry for `step` and `tier`, so a run always measures against what yard uses now |
| Review family | A configuration of a review step must be of a family other than the build model's, as the live config requires. A `build` suite is checked against the first review model's family, a `review` suite against the first build model's; a suite whose family cannot be told from the base config's pool is refused |
| Host | One host for every configuration of a run. A suite of tickets that must run on macOS names a Mac host; otherwise yardd's host |

## 4. The tickets

The draw is eval.md section 4's, with these changes:

| Rule | Detail |
|---|---|
| Pool | Yard's own tickets closed as merged, each by one PR that closes only it, whose tier when it started was the suite's `tier` |
| Size | 8 tickets for a `run` suite. 12 diffs for a `review` suite |
| Strata | A `run` suite draws by the ticket's kind: at least 2 bugs and 2 tasks. A `review` suite draws by outcome: at least 4 diffs whose review found a finding later fixed, and at least 2 whose review found nothing |
| Left out | eval.md section 4's rules, plus: a ticket that touched `[models]`, a brief, the review rubric or the gate's scripts, since it changes the thing measured; a ticket with an open blocker, or parked for an owner answer, at its first `claim.done`; a ticket whose merge commit closes another issue or ticket, or that another commit on the base branch or another merged ticket's text names, since its PR must close only it; and a ticket that a merged PR other than its own names, in its title, body, closing references or any of its commits (recorded `named_by_pr`, D-729-1), such as a role's doc PR or a fix-forward, so a frozen task never has a second fix hiding in history. The merged PRs and their commits come from the hosting service, read once per repo and cached for the draw, so a later build does not fetch the history again. Each ticket left out is recorded with its reasons: eval.md's, and `models`, `brief`, `gate`, `blocked`, `owner_park`, `tier_unknown`, `shared` and `named_by_pr` |
| Frozen text | eval.md section 4's, read from yard's own store: the body at its first `claim.done`, and the rulings posted on it before then |
| Public | Yard's repo is public, and so are its tickets. The suite files pass the same private-string scan as any commit before they are pushed |

A role draws a `run` suite by hand, from `yard/` (D-567-1):

```sh
python3 -I eval/pool_yard.py build --repo <owner/name> --repo-dir <clone> --out <pool.json> [--prs-cache <file>] [--refetch]
python3 -I eval/draw.py bench --suite bench/<suite> --pool <pool.json> --repo-dir <clone>
```

The first reads yard's store through `yard --json query`, the clone's history and the repo's merged PRs through `gh` (cached per repo; `--refetch` reads them again), and writes the pool with each ticket left out and why.
The second walks the seed's order of the pool's tickets at the suite's `tier`: the first 2 bugs and first 2 tasks, then the next tickets of any kind, to 8.
One pass, no retries and no reserves.
A ticket whose frozen text fails the check is passed over and the walk goes on.
For yard's own tickets the check lets through other tickets' ids, PR numbers and ruling ids, and fails the ticket's own PR number or merge commit, any commit after the pin, a ruling posted after its first `claim.done`, and its lane branch name.
It writes `bench/<suite>/tasks/` and `bench/<suite>/draw.json`, which records the picks and each ticket passed over with why.
The same seed writes the same files.
A pool too short for 8 with the minimums exits 2 and writes nothing.

The private-string scan is `eval/bench_scan.py`.
It matches home paths (`/Users/<name>/`, `/home/<name>/`), host names ending `.local`, email addresses, and each line of the patterns file that `BENCH_PRIVATE_PATTERNS` names.
That file lives outside the repo and is never committed.
A ticket whose text matches is passed over, recorded with the match's class only, never the string.
The scan runs again on every written file, and a match there fails the draw (exit 4) and writes nothing.
`yard bench run` reads the tasks and does not draw.

A `review` suite's diff is the PR's head at its first review, and its known findings come from that review's round:

| Label | A finding the first review filed and |
|---|---|
| Real | a fix claimed `fixed` on a round whose commit changed code, and a verify closed |
| False | a fix claimed `not_a_defect`, and a verify closed |
| Unknown | anything else: a `fixed` claim on an unchanged head, `cannot`, a finding still open, and any fix record from before forms, which has no claims |

The labels come from the ticket's events alone (`eval/bench_review.py`, D-569-1): each `fix.done`'s `claims`, whether its commit differs from the head before it, and which findings the next `verify.done` leaves out of `open`.
This check replaces the store link an earlier draft of this section asked for; no link is added.
Unknown findings count in neither recall nor false findings, and the report gives their number.
`pool_yard.py build` writes each kept ticket's first code review into the pool: the head it saw, and each finding's id, label and text from the store.

The frozen head (D-569-1 point 3, as D-569-2 amends it).
GitHub keeps `refs/pull/<n>/head` after a squash merge.
The draw takes the head the first review saw from that ref and checks it against the head the store recorded on the review's `review.done`; a diff whose ref is missing or differs is passed over with why.
The diff's base is the merge base of that head and the squash commit's first parent, and is the pick's pinned commit.
The clone needs the refs first: `git fetch origin '+refs/pull/*/head:refs/pull/*/head'`.
Each pick in `draw.json` records its base as `pin`, its `head`, and its known findings with their labels; its task file holds the frozen ticket text, because a live reviewer sees the ticket text.
Only tickets that had a code review are drawn, and a finding whose text fails the private-string scan passes its diff over.

A role draws a `review` suite with the same two commands as a `run` suite, on a `suite.toml` of `kind = "review"`.
The walk takes the first 4 diffs whose first review filed a Real finding and the first 2 whose first review filed nothing, then the next diffs of any outcome, to 12.

Each diff and configuration gets a throwaway mirror, made by the same mirror code and checked by the same App reach check as a `run` suite's.
The run pushes the base as the mirror's base branch and the frozen head as the ticket's branch, then files the ticket in that configuration's second `yardd`.
A reused mirror keeps every earlier run's `yard/t-<n>` branches, and a later draw can freeze its diff at another head, while a fresh instance starts its ticket ids at 1.
So before filing, the run moves the instance's next ticket id past every ticket branch the mirror holds, by raising the store's id sequence, which only grows.
No branch is forced or deleted, and none collides.
Once the ticket is claimed onto that branch, the run stops its first job and marks the ticket `run`, which keeps every pass and job off it whatever its parks (parks.md, "Tickets no lane works").
It then releases the park with a ruling, places the ticket with `yard ticket place <t> code_review --decision <that ruling>`, and only then clears the mark, so no build job can start between the unpark and the placement.
The normal review step then runs, with the review brief and rubric at the recorded commit.
The run stops the ticket's jobs once its first `review.done` is recorded.
Nothing is pushed to the real repo, and there is no PR and no merge.
`yardd` does not change: making it take a head from elsewhere, or start at a review node, would widen what reaches review, which pipeline.md leaves to the owner (D-569-2).

## 5. Running it

A run uses eval.md section 8.2's second `yardd`, one per configuration (D-568-2).
Each has its own directory, store and config, and all of them run the one binary built from the commit the run records.
Their configs are the same but for `[models].<step>.<tier>`.
The real `yardd` and its board are untouched, and `yardd` itself does not change.
The run is `eval/bench_run.py`; section 8.2's build, start and stop are `eval/second_yardd.py`.

| Rule | Detail |
|---|---|
| Who starts it | A role, with `yard bench run <suite> --commit <sha>`, from `yard/`. `--commit` is required and written in the run's log; nothing else is. The other settings (the base config, the repo template, the product, the clone, the run directory, both Apps, the quota feed, the rulings log, the coordinator) come from a flag, else `bench.run` in `eval/config`, else the checkout: the product from the clone's origin, the quota feed from the real `yardd`'s `quota.feed`, the Apps from the base config. The base config has no default and is the one setting to name. Never on a schedule |
| Exit | 0 when every ticket ran under every configuration. 1 when the run stopped early, at the cap or by an early stop, with the tickets not run recorded. 2 for bad input, a refused suite, or a mirror an App cannot reach |
| Load | The suite is checked against section 3 before anything starts: its configurations, review family, host, and each model's provider and family against the instance's pool entry for it (an entry with no provider draws on `model:<name>`, which no subscription lists). A `review` suite's step must be `review`. A `draw.json` with no picks is refused, as is a review pick with no full frozen head, a `--run` name that is not one plain name or that already has a `results/<run>` directory, and a base config with a path, socket or address that leaves the instance's directory or points at the real `yardd` |
| Mirrors | One per ticket per configuration, made by `eval/mirror.py` and named by suite, ticket and configuration. Before anything starts, the run checks that both Apps, agents and reviewer, can reach every mirror; if any cannot, it exits listing each mirror and what it lacks, and starts no ticket. Changing which repos the Apps reach widens a permission, which only the owner may do, so the run never does it and assumes nothing about it. The mirrors are archived on every exit, including one before any ticket runs.

A suite is reusable and its mirrors are reused (D-568-3).
Names stay suite, ticket and configuration, so the owner grants an App access once.
At the start of a run, for each mirror: unarchive it, create the branch `bench/<run>` at the frozen base commit, make it the default branch, and close any open PR from an earlier run with a comment naming this run.
Nothing is force-pushed and no earlier run's branch is deleted, since each is that run's record.
The run's ticket targets `bench/<run>` and its merge lands there.
A run id that already has its `bench/<run>` branch in any mirror is refused, exit 2, before anything starts |
| Instances | A second `yardd` per configuration, each with one lane and one build on the suite's host, and naming only its configuration's mirrors. Each step at each tier has one model: the configuration's for the suite's step and tier, and for every other the first entry of the base config's list as the built binary reads it, not the live `yardd`'s, so the lists are the commit's. The suite's model entry is added to the instance's pool when the base does not list it, so `yard set` accepts it. The instance gets the commit's `yard/briefs` and none of the real `yardd`'s environment (`YARD_URL`, `YARD_CONFIG`, `YARD_TOKEN`, `YARD_JOB`) All instances start before any ticket runs, so every configuration runs over the same period against the same quota. Each runs its tickets one at a time |
| Slots | The run logs the real `yardd`'s caps on the suite's host, posts one message asking the coordinator to lower them by one lane and one build per configuration, and polls `yard caps` until they are. There is no time limit, and the run prints that it is waiting. The ask scales with the number of configurations: one lane and one build each. It never lowers the caps itself. At the end, by the last ticket or an early stop, it sets back the caps it logged |
| Quota | Subscription quota only: a configuration on a provider `eval/config`'s `bench.subscriptions` does not list is refused when the suite loads. Spend is the drop in each provider's percent left on the quota feed since the run started, so it includes whatever the real `yardd` spends meanwhile on the same subscription. It is read before each ticket starts and again before the run reports success, across every instance together; a provider missing from a later reading, or with no number, stops the run as if it had reached the cap, and a run whose last ticket ends at the cap exits 1. When it reaches `quota_cap` for any configuration's provider, every instance winds down at once: a ticket still running is recorded as stopped at its step and counted for no configuration, as in eval.md section 8's early stop, and the tickets not yet run are recorded. Their jobs run in sessions of their own that outlive `yardd`, so each ticket's jobs are stopped with `yard job stop`, and each `yardd` is stopped with SIGTERM, then SIGKILL after 30 seconds, and checked to have exited, before the caps are set back and the mirrors archived. The log gives the start and end readings |
| A review run | Section 4's frozen head and placement, one ticket per diff per configuration. A review that saw another commit than the frozen head is recorded stopped, `head moved`; its measures file is still written, with `head_moved: true`, and it is left out of the blind strip and not scored. A review draw pick with no frozen head is refused at load, before any mirror is made. The caps, quota, host and stop rules above apply; replayed rulings do not (D-569-1) |
| Rulings | A `run` suite's: eval.md section 6's replay through `eval/measure.py ask`: one log per ticket, keyed by question, in `--rulings-log` (default `results/<run>/rulings`) and shared by every configuration, so each configuration gets the same answer to the same question |
| Stopping a ticket | eval.md section 8's rule, with its numbers in `bench.stop` in `eval/config`: a ticket is stopped, and recorded `stopped` with the reason, when its cost passes three times the median cost of the tickets ended so far, or passes a fixed initial cap until three have ended, or when it has waited 24 hours on a reason other than quota or a ruling. The reasons that count as quota are the waits of `src/store/waits.rs` for a limit of the model's own, spend and backoff |
| A bug in yard | A tooling bug that stops a ticket is that configuration's result. It is filed. The ticket is not run again in this run |
| Measures | Each ticket that ended gets one JSON file per configuration, `bench/<suite>/results/<run>/<ticket>.<configuration>.json`, from `eval/measure.py row` on that configuration's store. The log is `run.json` beside them. Each end step (stop the jobs and instances, set back the caps, write the measures, archive the mirrors, write the log) is tried alone, so one failing is recorded and the rest still run; SIGTERM runs them too. Every file passes `eval/bench_scan.py` before it is written; a match fails the write, as the draw does |

## 6. What is measured

A `run` suite measures eval.md section 7's Layer A and Layer B for every ticket and configuration, with section 7.1's cost from yard's own job records.
Layer B's judges are two models of families that no configuration of this suite uses.

A `review` suite measures, per diff and configuration, with eval.md section 7's rule C for the judges (D-569-1 point 4): a match both judges give counts, and so does a match neither gives; a split goes to the ruling role, still blind.
At the run's end it writes, under `bench/<suite>/results/<run>/`, `blind/<diff>.json` (every configuration's findings for that diff, shuffled by the seed under ids that name no configuration, and the known findings without their labels), `key/<diff>.json` apart, which the judges do not read, and one `<diff>.<configuration>.json` of raw measures: the head reviewed, findings filed, cost, and the count of known findings of each label.
The judges write `judges/<diff>.json`, each strip id with judge `a`'s and `b`'s verdict and any `ruling`; `python3 -I eval/bench_review.py score bench/<suite>/results/<run>` then writes recall, false findings and new findings into each measures file (it finds the configurations from the measures files, so a review that filed nothing is scored zero of the Real findings), and exits 1 while a split waits on a ruling.
Every file passes `eval/bench_scan.py` before it is written:

| Measure | Meaning |
|---|---|
| Recall | Of the diff's Real findings, how many the job filed, matched by the blind judges to the same defect |
| False findings | Findings the judges match to a False one, plus findings both judges find no defect in at the cited line |
| New findings | Findings matching nothing known that at least one judge finds a defect in. Listed, not scored |
| Cost | The job's cost |

## 7. The result

The result is named before the run, so the report cannot move it.

| Result | `run` suite | `review` suite |
|---|---|---|
| Replace | The candidate merged at least as many tickets as the incumbent, its median Layer B total is no more than 1 below, and its median cost is lower | Recall at least the incumbent's, false findings no more, cost lower |
| Fallback | The candidate merged at most one ticket fewer, and its median Layer B total is no more than 1 below | Recall at most one finding fewer, false findings no more |
| Keep | Anything else | Anything else |
| Not settled | Fewer than 6 tickets ran to an end in every configuration, or the run stopped at its quota cap | Fewer than 10 diffs ran in every configuration |

An incomplete cost (`cost_usd_known` only, a lower bound) makes "cost lower" harder to prove and never makes a run Not settled.
A candidate's incomplete cost sorts above every known cost; an incumbent's counts as its bound.
Cost lower holds only when the candidate's median so computed is below the incumbent's; when it fails only for an incomplete candidate cost, the result falls to the next row, and the report says so.
A median that includes a bound prints as `>= $x`, and each configuration lists how many of its tickets or diffs had incomplete costs (D-570-3).

Replace means the candidate may become the first entry for that step and tier.
Fallback means it may sit behind the incumbent on the list.
Keep means the list stays as it is.
A role changing `[models]` links the report in the PR that changes it, or says in that PR why no bench was run.
`eval/bench_report.py` writes the report from the collected measures and the judges' files, in `bench/<suite>/results/`.

How the figures are taken (D-570-1):

| Point | Rule |
|---|---|
| Layer B, `run` suite | The judges write `judges/<ticket>.<configuration>.json` under `results/<run>/`: `{"a": [s1..s5], "b": [s1..s5], "ruling": {"<item index>": score}}`, the items in eval.md section 7's rubric order (spec fit, docs, tests, code rules, size), each 0, 1 or 2, and an item index counting from 1. An item's score is the ruling when the judges differ by 2, otherwise the mean of a and b. A ticket's Layer B total is the sum of its five item scores, 0 to 10, so "no more than 1 below" means one rubric point. A merged ticket with no judges file, or an item split by 2 with no ruling, makes the script exit 1 naming it. A ticket that did not merge has no Layer B |
| Which tickets count, `run` suite | Ended means merged, or stopped by the cost or 24-hour rule, or stopped by a tooling bug: each is that configuration's result. A ticket stopped by the quota cap, or by the run's own end, counts for no configuration and is not ended. Merged counts are per configuration, over every ticket. Median Layer B total and median cost are taken over the pairs, one candidate against the incumbent, in which both merged, as eval.md section 9 does |
| Incomplete costs, `run` suite (D-570-3) | A cost that `measure.py row` could only give as a lower bound (`cost_usd_known`) makes "cost lower" harder to prove and never makes a run Not settled. For the candidate, such a ticket counts as unbounded, above every known cost; for the incumbent it is used as it stands, since its true cost is at least that. "Cost lower" holds only when the candidate's median computed so is below the incumbent's. When Replace fails only for that reason, the result falls to Fallback or Keep and the report says why. Cost does not enter Fallback, Keep or Not settled. A median that includes a lower bound is printed with `>=`, and the report counts each configuration's tickets with incomplete costs |
| Not settled, `run` suite | As the table above, and also fewer than 4 tickets merged in both the candidate and the incumbent: a median over one to three pairs names nothing |
| `review` suite | Totals over the diff set: every diff that ran in every configuration with no `head_moved: true` in any. Recall is the total Real findings found, false findings the total false findings, cost the total cost, all over that set. "At most one finding fewer" compares the recall totals. Not settled's 10-diff count is the size of that set. A measure in the set that `bench_review.py score` has not scored, or whose split waits on a ruling, makes the script exit 1 |
| One result per candidate | Each candidate against the first configuration, so a three-configuration report can say Replace for one and Keep or Fallback for the other. Where both say Replace, the report lists both and the role's `[models]` PR chooses and says why |
| Order | Not settled is checked first and overrides the rest; then Replace, then Fallback, then Keep |
| The report holds | The per-ticket or per-diff measures for each configuration (for a `run` suite, Layer A's fields and the reasons they are unfilled; for a `review` suite, the new findings, listed and not scored); the merged counts, medians or totals the result used, with the pair or diff set named; every stop and its reason; for a `review` suite, the number of Unknown findings in the set; and the line below, with no significance figure |
| Writing it | `python3 -I eval/bench_report.py bench/<suite>/results/<run>` writes `bench/<suite>/results/<run>.md`. The text passes `eval/bench_scan.py` first; a match writes nothing and exits 4 |

8 tickets (12 diffs) show a large difference and hide a small one.
The report says so, and gives no significance figure.

## 8. Not covered

- The ladder as a whole: a suite varies one step and tier.
  Two steps' models interact, for example a weaker build model with a stronger fix model.
  A later suite can vary both, as two configurations of the pair.
- Load: a run uses 2 lanes, not the real board's 11.
- Rulings and roles: replay holds them equal, so the suite says nothing about how a model behaves in a role activation.
