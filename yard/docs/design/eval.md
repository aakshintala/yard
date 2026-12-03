# Design: a paired eval of yard against the tools it replaces

Status: proposal, 2026-12-03; amended the same day to two repos with a base branch per ticket (sections 2, 3, 8, 8.1 and tickets E1, E2, E7). Runs before the switch of move.md section 7 and replaces one bar of its section 6. Items marked UNVERIFIED are claims nobody has checked.

## 1. Why

Yard's claim is that it lands the first product repo's tickets with less cost and fewer hands than the tools that land them today. Every ticket yard has merged so far is on yard's own repo: small, one language, a short CI. The trial of move.md section 6 compares the two systems on different tickets, so a difference in the tickets reads as a difference in the systems.

The eval runs the same tickets through both. Its result informs the go of move.md section 7 step 0; it does not give it.

Rejected: replaying tickets the old tools already merged. The old side would be free, but the roles have seen those tickets and their rulings, and the old runs' models and briefs have since changed. Rejected: a contrived benchmark repo, which has none of what makes the product repo hard (a long CI, tests that start the product's own sessions, thirty documents of rules, rulings in mid-run). Rejected: yard's own repo, where yard's briefs were tuned and where the old tools would be editing the system under test.

## 2. Shape

| Part | Rule |
|---|---|
| Tickets | 10 issues of the product repo that no lane has started, each run once by each system. A ticket's two runs are a pair |
| Arms | `old`: the tools in use today, with their roles. `yard`: yardd, its dispatcher and its roles |
| Repos | Two copies of the product repo in all, one per arm, made once and used for every run. Each ticket has its own base branch in each copy, cut from the same pinned commit, and an arm merges its ticket into that branch. So every ticket in both arms starts from the pinned commit, whatever has merged for another ticket |
| Models | The same model for the same step in both arms (section 5) |
| Order | Both arms of a pair run at the same time. Rulings are held equal by replay (section 6), not by order |
| End of a ticket | Its pull request is merged into its base branch, or it is stopped by the rules of section 8. A merge into a branch that is not the default closes no issue, so neither arm's end is read from the issue's state |

Why a base branch per ticket: a base moves when a ticket merges into it. With one base in all, the arm that merges second builds on the first arm's change. With one base per arm, the two arms' bases differ from the first merge on, by two different implementations, so later tickets would not start from the same code.

Why two repos and not a pair of repos per ticket: the eval may run more than once, and a pair per ticket means twenty repos made for every run, or kept and reset by a push that replaces their default branch. Two repos are made once. The price is that both systems must take a base branch per ticket, which neither does today: one ticket in yard (E7), and in the old tools a setting read at about 130 places in 15 scripts, some of them the code that decides whether a commit has landed (E1). Both changes route the base and nothing else, and both are frozen before the run (section 8). Rejected: a pair of repos per ticket, made once and reset between runs; it needs no change to either system, but the reset replaces a default branch against the repo's own rule on every run. Rejected: repos made and deleted per run, which needs a credential that may delete repos.

Why copies and not forks: an account cannot fork its own repo, and a pull request opened from a fork defaults its base to the parent, so a lane could open a PR against the real repo. A copy is a new repo that receives the pinned commit by a push and has no parent. This document calls them mirrors.

## 3. The mirrors

| Step | Detail |
|---|---|
| Make | Two new public repos, one per arm, made once by one script. Public, because hosted runners are free there; on a private repo the macOS jobs bill at ten times the Linux rate |
| Fill | The first run's pinned commit is pushed as each mirror's default branch: the script fetches that one commit into an empty repository and pushes that one ref. No tag and no branch of the product repo is pushed, so a mirror holds no commit past a pinned one. `git push --mirror` is not used: it pushes every ref of the clone it runs in |
| The default branch | Takes no merge, in any run. It exists so the checks that run on a push to it run once and save the build cache both arms' pull requests read. The collection script checks that it is where the script left it when each ticket starts and ends; if it moved, that is a setup bug (section 8) |
| Base branches | For run `r` and ticket `p`, the script pushes the run's pinned commit as `eval/r<r>/p<p>` on both mirrors, two digits for the ticket. A later run has a later pinned commit; it is pushed to the new base branches only |
| CI | Enable Actions. The product repo's PR checks run on hosted runners, read no secrets or repo variables, and run for a pull request into any base branch. Workflows that are not PR checks and need secrets (release, scheduled jobs) are disabled on the mirror |
| Required checks | The script copies the product repo's base-branch ruleset to each mirror with two targets, the default branch and `eval/**`: rulesets do not come with a push. Each system reads required checks and merge strictness from the ticket's base branch, never from the default branch (E1, E7) |
| Yard's Apps | The agents App and the reviewer App are installed on the `yard` arm's mirror only |
| Issues | Each mirror gets the run's issues from the frozen text of section 4, filed by the script. Their numbers need not match between the mirrors: every number that reaches the ruling role or a judge is rewritten by the strip (E3). A later run files new issues and never reopens one, because rulings are comments on an issue and a reopened issue would carry the last run's |
| Tickets in each system | The eval's script hands each issue to each arm with its base branch. `yard`: `yard ticket new --base <branch> --github-issue <n>`, with the frozen text as the body and the issue's labels. The `yard` arm's mirror is never imported and no issue of it reaches yard any other way, so no eval ticket can lack a base. `old`: the ticket is started with E1's base setting |
| Clones | Each arm works from its own clone of its mirror, under its own worktree root. The `old` arm has one run directory, as on the real repo. No eval worktree is cut from a clone of the real repo |
| After | The mirrors are kept between runs and archived when the switch of move.md section 7 is done. Nothing is carried back to the real repo by the eval; a ticket's fix lands there later through whichever system is in use |

UNVERIFIED: that the product repo's CI passes on a mirror at the pinned commit with no change, and that a pull request into an `eval/**` branch reads the cache saved from the default branch. E2 checks both with a smoke ticket on each mirror, on base branches of its own, before the 10 are filed.

## 4. The tickets

One role triages all 10 once, before either arm starts, and writes each issue's text. That text is frozen: both mirrors get it word for word, and nobody edits it during the run. Triage is the same work under both systems and is not compared.

| Rule | Detail |
|---|---|
| Pool | Issues open on the product repo, filed after a cutoff date the triage role names, that no lane has started |
| Sizes | The triage role gives every pool issue a size before the draw, and the assignment is written into `eval/` with the seed: needs-plan is the label; small is an expected diff of at most 100 lines in at most 3 files; medium is anything larger. A size judged after the draw is not random |
| Strata | By size only: 4 small, 4 medium, 2 that need a plan |
| Draw | At random within each stratum, by a seed. Nobody hand-picks. The same seed also draws two reserves for each stratum, in order (section 8). A reserve meets every rule of this table against the 10 and the other reserves, the left-out rules among them, or the next issue in the seed's order is taken; the reserves are held on the real repo as the 10 are |
| Type check | The draw stands when it holds at least 2 bugs, 2 test-only tickets and 2 enhancements, and one bug whose fix a user sees. Otherwise it is drawn again with the seed plus one. Every seed tried is in the report |
| A short pool | If the pool cannot fill the strata, the eval waits for it. The left-out rules are not relaxed |
| Held on the real repo | From the draw until the run ends, the 10 and the reserves are marked blocked on the product repo with a one-line comment naming the eval, so no real lane starts one and no ruling written there reaches both arms |
| Left out | Anything that must run on macOS; anything behind an open blocker; any two tickets whose expected files overlap; anything whose fix touches CI or the gate; flake tickets, whose outcome is luck |
| Not covered | Diagnosis of an intermittent failure. An optional eleventh item, outside the 10 and outside every total: a closed flake whose fix commit names its cause, with its own base branches cut at that fix's parent, scored on whether each arm names the known cause |

## 5. Holding the models equal

The `yard` arm's config for its mirror gives each step and tier a list of one model, so no fallback runs. The `old` arm pins the same model per step when a ticket starts. The review and verify models are from another family than the build model in both arms, which the old tools already enforce.

| Step | Both arms use |
|---|---|
| Plan, build, fix | The first entry of yard's list for that step and the ticket's tier (models.md) |
| Review, verify | The first entry of yard's review list for the tier |

A step one system has and the other lacks (the old tools' overbuild review; yard's question pass) runs as that system defines it, and its cost counts. The eval compares the systems as they are, not a common subset.

If quota runs out for a pinned model, that arm's ticket waits. The wait is recorded and left out of wall time.

## 6. Roles and rulings

Role work is part of what is compared: the old tools spend a large share of their tokens in long-lived role sessions, and yard's roles are short activations.

| Part | Rule |
|---|---|
| `old` arm | A scheduler session and one orchestrator session per ticket, started for the eval. The live sessions that run the real repo take no part |
| One scheduler, one view | The `old` arm's scheduler is one session with one run directory, one lane list and one inbox, as one session schedules every lane of the real repo today. A new session is started for each run of the eval, from the role's document: a resumed one carries the last run's rulings |
| What the eval's scheduler gets | Its own run directory, its own role name for reports, its own copy of the scheduler's scripts, and the scheduler's standing rules: its authority lines, its round cap, its job models as section 5 pins them, and its recipes for steering, parking and launching, with "merge your base" where they say to merge the default branch. Not the live scheduler's history of the real repo, which would give the `old` arm context the `yard` arm lacks |
| `yard` arm | Roles as roles.md activations, from the charter drafts of move.md section 9. The eval is where those drafts are first tested |
| Rulings | One ruling role serves both arms and never sees a diff from either. It rules from the question's text, which reaches it through the eval's script with the arm, branch and session names removed and issue numbers rewritten (E3): the wording of a system's questions would otherwise tell it which arm is asking |
| Replay | Every ruling goes into one log, keyed by its question. When an arm asks what is materially a question already in the log, it gets the logged answer word for word. A new question is answered fresh and marked so. The first of two like questions to be logged is the fresh one; the second is a replay even if it was asked before the answer was written |
| Cost of a ruling | The measured cost of the fresh answer is charged to every arm that asked, replayed or not. The count of rulings asked is kept per arm |
| Frozen memory | No wiki page, ADR or lesson is written from the eval until both arms of every pair have ended, so one arm's finding cannot reach the other through shared memory |
| The owner | A question only the owner can answer is logged and replayed the same way |

Who judges "materially the same question": the ruling role, which records the match in the log. The report lists every match so a reader can disagree.

## 7. What is measured

Per ticket and arm. Layer A needs no judge.

| Measure | From |
|---|---|
| Merged, or how it stopped | Each system's record |
| CI green on the first push | The mirror's check runs |
| Fix rounds before the merge | Each system's record |
| Cost in dollars at list price | Section 7.1 |
| Hands: instructions from a role or a person in mid-run | `yard`: notes, unparks and moves. `old`: the scheduler's action log and the ticket's state file |
| Rulings asked | The ruling log |
| Role wakes | `yard`: activations. `old`: turns of a role session caused by the ticket. The count of lanes live at each scheduler turn is recorded with it |
| Wall time from start to merge, waits for quota and for a ruling left out | Each system's record |
| The new test fails at the base commit | Run by the eval's script, the same way for both |
| Mutants on changed lines | The mirror's CI job |
| Files changed outside the plan's list | The diff against the plan |
| Lines taken from another eval branch | The eval's script: any added line of the diff that first appears in another ticket's branch or pull request on the same mirror. Listed in the report, not scored |

Layer B is a blind score of each merged diff.

| Part | Rule |
|---|---|
| What the judge sees | The frozen issue and the squashed diff, with branch names, commit trailers, PR bodies and any marker of a harness removed, the 10 issue numbers rewritten to `T01` to `T10` wherever they occur (test names included), and PR numbers removed |
| Rubric | Each item 0, 1 or 2, with a file and line cited: spec fit (every acceptance line holds, nothing added beyond it); docs (where behaviour changed, the doc and the code agree); tests (they assert behaviour, no wait loosened, no test deleted or ignored); code rules (the repo's own quality document); size (the smallest diff that meets the acceptance) |
| Judges | Two models of different families, neither used for a build or review step in the eval |
| Disagreement | Where the judges differ by 2 on an item, the ruling role decides it, still blind |
| A sample for a person | The report links both diffs of every ticket, unlabelled, with the key in a separate file |

### 7.1 Cost

Both arms are priced with yard's price list, from token counts, so a subscription's flat fee does not enter.

| Arm | Source | Gap |
|---|---|---|
| `yard` | Each job's four token counts and cost; each activation's usage | None once jobs record cost |
| `old`, delegated jobs | The old tools' cost ledger, one line per finished job, joined to the ticket by its worktree path | A job that was killed may report fewer tokens than it used, on harnesses that report usage only at the end |
| `old`, sessions | The orchestrator's and the scheduler's session transcripts, usage per turn. A turn caused by one ticket is that ticket's. A turn that served several is split: its input tokens evenly, since they are mostly the shared context, and its output tokens by the count of tool calls that name each ticket | None known: an in-session subagent writes its own transcript with usage per message, and those are summed with the session's. They are in no ledger, so a script that reads only the ledger undercounts |

The report gives each arm's cost with the estimated part shown apart. The report also gives the share of the `old` arm's cost that came from split turns. A comparison that turns on the estimated part, or an `old` cost of which more than a fifth came from split turns, is reported as not settled.

The `old` arm's scheduler does fixed work at each tick (the lane check, the inbox, the count against the cap) that the real repo spreads over about twelve live lanes and the eval over about two. The report gives each `old` ticket's share of that work twice.

| Term | Meaning |
|---|---|
| Tick | A scheduler turn started by the tick prompt. A turn started by a lane's report, a peer's message or a ruling is caused by a ticket and is that ticket's, as above |
| No-op tick | A tick whose tool calls name no ticket |
| F | The median cost of a session's no-op ticks. A tick that also acted on tickets counts F, or its whole cost if less, as fixed; the rest is split as a shared turn |
| Measured share | Over the eval's ticks during the ticket's life, the sum of each tick's fixed cost (F, or the tick's whole cost if less) divided by the eval's count of live lanes at that tick |
| Scaled share | The number of those ticks, times the real repo's F, divided by the real repo's median count of live lanes. Both are taken from the real scheduler's transcript over the same days, at the same prices. The real session's context is many times larger, so the scaled share can be the higher one |

The report leads with the measured figure. Where the two figures give different results under section 9, it is reported as not settled. The window, and the rule for a no-op tick, are written into `eval/config` before the run starts and not changed after.

## 8. Running it

| Rule | Detail |
|---|---|
| Pairs at once | 2, which is 4 lanes |
| Hosts | Both arms of a pair run on the same host |
| Slots | The eval's lanes count inside the host's existing cap on lanes. The scheduler of the real repo holds 4 slots free for the eval's length; no cap is raised |
| Load | The host's count of running lanes is recorded when each eval lane starts, so a slow ticket can be checked against load |
| Stopping a ticket | An arm's ticket stops when it has cost more than three times the dearer arm's median so far, or, until three pairs have ended, more than `eval/config`'s fixed cap (40 dollars to start), or has waited 24 hours on anything but quota or a ruling. It is recorded as not merged, with the reason |
| A bug in a system | A tooling bug that stops a ticket is that arm's result for that ticket. It is filed and may be fixed, but the ticket is not run again |
| A bug in the eval's setup | A fault in a mirror's CI, in a script of E3, or in either system's handling of the base branch is fixed, and that ticket is dropped from the run in both arms. Its place is taken by the next reserve of its stratum, on new base branches: the dropped ticket's pull requests stay readable on the mirrors, so running it again would let a lane find the earlier answer. No other ticket is touched. Whether a fault is the setup's or a system's is the ruling role's call, made from the fault's description with the arm removed and before the other arm's outcome on that ticket is known; a fault in handling the base branch is the setup's only when it is in the code that routes the base (E1, E7). A dropped ticket's rulings are kept out of replay: a like question from another ticket is answered fresh and marked as also asked in the dropped one. When a third ticket would be dropped, the run stops and its result is Not ready. The report lists every ticket dropped and why |
| Frozen systems | Before the smoke tickets, the commit of each system is recorded. Neither system changes until the run ends. A fix to either in mid-run is a setup bug as above for the ticket that met it, and the recorded commit moves; the report lists each move |
| The hold on a red base | Not exercised in either arm. Each system holds launches and merges while the base branch's own CI is red; an eval base branch has no CI of its own, because the checks that run on a push run for the default branch only. The report names it under what the eval did not cover |
| The real repo | Untouched. The fence of move.md section 6 and the old tools' own guards stay as they are; the eval's sessions are configured for the mirrors only |

### 8.1 A later run

A run after the first uses the same two mirrors.

| Rule | Detail |
|---|---|
| Tickets | A new draw. The last run's pull requests cannot be deleted and stay readable, so a ticket is never run twice on the same mirrors. Running the same 10 again would need new mirrors |
| Bases | New base branches under `eval/r<r>/`, cut from the run's own pinned commit |
| Issues | New issues from the new frozen text. The last run's issues stay closed and lose the label that marks a ticket ready |
| The `old` arm's state | Cleared by a script of E2, on every host that holds a copy of the run directory: the lane list; the inbox, its read copies and the eval role's inbox outside the run directory; every per-ticket file (state, steers, findings, notes, and the next-slot, waiting-on and handoff files), wherever the tools keep it; the scheduler's action log; file claims for the mirror; the worktrees under the eval's root; and the scheduler session's saved memory, which is keyed by its working directory. A file left behind attaches to whatever ticket next has its number. Kept: the copy of the standing rules the eval's scheduler starts from. Job records are not cleared: they are joined to a ticket by its worktree path under the eval's root, which carries the run |
| The `yard` arm's state | The last run's tickets are closed in yard. Nothing is deleted |
| Sessions | A new scheduler session; new activations as always |

## 9. The report

One document, written by the design role from the collected measures, with:

- the table of section 7 per ticket and arm, and medians per stratum;
- the ruling log with its matches;
- every stop and its reason; every bug filed;
- cost with the estimated part apart;
- what the eval did not cover: macOS tickets, flakes, blocked tickets, the hold on a red base, tickets held on one another, load at the real repo's rate of merges.

The results are named beforehand so the report cannot move them. Cost and hands are compared over the pairs in which both arms merged, by the median of each.

| Result | When | Reading |
|---|---|---|
| Not ready | `yard` merged fewer of the 10 than `old`; or a third ticket had to be dropped for a setup bug (section 8) | Each miss is a bug to fix. The bar is not met |
| Not settled | Fewer than 6 pairs in which both arms merged; or the cost comparison turns on estimates (section 7.1) | The eval says nothing about cost and hands. Its causes are fixed and it is run again on a new draw. The bar is not met |
| Met | `yard` merged as many of the 10 as `old` or more, at least 6 pairs merged in both, and `yard` is at or below `old` on both cost and hands | The bar of move.md section 6 is met |
| Above | As Met, but `yard` is above `old` on cost or on hands | The report says where the difference arises (which step, which role). The bar is not met until the cause is fixed and a second run, on a new draw of the strata where `yard` was above, gives Met |

Where `yard` merged more than `old`, the tickets only `yard` merged are listed with what stopped `old`, and count for nothing further: a system is not credited for cost on tickets the other did not finish.

Ten tickets show a large difference and hide a small one. The report says so, and gives no significance figure.

## 10. Changes to other documents

| Document | Change |
|---|---|
| move.md section 6 | The bar "hands per merged ticket at or below the old tools' figure" is replaced by "the eval of eval.md has run and its report names the result Met". No other result satisfies it. The other bars stay. The old tools' figure is still counted, as the eval's baseline |
| move.md section 7 preconditions | A row: the eval's report |
| move.md section 8 | The labels that stay on the product repo's issues after the switch are those that describe the issue or that CI and the repo's docs read: the type labels (the test-only label among them), the area labels, the split and mutants labels, and the triage outcomes (duplicate, invalid, wontfix, question, the release-deferral labels, the contributor labels). The workflow-state labels come off. The exact names are in the repo's own label document, which its triage role amends by a docs PR through that repo's own workflow, opened at the switch |

## 11. What must exist first

| Needed | From |
|---|---|
| Labels and milestone on a ticket | move.md V1. The import of V2 is not used: the eval files its tickets itself (section 3) |
| Per-repo settings and required checks | repos.md S1 onward |
| A list of models per step by tier | models.md M1 |
| Jobs record all four token counts and cost | The ticket filed for it |
| Brief assembly for role activations | roles.md R4 |
| Charter drafts | move.md section 9 |
| The old tools read their repo and their base branch from settings | E1 |
| A base branch on a ticket in yard | E7 |

Identities enforcement, the box install and parks P2 to P5 are not needed: the eval runs where yard runs today.

## 12. Tickets

### E1. The old tools take their repo and their base branch from settings

In the old tools' repo, not yard's. Done when:

- [ ] Every place that names the product repo reads one setting instead, with the product repo as its default; the brief templates take the repo's name, checkout path, worktree root and state-file prefix as values.
- [ ] Every place that names the default branch as a ticket's base reads a second setting, given when the ticket starts and kept in its state, with the default branch as its default: the worktree's start point, the stale-ticket check and overlap sweep at a ticket's start, the plan's pinned base and its check, the pull request's base, the merge of the base into the branch, the gate's base and its outside-the-plan diff, the patch id wherever it is computed (the merge script and the verify script must agree), the landed-commit check, the merge script's rule for a CI rerun, and file claims.
- [ ] Required checks and merge strictness are read from the rules that apply to the ticket's base branch, not from the default branch's.
- [ ] The brief templates and the scheduler's recipes say "your base" where they said the default branch's name, and the round report counts a merge into a ticket's base.
- [ ] Tests: a ticket started on a scratch repo with a base that is not the default opens its PR against that base, reads its rulings and merges there, makes no call to the product repo and none that names the default branch as its base; the landed-commit check finds a commit landed on that base and does not find one that landed only on the default branch.
- [ ] With neither setting given, every script behaves as before: the existing suite passes unchanged, and a state file written before this ticket, with no base in it, reads as the default branch.
- [ ] The guard that limits which repos a lane's GitHub calls may reach is not changed by this ticket. Adding a repo to it widens a permission and is done apart, by the owner.

### E2. The mirrors

Blocked on E1 and E7. Done when:

- [ ] One script makes the two mirrors as section 3 gives. A test shows a mirror made from a clone holding later commits, other branches and tags has one ref and no commit past the pinned one.
- [ ] One script, given a run number, a pinned commit and a count, pushes that run's base branches to both mirrors; one clears the `old` arm's state as section 8.1 lists.
- [ ] On each mirror the push checks have run once on the default branch, and a smoke pull request into an `eval/**` base is green with the same required checks as the product repo and reads the saved cache.
- [ ] The `yard` arm's mirror is a configured repo of yardd with one-model lists per step and tier; `yard doctor` passes for it.
- [ ] The `old` arm's clone, run directory and worktree root exist, and E1's settings name the mirror.
- [ ] One throwaway issue has been run to merge by each arm on smoke base branches, with both systems at their recorded commits.

### E3. The collection script and the blind strip

In yard's repo under `eval/`. Done when:

- [ ] One command, given a ticket and an arm, prints the layer A row of section 7 from that arm's records, and names each field it could not fill.
- [ ] The cost of an `old` ticket is the sum of section 7.1's sources, with the estimated part apart; a test covers the even split of a shared turn. Delegated jobs are joined by worktree path under the eval's root, never by a time window: the real repo's jobs run on the same host at the same time.
- [ ] One command prints a ticket's measured and scaled share of the scheduler's fixed work, as section 7.1 defines them; a test covers a tick that also acted on a ticket and one that cost less than F.
- [ ] One command writes the judge's input for a merged ticket: the frozen issue and the squashed diff with names, trailers and harness markers removed, the run's issue numbers rewritten to `T01` to `T10` and PR numbers removed. The same rewrite is applied to a question on its way to the ruling role. A test shows a diff from each arm is not told apart by any string the strip should remove.
- [ ] The rubric of section 7 is a file the judge is given word for word.
- [ ] One command lists the added lines of a merged diff that first appear in another ticket's branch or pull request on the same mirror.
- [ ] One command passes a question to the ruling role with the arm, branch and session names removed, and writes the question, its match if any and the answer to the ruling log.

### E4. The draw and the frozen issues

Done when:

- [ ] The pool with each issue's size, every seed tried, the 10 drawn and each stratum's two reserves in order are in a file in `eval/`, with the check of each reserve against section 4's rules; the triage role has written each issue's frozen text.
- [ ] The 10 and the reserves are marked blocked on the product repo with a comment naming the eval; E5 ends by removing the mark.
- [ ] Each of the 10 is an open issue on both mirrors with the frozen text, and its base branch exists on both at the pinned commit.
- [ ] Each of the 10 is a yard ticket whose `base` is its base branch and whose issue is its mirror issue; the script refuses to go on if any ticket of the mirror's repo in yard has no base.

### E5. The run

Blocked on E1 to E4, E7 and section 11. Done when:

- [ ] Each of the 10, or the reserve that took its place, has ended in both arms, merged or stopped, under section 8.
- [ ] Each mirror's default branch is where E2 left it.
- [ ] The ruling log is complete and every replay is marked.

### E6. The report

Done when:

- [ ] The report of section 9 is merged under `docs/`, with both judges' scores, and names which of the four results holds.
- [ ] move.md is amended as section 10 gives.
- [ ] The mirrors are kept for a later run; they are archived at the switch.

### E7. A base branch on a ticket

In yard's repo. Deep tier: it touches the conductor, the git and GitHub ports, the job runner and the worker. Done when:

- [ ] A ticket has an optional `base`; empty means the repo's `base_branch`. `yard ticket new --base <branch>` sets it, `yard ticket show` prints it, and a base that does not exist on the remote is refused when the ticket is filed.
- [ ] The ticket's base is what its worktree is cut from, what is merged into its branch, what its pull request is opened against, what "fails on the base too" is run on, and what the nothing-built check compares with, on the local path and through a worker alike.
- [ ] Required checks are read for the ticket's base. `yard doctor` checks the rules of every base an open ticket names.
- [ ] The hold on a red base is kept per repo and base: a red base holds only the tickets on it, and a base with no CI of its own is never red.
- [ ] Tests on the fakes: two tickets of one repo with different bases are built, checked, reviewed and merged, each into its own base, and the repo's default branch does not move; a ticket with a base opens no pull request against the default branch, at its first push or after a fix; a red default branch does not hold a ticket on another base.
