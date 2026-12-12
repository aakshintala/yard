# Design: a standing benchmark of model picks on yard's own tickets

Status: proposal, 2026-12-10. Items marked UNVERIFIED are claims nobody has checked.

## 1. Why

`[models]` names an ordered list of models for each step and tier (models.md, section 1). Nothing measures whether an entry is good enough for its step. A model is added, moved up or dropped on judgement, and the only evidence afterwards is the live board, where the tickets differ from week to week. models.md section 5 counts fallbacks and limit failures; it does not say whether the fallback model's work was worse.

A benchmark answers one question at a time: for this step and tier, does model B do the work as well as model A, and at what cost? It runs the same tickets, from the same commit, through yard with only that one model changed.

eval.md already builds what this needs: mirrors pinned at a commit (E2), the collection script and the blind strip (E3), the draw and the frozen text (E4), and a second `yardd` for the run (section 8.2). The benchmark reuses them. What differs:

| | eval.md | This design |
|---|---|---|
| Compares | Yard against the old tools | One model against another, inside yard |
| Repo | The product repo | Yard's own repo |
| Runs | Once, before the switch | Whenever a role wants to change `[models]` |
| Varies | The whole system | One step and tier's model |

eval.md rejected yard's own repo because yard's briefs were tuned there and the old tools would edit the system under test. Neither applies when both sides are yard.

Rejected: an LLM judge scoring a sample of live runs, with no replay. Live runs differ in their tickets, so a difference in scores reads as a difference in models when it is a difference in work. Rejected: a public coding benchmark. It has none of what makes yard's tickets hard (its briefs, its review rounds, its CI), and it says nothing about yard's own steps.

## 2. Two kinds of suite

| Kind | For steps | What runs | Mirrors |
|---|---|---|---|
| `run` | `build`, `fix`, `questions`, `diagnose` | Each ticket from its pinned commit to merge or stop, once per configuration | One per ticket per configuration |
| `review` | The review steps of a tier | One review job per frozen diff, once per configuration | None |

A `run` suite measures the whole ticket, because a weaker build model shows up as extra fix rounds and a weaker fix model as extra verifies. A `review` suite measures one job against findings already known, which needs no merge and costs a fraction of a `run` suite.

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
| Review family | A configuration of a review step must be of a family other than the build model's, as the live config requires |
| Host | One host for every configuration of a run. A suite of tickets that must run on macOS names a Mac host; otherwise the box |

## 4. The tickets

The draw is E4's, with these changes:

| Rule | Detail |
|---|---|
| Pool | Yard's own tickets closed as merged, each by one PR that closes only it, whose tier when it started was the suite's `tier` |
| Size | 8 tickets for a `run` suite. 12 diffs for a `review` suite |
| Strata | A `run` suite draws by the ticket's kind: at least 2 bugs and 2 tasks. A `review` suite draws by outcome: at least 4 diffs whose review found a finding later fixed, and at least 2 whose review found nothing |
| Left out | E4's rules, plus: a ticket that touched `[models]`, a brief or the review rubric, since it changes the thing measured; a ticket parked for an owner answer |
| Frozen text | E4's, read from yard's own store: the body at its first `claim.done`, and the rulings posted on it before then |
| Public | Yard's repo is public, and so are its tickets. The suite files pass the same private-string scan as any commit before they are pushed |

A `review` suite's diff is the PR's head at its first review, and its known findings come from that review's round:

| Label | A finding the first review filed and |
|---|---|
| Real | a fix changed code for, and the verify closed |
| False | the fix refuted without a code change, and the verify accepted the refutation |
| Unknown | anything else: closed as older, held for surveyor, or never answered |

UNVERIFIED: that the store links each finding to the fix commit that answered it. If it does not, B3 adds the link before the first `review` suite is drawn.

## 5. Running it

A run uses eval.md section 8.2's second `yardd`, with its own directory, store and binary, built from a recorded commit. The real `yardd` and its board are untouched.

| Rule | Detail |
|---|---|
| Who starts it | A role, with `yard bench run <suite>`. Never on a schedule |
| When | Only when the coordinator has lowered the real `yardd`'s caps on the suite's host for the run, as section 8.2 sets. The run asks the coordinator for the slots and waits for them |
| Lanes | 2 on the host, so a `run` suite of 8 tickets and 2 configurations takes about 8 lane-turns |
| Quota | Subscription quota only. A configuration on a provider that has no subscription is refused when the suite loads. The run stops when its spend reaches `quota_cap` for any provider, and records the tickets not yet run |
| Rulings | eval.md section 6's replay: one log keyed by question, shared by every configuration, so each configuration gets the same answer to the same question |
| Stopping a ticket | eval.md section 8's rule: three times the median cost so far, or a 24-hour wait on anything but quota or a ruling |
| A bug in yard | A tooling bug that stops a ticket is that configuration's result. It is filed. The ticket is not run again in this run |

## 6. What is measured

A `run` suite measures eval.md section 7's Layer A and Layer B for every ticket and configuration, with section 7.1's cost from yard's own job records. Layer B's judges are two models of families that no configuration of this suite uses.

A `review` suite measures, per diff and configuration:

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

Replace means the candidate may become the first entry for that step and tier. Fallback means it may sit behind the incumbent on the list. Keep means the list stays as it is. A role changing `[models]` links the report in the PR that changes it. The design role writes the report from the collected measures, in `bench/<suite>/results/`.

8 tickets show a large difference and hide a small one. The report says so, and gives no significance figure.

## 8. Not covered

- The ladder as a whole: a suite varies one step and tier. Two steps' models interact, for example a weaker build model with a stronger fix model. A later suite can vary both, as two configurations of the pair.
- Load: a run uses 2 lanes, not the real board's 11.
- Rulings and roles: replay holds them equal, so the suite says nothing about how a model behaves in a role activation.

## 9. Tickets

### B1. Yard's own tickets as a pool

Done when:
- [ ] E4's draw and frozen text read yard's own store and repo as their source, for a suite's `kind`, `tier`, strata and left-out rules (section 4) (tests on a fixture store).
- [ ] `bench/<suite>/tasks/` is written from a seed, and drawing again with the same seed writes the same files (test).
- [ ] The private-string scan runs on the written files and fails the draw on a match (test).

### B2. `yard bench run` for a `run` suite

Depends on B1. Done when:
- [ ] `suite.toml` loads and is checked as section 3 sets: configurations, review family, host and providers with subscriptions (tests for each refusal).
- [ ] The run starts eval.md section 8.2's second `yardd` with one mirror per ticket per configuration, through E2's scripts, and gives each configuration's tickets its `[models]` (test on a scratch pair).
- [ ] The run waits for the coordinator's slots, and stops at `quota_cap` with the tickets not run recorded (tests with a fake quota reading).
- [ ] E3's collection script writes each ticket's measures per configuration.

Whichever of B2 and E5 (t-189) lands first builds section 8.2's start and stop script; the other reuses it.

### B3. A `review` suite

Depends on B1. Done when:
- [ ] Each drawn diff's first-review findings carry their label of section 4, read from the store (test on a fixture round with one finding of each label).
- [ ] `yard bench run` runs one review job per diff per configuration against the frozen head, with no mirror and no merge, and E3's blind strip gives the judges each finding without its configuration (tests).
- [ ] The section 6 measures are written per diff and configuration.

### B4. The report

Depends on B2 or B3. Done when:
- [ ] A script turns a run's measures into the tables of sections 6 and 7, names the result by section 7's rules, and writes `bench/<suite>/results/<run>.md` (test on fixture measures for each result).
- [ ] models.md section 1 gains one row: a change to a step's list links a bench report or says why none was run.
