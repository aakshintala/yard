# Design: a paired eval of yard against the tools it replaces

Status: proposal, 2026-12-03. Runs before the switch of move.md section 7 and replaces one bar of its section 6. Items marked UNVERIFIED are claims nobody has checked.

## 1. Why

Yard's claim is that it lands the first product repo's tickets with less cost and fewer hands than the tools that land them today. Every ticket yard has merged so far is on yard's own repo: small, one language, a short CI. The trial of move.md section 6 compares the two systems on different tickets, so a difference in the tickets reads as a difference in the systems.

The eval runs the same tickets through both. Its result informs the go of move.md section 7 step 0; it does not give it.

Rejected: replaying tickets the old tools already merged. The old side would be free, but the roles have seen those tickets and their rulings, and the old runs' models and briefs have since changed. Rejected: a contrived benchmark repo, which has none of what makes the product repo hard (a long CI, tests that start the product's own sessions, thirty documents of rules, rulings in mid-run). Rejected: yard's own repo, where yard's briefs were tuned and where the old tools would be editing the system under test.

## 2. Shape

| Part | Rule |
|---|---|
| Tickets | 10 issues of the product repo that no lane has started, each run once by each system |
| Arms | `old`: the tools in use today, with their roles. `yard`: yardd, its dispatcher and its roles |
| Repos | Two mirrors of the product repo for each pair, one per arm, both made from the same commit of its base branch: 20 in all. An arm merges its ticket into that pair's mirror. So every ticket in both arms starts from the pinned commit, whatever has merged in another pair |
| Models | The same model for the same step in both arms (section 5) |
| Order | Both arms of a pair run at the same time. Rulings are held equal by replay (section 6), not by order |
| End of a ticket | Merged into its mirror, or stopped by the rules of section 8 |

Why a pair of mirrors for each ticket, and not one mirror per arm or one in all: a mirror's base moves when a ticket merges into it. With one in all, the arm that merges second builds on the first arm's change. With one per arm, the two arms' bases differ from the first merge on, by two different implementations, so later pairs would not start from the same code. Rejected: one mirror per arm with a base branch per pair, which would leave two repos to make in place of twenty. It needs each system to take a base branch per ticket: in the old tools a setting read at about 130 places in 15 scripts, some of them the code that decides whether a commit has landed, and in yard a change across the conductor, both ports, the job runner and the worker. That is new code in both systems just before they are measured, for tools that are deleted after the switch. A mirror per pair needs only the repo setting of E1. The eval is expected to run once or twice; a later run makes its own mirrors (section 8.1).

Why mirrors and not forks: an account cannot fork its own repo, and a pull request opened from a fork defaults its base to the parent, so a lane could open a PR against the real repo. A mirror is a new repo that receives one push of the pinned commit, as its base branch and has no parent.

## 3. The mirrors

| Step | Detail |
|---|---|
| Make | For each pair, two new public repos, made by one script. Public, because hosted runners are free there; on a private repo the macOS jobs bill at ten times the Linux rate. A mirror is named `<product>-eval-<pair>-<arm>`, the pair as two digits, so one pattern names every mirror of an arm |
| Fill | The pinned commit is pushed as the mirror's base branch and nothing else: the script fetches that one commit into an empty repository and pushes that one ref. No other branch and no tag is pushed, so a public mirror holds no commit past the pinned one. `git push --mirror` is not used: it pushes every ref of the clone it runs in |
| CI | Enable Actions. The product repo's PR checks run on hosted runners and read no secrets or repo variables. Workflows that are not PR checks and need secrets (release, scheduled jobs) are disabled on the mirror, before any push that could start them: Actions are off while the commit goes to a staging branch, those workflows are disabled, Actions go on, the commit is pushed as the base branch, and the staging branch is removed. The first checks are the required ones and every enabled workflow that runs on push; a workflow with no run yet holds the pair. A pair's ticket starts in neither arm until the checks that run on the first push have finished on both of its mirrors, and the script has found a saved build cache under the same key on both, so both arms start warm alike. A mirror whose first checks failed or saved no cache is a setup bug before any ticket has run: it is fixed or remade, and counts as no dropped ticket |
| Required checks | The script copies the product repo's base-branch ruleset to each mirror: rulesets do not come with a push. The one script of the old tools that names the ruleset by id reads the mirror's id from config; the rest read required checks by branch |
| Yard's Apps | The agents App and the reviewer App are installed on the `yard` arm's mirrors only |
| Issues | Each mirror gets one open issue, its pair's ticket, from the frozen text of section 4. It is created straight after the closed placeholders of the next row, so it carries the pair's number in both mirrors of the pair. Nothing else is created on a mirror before its ticket runs: an issue or a PR takes a number that a reset of the git history does not give back |
| Clones | Each arm works from its own clone of each of its mirrors, under its own worktree root. The `old` arm has one run directory per mirror, since its tools assume one repo per run directory. No eval worktree is cut from a clone of the real repo |
| Branch names | Every eval branch starts `eval-<pair>-`, so no branch can carry the name of an old branch of the real repo |
| Issue numbers | Pair `NN`'s ticket is issue `NN` on both of its mirrors. The mirror script first files and closes `NN` minus 1 placeholder issues, each with the title `placeholder` and an empty body, the same on both mirrors. The old tools name a lane's session and its inbox by issue number alone, on a host and not in a run directory, so ten tickets with the same issue number would share one session name and one inbox: one live lane would make the others look live, and a ruling for one pair would reach all ten. The 10 pairs are 01 to 10, the reserves' pairs 11 to 16, one for each of the six reserves, taken in the order the reserves are used, the smoke pair 20; no lane inbox below 100 exists on either host from the real repo. The first pull request on a mirror is then `NN` plus 1 in both arms. Rejected: a namespace setting in the old tools for session names and inboxes; it changes four scripts the eval is meant to measure unchanged |
| After | The mirrors are archived when the report is written. Before that, the run's evidence is copied under `eval/<run>/` in yard's repo: both arms' squashed diffs, the judge's inputs and scores, the ruling log, and each ticket's CI results and layer A rows, so every link in the report resolves without a mirror. A run's mirrors are deleted once its report is accepted, and not before. Deletion is the owner's step: it needs a credential that deletes repos, which no script or role of the eval holds. During a run nothing is deleted (section 8). Nothing is carried back to the real repo by the eval; a ticket's fix lands there later through whichever system is in use |

UNVERIFIED: that the product repo's CI passes on a mirror at the pinned commit with no change. E2 checks it on a smoke pair, with the order above (a workflow can be disabled while Actions are off and the repository's default branch is the staging one), two more mirrors made the same way that carry no ticket of the 10 and are archived after.

## 4. The tickets

One role triages all 10 once, before either arm starts, and writes each issue's text. That text is frozen: both mirrors get it word for word, and nobody edits it during the run. Triage is the same work under both systems and is not compared.

| Rule | Detail |
|---|---|
| Pool | Issues open on the product repo, filed after a cutoff date the triage role names, that no lane has started: none with a lane at work, an open pull request or a claim at the cutoff, since holding it would throw away work in flight. The triage role lists each issue it leaves out of the pool, with the rule that left it out, in `eval/` before the draw |
| Sizes | The triage role gives every pool issue a size before the draw, and the assignment is written into `eval/` with the seed: needs-plan is the label; small is an expected diff of at most 100 lines in at most 3 files; medium is anything larger. A size judged after the draw is not random |
| Strata | By size only: 4 small, 4 medium, 2 that need a plan |
| Draw | At random within each stratum, by a seed. Nobody hand-picks. The same seed also draws two reserves for each stratum, in order (section 8). A reserve meets every rule of this table against the 10 and the other reserves, the left-out rules among them, and the type check: with the reserve in place of any pair of its stratum, the draw still stands. Otherwise the next issue in the seed's order is taken |
| Type check | The draw stands when it holds at least 2 bugs, 2 test-only tickets and 2 enhancements, and one bug whose fix a user sees. Otherwise it is drawn again with the seed plus one. Every seed tried is in the report |
| A short pool | If the pool cannot fill the strata, the eval waits for it. The left-out rules are not relaxed |
| Held on the real repo | From the draw until the run ends, the 10 and the reserves are marked blocked on the product repo with a one-line comment that says it is held for an evaluation run and is released when the run ends, and names no evaluator, arm or model, so no real lane starts one and no ruling written there reaches both arms. The triage role checks each issue again as it marks it: one that has closed, that has gained a lane, an open pull request or a claim since the cutoff, or that a "Left out" rule now covers, is not marked, and the next issue in the seed's order that meets every rule takes its place before either arm starts, as for a reserve; its text is written and frozen before it is filed on either mirror. The whole check is made again straight after the mark, since a real lane can start between the check and the mark: an issue that by then has closed, has a lane, an open pull request or a claim, or that a "Left out" rule covers, loses its mark and is replaced the same way, and the lane keeps its work. A claim made once the mark stands is the real scheduler's error: the mark blocks the issue, and the claim is released. At the hold the draw records, per issue, whether it already carried the label. Release removes the eval's comment from every issue, and removes the label only when the eval added it and the issue names no open blocker at release time, read the way the old tools read one (a blocking sentence in the body or a comment, each `#N` in it open). Otherwise the label stays and the run's report lists the issue as `left blocked: blocked before the hold` or `left blocked: gained a blocker during the run`. When the check cannot be made (a blocking sentence naming no issue, or a failed read) the label stays and the issue is listed |
| Left out | Anything that must run on macOS; anything behind an open blocker or waiting on a decision; an issue the product repo cannot wait for, since holding it would stall main or the release: one that fixes a red main, one marked urgent, one in the next release's milestone, or one that an open ticket of that release is blocked on; any two tickets whose expected files overlap; anything whose fix touches CI or the gate; flake tickets, whose outcome is luck |
| Not covered | Diagnosis of an intermittent failure. An optional eleventh item, outside the 10 and outside every total: a closed flake whose fix commit names its cause, with its own pair of mirrors pinned at that fix's parent, scored on whether each arm names the known cause |

## 5. Holding the models equal

The `yard` arm's config for each mirror gives each step and tier a list of one model, so no fallback runs. The `old` arm pins the same model per step when a ticket starts. The review and verify models are from another family than the build model in both arms, which the old tools already enforce.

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
| One scheduler, one view | The `old` arm's scheduler is one session for all ten mirrors, as one session schedules every lane of the real repo today. So that ten repos do not charge it work it does not do today, a wrapper (E1) gives it one combined lane list and one combined inbox across the ten run directories. A new scheduler session is started for each run of the eval, from the role's document: a resumed one carries the last run's rulings |
| What the eval's scheduler gets | Its own run directories, its own role name for reports, its own copy of the scheduler's scripts, and the scheduler's standing rules: its authority lines, its round cap, its job models as section 5 pins them, and its recipes for steering, parking and launching. Not the live scheduler's history of the real repo, which would give the `old` arm context the `yard` arm lacks |
| `yard` arm | Roles as roles.md activations, from the charter drafts of move.md section 9. The eval is where those drafts are first tested |
| Rulings | One ruling role serves both arms and never sees a diff from either. It rules from the question's text, which reaches it through the eval's script with the arm, branch and session names removed (E3): the wording of a system's questions would otherwise tell it which arm is asking |
| Replay | Every ruling goes into one log, keyed by its question. When an arm asks what is materially a question already in the log, it gets the logged answer word for word. A new question is answered fresh and marked so. The first of two like questions to be logged is the fresh one; the second is a replay even if it was asked before the answer was written |
| Cost of a ruling | The ruling log records the measured cost of each fresh answer. A ticket's cost row adds that cost for every arm that asked, replayed or not, and the report also shows the ruling charge in its own column, so a reader can take it out. The count of rulings asked is kept per arm |
| Frozen memory | No wiki page, ADR or lesson is written from the eval until both arms of every pair have ended, so one arm's finding cannot reach the other through shared memory |
| The owner | A question only the owner can answer is logged and replayed the same way |

Who judges "materially the same question": the ruling role, which records the match in the log. The eval's script always calls the role, with the question and the log, both with the arm, branch and session names removed; on a match it returns the logged answer word for word, and it does no matching of its own. `eval/config` names the ruling role and the command that reaches it. The report lists every match so a reader can disagree.

## 7. What is measured

Per ticket and arm. Layer A needs no judge.

| Measure | From |
|---|---|
| Merged, or how it stopped | Each system's record |
| CI green on the first push | The mirror's check runs |
| Fix rounds before the merge | Each system's record |
| Cost in dollars at list price | Section 7.1 |
| Hands: instructions from a role or a person in mid-run | `yard`: notes, unparks and moves. `old`: the actions a person or a role took on the ticket in mid-run (a steer, an unpark, a manual move of its state or its lane), from the scheduler's action log and the ticket's state file. The scheduler's own launches, parks and cap-driven moves are not hands. An action recorded in more than one of those places, and in a role's transcript, counts once |
| Rulings asked | The ruling log |
| Role wakes | `yard`: activations. `old`: turns of a role session caused by the ticket. The count of lanes live at each scheduler tick is recorded with it |
| Wall time from start to merge, waits for quota and for a ruling left out | Each system's record. Unfilled when the waits for quota are not given |
| The new test fails at the base commit | Run by the eval's script, the same way for both. "The new test" is each test the diff adds that does not exist at the base commit; the script runs those at the base with the diff's test files applied (only those files: a test inside a source file cannot be applied without the code beside it), with the test command `eval/config` names, and records pass or fail per test, each test named by its file and name. A build that fails at the base is a failure. The field is unfilled when the diff adds none or the command cannot select every one |
| Mutants on changed lines | The mirror's CI job |
| Files changed outside the plan's list | The diff against the plan. "Not applicable" for `old`, which has no plan; never guessed |

Layer B is a blind score of each merged diff.

| Part | Rule |
|---|---|
| What the judge sees | The frozen issue and the squashed diff, with branch names, commit trailers, PR bodies and any marker of a harness removed |
| Rubric | Each item 0, 1 or 2, with a file and line cited, by the anchors below. The judge is given `eval/rubric.md` word for word |
| Judges | Two models of different families, neither used for a build or review step in the eval |
| Disagreement | Where the judges differ by 2 on an item, the ruling role decides it, still blind |
| A sample for a person | The report links both diffs of every ticket, unlabelled, with the key in a separate file |

#### Rubric

- Spec fit. 2: every acceptance line holds and the diff does nothing the ticket did not ask for. 1: every acceptance line holds and the diff adds behaviour beyond it, or one line holds only in part. 0: an acceptance line does not hold.
- Docs. 2: every doc that describes the changed behaviour agrees with the code, or no behaviour changed. 1: a doc was updated but one statement in it no longer matches the code. 0: behaviour changed and no doc that describes it was touched, or a doc now says the opposite of the code.
- Tests. 2: each changed behaviour has a test that fails without the change, and no test was deleted, ignored or loosened. 1: tests were added but one changed behaviour has none, or a test asserts only that code runs. 0: a test was deleted, ignored, or had a wait or an assertion loosened to pass; or no test covers the change.
- Code rules. 2: no breach of the repo's quality document, named by `eval/config`. 1: one or two breaches, none of a rule the document marks as must. 0: a breach of a must rule, or three or more breaches.
- Size. 2: no smaller diff a reviewer can name would meet the acceptance lines. 1: one removable piece is present (an unused helper, a second code path, a refactor the ticket did not need). 0: more than one such piece, or the diff is at least twice the size a named smaller approach would need.

### 7.1 Cost

Both arms are priced with yard's price list, from token counts, so a subscription's flat fee does not enter. A cost that leaves out a source (no orchestrator transcript, no ruling log, an unpriced model) is reported as unfilled and the known part as a lower bound.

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
| F | The median cost of a session's no-op ticks |
| Measured share | Over the eval's ticks during the ticket's life, the sum of each tick's fixed cost (F, or the tick's whole cost if less) divided by the eval's count of live lanes at that tick. What a tick cost beyond its fixed cost is split as a shared turn; when its tool calls name no ticket, evenly over the lanes live at that tick |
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
| A bug in the eval's setup | A fault in a mirror's CI or in a script of E3 is fixed, and that ticket is dropped from the run in both arms. Its pair of mirrors is archived, and the next reserve of its stratum takes its place in a new pair. The ticket is not run again: an archived mirror can still be listed and read, so a lane could find the first attempt's answer, and deleting a mirror needs a credential the eval is not given. No other pair is touched. Whether a fault is the setup's or a system's is the ruling role's call, made from the fault's description with the arm removed. The ruling role is shown neither arm's state on that ticket, so the call is blind to outcomes even when the other arm has already ended. A dropped ticket's rulings are kept out of replay: a like question from another pair is answered fresh and marked as also asked in the dropped one. When a third ticket would be dropped, the run stops and its result is Not ready. The report lists every ticket dropped and why |
| A held issue turns urgent | If an issue the eval holds becomes one the product repo cannot wait for, by any cause "Left out" names (it fixes a red main, is marked urgent, joins the next release's milestone, or an open ticket of that release comes to be blocked on it), the triage role removes its mark so a real lane can take it. The mark is only what the eval added, by the release rule of section 4: a blocked label the eval did not add, or a blocker gained during the run, stays, the log line says so, and the triage role does nothing more, since a real lane takes the issue once its own blocker clears. The cause is a fact on the product repo, and it is logged with the time. The rule is the same for one of the 10, a reserve still on the list and a reserve that has taken a place. A reserve still on the list is struck from it. A ticket that has ended in both arms keeps its result. One that has not is dropped in both arms, its pair of mirrors is archived and the next reserve of its stratum takes its place in a new pair, as for a bug in the eval's setup. When the stratum has no reserve left, nothing takes its place and the run goes on one pair short, and the same holds for a ticket dropped for a setup fault once urgent issues have used the stratum's reserves; section 9's count of pairs decides whether the result is settled. These drops are in the report with their cause, and they do not count toward the three that stop a run for setup faults, since the eval's setup did not cause them. The triage role is not shown either arm's state on the ticket |
| Frozen systems | Before the first pair is claimed, the commit of each system is recorded, and neither system changes until the run ends. For `yard` the system is the instance of section 8.2, not the `yardd` that runs the real repos, which goes on changing. A system's bug found in mid-run is that arm's result for the ticket, as above, and is fixed after the run. If an arm cannot go on at all without a fix, the run stops: its result is Not ready when the arm is `yard`, and Not settled when it is `old`, and a later run starts from new recorded commits |
| The real repo | Untouched. The fence of move.md section 6 and the old tools' own guards stay as they are; the eval's sessions are configured for the mirrors only |
| The run stops early | When a rule of this section stops the whole run (a third setup drop, or an arm that cannot go on without a fix), the run winds down at once (D-189-1). Tickets in flight are stopped and recorded as stopped by the run, with the step each had reached; they count for neither arm. Pairs not started are logged as not owed. The mark is removed and the real repo's issues are released at once. E5 closes with the partial table, the result's name (Not ready or Not settled) and the fault that stopped it. The table says which rows are complete pairs; no figure is computed from an incomplete pair. A later run starts from new commits and a new log; nothing of the stopped run carries into it but the fault's ticket. Rejected: letting started tickets run to their end first. The result is already fixed by this section, their numbers could not be used, and they hold the real repo's issues and lanes meanwhile |

### 8.1 A later run

A run after the first takes a new draw of tickets and its own mirrors, made by the same script at a new pinned commit; the last run's mirrors are archived and not used again. The `old` arm starts from a new run directory for each mirror, a new scheduler session and a cleared inbox for the eval's role, and the scheduler session's saved memory is cleared, since it is keyed by working directory. Kept: the copy of the standing rules the eval's scheduler starts from.

### 8.2 The `yard` arm's `yardd`

The `yard` arm runs on a second `yardd`, started for the run, and not on the one that runs the real repos. The freeze of section 8 lasts the whole run; on one `yardd` it would hold back every merged change to yard for that long, and a restart for a deploy would break it.

| Part | Rule |
|---|---|
| Binary | `yardd` and `yard`, both built from the recorded commit into its own directory: `yardd`'s git credential helper runs the `yard` beside it, and every command to this instance uses that `yard`. The real `yardd`'s deploys do not touch it |
| Directory | Its own directory, with its own config file. Database, clones, worktrees, job state, backups and socket are relative paths in that config, so all of them fall inside it. Nothing of it is under the real `yardd`'s directory |
| Repos | The config names only `yard`-arm mirrors of this run: the check pair's, of this section, first, then each pair's as it is made, and the new pair's when a reserve takes a dropped ticket's place. No other repo is ever named. `yardd` reads its config at start, so a mirror is added by editing the repo list and restarting this instance with the same binary; its running jobs outlive the restart (worker.md section 5). The freeze allows that and nothing more: the binary and every other setting stay as recorded |
| Reaching it | The CLI with `--config` naming the eval's config, which reaches its socket. That config leaves `[client] url` unset: set, the CLI would send to that address, and a copied one is the real `yardd`'s. `YARD_URL` is cleared in the environment this instance starts in, so neither it nor its jobs inherit the real `yardd`'s address: `yard credential` asks that address first when it is set. `[console] listen`, when set, is a loopback port the real `yardd` does not use |
| Tokens | Its store is its own, so its role and lane tokens are issued by it and mean nothing to the real `yardd`, and the reverse. `[identity]` is set as the real `yardd`'s is at the recorded commit, but never with enforcement on: this instance's jobs run inside it, which `yardd` refuses under enforcement, and section 11 does not need enforcement |
| GitHub | The agents App and the reviewer App, which section 3 installs on the `yard` arm's mirrors. The config names the same key files as the real config; a token either App gives is for one repo. Known limit: this instance's jobs run as its own user with enforcement off, so a job can read those key files, and the Apps are installed on real repos too. That is the exposure the real `yardd` has on this host while its jobs run inside it, and the repo list does not fence it. Rejected for the run: Apps of the eval's own, installed on the mirrors only, and jobs under another user through a worker. Each closes the gap, each needs credentials or an account that are the owner's to make, and each makes the `yard` arm differ from yard as it runs. The report names the limit |
| Roles | The `yard` arm's roles are this instance's activations, from the charter drafts. Their parks and cards stay in its store and reach no board of the real repos |
| Host and caps | One host, the one the pairs run on, with no worker: its jobs run inside it. `lanes = 2`, the `yard` arm's half of two pairs, and `builds = 1`. The two instances do not know of each other, so for the run's length the real `yardd`'s caps on that host are lowered by the 4 lanes of section 8 and by 1 build, with `yard caps`. `yard caps` keeps its values in the store, so the caps as they were are written in the run's log first and set back when the run ends, by its last pair or by an early stop |
| Quota | Both instances draw on the same subscriptions. Each reads quota for itself; the eval's spend shows to the real `yardd` only as less quota |
| Start and end | Started before the first pair is claimed and stopped when the run ends. Its directory is kept until the evidence of section 3 is merged, then removed. No service is installed for it |
| Measuring | The collection script of E3 is given this instance's database file: `measure.py row --arm yard --db <file>` |

UNVERIFIED: that two `yardd` processes of different commits run on one machine without sharing anything outside their directories. The smoke pair of E2 is archived before the run, so the check has a pair of its own. Its number is added to the `pairs` of `eval/config` before the run starts, apart from the run's pairs, the reserves' and the smoke pair's. `mirror.py make` makes both of its mirrors at the pinned commit. The role writes one throwaway ticket, as E2 did for the smoke pair, and `mirror.py file` files it on both. The check uses the `yard` arm's mirror only, and `mirror.py archive` archives both when the check has passed. Before the first pair is claimed a second instance is started from a candidate commit, and `yard status` is read from both. Then the throwaway issue on the check pair's `yard`-arm mirror is run through a build job and a check in the second instance while the real `yardd` has a lane and a build running, and each instance's job directories, worktrees, temporary paths and build cache are compared. Anything the two share (a lock, a temporary path, a build cache server) is filed as a bug and fixed, and the check is run again on the commit that holds the fix, on a new check pair with a new throwaway ticket: the first pair's ticket has been built, and `mirror.py file` does not file a second. When an attempt ends, passed or not, its throwaway ticket's jobs are stopped and the ticket is closed in the second instance, so nothing resumes it, and then its check pair is archived; each check pair has its own number in `eval/config`. The commit that passes is the one recorded, and the run's instance is built from it.

Rejected: one `yardd`, frozen for the run. It keeps one board and one set of caps, and costs yard a week or more of undeployed merges while the switch is being built. Rejected: the eval's tickets in the real store with only the binary pinned. The store's schema moves with the binary, and the eval's tickets and parks would sit on the board the roles work from.

## 9. The report

One document, written by the design role from the collected measures, with:

- the table of section 7 per ticket and arm, and medians per stratum;
- the ruling log with its matches;
- every stop and its reason; every bug filed;
- cost with the estimated part apart;
- what the eval did not cover: macOS tickets, flakes, blocked tickets, load at the real repo's rate of merges.

The results are named beforehand so the report cannot move them. Cost and hands are compared over the pairs in which both arms merged, by the median of each.

| Result | When | Reading |
|---|---|---|
| Not ready | `yard` merged fewer of the 10 than `old`; or a third ticket had to be dropped for a setup bug, or `yard` could not go on without a fix (section 8) | Each miss is a bug to fix. The bar is not met |
| Not settled | Fewer than 6 pairs in which both arms merged; or the cost comparison turns on estimates (section 7.1); or the `old` arm could not go on without a fix (section 8) | The eval says nothing about cost and hands. Its causes are fixed and it is run again on a new draw. The bar is not met |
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
| The import, and labels, milestone and branch on a ticket | move.md V1, V2 |
| Per-repo settings and required checks | repos.md S1 onward |
| A list of models per step by tier | models.md M1 |
| Jobs record all four token counts and cost | The ticket filed for it |
| Brief assembly for role activations | roles.md R4 |
| Charter drafts | move.md section 9 |
| The old tools read their repo from one setting | E1 |

Identities enforcement, the box install and parks P2 to P5 are not needed: the eval runs on the host yard runs on today, on its own `yardd` (section 8.2).

## 12. Tickets

### E1. The old tools take their repo from one setting

In the old tools' repo, not yard's. Done when:

- [ ] Every place that names the product repo reads one setting instead, with the product repo as its default, so each run directory works against its own mirror; the brief templates take the repo's name and checkout path as values.
- [ ] A ticket started with the setting pointing at a scratch repo opens its PR, reads its rulings and merges there, and makes no call to the product repo.
- [ ] A wrapper runs the lane check once per run directory, each with its own repo setting, and prints one list with the pair on every line. It gives one combined inbox whose entries are named by pair; a pair's ticket number is its pair number (section 3), so the lanes' own inboxes and session names do not collide. It prints a line only for a mirror with a live lane or a line that is not live, and prints the summary lines once. The lane check and the shared library are otherwise unchanged.
- [ ] The guard that limits which repos a lane's GitHub calls may reach is not changed by this ticket. Adding a repo to it widens a permission and is done apart, by the owner.

### E2. The mirrors

Done when:

- [ ] One script makes a pair of mirrors as section 3 gives, and one archives a pair. Neither script can delete a mirror. A test shows pair 07's first open issue is number 7 on both mirrors, after six closed placeholders. The placeholders are filed before any other issue or pull request on a mirror, and the script that files a pair's ticket fails as a setup fault unless issue `NN` is open on both mirrors and carries the ticket's title. A test shows a mirror made from a clone holding later commits, other branches and tags has one ref and no commit past the pinned one.
- [ ] On the smoke pair, CI is green at the pinned commit with the same required checks as the product repo.
- [ ] Each of the `yard` arm's mirrors is a configured repo of yardd with one-model lists per step and tier; `yard doctor` passes for each.
- [ ] The `old` arm's clones and worktree root exist, and E1's setting names each ticket's mirror.
- [ ] One throwaway issue has been run to merge by each arm on the smoke pair, and the smoke pair is archived. The 10 pairs' mirrors are made after that and hold nothing but the pinned commit.

### E3. The collection script and the blind strip

In yard's repo under `eval/`. Done when:

- [ ] One command, given a ticket and an arm, prints the layer A row of section 7 from that arm's records, and names each field it could not fill.
- [ ] The cost of an `old` ticket is the sum of section 7.1's sources, with the estimated part apart; a test covers the even split of a shared turn. Delegated jobs are joined by worktree path under the eval's root, never by a time window: the real repo's jobs run on the same host at the same time.
- [ ] One command prints a ticket's measured and scaled share of the scheduler's fixed work, as section 7.1 defines them; a test covers a tick that also acted on a ticket, one that cost less than F, and a no-op tick that cost more. The command records the size of the wrapper's output at each tick; where that is more than a twentieth of a tick's tokens, the report gives F with and without it.
- [ ] One command writes the judge's input for a merged ticket: the frozen issue and the squashed diff with names, trailers, harness markers and PR numbers removed. A test shows a diff from each arm is not told apart by any string the strip should remove.
- [ ] The rubric of section 7 is a file the judge is given word for word.
- [ ] One command passes a question to the ruling role with the arm, branch and session names removed, and writes the question, its match if any and the answer to the ruling log.

### E4. The draw and the frozen issues

Done when:

A lane cannot do the draw itself: it may not mark issues on the product repo, file on the mirrors, or write the triage role's text. So this ticket builds the tools, and a role runs them as E5's first step (D-188-3).

- [ ] One command draws: from a pool file with each issue's size and a seed it writes, into `eval/`, every seed tried, the 10 drawn and each stratum's two reserves in order, with the check of each reserve against section 4's rules. Tests cover the type check, a redraw with the seed plus one, and a reserve that fails a rule.
- [ ] One command marks the 10 and the reserves blocked on the product repo with a comment naming the eval, and one removes the mark; removing it keeps a label the eval did not add (D-188-2). Tests run against the fake `GitHub`.
- [ ] One command files each pair's issue on both of its mirrors from the frozen text, so it carries the pair's number on both (test).
- [ ] The README in `eval/` gives the steps in order, with the exact commands, for the role that runs them.

### E5. The run

Blocked on E1 to E4 and on section 11. No lane does this ticket: it is a run that the role that runs `yardd` drives, with the triage role, and it has no build job. It is closed by hand with the evidence's pull request. Done when:

- [ ] The check of section 8.2 has passed on the recorded commit, its check pair is archived, and the run's second `yardd` is built from that commit and started, before the first pair is claimed.
- [ ] The real `yardd`'s caps are set back to what the run's log recorded, whichever way the run ends.

- [ ] Before either arm starts, the triage role has run the draw with E4's tools, in this order: it names the cutoff, lists what the pool leaves out and sizes the pool; it draws; it writes each drawn issue's frozen text; it marks the 10 and the reserves on the product repo, and writes the frozen text of any issue that takes another's place at the mark; it files each pair's issue on both mirrors. The pool, the seeds, the draw and the frozen text are merged into `eval/` by a pull request before the first ticket of either arm is claimed.
- [ ] The run ends by removing the mark from the product repo.
- [ ] Each of the 10, or the reserve that took its place, has ended in both arms, merged or stopped, under section 8. A place section 8 leaves empty, because its stratum had no reserve left when its ticket was dropped for either cause, is logged and is not owed.
- [ ] The ruling log is complete and every replay is marked.
- [ ] Every issue whose mark was removed during the run is logged with its cause, its time and what took its place.

When section 8 stops the whole run early, "each of the 10 has ended in both arms" reads as: each has ended in both arms, or the run was stopped under section 8's wind-down (D-189-1).

### E6. The report

Done when:

- [ ] The report of section 9 is merged under `docs/`, with both judges' scores, and names which of the four results holds.
- [ ] move.md is amended as section 10 gives.
- [ ] The evidence section 3 lists is merged under `eval/<run>/`, and a test follows every link in the report to a file in the repo, none to a mirror.
- [ ] Every mirror is archived. The report's last section lists the mirrors to delete once it is accepted.
