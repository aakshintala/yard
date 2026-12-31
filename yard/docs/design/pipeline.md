# Design: the pipeline is config, a job ends through a tool, and a lane's session continues

This design changes how a ticket's steps are defined and how the jobs of one lane hand work to each other. It builds on harness.md, which lets yard resume a session and read its events.

The `fix_ci` job reads finished failed jobs' logs even while their Actions run continues. If such a log is empty, the fix waits and retries; once the run ends it starts even if the log is still missing, naming it as missing. Logs of running jobs are not read. Finished-run-only readers keep their existing scope.

## CI failure history reads

The shared-failure brake compares failures only within the same repo and six-hour window. A failed git history read waits for another pass without sending a fix or parking as shared; three consecutive failed reads on the same head park with the read error. Success or unpark resets the count. A branch walk over 500 commits still uses the ancestry fallback. Push recovery carries checks and reviews only when both tree reads succeed and the trees match (repos.md, CI failure history comparisons).

## The problem

Four things are fixed in code or left to text today.

- The order of a ticket's steps is the `Step` enum and the fold in `src/conductor/position.rs`. A repo that wants one more step, such as a formatter before the check or a second review, needs a code change. So does a repo that wants fewer.
- A job reports its result as text yard parses: a `STATUS:` line, `CHANGED:` and `CHECK:` blocks, one line per finding, `EVIDENCE` blocks. A job that gets the format wrong fails though its work is good. A job cannot ask a question: its only results are done and blocked.
- Every step is a fresh job (spec 4.4: "A fix job gets the findings and the diff, not a resumed builder context"). The fix job reads the code again and does not know what the builder tried, rejected or was told. roles.md section 10 found the opposite rule right for roles: a session lasts as long as its subject.
- The local check runs again on a tree it has already passed, and a failed check starts a fresh repair job that knows only the log.

## Evidence

- `briefs/build.md`, `fix.md`, `diagnose.md`, `merge.md` and `check-repair.md` each end with a parsed `STATUS:` line. `build.md` and `fix.md` add `CHANGED:` and `CHECK:` blocks of at most 5 lines each, and `fix.md` adds a line and an optional `EVIDENCE F-<id>:` block per finding. Each is a format a model must reproduce exactly.
- `job.retried` exists partly for a job that "ended done" with a result yard could not use.
- roles.md section 10 measured resume on Claude Code: a 97,000-token session resumes in 4 to 9 seconds while its cache is warm and in 23 seconds after six minutes idle. Its rejected options include a fresh session whenever the cache has expired: "It loses the session's working state on every late reply to save one cache write."
- contracts.md (How the position is derived), is 30 rules in prose. Most are about what the engine does inside one step (a moved worktree, a merge of main, a rerun of CI). Few are about the order of steps. The order is the part a repo wants to change.

## What this design sets

1. A ticket's steps are a graph in config: nodes, each node's outcomes, and the node each outcome leads to. The default graph is today's steps.
2. A job ends by calling `yard job end` with an outcome and a handoff form. yard validates and stores both. No result is parsed from a job's text.
3. The handoff form is the standard record of a job's work. Each field names who reads it.
4. One lane has one author session. The build, every repair and every fix resume it. Reviewers start fresh; a verify after a small fix resumes the reviewer whose findings it checks (section 4, "Reviewers").
5. A passed check leaves a receipt keyed by the tree and the command, and a failed check goes back to the session that wrote the code.

## 1. The pipeline is a graph in config

### Nodes

A pipeline is a set of named nodes. Each node has a type. The type fixes what the engine does there and which outcomes the node can have. A node's config says only which node each outcome leads to, and the type's own settings.

| Type | What the engine does | Outcomes |
|---|---|---|
| `job` | Starts a model job on the author side, in the lane's worktree, with a brief. Section 4 says which session it runs in | `done`, `question`, `blocked` |
| `review` | Starts a reviewer job: fresh, on a family other than the author's (a preference under `review_family = "prefer_different"`, models.md section 1), with no write to the worktree. Its findings are recorded as today. After a fix or a changed check repair it runs the scoped verify of that diff, retaining prior readings (below) | `approved`, `findings` |
| `check` | Runs the repo's `check` on the worktree's head, with the receipt of section 5 | `pass`, `fail` |
| `command` | Runs one configured command in the worktree, through the build slot, with the check's environment and timeout. It must leave the worktree as it found it: a run that changes or adds a file is `fail`, naming the files. A file means what `git status` reports: a changed tracked file or an untracked file that is not ignored. Ignored files, where build outputs live, do not count, and a receipt's clean tree means the same | `pass`, `fail` |
| `group` | Runs its members, the check and reviews it lists, on one head, and ends once, when all have ended ("Groups" below) | `pass`, `fail` |
| `publish` | Pushes the head and opens the PR if there is none | `done` |
| `wait_ci` | Waits for the required checks on the pushed head | `pass`, `fail` |
| `park` | Parks the ticket with a configured reason. An unpark goes along the node's `released` edge | `released` |
| `merge` | Merges the PR | `merged` |

The claim before the first node and the after-merge work after a `merge` node are not nodes. Every pipeline has them, and they are not configured.

A node of type `job` names its `brief`, its `models` list (models.md), its `form` (section 3) and its `session` (section 4). A `review` node names its brief and its kind (`code`, `behaviour`); verification uses the shipped `verify` brief. A `command` node names its `run`, an optional `timeout_secs` and an optional `receipt`; one without `receipt = true` runs each time the walk reaches it, on a head it has passed too. A `park` node names its `reason` (one of the park reasons) and its `released` edge. A `group` node names its `members`. A job's `models` names the `[models]` step whose list the job walks (`diagnose`, `build`, `review`, `behaviour`, `questions`, `fix`, `verify`); load refuses any other name. A command that must change files, a formatter that writes, is an author job's work and not a `command` node: a build or fix job runs the repo's `format` command as it ends, before its change is committed (contracts.md, Adapters), and the node runs the formatter's check mode.

### What stays the engine's

Everything the conductor does today inside a step stays in the type, and is not expressed as nodes or edges. A pipeline's author cannot leave it out or get it wrong.

- `wait_ci`: the rerun of failed jobs once per commit, flake and host tickets, the merge of main into a conflicting branch and its repair, `ci_missing`, `head_moved`. If the no-check window expires with GitHub's mergeable state still unknown, yard fetches main and tests the pushed head against it without changing the worktree: a conflict wins over `ci_missing` and goes to the merge of main; a clean result still parks `ci_missing`. A failed read is not a clean result. Where the repo sets `fix_first_pattern` (repos.md section 2), no merge of main or rerun is made for a failed job before its log is read, and a match, or a log not yet readable (the job may not be listed or finished), in a run still going waits for the run to end (t-2105).
- `check`: `check.lost`, a moved worktree, the comparison with the base that tells a repairable failure from a red main.
- `publish`: `push.held` for a workflow path, and the token it pushes with. A head that does not descend from the remote tip but has its first parent (a job amended a pushed commit) is pushed as a commit with the head's tree and the tip and the head as parents, recorded as the head; it is never force-pushed, and any other non-fast-forward parks (parks.md, "A rewritten pushed head", D-894-1). A branch behind main on a workflow: before a first push (no remote branch), when a workflow file's blob at the head equals the merge-base's but not main's tip's, the branch never touched a file main changed after it forked, and GitHub refuses to create the branch without `workflows` all the same. The push step merges main into the branch first, as the CI wait does, and the next pass pushes the merge; a clean merge keeps its reviews (conductor-holes.md section 1). When git's own merge is clean and no migration is renumbered, `workflow_merge.check_carried` carries a passed check of the pre-merge head to the merge; the PR's CI checks that head. A conflicting or repaired merge, or one with migration renumbering, still runs the local check. A merge that conflicts starts the merge repair that any conflict with main gets, and no push is held (DECISION-t-1456-1, t-1456). A push GitHub refuses for want of `workflows` on a branch that edits no workflow merges main the same way, even when the read before the push saw nothing behind. Only a push still refused once main is in the branch parks `workflow_edit` as a held push, worded "GitHub refuses a new branch that is behind main on <path>; the branch does not edit it" (parks.md section 3b; t-1170). No permission widens, and the branch still never pushes a workflow edit of its own.
- `review`: which job it runs. With no review of this node on the ticket, the full review. With findings of its own open and a fix not yet verified, the scoped verify of that fix (review-rounds.md), from the fix's base to the head. Its outcome is `approved` when no finding of the node is open and `findings` when one is. A changed check repair after any review keeps those readings and gets one scoped verify, even after a merge of main before a rerun. Consecutive repairs share the base before the first; a pending fix verify keeps its base and covers the repair too. Unread review nodes still run in full; an unchanged repair owes no verify. A full review runs again only where today's rules say so: a repaired merge past the limits of conductor-holes.md section 4, or a commit no job made. `finding_stuck` and the `spec_gap` and `environment` parks are raised here. After every review, behaviour review or verify job, whatever its end (failed and stopped included), a worktree `git status --porcelain` finds dirty is put back at the head the job judged: `git reset --hard <head>` drops a changed tracked file and `git clean -fd` deletes untracked files that are not ignored; ignored files (build output, caches) stay. A reviewer produces findings, not work, so its edits are discarded and the next step finds the tree clean. When there was anything, `worktree.reset` names the stray paths. In a `group` the last review running does this for all of them. Unlike every other job's, a reviewer's dirty files are not saved to `refs/yard/wip/<branch>`, and no save follows it: a later build resumes from that ref and would carry the strays into its work; the event's path list is the record (D-640-1).
- `fix`: a fix job answers open findings or a failing check (D-803-1). A fix node reached, by a placement or an unpark, with no open finding, no fix owed by a ruling and CI passed on the head starts no job: it is done, and the walk goes on to the next node (the merge, or the next review).
- `merge`: the trusted read, `merge.refused`, the hold on a red main, and the merge guard: the node merges only a head on which every required check passed, on a ticket with no open finding, where every `review` node of the pipeline is `approved` for that head. Otherwise it waits or sends the ticket back to the node that is not done. After a merge call that got no answer, no node or repair that can add commits runs until the PR's head has moved (code-hosts.md section 1, "An answer that never comes"). The graph cannot route around it.
  With the per-repo rules of repo-policy.md (**not built**) the guard reads them from the config at the merge, not from the graph: `review = "off"` counts every reviewer node as passed, and `merge_approval = "owner"` asks for the owner's yes to the head, or to one it carries over from. Neither adds or removes a node.
- Every node: the claim and its lease, the wip save after each job but a review's or verify's (above), the spend brake, the stop fence, `no_progress`, and every park a failure inside a node raises (`job_failed`, `environment`, `ci_failed`).

A park raised inside a node is not an outcome. It stops the ticket where it is, as today, and an unpark tries the node again.

Rejected: nodes small enough that the merge of main or the CI rerun are edges in the graph. It moves the 30 rules of contracts.md into every pipeline file, where each repo can break them.

### Edges and loops

Each outcome of a node names the next node. The graph may have cycles: a review with findings leads to a fix, and a fix leads back to the check. Every cycle must pass through a node that carries a `limit`:

```toml
[pipeline.default.fix]
type = "job"
brief = "fix"
models = "fix"
form = "fix"
session = "continue"
limit = { alert = 4, park = 6, reason = "round_limit" }
done = "check"
```

`limit` counts rounds: the node's jobs that ended `done`, plus one for the run about to start. A run that ended `question` or `blocked`, was retried, or was refused before a model ran is not a round, and neither is a verify. The run that follows an answered question is the same round as the run that asked: a round is one fix and its verify (contracts.md), counted by fixes that finished, and the alert is set again at that run's start when the round is `alert` or later. Load refuses a `limit` whose `park` is not above its `alert`. Starting round `alert` or any later one sets the ticket's alert. Starting round `park` or later parks with `reason` before the node runs, unless acknowledged (`yard ack`, as today). The values above are today's round rule (contracts.md). A ticket's `rounds_before` counts toward the limit of the node named in `[pipeline.<name>] rounds_node`. Load takes a `limit` only where it is enforced: on a `job` or `command` node (an `alert` only on the `fix` and `fix-ci` jobs, whose rounds raise it), with a `repair`'s fixed at `{ park = 2, reason = "job_failed" }`, and `rounds_node` must name the `fix` job; a `limit` on any other node type is refused.

The `fix` job's `limit` takes two more keys, which govern only what an acknowledgement admits and the last round (t-1199, D-1199-1). `per_unpark` is how many rounds one acknowledgement admits, counted from the round that was next to start when it was given: an unpark of a `round_limit` park and a `yard ack` admit the same. Unset, an acknowledgement admits every later round, today's rule. `max_round` is the last round a ticket may start. Starting a round past it parks with `reason` whatever was acknowledged or ruled: a ruling's owed fix round does not start past it either, and an unpark or `yard ack` of that park is refused, naming close, split or raise `max_round` (parks.md, "Lift a brake"). The park's `seen` reads `round <n> is past max_round <max>`, the words the refusal looks for. Load refuses a `per_unpark` of 0, a `max_round` below `park`, and either key on any node but the `fix` job. Fiber's live rule, a park before round 5, sets neither key, so one unpark or `yard ack` admits every later round:

```toml
limit = { park = 5, reason = "round_limit" }
```

yard's own pipeline sets neither, so its rule is as above.

There are no expressions and no variables. An edge depends on one thing, the outcome.

The walk. The position is found by walking from the start. A node that is done is passed through along the edge of its recorded outcome, and the first node that is not done is the position. Whether a node is done is its type's rule, and this is where the state of the ticket enters, not the edges: `check`, `command`, `publish` and `wait_ci` are done only for the branch's newest commit, and a `review` node is done by the rule above. So after a fix the walk passes `build`, finds `check` not done on the new head, and later reaches the `review` node again, which runs its verify. One set of edges gives both the first pass and every fix round. In a cycle, a node's k-th visit is done only by its k-th record; a visit with no record left is the position.

One setting covers the one case of a node that some tickets skip: `when` on a `job` node makes it run only for some tickets. Any other ticket passes through it along its `done` edge. It takes `"bug"` (a bug), `"diagnose_first"` (a bug or a ticket marked `diagnose_first`) or `{ label = "<label>" }` (a ticket carrying that label, whatever its kind; t-1150). Load refuses an empty label, any other word and any other key. `"diagnose_first"` is how the diagnose step is in the default pipeline for every kind. `when` on a `park` node takes the same values under the same rules: a ticket it does not match passes through along `released`, with no park (t-1260). A code review node named `second_review` alone may use `when = "second_review"`: it runs under the same path and approval rules as the built-in second review (t-2309). Load refuses that value on every other node and refuses other `when` values on reviews.

A worked example, Fiber's plan step, in Fiber's repo's own pipeline (yard's does not change). A ticket labelled `needs-plan` is planned, its plan checked by another model family, then built; any other ticket goes straight from `questions` to `build`:

```toml
[pipeline.fiber.questions]
type = "job"
brief = "questions"
session = "fresh"
done = "plan"

[pipeline.fiber.plan]
type = "job"
brief = "plan"            # posts the plan on the ticket
when = { label = "needs-plan" }
done = "plan_verify"

[pipeline.fiber.plan_verify]
type = "job"
brief = "plan-verify"     # its handoff form holds its notes; it writes nothing
when = { label = "needs-plan" }
session = "fresh"
models = "verify"         # may share the planner's families: the plan's own family is passed over
limit = { park = 3, reason = "round_limit" }
done = "plan_review"
findings = "plan"         # the planner revises with the findings; verify runs again

[pipeline.fiber.plan_review]
type = "park"
reason = "plan_review"    # the repo's role reviews the plan before any build spend
when = { label = "needs-plan" }
released = "build"

[pipeline.fiber.build]
type = "job"
brief = "build"
session = "fresh"         # plan defaults to continue; without this build would resume the planner's session
done = "check"
```

`plan_verify` sits after `plan`, so an unlabelled ticket passes `plan` along its `done` edge into `plan_verify`, which carries the same `when` so it is skipped too. The `build` node sets `session = "fresh"` and needs nothing else new: a fresh author session already receives the previous handoff (`state`, `traps`; section 3), and the plan, posted on the ticket, reaches it in the ticket's brief. `plan_verify` is an ordinary `job` node: it waits, retries, fails and parks as any job node does (D-1150-1). A repo that wants it to go on when no other family has quota puts a fallback model at the end of its `models` list.

`plan_review` is optional: a `park` node with reason `plan_review` after `plan_verify` stops the ticket for the repo's role once verify passes, with the same `when`, so an unlabelled ticket passes it along `released` (t-1260). Its `seen` holds `plan_verify`'s last result and the plan as posted. Load refuses a `plan_review` park that some path from the start reaches without passing a `plan` node. The role takes one of four actions (parks.md section 2):

- Accept: a plain `yard unpark`; the walk takes `released`, to `build`.
- Rule: `yard unpark --ruling`; the ruling is carried in the `build` brief.
- Split: `yard ticket close <ticket> --split '<json>'`, as at `too_big` (section "Splitting a big ticket").
- Replan: `yard ticket place <ticket> plan --decision <D>`; the planner runs again with the decision in its brief, then `plan_verify`, and the ticket stops at `plan_review` again.

The `plan` brief edits no file: it ends `done` with its plan in the form's `plan` field (event `plan.done`), and yard posts the plan on the ticket as a note and adds it, under `## Plan`, to the briefs of the `plan_verify` and `build` jobs after it. The `plan-verify` brief reads the plan against the ticket and its docs and ends as a verify does: `done` when the plan holds, or `findings` with a list of them (event `plan_verify.done`). Load refuses a `plan_verify` node without a `findings` edge back to a `plan` node (D-1198-1): the planner revises with the findings, listed in its brief under `## Plan verify findings`, and verify runs again. The node's `limit` bounds the loop and parks `round_limit` as any other loop does; load refuses the loop without one, as it refuses any unbounded cycle. Under `review_family = "different"` (models.md section 1), load also refuses a `plan_verify` whose list, at some tier, holds no entry of another family than one the `plan` node's list can pick (D-1431-1); the two lists may otherwise share families. At run time, under `"different"`, the job never runs on a family a `plan` job of the ticket ran on unless it reaches the list's last entry, its fallback; under `"prefer_different"`, it takes an entry of such a family only when no other passes (models.md section 3).

Rejected: conditions written in an expression language on each edge. An expression that reads the event log is a second fold beside the first. Rejected: `verify` as a node of its own. Its place in the order depends on whether a fix is unverified, which an outcome-only edge cannot say.

Rejected for now: a node written as a script (Lua or another embedded language). A `command` node already runs any program a repo wants, with a result of pass or fail, and a script inside `yardd` would need a sandbox and an API of its own. It is taken up when a repo needs a node that a command cannot be.

### The default pipeline

With no `[pipeline]` in config a ticket runs `default`, which is built in. Review runs before the first push (ci-throughput.md section 2):

```
questions → diagnose (bugs) → build → check → review → publish → wait_ci → merge
                                        ↑          │ findings                │ fail
                                        ├── fix ←──┘                       │
                                        └── fix_ci ←───────────────────────┘
```

**A cancelled run** (t-2785). A run that ends `cancelled`, such as a job past its time limit, gives no verdict, and left alone the ticket would wait for ever. While a ticket waits on CI for its pushed head, yard looks at the newest `pull_request` run of each workflow on it. One that ended `cancelled` has its failed and cancelled jobs rerun once, recorded as `ci.cancelled_rerun` before the request. A merge hold does not stop it: the rerun is not the merge. A refused or failed request leaves the run on the recorded attempt and is asked again, and is not the one rerun. If the rerun ends `cancelled` too, the ticket parks `ci_failed`, naming the run and its jobs; an unpark allows one more rerun. A run yard cancelled itself for a red main's fix (ci-throughput.md, section 6), a run on a head that has moved, a stopped or closed ticket, and main's runs are left as they are. The wait shows as any other wait on CI.

A role can wait for CI to end on a ticket's head with `ticket:<id>:ci_ended`: in `wait_ci` it is told yard's verdict, and at other steps GitHub's results (roles.md section 2a, CI ending on a head).

`review` here is two nodes in a row, `code` then `behaviour`, then the `second_review` that runs only on a head touching the repo's `second_review` paths (move.md). A role's approval of a head stands in for that review, and carries over a later merge of main that leaves the PR's diff byte-identical, recorded as `second_review.carried`; any other new commit needs a new approval (move.md, DECISION-1062-1). A fix leads to `check` and then back to `review`, whose verify reads the fix. After the reviews approve, `publish` pushes and opens the PR, and `wait_ci` waits on CI for that reviewed head. `wait_ci` `fail` leads to `fix_ci`, a `job` node with brief `fix-ci` whose `done` leads back to `check` and so to the reviews again, as a `fix`'s does, with `limit = { alert = 3, park = 5, reason = "ci_failed" }`; every round counts, one that ended `blocked` with kind `flake` included (ci-throughput.md, section 3). Inside `wait_ci` the type first reruns the failed jobs once per commit and merges main as before (a clean merge runs no local check where the repo says CI covers it: `ci_covers_check_on` and `skip_check_after_ci_failed`, repos.md section 2; t-2762): only a failure that stands after those, less the failures main's own red run names, is `fail`, recorded as `wait_ci.failed`. A merge of main and rerun is tried at most once per failure, in every repo (t-1104, D-1104-1): wait_ci's merge records what failed on the head it merged onto (`wait_ci.merged_main_before_rerun`'s `failed`, each test a failed check's log names, or `job:<workflow>/<job>` for a check whose job's log names none; a failed log read stops the pass to be read again, and is never taken as naming no test), and a failure on a later head that names one of those again is a repeat. A repeat is `fail` at once, with no second merge of main, and no once-per-commit rerun (failing twice is no flake), and goes to the `fix_ci` round, or to yardd's own CI fix round where the pipeline has none. A fix or a green head between them ends the repeat, and a merge that conflicts carries the failure through its repair (`merge.repair_started`'s `failed`), so the repaired head's repeat is a repeat; a repaired merge that names no failure keeps the earlier record, and a build, a fix or a pass of CI clears it (t-1587). A stale quarantine entry is `fail` at once too, on its first failure: a failed check's log naming `quarantine-skips: error: scripts/quarantine/<ws>/<test> names no test` is the failure `stale quarantine entry scripts/quarantine/<ws>/<test>`, which only the branch renaming or deleting the file fixes, so it gets no merge of main and no rerun (t-1252). So is a failure a repo's `fix_first_pattern` names (repos.md section 2), such as a missed mutant: when any failed check's log has a match it is `fail` at once, on its first failure and whatever other checks failed beside it, with no merge of main and no rerun, since neither can write the test the branch lacks. `seen` names each match, the fix is told it, and it is the failure's name in place of `job:<workflow>/<job>` (t-1770). Any other first failure, or one main's own red covers, is merged and rerun as before. The `fix_ci` job is sent those checks and their full available logs, so each new failing test's panic or assertion remains in the brief even when it is far from the end. This can make the brief large; no log is invented when one is unavailable. From round 2 it is sent the earlier rounds' handoffs, and from round 3 the rule to show the cause before any change. A job that ends `blocked` with kind `flake` has CI's failed jobs rerun once more on the same commit (`fix_ci.flake`): a pass records `flake.seen`, a failure starts the next round, told the rerun failed. A pipeline whose `wait_ci` has no `fail` edge parks `ci_failed`, or owes a fix after a ruling, as before; config load refuses a `fail` edge to anything but a `fix_ci` node, and a `fix-ci` node named other than `fix_ci`.

When a failure verdict is newer than the PR's checks, wait_ci may see only its synthetic, run-less `yard/ci` check. For that check it records the verdict's unforgiven test names and failed jobs in the same identity form as a job log; `job:yard/ci` is the fallback only when the verdict names no test or job (t-1338).

A merge made for a rerun is saved to the WIP ref before its head is recorded, so relocation can restore it before any later check or push (t-1293). If a relocation nevertheless returns to the original failed head, the recorded merge attempt still counts: the same failure goes to the fix, not another merge.

The local check before the push has the same rule (contracts.md has the whole path of a failed check). On a branch that lacks main's head, a failed check merges main once and runs again, and what fails again on that merge goes to the repair with no second merge. This holds when the merge conflicts and needs a repair too: `merge.repair_started` carries the local failures through the repair, including when it starts over in a new worktree. A different failure may still merge main once. A failed scan is named like a test, `scan:<name>`, from the line `<script>: failed: scan:<a> scan:<b>` that `repo-checks.sh` and `console/contract.sh` end with (t-1531, P-11557):

- When a scan and a test fail together, the same-head rerun runs the whole check, not just the named tests: a passing test-only rerun cannot clear the scan.
- One scan of the same name failing again after the merge is a repeat, whatever the other scans do.
- A branch that already holds main's head has nothing to merge: the failure goes straight to the repair.
- A scan main fails too is not the branch's to repair: the scans run on the base, and a failure the base has all of is handled as any failure main has (a host ticket, `check.done`), on a `fixes_main` ticket excepted. A format or lint failure alongside that scan remains the branch's to repair: the shared scan exempts no branch text.
- The repair's brief carries each scan's own output lines, all of them, not only its name.
- The base run has the branch's rerun script but the base's own scan scripts, so the rerun script prints the `failed:` line for each scan itself, from the scan's exit: a base older than that line still names what it fails.
- A failure that names nothing (`check`) goes to the repair, with the end of its log, when it is the third in a row on one ticket. A pass or a named failure starts the count again. `timeout` neither adds to it nor starts it again.

A review's `findings` that leads on to another review is carried to it: a later review that would approve while those findings are open does not send the ticket on to `publish`. The merge guard takes the ticket and sends it to the fix or the verify they are owed. The merge guard's order follows the pipeline: in one that reviews before it publishes, an unreviewed head goes to the review before an unpushed head goes to the push.

The `fail` of a `check` outside a group leads to `repair`, a `job` node on the author's session with `limit = { park = 2, reason = "job_failed" }` per head. Its `done` leads back to `check` in the built-in pipeline. A changed repair of a reviewed head gets one scoped verify, not full reviews; the prior approvals stand for the rest, and verify findings go to `fix`. In a reviews-first pipeline that verify runs before the check of the new head, then `publish`; the built-in keeps its check-first order. The verify may report a P1 on an added, changed or deleted repair line, or a repair that passes by weakening, skipping or deleting a test or check or hiding the failure (review-rounds.md section 1h). The repair limit and a group's `check.fixed` rule do not change.

### Straight to the fix

A repo that sets `fix_before_full_check` (repos.md section 2; t-2768) sends a failed local check that is the change's to mend to the repair, or in a group to its fix, with or without findings, with no second full check first:

- Main is merged in before the job starts, also for a failure no merge mends. A merge with conflicts goes to the merge repair first, and the check runs on what it makes, as without the key. A failure that repeats one a merge was already made for is merged no second time.
- The job first runs again only what failed: the named tests, or the lint, compile or scan step. If that passes it changes nothing.
- A change is checked as any repair or fix is.
- No change by a repair or a check-only fix records `check.rerun_passed` and no full check runs, when the failure was named and `ci_covers_check_on` lists this host, so CI runs the parts the failed check never reached. Otherwise the full check runs once, as after any repair that changed nothing. CI must pass on the pushed head either way; reviews, approvals, the check before a merge and the check after a build are unchanged.
- A failure that is main's, every failed test failing on the base or a base run that hangs, is judged as without the key.
- The key is read when a check starts (`check.direct`), so a check already running finishes under the old rule, and a ticket already sent to its fix (`check.to_fix`) goes on if the key is turned off.

### Groups

A repo can say that its check and its reviews belong together, so that one of them finding something does not send the author back before the others have looked (t-1736):

```toml
[pipeline.fiber.verdicts]
type = "group"
members = ["check", "code_review", "behaviour_review"]
pass = "publish"
fail = "fix"
```

Members are `check` and `review` nodes of the same pipeline, written as their own tables with no edges. Edges lead to the group, never to a member. A path-gated `second_review` cannot be a group member: it uses the separate second-review dispatch. A pipeline without `unreviewed = true` must have a review that always runs; the path-gated second review alone does not meet that requirement. The built-in pipeline has no group.

Yard's own pipeline is `yard/deploy/pipelines/yard.toml` (t-2309, replaced by t-2764 for P-18467's one-week reviews-first trial). It has no group: build, reviews, fix and verify until approved, check, publish. Build, fix, CI fix and repair lead to code review; the path-gated second review's approval leads to check; check passes to publish or fails to repair. Nodes, limits and conditions otherwise match the built-in. Merging the file changes no live setting; yard's role makes the switch after deployment.

At a switch from the built-in, every node name remains, so no open ticket parks because of the switch. With no later result, a build or passed check goes to the first unread review; a failed check goes to repair after any unread reviews; a changed check repair goes to its owed verify after any unread reviews; review findings finish unread reviews then go to fix; a fix or CI fix goes to its verify after any unread reviews; a push goes to the CI wait when its check and reviews stand. Already-passed checks on the same head stand; a new repaired or fixed head gets its own check. These are derived positions, not a migration.

`yard/deploy/pipelines/yard-one-review.toml` is an alternative: the default pipeline without the behaviour review, using the combined review brief. It takes effect only when live settings select it for Yard's repo.

- **The walk.** A group is one place in the walk. Its members run at the same time on the same head (t-1739). The position is the first member not done; with every one done the group ends with one outcome.
- **The outcome.** `pass` when the check passed on the head and every review is `approved`, else `fail`. Neither a failed check nor a review's findings end the group: the other members still run, and one fix job then gets it all.
- **After the fix** the group runs again on the new head, or on the same one when the fix left it as it was: the check in full (a pass from before the fix does not count; receipts answer it as they do any check), and for each review what the `review` type runs today, the scoped verify or nothing when it stays approved.
- **Findings carried into it.** A group is held as a review is: with findings open from a review before it, its `pass` does not send the ticket on. The merge guard takes the ticket.

**Running side by side** (t-1739). One pass, under one claim and one lane, runs every member:

- **Starting.** Each member starts as soon as it has a slot. One that waits (a build or job slot, a host that is down, a rate limit) is tried again while the others run and holds none of them back; the ticket waits only when no member runs. Two review nodes of one kind each have a job of their own. Members that would be one job take turns: two scoped verifies after a fix (one verify judges every open finding), or two reviews of a merge's resolution (one review reads it, so it also waits for a member's first review). A verify runs beside a full review: it is sent the findings open when it starts, and one the review raises beside it stays open, counts no `finding_stuck` round and goes to the next fix. A check whose head is known to meet a red main starts last, once the reviews have ended without a finding.
- **The worktree.** The check runs in its slot's checkout (repos.md section 3); the reviews share the lane's worktree. The reset after a review (D-640-1, the `review` type above) waits for the last review running, so it takes no file from under another: that one's `worktree.reset` names what all of them left.
- **A park** of one member stops no other. It is recorded as `member.parked`, and the ticket parks once all have ended (parks.md section 1b).
- **A stop** stops every running member, and the ticket parks `stopped` once. A lost claim ends the pass and leaves the jobs, as for one job.
- **A restart** takes up each member still running and starts none twice: every job started is an unfinished row in the store, and a member with one goes on from it.
- **What is shown** while they run: console-api.md, "Running members".

**A group's failed check** (t-1738, D-1738-1) has no repair of its own. The failure is recorded (`check.failed`, with `check.compared` for the comparison with main) and the reviews still run. What follows depends on what they left open:

- **With a finding open**, one fix job gets the open findings of every review and the failed check's tests and log. It is one round, for the findings; the check adds nothing. There is no merge of main, no wait for a red main and no park for main's failures first. A failure main has too is named in the brief as main's, not this ticket's to repair; when main has all of them, the fix gets the findings only.
- **With none open**, main is merged in once if it moved, whatever the comparison showed, and the group runs again; a clean merge keeps the reviews. A format or lint failure, a repeat of what failed before that merge, and the third failure in a row that names nothing skip the merge, since none is fixed by it. When main has all the failures they are handled as any failure main has (contracts.md): a wait while main is red, else a host ticket and the check done. Any other failure goes to a **check-only fix**: the fix node's job with the failed check and no finding. It is recorded as `check.fixed`, not `fix.done`, so it is no round: it moves no count, needs no acknowledgement and runs after `max_round` too.
- **The stop.** When the check still fails after two check-only fixes in a row, the ticket parks `job_failed` at the check step, `seen` naming the failed tests. A passed check, a fix that is a round, or an unpark starts that count again; a merge of main does not. This is the only stop for a group's check, so a repaired merge of main and a head no job made (a hand commit, a clean merge of main) get check-only fixes too, and end in `job_failed`, never `merge_conflict`.
- **A fix that changes nothing** after a failed check gets one more check on the same head: a pass goes on, a failure parks `job_failed` at once (parks.md section 3a).

`publish` is reached only with the check passed and every review approved on the head, so the check always runs again after a fix. `check.lost`, a check that did not run and a lost lane token are handled as outside a group. The built-in repair a group's check had before (D-1737-1) starts no more; a `check.repaired` in an older record still reads as the check's. A group's fix is not offered the repair form's `main_red` outcome: the comparison finds main's failures.

A repo picks its pipeline with `[repos.<name>] pipeline = "<name>"`, and a pipeline may be given per ticket kind: `pipeline = { task = "default", bug = "default", sweep = "sweep" }`.

### Splitting a big ticket

PRs of 1,000 lines and more are the pipeline's long tail: on 676 merged tickets they stayed active over a day four times as often, took three or more fix rounds 44% of the time, and needed a merge repair 71% of the time. Every PR also pays a floor of an hour or two and about one finding, so only the tail is split (t-955, DECISION-split-1).

**Size.** A change's size is its added plus deleted lines against the merge base, less the repo's `generated` paths and a fixed list: `Cargo.lock`, `package-lock.json`, `yarn.lock`, `pnpm-lock.yaml` and `*.snap`. Git's rename detection, at its default threshold, finds moves: a renamed file counts only the lines it changed. In other moves and verbatim splits of a file, each moved line counts once ("The backstop at PR open", below); a branch over the backstop for one is its park's taker's to rule whole. One function, `conductor::split::size`, computes it from the git port's `branch_lines` and `moved_lines`.

**Merge holds on slices.** The filing transaction also gives every slice the parent's merge hold, setter and reason, with a `ticket.merge_hold` event. It copies the trigger and its observation window unless the trigger is about the parent, including its jobs or posts; in that case the slice has no trigger and remains held until cleared by hand. A parent with no hold gives its slices none. This applies to both questions and hand splits; the setter clears holds that a slice does not need (move.md, Merge holds).

**The questions step estimates it.** The questions form's `estimate` is the lines the job expects. Above the repo's `split_lines` (repos.md, default 800) the job ends with `split` instead of a build: 2 or 3 slices in order, each a `title`, a `body` and `leaves`, what it leaves working. Each slice stands alone and leaves main green: additive parts first, callers after. `yard job end` refuses a split with an estimate at or under `split_lines`, beside questions, or on a slice. A form with no questions on any other ticket must carry an `estimate`, and over `split_lines` a split. A form that asks questions may carry an estimate over the limit with no split: the questions park first, and `yard answer` on it sends the ticket back to the questions pass (`question.answered` with `then` set to `questions`, not `questions.answered`), so the size check runs again once they are answered. A questions form that asks questions with no `estimate` is sent back the same way. The questions job's docs section states the repo's `split_lines` and `generated` paths. Closing the parent would free the tickets it blocked, so the split moves each of them to wait on the last slice, in the same transaction. yardd files the slices in one transaction with the questions event: each a ticket of the parent's repo, kind and tier, with its priority, milestone, labels, `host:` mark and `not-harness:` marks, filed by its filer and blocked by the slice before it. Each slice's body opens with its own `## Problem` and `## After this` (descriptions.md, sections 2 and 3: `yard job end` refuses a questions job's slice without them; a split by hand is only warned). yardd adds the parent's problem at its end, the parent's `## Problem` section or else its prose before `Done when` (without headings), under `## The problem of the ticket this was split from`, so the slice keeps its evidence (t-1250). It is left out when it is the same text as the slice's own, and a parent that states no problem adds none. `ticket.split` {`parent`, `slices`, `estimate`} goes on each slice and on the parent, and the parent's close is requested with the reason "split into t-a, t-b", so its next step is the close. A slice is never split again: its questions step skips the size check, with no depth to count. The questions check always runs on a ticket no split filed. Every job on a slice, including questions and build, receives the parent's full current body and every parent decision (`D-<parent>-n`) after the slice's own body, labelled as the parent's. Brief construction reads the parent from `ticket.split` afresh, rather than copying this context at split time, so decisions recorded on the parent after the split reach later slice jobs too. Every open slice receives a later parent decision at its next boundary, including live delivery to a running model job, just as it receives its own decisions; the decision keeps the parent's ticket id and its delivery is recorded on the slice.

**The backstop at PR open.** Before `publish` opens the PR, a branch over twice `split_lines` parks `too_big` (parks.md) for its taker, the ticket's repo's role unless a role's `parks` lists `too_big`, its `seen` the size, how many moved lines it counted once, and the biggest paths. A line moved between files counts once, not as a deletion plus an addition: git's move detection (`--color-moved=zebra`) marks the moved lines, and each moved removal in a counted file that matches the text of a moved addition in a counted file (paired after uncounted paths are left out, not by totals) comes off the total, so a branch that moves 1000 lines counts about 1000 (t-1151). A deletion still counts each line, and the paths in `seen` count a move on both sides. Slices are checked too. The role either splits the ticket by hand or rules that it stays whole, with `yard unpark --ruling` and the reason. That ruling records `ticket.whole` {`by`, `ruling`}, and the PR then opens; a ticket ruled whole skips the backstop from then on. Only the park's taker or `admin` rules it, and only at that park: yardd refuses the ruling from anyone else. A split by hand is `yard ticket close <ticket> --split '<json>'`, the JSON the questions form's `split` list (2 or 3 slices, each `title`, `body`, `leaves`). It is one write, as a questions job's split is: the slices are filed in order, each blocked by the one before, with `ticket.split` on each slice and on the parent (`estimate` 0), so a slice is never split again by the questions step; whatever waited on the parent waits on the last slice; and the parent gets `close.requested` "split into t-a, t-b". Only the park's taker or `admin` may, only while the ticket is parked `too_big` or `plan_review`, and `--split` takes no `--into`; a close by hand with no `--split` would release the parent's dependents before the work lands.

### Already on main

Before a build starts, yard fetches the saved-work refs named in the ticket body on the lane host, and tells the job which are gone from the remote; a missing ref does not stop the build (worker.md section 3). Other fetch failures remain errors.

Before a fresh build starts, yard fetches and merges main into its worktree, so a blocker that merged since claim is present. A clean merge is saved and recorded as `build.main_refreshed` with `commit`; a conflict records the starting head there and follows the normal merge repair and overlap-wait path. This record is not a completed build: after a repair the build still runs. The repair's prompt states whether the pre-merge head passed yard's check and whether reviews are recorded since the last review reset, from the ticket's record rather than git history. When a branch has not yet passed its check and a build or fix still owns unfinished work, the repair may commit despite failures established to be only that unfinished work; it records those failures and their evidence for the next author. Failures caused by the resolution remain the repair's responsibility, and a reviewed branch's repair has no such exception. No check, review or test before final merge is skipped. When the confirmed diagnosis wrote a test committed before this refresh, the merge repair's brief names it and says it is expected to fail until the build fixes the bug. The repair may end `done` if that test is its only failure apart from failures in code identical to main's, naming it in `traps`; other failures block unless they meet the unfinished-work exception above. The check after the build runs the diagnosis test normally. After a build, or without a diagnosis-written test, the merge repair brief has no diagnosis-test instruction. When main is already in the branch, no merge or refresh event is made. Yard does not merge into a worktree owned by an unfinished build or between attempts sharing a baseline; it resumes that work instead.

Before a build job starts, yard commits a diagnosis's `test_patch` by itself (review-rounds.md, section 2e), so on a new branch that commit is the first one and `build.baseline` comes after it. Before a questions job starts, yard records its starting head as `questions.start_head`. If its `wip.saved` names a different commit, the first build uses that starting head as its baseline: work the questions job committed, or left for the pre-build refresh to commit, counts as build work. An unchanged questions job does not make a clean refresh count as work. A ticket edit and a `nothing_built` park do not discard the questions starting head before a completed build, so committed questions work still counts after either. Before the first build job of a build step and ticket revision, yard records `build.baseline` with `head`, otherwise the worktree's starting head. Its attempts share that baseline, including after an interrupted pass. When a build ends done, yard commits any files it left changed; if it left none, its head must differ from the baseline. Otherwise it parks `nothing_built` immediately rather than running a check or review on old work. A commit an earlier attempt or the conductor made counts. An older job with no baseline event keeps the former recovery rule: a clean branch ahead of main is taken as its work. A completed build, placement, ticket edit or reopening, or a `nothing_built` park ends the baseline's scope (D-1302-1).

A branch whose diff against main is empty has nothing to merge: main already carries its change, landed by another PR. CI on it can only fail, since a job that scopes itself by changed paths skips, and every rerun fails the same way (t-1125). So yard asks the git port's `already_on_main` before a head is pushed (the first build's and each merge of main's alike), and again at the `wait_ci` and rerun steps, since another PR may land the change after the push. The port first fetches main, so a decision never rests on a stale ref, then merges main into the branch's head in memory (`git merge-tree`): when the result is main's own tree, the diff is empty, whether or not main was merged in already and whatever main did to other files. It does not need a commit exclusive to the branch: a head that main already reaches (landed by a merge or fast-forward, not a squash) is on main. A conflict is not on main. The head is always one a build recorded, so a branch no build committed to is never asked.

When it says so, the ticket's close is requested by yardd with the reason `already_on_main: the branch's diff against main is empty; main carries the change in <commit>`, where `<commit>` is the first main commit since the branch left it that touches a path the branch's own commits touched and holds the branch's version of each of them (a later unrelated edit of the file is not it); with no such commit found the reason stops after "empty". Nothing is pushed, and the close runs as any other: an open PR closes unmerged with the comment `Closed without a merge: <the reason's words after "already_on_main: ">.`, and the issue's resolution note says the same.

A test job whose own scope step skips the suite is not a failure either. It still uploads its artifact, holding an empty report (no test, no binary), so the `yard/ci` verdict (ci-throughput.md, rule 3) reads zero tests where it would read a missing artifact. yard.yml does so for a change to docs only, and app.yml for a change to docs only or to nothing under `app/`, `yard/` or app.yml (ci-throughput.md, section 1, "The split"). The verdict stays fail-closed: a test job that ran and uploaded nothing still fails it.

### How the position is derived

The rule is unchanged: the position is the first node the record does not show as done, walking the graph from its start. Each event a node writes gains two fields, `node` (its name) and `outcome`. Events keep their names by type: a `job` node with brief `build` writes `build.done`, a `review` node writes `review.done`, a `command` node writes `command.done` or `command.failed`. An event written before this design has no `node`; the fold reads it as the default pipeline's node of that type, with the outcome its name implies.

A group writes no event of its own: its members' events place the ticket. A result keeps its node when that node moves into a group, so a check or review done before stays done. A `check.repaired` that reads as one with no `node` is of the group's check in a pipeline that has no node named `repair`.

The fold stays keyed on the branch's newest commit where it is today: `check`, `command`, `publish` and `wait_ci` done on an older commit are not done.

A placement drops a send-back from an earlier answer.

A pending `close.requested` comes before the walk: the position is `after_merge`, so the pass runs the close's steps and starts no job and no merge of main, on any pass, an unpark's included. A close requested by `yardd` follows the same steps after a config reload; `yardd` is the requester, not a configured role. If its worktree save fails, the `job_failed` park goes through normal park routing rather than being addressed to `yardd`. A park after the request ends it only when it is the close's own (at `after_merge`) or the owner's Stop (parks.md, t-895). A reopening ends an earlier run's close request: it cannot stop a worker or close the new run.

A change of a repo's rules (repo-policy.md section 3; **not built**) is not a change of the pipeline and never parks a ticket `pipeline_changed`: each step, and the merge, reads the rules then in force.

A pipeline changed while tickets are open: a ticket's position is derived against the pipeline as it now is. A ticket whose last done node no longer exists parks with `pipeline_changed`, naming the node, for the ticket's repo's role. Exception: a result from a removed review does not park when the new pipeline has an unconditional review. The remaining reviews run if they have not read the head; their approvals still stand, and findings from the removed review go to a fix and verify along with other open findings, including findings recorded by a review that was running during the switch. A hand placement at a removed node still parks, as does a removed non-review node or a pipeline whose only review is path-gated. The node is matched by the name its result carries, not by its type or brief: a `job` node renamed with its brief kept no longer exists for a ticket whose last result is of it. A result records the node the job was sent for, written with the job when it is dispatched (`jobs.producer`), so a job taken after a restart is of that node, not of what the config now names. A result written before results carried a node (before t-530) records every build-brief node as `build`, and reads as the node named `build` (D-530-1): a config that ran a custom-named build node before then keeps that node's name until its open tickets close. `yardd` refuses to start on a config that would park an open ticket this way and names the tickets, unless it is started with `--accept-pipeline-parks`; `yard pipeline check --against-open` gives the same list beforehand.

The remedy for such a park, and for any ticket a role must put somewhere by hand, is `yard ticket place <ticket> <node> --decision <id>`. It is a role's command. It appends `ticket.placed` {`node`, `by`, `decision`, `after_job`: the ticket's newest job then}, and the walk starts from that node. It cannot make an unreviewed head merge: the merge guard reads the head, not the placement. The placement stays the walk's start until the next one, so a placed node must read as done once its work ended after the placement: a `job` node with brief `repair` is done on the walk's first visit once a repair ended since the placement, and the walk goes on to the check's own result (t-723); a `job` node with brief `fix` is likewise done on the walk's first visit once a fix ended since the placement, and the walk goes on to the check (t-898). Until then a placed `job` node with brief `build`, `fix` or `repair` runs its job on the walk's first visit, whatever its own rule says: a pushed head does not make a placed build done, a placed fix runs with no open finding, and a placed repair runs whatever the state of the head's check, with no failed check on a head whose check passed or has no result (t-1534). That job's brief carries the placing decision, and any merge of main owed comes first (t-1037). On a head with no check result the brief also says the head is not checked and carries the ticket's last failed check with the commit it ran on, or, with no failed check on record, the decision alone; a failed `command` node is not a failed check. A placement buys one repair: when that job ends the check runs as after any repair. A repair that dies without finishing keeps the placement, under the usual retry limits, and one blocked on a red main waits until main is not red, merges it in if it moved, and then runs. A job from before the placement (`after_job`) is never taken for that repair, nor for a repair by a build the ticket was placed at, also when the head's check failed; one still running is waited on first, and however it ends it parks nothing and spends no retry, unless `yard job stop` stopped it; for a placement recorded without `after_job`, that is any job started up to the placement's time (P-11601, t-1534). A check is the exception, since the code it tests is about to be replaced: a placement at a step that writes code (`build`, `fix` or `repair`; a group counts as its first member) appends `check.superseded` for each check that has not ended and ends it, waiting for a build slot or running. Its processes are stopped, its slot goes to the next build, and it parks nothing, spends no retry and is not read as a failed check. A check whose stop fails keeps its slot until a retry stops it. A placement at a check or a later step stops nothing (t-1964). A placed `job` node with brief `plan` likewise runs the planner on the walk's first visit until a plan ends since the placement, its brief carrying the decision. A placement releases a `pipeline_changed` or `plan_review` park; it does not count as releasing a `park` node, so a replan from `plan_review` stops there again (t-1260). A plain unpark of a `job_failed` park at the check runs the check again with no repair job, since the repair's park limit is spent. An unpark with a ruling starts the repair with the ruling: a ruling always reaches a model job (parks.md section 3a, t-912).

A placement recorded while a repair is running still buys its own later repair: the earlier completion can record its head but cannot satisfy the placement. The fresh check after the placed repair runs even when that repair leaves an already checked head unchanged. If a later ruled unpark restores a failure dropped by a placement at check, the restored repair carries that later ruling (t-2245).

A placement at `check` after a no-merge-commit park recovers the successful repair's saved head when it is a clean, valid multi-merge repair and no later work replaced it; the recovered head is recorded as moved, checked and fully reviewed (t-2567). A placement at `check` runs the check next, whatever left the earlier failure standing (a repair stopped, failed or ended blocked, or a ruled unpark that owed a repair): the role named the node (t-1463, D-1463-1). Before that check, if the last job before the placement was an unsuccessful author and it left uncommitted edits, yard commits those edits and records `worktree.moved`, so the check and subsequent reviews read that head (t-2207, D-2207-1). This happens at most once per placement, never during a merge or for edits left by a check; an unchanged worktree keeps its head. A commit left unrecorded by a stopped pass is recovered as any other unrecorded head. It drops only what came before it: the failed check, its repair, and the repair an earlier ruling owed. A ruled unpark after the placement starts that repair as above. An earlier ruling stays in the ticket's amendments, so if the new check fails, its repair job's brief carries it. The repair rounds and limits are what they were, so a failure with the round's repair spent parks. Only `yard ticket place` does this, not a host move (`placement.moved`), a plain unpark or a restart, and a placement at another node is as before. The node is matched by the name `check`. A placement at a member of a group starts the walk at its group, at its first member not done; one at the group's `check` after a failure so runs that check next.

A completed build clears the reviews recorded before it: after a placement at build or an answer sent to build, both code and behaviour reviews must read the new head before merge. Open findings remain open. A clean merge of main still carries reviews under conductor-holes.md section 4; it is not a build (t-2919).

A placement at a `review` node runs that review again in full on the current head, and then each code or behaviour review that follows it, whatever they found before (t-1773). A review follows when the edges come to it with no `job` node between. Placed at a group, all its reviews run again and then those after the group; placed at a member review, that one, the group's later reviews and those after the group. The earlier reviews stand. The walk and the merge guard read this alike, so the ticket does not merge until these reviews have ended, and a merge hold does not keep them from running. Each runs once for one placement: a review answers every placement made before its job started, its order carries their decisions, a placement made after the pass read the record and before the job is reserved stops that job so the order is written again, and a review job begun before the placement answers none (`after_job`), so one a dead pass left behind is discarded. Placements add up: a later one, at any node, drops no review an earlier one is still owed. Findings already open stay open (a review run again after a placement supersedes none raised before it), a fix still waiting on its verify still gets it, and a finding of the new review goes to a fix and its verify as any does.

A verify's event carries all findings still open when it is recorded, including findings a later review raised that were not sent to that verify. Its `unsent` field names those findings, which stay open but do not count as left open by the older verify (t-2244). Its verdict closes only findings it was sent; a verify's own new findings count from that verify. Records without `unsent` retain their previous counting rule. A verify whose start is retried retains its first finding list whether or not the failed start wrote its order; settlement still stands, and the form is read against that list.

A placement at a check with no recorded commit captures the claimed worktree's current head as `worktree.moved`, then runs the check and reviews on that head (t-1895). A placement that would start at a commit-dependent node without a recorded commit is refused before `ticket.placed`, naming the build node to use instead. A group starts at its first member for this refusal; a check first can capture the head.

A placement at `second_review` is accepted only where that review runs: the merge step has found this head due one, not for a change to a required check, and the role has not approved the head (move.md, "A second review for named paths"). It then runs again on the head, and an approval recorded after the placement still stands in for it. Anywhere else the placement is refused, writes nothing and gives the reason: no `second_review.due` for this head, the role's approval of it, or a required check's change, which only `yard approve` satisfies. A placement at an earlier review does not run it again (D-1773-1).

A placement and the start of a job are ordered in the store too. A placement after the pass reads the ticket's position but before it records a new job stops that start; the pass reads the position again. A placement after the job was recorded leaves that job to run as before.

A placement and the start of a merge are ordered in the store, as a merge hold and that start are. One made after the merge step read the record and before its merge call stops that merge, and the step reads the record again. One made while the merge call is under way, or after the merge, is refused and writes no `ticket.placed`. The merge record ends only once `merge.done` is written, so none falls between the two.

`--decision` takes a decision's `D-<ticket>-<n>` id, and only that. Unpark rulings, answers and settles mint one, and so does a decision post on the ticket (t-1231, D-1231-1): `yard post --kind decision --ticket t-N` by a role, the owner or admin records `D-<N>-<n>`, numbered with the ticket's other decisions, and prints it beside the post's id: a line `D-<N>-<n>: this decision's id, ...` on stderr, and `decision` in its JSON. The post's own output stays its id alone, which callers pass on as `--reply-to`. Minting records only: no event, no unpark, and the post's kind and delivery stay as they are. The post carries it to briefs and running jobs as `P-<post>`, so the minted row (`decisions.post`) is not carried a second time, `yard read --decisions --by` lists the post, not the row, and the decision guard (roles.md section 5) counts the post, not the row. `yard note` never mints one. A `P-` id given to `place` is refused with a message naming the `D-` form, so a running ticket is sent back to a job node by posting the decision, then placing it under the `D-` id printed.

### What config load refuses

- An outcome with no edge, an edge to a node that does not exist, a node no path reaches.
- A cycle with no node that carries a `limit` with `park`.
- An edge into a `merge` node from anything but the `pass` outcome of a `wait_ci` node or the `approved` outcome of a `review` node, or the `pass` outcome of a `group` node.
- A path into a `merge` node that does not pass, after the last job node, an `approved` outcome of each `review` node the pipeline has and a `pass` outcome of a `wait_ci` node, in either order. A group's `pass` counts as the `approved` of each review in it. In a pipeline that sets `unreviewed = true`, the `wait_ci` `pass` alone.

Together these fix the order and not only the presence: on every path to a merge, passed CI and every review's approval come after the last node a model writes in. `build → wait_ci → review → fix → merge` is refused at its last edge, and so is `build → check → review → merge`, which has no `wait_ci` `pass`. A path is one the walk can take: one through a review's `approved` while an earlier review's `findings` is carried is not (above). `wait_ci` changes the tree only by merging main into the branch, and that keeps conductor-holes.md section 4's rule: a clean merge keeps the reviews, a repaired one gets a `merge` review. So the load rule counts job nodes, not merges of main.

The rules before ci-throughput.md section 2 took a merge edge only from a review's `approved`, and refused a review a path reached before a `wait_ci` `pass`. A pipeline written in that order (`check → publish → wait_ci → review → merge`) still loads under the new rules.

The review worker reads a head not yet pushed to its branch from `refs/yard/wip/<branch>`, which the job that made it saved; the review order names the ref, and a fetched commit that is not the job's recorded head fails the job as a host error (ci-throughput.md section 2).

- `session = "continue"` on anything but a `job` node.
- A group of fewer than two members, or with no `pass` or `fail` edge. `members` on any other type.
- A group member that is no node, is not a `check` or `review` node, has an edge of its own, is listed twice or is in two groups.
- An edge into a group's member, or a pipeline whose first node is one.
- A `command` whose `run` is empty.
- A `park` node with reason `plan_review` that a path from the start reaches without passing a `job` node with brief `plan`.

`yard pipeline show [<name>]` prints a pipeline as a table of node, type and edges, a group with its members and each member with its group. `yard pipeline check <file>` runs the load rules on a file and prints each refusal.

A pipeline is a rule for a whole repo. Adding a `command`, a second review or a reordered diagnose to one a repo already runs is a minor decision unless it would stop or strand running tickets, which makes it major (roles.md (Minor and major decisions)). Setting `unreviewed`, or taking a `review` or `wait_ci` node off a path, widens what may merge. That is not the team's to decide: it stays the owner's, as widening any guard does.

## 2. A job ends through a tool

A job ends its work by running one command, with the lane token it already holds:

```
yard job end done     --form <file>
yard job end question --form <file>
yard job end blocked  --form <file>
```

The form is a JSON file whose fields section 3 gives. `yardd` checks it against the node's form and either stores it and answers `recorded`, or refuses with one line per fault ("`changed`: 7 lines, at most 5"). The job corrects the file and runs the command again. The command is refused for any job but the caller's own. After the first `recorded`, an identical repeat for the same job, outcome and JSON form (after the same leak scan used when storing it) returns the recorded handoff without another write; a different outcome or form is refused.

When the job's turn ends, the supervisor reads the result:

| The turn ended and | The node's outcome |
|---|---|
| `yard job end` was recorded | The outcome it named |
| No form was recorded, and Fiber's reviewer denied the last `yard job end` call | Park `denied` without a retry. `seen` gives the command's first line, not the form, and the reviewer's reason verbatim; another command's refusal does not count |
| It was not, and the harness reports no error | yard retries the job once (`job.retried`, rule `no_result`): the next turn is told that the last one recorded no result and to end with `yard job end`. If that turn also records none, the ticket parks `job_failed` with "no result recorded" |
| The harness failed | As today: `job.retried` by its rule, or `job_failed` |
| Its job dir or `exit` file is missing when `yardd` reads it, and no supervisor runs it | Lost (D-883-1): it counts toward no failure limit, the pass ends, and the node runs again with a new job (worker.md section 5) |

The outcomes of an author-side job:

- `done`: the work is finished. The next node runs.
- `question`: the job cannot go on without an answer that no doc gives. The form holds `question`, with what the job would do under each answer; `kind`, which routes the park: to the role `[questions]` names for it, else to a role whose `parks` lists `question`, else to the ticket's repo's role (`[repos.<name>] role`; amended: owner 2026-12-19, one role per repo). The kinds are `design`, `process` and `tools`; `[questions]` cannot add one, and naming another, or a role that is not configured, fails config load; and `checked`, the docs and lines the job read before asking, which is required. The ticket parks with reason `question`. A role that finds the question is another's, or the owner's, moves it with `yard park move`. The answer is a decision on the ticket. By default the unpark resumes the same session with it (section 4) and the node runs again; `yard answer --then <node>` sends the ticket to an earlier `job` node of its pipeline instead, as when an answer shows the diagnosis was wrong. Today a job in this position either guesses or ends `BLOCKED`, and a fresh job starts over.
- `blocked`: the job cannot go on and no answer would help: a guard refused a command the job needs, the host failed, main is red. A refused command the job does not need (tidying, say) does not end `blocked`: the job carries on without it, names what it left out in `left_out` (build, fix, repair) or `traps` (diagnose, merge), and ends as it otherwise would. A skipped test or check is never "not needed": a job that cannot prove its change ends `denied`. Exception: a build or fix records a refused final format, lint or scan in `left_out` and ends as otherwise; a final lint refused in this job or an earlier one goes in `left_out` and the job ends as `done` even when repairing a lint failure, because the local check runs it on the new head (parks.md, `denied`). The form's `blocked` field holds the kind (`denied`, `environment`, `flake`, `main_red`, `other`) and its details, which today are text after `STATUS: BLOCKED`. A `denied` also gives `command`, `cwd` and `refused`, each required, as today's `STATUS: BLOCKED denied:` line does. The park reasons are today's.
- A merge repair likewise records a refused final format, lint or scan, including one refused in an earlier job of the session, in `traps`, commits the merge and ends as otherwise. A refused test still ends `denied`; the local check runs lint on the merged code before push (t-2954).
- Both `question` and `blocked` also take `summary`, required: one line of at most 80 bytes saying what stopped the job, which leads the stop's notice (console-api.md, "A stop's notice"). A blank one, one over 80 bytes and one holding a newline are refused with the rule.

A review job ends the same way, `yard job end approved` or `findings`, and so does a verify, whose form lists each finding it was sent as closed or open; both carry their findings in the form in place of the `yard-review` and `yard-verify` blocks. It does not hold the review worker's token, which stays with the worker (identities.md). At a reviewer job's launch `yardd` mints a job token, as it mints a lane token: it permits `job end` for that one job and `slot run` for that job on its host (repos.md), and nothing else, and it dies when the job ends. A verify judging a `test_gap` or regression finding runs the test it names through `slot run`, as a lane does; the command copies nothing back, since a reviewer job does not write its worktree.

What is removed, as each brief moves: the `STATUS:` line and its parser, the `CHANGED:` and `CHECK:` blocks, the per-finding lines, the `EVIDENCE` blocks, and the two review blocks. The retry of a job that "ended done" with an unusable result goes with them. So does the harness's `STATUS:` instruction for a job that ends through `yard job end`: its prompt does not ask for the line, and a line it writes anyway is not read. Its harness exit decides only whether it ended clean; a clean end with no form recorded is `no_result` (parks.md), never done (harness.md section 1, D-642-1).

Reason: a refused form is corrected in the same session in seconds, where a mis-formatted last message costs a job. And a third outcome, the question, needs a structured result to carry it.

Rejected: a schema passed to the harness for its final message. Only some harnesses take one, and it cannot refuse and ask again. Rejected: an MCP server in every job for this one call. A command works in every harness that runs a shell, and each job already has the CLI and a token.

### Why a job failed

A ticket job that ends `failed` records a short reason in `jobs.reason`; one that succeeds leaves it NULL (t-1094). `Store::finish_job_using` writes it with the end, taking the first that applies:

- The job ended by form: the outcome it named (`question`, `findings`, ...), or `blocked: <kind>` for a `blocked` form (`blocked: environment`, `blocked: denied`, `blocked: flake`, `blocked: main_red`, `blocked: other`). A `STATUS: BLOCKED` line from a job that has no form gives `blocked: environment` or `blocked: denied`.
- How the harness or command ended, as the job runner reports it in `Usage.failure`: `timeout` (past the job's limit), `exit <n>` (the harness or check command exited with code n), `signal` (it died with no exit code), `cut` (the harness died with no result line: a kill, an out-of-memory stop), `idle` or `tool_idle` (the supervisor stopped a silent session), `limit` (the harness hit a usage limit), `harness error` (it exited clean but reported an error), `lost` (the job dir or `exit` file was gone) or `stopped`.
- What `yardd` wrote when it ended the job itself, by the log's first word: `lost` (a worker or job lost), `stopped` (`yard stop`, a cancel), `discarded`, `not started` (a dispatch that never started).
- Otherwise `no_result`: the job ended with no form and nothing above.

So `yard query "select reason, count(*) from jobs where state='failed' group by reason"` tells a review that found problems (`findings`) from one that crashed. A helper job's reason is the one `yard job` gives it, else this one.

## 3. The handoff form

The form a job submits with `yard job end` is its handoff: what it did, how to check it, and what the next session needs to carry on. It is written at every job end, whatever the outcome, and stored in `handoffs` (`job`, `ticket`, `node`, `outcome`, `form` as JSON, `at`).

Where the form's file may sit is the `job.ended` row of `docs/contracts.md`.

It has three uses, and each field is for one or more of them.

| Field | In the form of | Readers |
|---|---|---|
| `changed`: what the branch changes, as it now stands, at most 5 lines | `build`, `fix`, `repair` | The PR's description (descriptions.md), reviewers, roles, the owner |
| `check`: how to check it, each line a command with its expected result, at most 5 lines | `build`, `fix`, `repair` | The PR's description, reviewers |
| `left_out`: what the ticket asks that the branch does not do, and why; for a refused command the job carried on without, what stays in the branch because of it | `build`, `fix`, `repair` | The PR's description, reviewers |
| `weakened`: every test ignored, skipped or removed and every assertion loosened on the branch, with the reason, or `none` | `build`, `fix`, `repair` | The PR's description, reviewers |
| `symptoms`, `cause`, `verdict`, `reproduce`; with them `file` and `line` for a confirmed cause, `file`, `line`, `explains` and `tried` in place of `reproduce` for one found and not reproduced, and `ruled_out` for one not found, the checks of review-rounds.md section 2a | `diagnose` | The builder, reviewers, roles |
| `failing_test`, `failure_line`: the test seen to fail before the fix and the line it failed with; required when the diagnosis is `unreproduced` (review-rounds.md section 2e) | `build` | The PR's description, reviewers, roles |
| `approach`: how the change works and why this way, at most 20 lines | `build`, `fix` | A fresh author session only |
| `rejected`: what was tried or considered and dropped, with the reason | `build`, `fix`, `diagnose` | A fresh author session only |
| `traps`: what the next session would otherwise find out the hard way | every author form; with `state`, all the `merge` form (a merge repair) has | A fresh author session only |
| `state`: where the work stands, and the next thing to do | every author form | A fresh author session only |
| `claims`: per finding sent, `fixed`, `not_a_defect` or `cannot`, with one line | `fix` | The verifier, as today's finding lines |
| `evidence`: per finding that asks for one, at most 20 lines; one text of at most 20 lines when the fix was sent no finding | `fix` | The verifier and the PR body (review-rounds.md section 3) |
| `not_this_change`: in yardd's own CI fix round, why the failure is not the change's; the ticket parks `ci_failed` with it (repos.md, `rerun_failed_checks`) | `fix` | Reviewers, roles |
| `question`, `kind`, `checked`; `blocked` | every author form, with that outcome | The role the park goes to |
| `questions`, `description`; `estimate`, `split` (section 1, "Splitting a big ticket") | `questions` | As today; a split is filed as tickets |
| `findings` | the review and verify forms | As today's blocks |

A reviewer and a verifier are sent `changed`, `check`, `left_out` and `weakened`, with `failing_test` and `failure_line` where the handoff gives them, and for a bug `symptoms`, `cause` and `verdict`, beside the ticket and every decision on it in full, as today. `changed`, `check`, `left_out` and `weakened` are required of `build`, `fix` and `repair` alike and describe the whole branch, so the newest author handoff always holds all four. The review briefs say what they are: the author's claims, to be run and checked, not facts. A `weakened` that says `none` on a diff that adds an ignore attribute is a finding. They are never sent `approach`, `rejected`, `traps` or `state`. Those are the author's account of its own reasoning, and a reviewer that reads why the author thinks the change is right reviews the argument and not the code. What a PR's description would say is what a reviewer may read.

A fresh author session (section 4) is sent the newest handoff of each earlier author node of the ticket, whole.

`approach`, `rejected`, `traps` and `state` are strings, and a job may give each as a list of strings instead (t-2520): yard joins the items with newlines, checks the joined string against the field's limits and stores that string, so every reader gets a string. An empty list is an empty string. A list holding anything but strings is refused, as is a list in any other text field.

Forms are config beside the pipeline: `[forms.<name>]` lists each field with `required`, `max_lines` or `max_bytes`, and `readers` (`pr`, `reviewer`, `author`, `role`). The shipped forms are the table above. Every text field passes the leak scan before it is stored, and a JSON form over 16,384 bytes is refused. Each job's form brief states that total limit and its applicable field shapes, so jobs can submit a valid handoff without discovering the rules by refusal (t-2738).

Reason for writing it at every job end: the form is the record of the work whether or not a later session reads it, it is the only thing a fresh session has when the old one cannot be resumed, and a job cannot know at its end which of those will happen.

Rejected: asking for the handoff only when a fresh start is known to be coming. The old session must then be resumed just to write it, which pays for the whole context once more, and cannot be done at all when the session's model is out of quota. Rejected: free text. The fields with readers other than the next author cannot be cut out of prose reliably.

## 4. A lane's session continues

### The rule

A lane has one author session per ticket. It starts with the first author node that runs and is resumed by every later author node of the ticket, as the session-age rule below allows. The table `sessions` (roles.md section 10) gains kind `lane` with the ticket as its key and no role.

This is the rule roles.md gives a role's session, applied to a lane, and it replaces spec 4.4's "A fix job gets the findings and the diff, not a resumed builder context."

A node's `session` setting is one of two values:

| `session` | What the node's job runs in |
|---|---|
| `continue` | The lane's author session, resumed. The default for `job` nodes |
| `fresh` | A new session that ends with the job and is never resumed |

`review` nodes take no setting: a review is always fresh, and its verify resumes the reviewer only under the limits of "Reviewers" below. A `plan_verify` node's job is always fresh too, whatever its `session` says or defaults to: it neither resumes the lane's session, which is the planner's, nor prefers that session's model. The shipped pipeline sets `continue` on `questions`, `diagnose`, `build`, `repair` and `fix`: the question pass starts the lane's author session, diagnose or build resumes it, and an answered question resumes it too, each as the session-age rule below allows (t-1083). Rejected: `fresh` on `questions`, the earlier setting, because the work has no shape yet. Diagnose or build then read again the ticket, docs and code the question pass had just read, 20,000 to 60,000 tokens a ticket (DECISION-tokens-1).

A `continue` node starts a new session, which then becomes the lane's author session, only when the old one cannot be resumed:

- The session-age rule (below) says fresh: the model picked for the node is not the session's model, or its harness is not the session's harness (a session is one model's), `why` `model` or `harness`; or the session is past its harness's cache TTL with a transcript over the limit, `why` `size`.
- The lane's host or the worktree's path changed (`worktree.rerooted`). The session's file is on the host that ran it, and a harness finds a session by the directory it ran in.
- The harness refuses the resume.
- A role or the owner ran `yard session reset` on it (roles.md section 10), naming the session `S-<n>` or the ticket `t-<n>`. A ticket with no lane session yet, or a closed one, has none to reset: the command exits non-zero with one line and records nothing (D-703-1).
- The job is the retry of one that was cut short (`job.retried` rule `cut`, parks.md section 1) and the harness cannot resume the cut job's session (a killed process or a lost worker can leave none behind): it starts new with the full brief, `why` `cut`. A cut retry whose session can be resumed resumes it, under the rules above, and is sent what is new, the note about uncommitted work with it, as a no-result retry is (t-1085: a fresh start re-reads 50-150k tokens the session already held).
- The job is the retry of one whose context filled up ("A context that fills up" below): `why` `context`.

The new session's prompt is the node's brief in full, with the newest handoff of each earlier author node. `job.model_picked` gains `session` (`resumed`, `new`, `fresh`) and, when a `continue` node started new, `why`.

Model picking changes in one way. For a `continue` node whose list holds the session's model, that model is picked while it has quota, ahead of the list's order. A session is given up for a better-placed model only when its own cannot run.

Session files. A lane's session file must outlast the waits between its jobs, so the harness layer sets each harness's own retention to no less than `[jobs] session_keep_days` (default 60) where the harness has such a setting; a file gone sooner is the third cause above. Claude Code's setting, `cleanupPeriodDays`, is given to each author job with `--settings`. A harness that refuses a resume only after its job started (the session file is gone) fails that job with its text; yard retries it once as a new session from the handoffs, recorded `job.retried` with rule `session_refused`. After-merge deletes the ticket's session files on its host with the worktree; Fiber keeps its sessions in its hub, so after-merge asks the hub on that host for the exited sessions whose workspace is the worktree, archived ones included, and deletes each through it. A cascade that would reach a session of another workspace deletes nothing for that session, and a stopped hub that still holds sessions for the worktree is an error to retry, not a finished cleanup. The session log (harness.md section 3) is the record that is kept.

### The session-age rule

One function, `session_age::decide` (`src/session_age.rs`), decides resume or fresh for every session yard resumes: a lane's author session here and a role's session (roles.md section 10). It is given the session's last turn (its model, harness, when it ended and its transcript size) and the next turn's model and harness, and checks in this order:

1. A different model or harness from the last turn: fresh. Effort is part of a recorded model, so a role's session with another effort starts fresh, except in a covered owner thread, where the model comparison leaves effort out and a change of effort alone keeps the conversation (roles.md section 10, "The owner's pick"). Lane sessions also compare the model without effort, as before. The harness comparison still applies.
2. Inside the harness's cache TTL, measured from the end of the session's last turn: resume, whatever the size. The TTL is `[harness.<name>] cache_ttl_minutes`; unset, claude is 60; fiber and grok 30; antigravity and any unknown harness 5. For a role's session whose last activation recorded `prompt_cache` `5m` (roles.md section 1) the TTL is 5 minutes, not the harness's, whatever the role sets now; one that recorded `1h`, as every Claude Code activation of a role without the key does, keeps the harness's.
3. Past the TTL: resume when the transcript is under the session's limit: `[jobs] resume_max_tokens` (default 100,000) for a lane's author session, `[jobs] role_resume_max_tokens` (default 40,000) for a role's session (roles.md section 10). A lane between the two limits resumes; a role between them starts fresh.
4. Past the TTL and over the limit: a fresh session sent a handoff, the session's own final text whole and the PR's unsettled findings (the ticket's open findings), in place of the 1,500-byte tail an earlier activation's final text is otherwise cut to. A role's brief leaves that tail out when the handoff carries the same text whole, so it is not sent twice (roles.md section 3, "A returning subject"). A lane's new session already carries the newest form of each earlier author node whole and adds the findings.

A covered owner thread with `owner_threads.prompt_cache` set instead uses the harness's own TTL for step 2 even when the preceding run recorded `5m`; the recorded setting still describes the actual cache. This exception does not apply when that key is absent, or to any other session.

Why: a resume inside the cache's lifetime reads the context at about a tenth of the price of a fresh session re-reading the ticket, docs and code; past it the whole context is written again, which still costs less than a fresh read for a small transcript and more for a large one.

What is recorded per session (`sessions`): `last_ended_at`, when its last turn ended, now kept for lane sessions too; `transcript_tokens`, the context the harness reported for the last turn; and `transcript_estimated`, 1 when the harness reported none and the size is the run log's bytes over 4. A resumed run's estimate is added to the session's earlier one, and a reported context replaces it. A new lane session clears all three.

A last turn of no known time counts as past the TTL. A transcript of no known size (a session from before sizes were kept, or a run whose log could not be read) is resumed: only a size known to be over the limit costs the session its transcript.

### What a resumed node is sent

A resumed session already holds the ticket, the code it read and what it did. Its prompt is short:

1. One line naming the node and what is asked: "Fix the findings below", "The local check failed", "Your question is answered".
2. What is new since the session's last prompt: decisions on the ticket, the ticket's body if it was edited, notes to the lane.
3. The node's own input: the open findings with their causes, or the failed tests and the last 200 lines of the check's log, or the conflicted files.
4. The lines on how to end, with the node's form.

A fix job is not sent the diff. It wrote it.

### Skills

A `job` or `review` node may name skills from the owner's pack with `skills`; which job takes them, the pin and the brief are in skills.md, "Skills of pipeline jobs".

### Compaction

A long ticket fills the session. roles.md section 10 settled the approach for roles, and it holds here: compaction is not the loss; losing what was compacted away without putting the fixed state back is.

- `[pipeline.<name>.<node>] compact_window_tokens` on a job node sets the window the harness compacts at, as roles.md's does for a role. Default 150,000; config load refuses a value below 100,000 or a non-integer, naming the key. A resumed job receives its node's value, subject to the harness limitation below.
- After a compaction the harness layer reports `compacted` (harness.md section 3), and yard puts the brief back into a session that no longer holds it (harness.md section 1): the ticket's id, title, body and done-when list, every decision on the ticket, and the open findings. It does not put a handoff back. The summary the compaction wrote already covers what a handoff would say, and the brief is the part a summary may not paraphrase.

| Harness | Result |
|---|---|
| Claude Code 2.1.337 | Compacts at once. A session of four turns, 269,613 tokens, resumed with `CLAUDE_CODE_AUTO_COMPACT_WINDOW=100000` compacted before its first turn (`compact_boundary`, trigger `auto`, 269,613 to 6,792 tokens), and that turn read 24,320 tokens. A session that is one message of 269,000 tokens tried and failed (`compact_result: failed`) and the turn ran on the whole context: a compaction keeps the newest exchange, and there was nothing older. Claude Code takes no window under 100,000 |
| Fiber 0.0.0 (390de50) | Compacts at once. Fiber's window is `compaction.tokens`, a token count (it also compacts at `compaction.window_fraction`, 0.7 of the model's context by default, whichever comes first; yard leaves the fraction at Fiber's default, so a window over what the model holds compacts at 0.7 of it). A session of four turns, about 150,700 tokens on `opencode-go/muse-spark-1.3-contributor`, resumed with `fiber ask --resume -c compaction.tokens=100000` compacted before its first request (`compaction_started`, trigger `auto`; `compaction_completed`, `tokens_before` 140,383), and the turn's two requests then read 757 and 6,039 tokens. yard's Fiber driver gives a new session the node's `compact_window_tokens` as `compaction.tokens` in the hub's `start` overrides. Fiber's hub resumes a session with no overrides, so a resume uses Fiber's own window until aakshintala/fiber#6379 is on the lane hosts |

Rejected: a fresh session from the handoff at every phase. It is the cheapest prompt and throws away exactly what a fix needs: what the builder tried. Rejected: a fresh session whenever the cache has expired. A small transcript is cheaper written again than read fresh, so the session-age rule (above) goes fresh past the TTL only over the session's limit: `resume_max_tokens` for a lane, `role_resume_max_tokens` for a role. Rejected: no compaction limit short of the model's own. Cost per turn grows with the context, and a fix is many short turns.

### A context that fills up

A job whose reads fill its context faster than compaction can empty it dies with Claude Code's error "Autocompact is thrashing: the context refilled to the limit within 3 turns of the previous compact, 3 times in a row." (t-1430 job 28388, t-1500 job 28880). yard knows it by the words "Autocompact is thrashing" in the job's `stderr`. It does not read the job's text for them: that is a model's words, which may quote the error.

It covers every job that writes code: build, fix and merge repair. Such a job is tried once more, without a role, logged as `job.retried` with rule `context_full`:

- The retry starts a new session (`why` `context`), since the old one is what filled up. On a `fresh` node it is `fresh` with the same `why`, and never becomes the lane's session.
- The worktree stays as the dead job left it; nothing uncommitted is thrown away.
- Its brief ends with fixed reading limits, put back after a compaction too, on a `continue` and a `fresh` node alike: at most 200 lines per call; one file per call, never several large reads at once; at most 6,000 bytes printed by every search, command and test; each part's code and tests written before reading for the next; and `git status` and the diff read first.
- The output is capped by writing it to a file, keeping the command's exit status and printing the file's end. Rejected: a pipe into `head -c 6000`, which reports `head`'s success for a failed test and can stop the command once the cap is reached.

It is one retry per step, not per commit: a job of the kind that does its work, or an unpark, starts the count again. It spends no other automatic retry, and no other retry runs on top of it, whatever way it fails. If it fails, the ticket parks as that job would (`job_failed`, or `merge_conflict` for a merge repair), and `seen` says that the context filled up, whether it filled it again or failed another way.

A failed job's park (`job_failed`, or a merge repair's) names the log that has content: `stderr` in place of an empty text, and both when the context filled up beside some text.

The limits are in the retry's brief only, not in every build brief: every brief would pay for the text (P-11529). If more than three tickets hit this in any 7 days, design looks again at one line in the build brief.

### Reviewers

A reviewer never resumes an author's session and no author resumes a reviewer's. A full review, a re-review and every `second_review` node are new sessions, sent the earlier findings as today. Independence from the author is the point of the step, and a reviewer's context holds only its reading of the diff.

One reviewer session is resumed: the verify after a fix resumes the session of the reviewer that raised the findings (t-1086). That reviewer is the newest review or verify job of the verify's node. The verify resumes it when all of these hold, and otherwise starts fresh with the full verify brief, as before:

- The node is not a `second_review` node. A review by another model family stays fresh.
- The fix's diff since the reviewed head (`Git::lines_between`, the fix's base to the head, as `git diff --numstat -M`) changes no more than 200 lines, added and deleted together.
- Every file the diff touches is named by an open finding of that same reviewer. A finding another reviewer raised does not count: the resumed reviewer knows only what it looked at, so a file new to it goes fresh. A finding that names no file (a missing test, say) counts as naming every file, so while one is open only the 200-line limit applies (D-1086-1). A finding names a file by its path from any root, or by its name.
- The session-age rule allows it: the same model and harness, inside the TTL or under `resume_max_tokens`, with the reviewer job's run log as the transcript size. A session over the limit is not handed off; the verify goes fresh.
- The harness can resume the reviewer's job. A resume the harness refuses retries once as a fresh verify (`session_refused`). Fiber's hub refusing the `model` command a resumed session is sent to set its thinking level (`hub rejected model`) is such a refusal; the retry is the same round, since rounds count fixes (t-1165). A resumed session whose job ran at the same model and effort is sent no `model` command: Fiber refuses one naming the session's reviewer model.

The resumed verify is sent the verify's ask, "check each finding below, and review this diff itself for new problems", then the brief from the author's claims on: the builder's claims per finding, the fix's diff since the reviewed head (the `git diff` of the fix, as a fresh verify gets it), the fix report and the findings. `job.model_picked` records `session` `resumed`, or `fresh` with `why` naming the rule that sent it fresh: `second_review`, `fix_size`, `fix_files`, `refused`, `harness`, `size`, a session-age reason, or `no_reviewer`, `no_fix`, `fix_unread` when there was nothing to resume or measure. A verify is not the lane's author session and changes nothing in `sessions`.

Why: a fresh verify reads the docs, the ticket, the claims and the diff again, two or three fresh sessions per fix round; the reviewer that raised the findings already holds them. The two limits keep the resumed reviewer on what it read: a large fix, or one that reaches a file it never looked at, is a new change and gets a fresh reading.

## 5. The check and its receipt

During a CI wait, queue tracking keeps the pass's first PR read after host checks taking less than ten seconds.
After host checks taking at least ten seconds it refreshes the PR; a failed refresh leaves no snapshot, and an access-only repo reads none (t-3296).

The local check stays a step yard runs, not something a job reports. It runs when an author job ends `done` and the next node is `check`.

Rejected: the job calls a `yard check` command and its turn goes on. The job then holds its turn open through a run that can take half an hour, and the receipt below already gives what the command was for.

### Receipts

A passed `check` node writes a receipt, and so does a passed `command` node that sets `receipt = true` (default false). A receipt says the command's only result is its exit status for this tree. A command that acts outside the worktree, one that uploads or notifies, must run every time and does not set it: `check_receipts` (`repo`, `tree`, `command_hash`, `tools`, `host`, `job`, `at`). `tree` is the git tree of the head commit, `command_hash` is a hash of the command line and the names and values of `check_env`, and for a `check` node also the base the change was diffed against, `Git::merge_base` of the head and `origin/<main>` (ci-throughput.md section 4: the tests a scoped check chooses depend on it), and the head's commit (a check or build script may read it), `tools` is the worker's tools version (worker.md section 9), and `host` is the host that ran it. A receipt is written only when the worktree was clean when the run started and when it ended, so a check that rewrites a lock file leaves none.

Before a `check` node or a `command` node with `receipt = true` runs, yard looks for a receipt with the same five values, written in the last `[repos.<name>] receipt_days` (default 3). A receipt is good only on the host that wrote it: tests differ by operating system, and what a host has installed beyond yard's tools is not pinned and changes under it, which is what the age limit is for. When one exists, the node is done with `pass` and `check.done` records `receipt: <job>` in place of a run. So the same head checked again, on a ticket or another, does not run the check again; a head with the same tree as an earlier one but another commit does, for a `check` node (a `command` node, which diffs nothing, keys on the tree alone, so a fix that changed no file does not run it again).

A receipt is never written for a failure, and never read across repos. `yard check forget <ticket>` deletes a ticket's receipts, for a role that has reason to distrust one.

### A failed check goes back to its author

`check` `fail` leads to a `job` node with `session = "continue"`: the session that wrote the code is resumed with the failed tests and the log. This replaces the fresh check-repair job and `briefs/check-repair.md`, whose rules on what a repair may not do move into the prompt of section 4. The limits on repairs per head are today's.

The full log a repair, or a group's fix, is named is a file the job can read on its own host (t-2292). On `yardd`'s host it is the check's own log. For a job on another host `yardd` sends the whole log in the order, never a part of it, and that host writes it as `check.log` in the job dir and names it in the brief. One log goes per job, the repair's before the group's. Where a log cannot be read or sent (one over 16 MiB is not sent), or the host's worker predates this, the brief says the full log is not available and gives no path.

### File size never gates

File size never gates a ticket (t-1051): yard has no step, event or job of its own for it. It raises no ceiling and clamps nothing after a merge of main; `file-size-raise.sh`, `file-size-clamp.sh`, `Git::clamp_ceilings` and the code that wrote `check.file_size_only` and `check.ceilings_raised` are gone (t-1052). Those two events stay readable in old records and are never written. No check looks at file size either: `file-size.sh`, its ceilings file and its CI step are gone (t-1053), so a branch that grows a file past 800 lines passes every check. A daily report that lists oversized files to split replaces the ratchet (t-1051).

Size is an architecture signal, never a gate (owner ruling 12-19): a daily review reads the largest, busiest files and files a split ticket for each one that carries more than one job. `yard/scripts/file-size-report.sh` gives it its list, and no CI job runs it (t-1054, D-1054-1). The report holds every tracked `.rs`, `.js` and `.md` file under `yard/` and `app/` over 800 lines, except any path with a `fixtures/`, `vendor/` or `node_modules/` component, `*.min.js` and `app/screens/*.txt`. Each is one line, `lines commits path`, where commits are the commits on main (`origin/main` when the clone has it) touching the file in the last 7 days. Lines are ordered by lines times commits, largest first, so a file with no commits in the window follows the busy ones; ties break by lines, then by path. A big quiet file is still a split candidate: churn only orders the list.

### A check that could not run

A `check` or `command` that exits 75 with its own recorded build-slot timeout for a full-slot cause waits on `build_slot`, releases its lane and retries without recording `check.lost` (parks.md section 1). This also applies to merge and host checks. Otherwise, when exit 75 has an output line starting `not started: ` or containing `: not started: `, the last such line is a refusal. A local check or command records `check.lost` once and parks `environment` immediately, quoting up to 500 characters of the line; no repair starts, and unpark retries the step. A merge or host check retains its existing park reason and quotes the line too. An exit 75 without matching slot evidence or a refusal, or a signal other than yard's own timeout, is recorded as `check.lost` for a local check or command: the node runs again and no repair starts. Three such losses in a row on one head park the ticket `environment`; merge and host checks retain their existing treatment for unmatched exits.

### Narrow locally, full in CI

`[repos.<name>] check` should be the tests that catch a broken change quickly: the crates the repo's lanes usually touch, without the slow suites. CI is the full gate, and `wait_ci` is where the ticket waits for it. A local check that repeats CI doubles the time to a PR and proves nothing CI does not. The measures of section 6 say when a repo's local check is too narrow. Yard's tracked replacement, `yard/scripts/lane-check.sh`, runs source scans, fmt and conditional clippy, plus app tests on a Mac when the app changes; it runs no server tests. The chief switches the live configuration after it lands (ci-throughput.md section 4). The proposed crate-based replacement and its separate local-check decision are in crates.md.

A job runs only the tests for the code it changed, through `yard slot run`, except a command that compiles nothing, which runs directly in the worktree; `briefs/host-cpu.md` holds the list of what takes a slot (t-2014). It runs them as evidence it works: a module filter, one test file, one named test, or the one browser test that covers the change in place of all of `console/check.sh`. Those are examples, not the rule. The whole suite runs in CI on the pull request, and a failure there goes to a `fix_ci` job (section 1); the job does not run the whole suite. The build and fix briefs say so, and the job names each test it ran, with its command and result, in its handoff's `check`, which becomes the PR body's How to check. New behaviour gets a new or changed test, named there; a test for the change that also fails on main is named as such and not fixed. The reviewer reads the named tests against the diff, and a claim with no test or a weak one is a finding. Those runs write no receipt: they are the job's own evidence, and the check yard runs is the record.

### A red main files its fix

A macOS-only break is found after merge by the timed `yard-macos` run, every three hours; a failed one starts a session for the repo's role (order.md, A failed listed workflow starts the repo's role), and its check run stays on that commit (t-2337). While that commit is main's head and `check-macos` counts for `main_checks`, main reads red as below; yard's own repo leaves it out of the list. A break main's own run finds after merge is fixed forward through a ticket: no revert, no merge hold beyond order.md section 4's. yardd files that ticket (t-552). It acts when main is red by its `main_checks` on a finished push run, the read of order.md section 4, "Which run decides main"; a run still going files nothing. It reads the head's failed jobs' logs, takes the failing test names with the repo's `failed_test_pattern` (the libtest line when it has none; the counted failed checks' names when the logs name no test), and reads back up to 30 of main's commits for the newest that was green by the same `main_checks` (a failed workflow outside them does not disqualify it, and the workflow's name does not matter). The head, the red read, the failed checks and the head again are read as one snapshot: if main moved between them nothing is filed and the next tick reads again. A run is the head plus the Actions run and attempt of each failed check, so a rerun of one commit is a new run; a run already filed or noted is skipped.

A run is matched against yardd's open fix tickets by those names (D-552-1):

1. Overlap adds. A run that shares at least one failing name with an open `fixes_main` ticket's list adds to that ticket, the oldest when several overlap, and its new names join the list. A run that shares no name with any open one files its own ticket: a second, different break gets its own fix.
2. Only an open ticket is added to. A closed ticket is never reopened. A red run after its fix landed files a new ticket whose body begins "Red again after t-<n>".
3. "Adds to" is a `yard note` from yardd on the ticket: the run and its head commit, the range since the last green run, and the names new to the list. The ticket's body is not rewritten. The list the match reads is kept by yardd beside the ticket, never parsed from the body: `main_fix.filed` {`commit`, `run`, `tests`} and `main_fix.noted` {`commit`, `run`, `tests`, the new names} on the ticket's record, whose union is the list.

A new ticket is a bug filed by yardd, `urgent` and marked `fixes_main` (order.md section 4), in one transaction with its `main_fix.filed`. Its body names the run and its failed checks, the range `<green>..<head>` with the commits in it (or says no green run was found in the 30), the failing tests, and failure contexts from each counted job's log, bounded to 40 lines and 4,000 bytes per log. Each `##[error]` gets preceding context no earlier than its step's `##[group]Run ` line, sharing the budget across failures. With no error annotation, the excerpt is the tail before a `Post job cleanup:` or `Post job cleanup.` line (or the log's end). When an excerpt omits log content, yardd stores the full log as `<job>.log` on a self-addressed evidence post on the new ticket, in the same transaction as filing; this post wakes no role or activation. The body gives `yard file get <id> --out "$TMPDIR/<job>.log"`, which a lane on any host can read with its existing lane token. A log over the configured file limit keeps only its last allowed bytes, cut on a character boundary, and says so; a refused file leaves the ticket's excerpt and a line saying the log was not kept. Jobs have no GitHub sign-in and cannot use `gh` to fetch logs; no GitHub token is passed to them. A green run closes nothing: the ticket closes when its fix merges, like any other.

### One failure on many tickets

When one test fails on two or more tickets of a repo within that repo's `failure_group_hours` (repos.md section 2, default 24), yardd alerts the repo's role once (t-1213, D-1213-1). It lives in `src/store/failure_groups.rs` (`Store::group_failures`), which the dispatcher runs for each repo every tick (`src/dispatcher/upkeep.rs`). It is a query over the store, not over GitHub, and names no CI job. A failure is a test identity: the tests of a `wait_ci.failed` and the `test` of each `flake.seen` (a pass on rerun included). For a repo with `ci_verdict` the tests are the event's `new` list; for one without, `new` stays empty and the tests are in its `tests` list, each test the logs of the failed checks name, or `job:<workflow>/<job>` for a check whose log names none. A failure that names only a job or a whole check is counted on no ticket (t-1720): a `job:` or `check:` name (`conductor::names_no_test`), or a verdict entry for a job with no test (`<workflow>/<job> ended failure`, no report, an unrun binary), which `wait_ci.failed` and `ci.tests_failed` list in `jobs`, as the verdict recorded them apart from its tests; yard does not tell them by their text, which a test's name can match. The name says where something failed, not why, and a job that checks each branch's own diff, such as a mutation test, fails for each branch's own reason. The cost is that a job broken for every ticket with no test named, such as a runner fault, raises no group alert. A stale quarantine entry (`stale quarantine entry <file>`, ci-throughput.md section 1) is the branch's own file, not a test, so it is counted on no ticket (t-1252). A name is cut to the bare test (`conductor::test_identity`) before it is counted: the verdict's full `<workflow>/<job>: <binary> <test>` and its ` (fixes_main target)` mark both go, so one test failing on an ordinary ticket and on its `fixes_main` ticket is one group. A failure forgiven because main was already red on it is in neither list, so it is not counted. A failure recorded before the merge (`merge.done`) of the test's closed flake ticket is not counted either (t-2961): it is the fault that ticket fixed. One whose head already holds the merged commit still counts, whenever it was recorded; yardd asks its own clone of the repo, fetching a commit it lacks, so a removed worktree changes nothing; when git cannot answer (a head that was never pushed from another host, say) the older failure is not counted. An open ticket with the same test beside the closed one does not stop this: it only names what covers the alert. With no closed flake ticket for the test in the repo, or no merge known for it (a quiet close, a host ticket), every failure counts. "Same cause" means the same recorded name. A repo that wants such a job's failures grouped sets `failed_test_pattern` to read the cause from the job's log (repos.md section 2), and two tickets with the same cause then alert as one test does (with `ci_verdict`, `new` comes from the test reports, so the pattern adds no cause to it); yard itself knows no job by name. A pipeline whose `wait_ci` `fail` has no `fix_ci` edge writes no `wait_ci.failed`; `ci_failed` writes `ci.tests_failed` {`commit`, `tests`} on it instead, the same tests by the same rules, and the groups count it as that event. The caller parks or runs yardd's own CI fix round as before.

Tests reaching the threshold on the same set of tickets in one pass share one alert naming every test and its coverage. The alert sweep gives the role every grouped test name even when the board moves long text into the post's detail. The shared post is recorded in a `ci.failure_grouped` event for each test, so the existing per-test window suppression remains in force and one reply answers the shared alert. Tests with different ticket sets remain separate. A JUnit case reporting a failed build remains a failure for repair, but is listed separately as `build_failed` on `wait_ci.failed` and is not a flake sighting or a failure-group member; older events without that field retain their original meaning. Where only job logs are available, an explicit failed-build message applies to the names from that job's log, since the log does not reliably associate output with an individual test. The markers read are `error: could not compile`, `did not build:`, and `build failed` (case-insensitive).

The alert is a `yardd` post of kind `alert` to the repo's role (`[repos.<name>] role`, else its triage role) naming the tests and the tickets, and the open ticket of that repo that covers the test when one does: its open flake ticket; else the ticket main's quarantine lists it under, read from the repo's newest `flake.seen` of the test inside the window: the `flake.sighted` with `quarantine` set that the same sighting wrote on the listed ticket, which names the ticket the test was seen on (a sighting that found the test unlisted writes none, so an entry since removed or moved covers nothing, and a `flake.sighted` that only tracks a test after `--into` or during a close is no quarantine); else the oldest open `fixes_main` ticket whose `main_fix.filed` and `main_fix.noted` lists name the test (`is_target`, so `store::t::slow` matches a fix for `slow`), not any open fix for red main. `ci.failure_grouped` {`test`, `tickets`, `post`, `covered`} on the group's newest ticket records it, and no second alert for that test and repo is posted while one is within the window. Past the window, the test alerts again only once two tickets have failed on it inside the new window.

A failure of a test whose flake ticket (in the same repo) is closed reopens that ticket rather than filing a new one, whatever the close reason, unless the failing head lacks its merged fix commit, and whether the test passed its rerun (`flake.seen`) or failed it too: `ci_failed` reopens the ticket of each failed test, on a pipeline with a `fix_ci` edge as it writes `wait_ci.failed` and on one without as it writes `ci.tests_failed`. A recurrence while the close is still under way is noted on the ticket and reopens it once the close finishes, except when its head lacks the merged fix. Such a sighting is recorded without reopening or filing, and wait_ci merges main and runs CI again rather than starting a fix job for that test. A ticket without a merged fix reopens as before. A branch's own repeated failure is the exception (D-1520-1): a test in the verdict's `new` list that failed twice on a head holding the fix, while main passes it, is only noted on the closed ticket, and a second ticket doing so posts to the repo's role. Contracts.md's flake ticket paragraph and move.md section 4a hold the rule.

## 6. Measures

The trial of this design needs these numbers, each from the store:

- Fix rounds per merged ticket, split by whether its fix jobs resumed the builder's session or started new, and beside both the same repo's tickets of the four weeks before the trial. The split alone misleads: a lane starts a new session when its model or host changed, which is when a ticket is already going badly.
- Tokens per merged ticket, by the same split and baseline. Every sum is of token usage, never of a reported cost (roles.md section 10).
- Repeated findings: findings an author claimed `fixed` that the next verify left open, per ticket, and the uses of `yard session reset`. This is the failure a resumed session adds, one that keeps a wrong idea.
- How jobs end: turns that needed the "End with `yard job end`" line, `no result recorded` parks, and form refusals per job.
- `question` outcomes per ticket, and the time each stayed parked.
- Time from claim to merge.
- CI failures on a head whose local check passed, per repo and week: the price of a narrow check.
- Checks answered by a receipt, and the run time they saved.

`yard stats pipeline [--repo] [--since]` prints them. The design is kept if resumed tickets take no more rounds than the baseline, with no rise in repeated findings, at a token cost within one and a half times the baseline's; the figures are revisited with four weeks of tickets.

Weeks and days here are in the owner's time zone (`[console] time_zone`): a week begins on Monday at 00:00 there, a bare `--since YYYY-MM-DD` is that day's midnight there, and the dates printed are days there. `--since` with a time and `Z` is UTC. From a midnight, the baseline starts at the midnight 28 calendar days before.

## 7. Tick cadence

### Live-size query time

`dispatcher::tests::live_size::live_size_tick_does_not_stall_dispatch` runs in
ordinary CI tests, not as an ignored benchmark (t-3028). It prevents a query
plan that blocks all dispatch from merging. It builds a temporary store from
3,020 generated closed tickets and 228,090 generated events, then runs `ANALYZE`
before opening the measured dispatcher's connection. Histories are spread
across tickets; almost all events are edits, a small minority are flake/host
filings, and two recent sightings of one test on different tickets force the
failure-group lookup. No live store or statistics are copied.

The **whole synchronous tick must finish in less than 5 seconds**, measured
with a real monotonic clock, excluding store creation, seeding, `ANALYZE` and
dispatcher construction. This generous regression budget is not the desired
tick latency. The test asserts that the failure group was actually recorded:
a swallowed query error cannot pass as a fast lookup. In particular it covers
the pre-#4834 `flake_tickets_in` join-plan regression.

Covered queries are the tick's unconditional chores and empty-work reads
(timed commitments, stop/merge-hold settlement, cleanup, host marks, waits,
triage, watch and candidate selection), plus failure grouping's `failed_tests`,
`grouped_tests` and `closed_flake_fix`/`flake_tickets_in` reads. It runs the real
tick rather than a copy of its SQL, so changed and new unconditional reads are
measured automatically. Network work and conductor passes run off the main
loop and are not timed; populated jobs, waits, activations, open-ticket
histories and merged-flake-fix branches are not exercised by this fixture.
When adding or changing a main-loop query, extend this fixture to reach its
branch and assert its visible result; do not claim an empty-work read covers
a populated branch. The existing whole-operation read-work bounds below
remain in force independently. Backup compression is replaced with a no-op
because it runs asynchronously and has separate lifecycle tests.

The test prints tick time and total fixture/check time under `--nocapture`;
report the measured added CI execution time in the PR, apart from compilation.
The initial local measurement added 2.24 seconds of test execution (2.23 seconds
fixture/check, including a 0.18-second tick). Temporarily reverting only the
`flake_tickets_in` CROSS JOIN to the pre-#4834 JOIN made the same test fail at
63.41 seconds for the tick against the 5-second bound. These are local
measurements, not a claim about a particular GitHub runner.

### Whole-operation read work

The cost contract is owned by console-api.md, "A read costs what it returns, not what the store holds" (t-2087, D-2100-1), and applies to a whole dispatcher tick as well as a console request. Hold open/running work and the returned page fixed; grow each history axis alone to 10x: closed tickets, one open ticket's events, one session run's events, ended jobs. The operation adds no prepared SELECTs and at most 20% SQL VM steps. A history-returning route keeps its page size or `after`. Count loaded event content rows too, so Rust filtering cannot conceal a full-history load. A dispatcher pass or console request reads one ticket's history at most once; `from`, `after`, filters and limits apply in SQL or by file position, never after loading (P-13832, ratified in post 13844). Console GETs make no writes except a named lookup record kept on purpose, with its reason. Search keeps D-1324-1 from console-api.md.

`store::testing::count_operation` is test-only: its scope covers every Store connection to that test's database file, on any thread, including a connection opened before measurement. Different files isolate simultaneous operations; read the counter after participating threads end. Statements are each prepared SELECT, subqueries included, as with legacy `count_work`. SQL VM steps are summed across connections exactly, including many statements each below 1,000 steps. Writes are a signal, not an exact statement count (D-2100-3): each authorizer Insert, Update or Delete against the store's own tables adds one, including trigger writes and writes affecting no rows. Each such prepared statement adds at least one; a multi-column UPDATE or an upsert may add more. Zero means no write was prepared. Temporary tables and SQLite's own schema tables (`sqlite_master`, `sqlite_schema` and their temp forms) do not count. Event rows count each result row exposing content (`payload`, or `text` or `meta`) from `events` or `session_events` to Rust through a plain SELECT, before filtering there. A result row counts once for each of those two tables it carries content from; a self-join's row counts once. Read event content with a plain SELECT, never through a UNION: SQLite reports only the first arm's column origins, so UNION content is not counted correctly. Count, EXISTS and a single `json_extract` value are SQL work, not event rows. `yard query` (`store/search.rs::run_query`) keeps its own limiting hooks on a separate connection and is outside the count. Do not combine scoped and legacy counter hooks on one connection during measurement; existing `count_work` units and limits stay unchanged.

Console-api.md names the retained individual-read cost tests, and `store/work/tests.rs` holds the shared instrumentation contract, including other connections and threads and write-table diagnostics. `yard/src/dispatcher/tests/history_cost.rs` holds a whole dispatcher tick to the bound, one history axis at a time. `yard/src/service/console/tests/cost.rs` runs every GET through the real router and owner reader gate on those same four axes, with fixed pages and a fixed session cursor, and additional list/filter/search cases. Its exhaustive match over the GET dispatch enum in `yard/src/service/console/get.rs` prevents a new route from compiling without a measured case. The bound and the one exception list are in `yard/src/testing/history_cost.rs`: each entry names the failing operation, axis, measure and open fix ticket. GET writes are checked even when they do not grow with history; an unintended write is a defect, not a lookup allowance. No exception entry is listed now: one ticket's events have none since its state is kept (t-2973, contracts.md, Migrations). An entry for a write names its table, and a write to any other table still fails. Every entry must still fail and leaves the list when fixed; a newly found failure needs its own ticket. The console matrix measures and reports all routes and axes before failing. Search retains its separate matching-history rule and loaded-page coverage in `console/topics/history_cost_tests.rs`.

### Cadence

The dispatcher ticks, then pauses. A tick runs every chore and starts each pass that is due; the pause sleeps out `[service] tick_secs` (default 30), which stays as the backstop for what nothing signals: CI state, PR changes and anything that fires by time.

A wake signal ends the pause early (t-1101). It is raised by:

- a job ending: a worker's `finished` message (worker.md section 2), the end of a wait on a job inside a pass (in process or on a worker), and a pass releasing its lane;
- a socket command, once it succeeds, that changes what a tick acts on: `claim`, `unpark`, `answer`, `settle`, `approve`, `ticket new`, `ticket close`, `ticket reopen`, `ticket block`, `ticket unblock`, `park move`, `pause` and `resume`;
- `yard config reload`, once the new config is in force.

A woken pause returns once 2 seconds (never above `tick_secs`) has passed since the last tick ended, so a burst of commands cannot spin the dispatcher. The signal is one flag, not a count: any number of wakes during a tick or its pause make one following tick, and the flag is cleared as that tick starts, so a wake raised while it runs makes one more. With no wake, ticks stay `tick_secs` apart.

A tick that has run for 5 minutes, ten times the default `tick_secs`, shows in `yard status` with how long it has run and the step it is in, until it ends (D-1694-1). The figure is a constant, not a key: a wrong one costs one line of output. Nothing alerts. The line and its JSON field: `yard/docs/contracts.md`.

With no tick running, once none has finished for 5 minutes, or twice `tick_secs` when that is longer, `yard status` says the dispatcher has stopped and since when, counting from `yardd`'s start before the first tick (D-2603-2). The console read and the app say the same, and also say a tick past 5 minutes is running and at which step, since Yard cannot tell a slow tick from a hung one. Paused shows as paused instead.

A tick that runs for more than 1 s writes one log line when it ends, also when it ends in an error or a panic. The line gives the tick's wall time and the CPU time of its thread, so a wait on GitHub is not read as work. Then it gives the wall and CPU time of each step that took 50 ms or more, longest first. A step that runs more than once in the tick is one entry, with its count. The steps under 50 ms are one sum. The line ends with three counts for that tick, of the dispatcher's thread only: model picks made, stores opened and merged configs built (settings.md). A tick of 1 s or less writes nothing. The limits are constants, not config keys. Nothing alerts, and `yard status` and D-1694-1 are as above.

### Launch scan work

The slow-pass line measures `fitting tickets to hosts` (placement and the explanation of why no host fits), `checking quota` (`out_of_quota`), `admitting tickets` (`admission`), and `recording why tickets wait` separately. Fitting time is not the cost of a model pick: it includes placement and explanation work. Repeated steps remain one entry with their count.

Picks of a repo share a built runner policy while the config in force is the same `Arc<Config>`; a set, clear or reload is visible to the next pick. Host refusals, connections and lane tokens are still read on each pick, and ticket marks and host marks are read on the next tick. Successful stop targets, including no target, are worked out once per ticket per tick across hosts. Failed reads are not cached: they remain unread fits, and malformed events still fail their own ticket before the shared fit cache is touched. The three log counts keep their existing meanings.

## 8. The watch

### Merge lock turns

Merge-lock order belongs to the ticket's merge visit, not a pass or claim generation (t-2722; contracts.md, the merge step). Pass retries and replacement claims keep the first-wait order. A ticket keeps that place until it merges or really leaves the merge step: a hold, a park, a new push, a merge repair and the other events that end a visit drop it. Taking the turn, yielding it for lack of a build slot, the start of its own merge check and the discard of that check because main moved all keep it. A waiter without a live lane claim is skipped until it reclaims a lane, without losing its original position among eligible waiters, even if its claim had already lapsed when it joined (t-2824). It cannot block healthy lanes while capped or disconnected. A caller that has used neither a claim nor a lane run still takes turns, for yardd-less callers and tests. A merge check, including a host check at merge, asks for a build slot without waiting under the merge turn. A reserved check that has not started yields the turn until it can start; another host's ready ticket can merge meanwhile. Once a ticket merges after that check was reserved, the check is stale and its ticket can act: it is next in its first-wait order, to discard the check and start a new one. A ticket which had the turn, gave it up with no check reserved and has not asked since is skipped until it asks. A ticket which asks while its own lock is live under another holder keeps its place, and is still ahead of later waiters if that holder ends with no merge. Main also moves with no yard merge, by a push or a merge by hand: a merge check's read of main which differs from the last one counts as a merge does, and the pass asks for the turn again, so an earlier ticket takes it. A merge call already under way keeps its lease. An open overlap wait also yields the turn: when the latest `merge.overlap_wait` or `merge.overlap_done` event is `merge.overlap_wait`, the ticket cannot head the queue, recover an expired turn or take a free turn until the overlap wait is done. This lets the ticket whose merge it needs go first. An interrupted pass with a running or finished-unread merge check keeps its current turn while it has a live lane claim; a reserved check with no runner handle is not such a check. Later waiters do not move a recovering check to the back of the queue. A recovering check uses the exact temporary merge commit when its head and base still match, including when the interrupted pass reset the clean worktree to the pushed head before recording the job end. A ticket with no running job waiting on another ticket's `merge_lock` raises no stall alert: the ticket ahead is watched on its own. A self-lock wait, as after lock loss or an interrupted check, is still judged for a stall because no other ticket accounts for its quiet.

Some faults raise no event: a job that died on a host leaves its ticket silent, a loop of parks or main merges goes round without a new kind of event, and a free lane stays free while tickets wait. Each tick, at most once a minute, `yardd` reads these itself, with no model session, and opens a wait condition for each that holds (D-1148-1; `src/dispatcher/watch.rs`; the merge stall, `merge_stall.rs`). Its alert goes to the role `[alerts]` names for its key. Unset, `stall` and `churn` go to the role of the ticket's repo, and `idle` to the chief of staff, or with no chief to the role `[tickets] unknown_filer` names (D-1598-1, D-1708-1; roles.md section 9, "The coordinator's watch duties").

| Condition | Holds while | Key |
|---|---|---|
| `stall:<ticket>` | One liveness rule (t-1167): a ticket is stalled only when it has a running job whose own activity (the job dir's last `events.jsonl` write, or the supervisor heartbeat) is older than the window, or an open PR with no running job and no ticket event inside the window. Ticket events alone never decide that a running job is dead. The window is 45 minutes. `yardd` reads a job's activity as the newest of its job dir's `events.jsonl` write, where the dir is on its own disk, and the last session-log event a worker sent it (harness.md section 3), which stands in for the heartbeat of a job on another machine. A running job is judged by that activity alone: a ticket event, however recent, neither keeps it live nor stalls it. "No activity" means the job is gone or silent: before it counts a running job as live, `yardd` asks the job's host whether the job is alive, and a job whose job dir holds a `lock` naming a supervisor that no longer runs, with no `exit`, is gone, so its session log, however fresh, keeps nothing live (t-1266); a job in a long model turn, its supervisor up and its session log advanced inside the window, is live whatever its ticket events. A job on a worker's machine is judged by its stored session log alone: `yardd` cannot see its supervisor. Only when no activity of the job can be read, or every running job of the ticket is gone, is its last ticket event used. A PR is open from an `open_pr.done` with no `merge.done` or `after_merge.pr_closed` after it, unless GitHub reports it closed. At startup and at most once a minute thereafter yardd reads each such ticket PR, recording only changes between closed and open; the watch and open-PR limit use that observation, including when a PR is reopened. A failed read retains the last observation (or the event-based assumption if none); the next refresh retries. Observation events do not reset the stall clock. Nor is an open PR with no running job stalled while its head's checks were seen running (t-1767): each pass that waits on checks at `wait_ci` keeps when it last read one running (pending and not queued, required or not, excluding yard's own `yard/ci` verdict status), in the store and not as a ticket event. The window then counts from that read where it is later than the last ticket event, so a run that ends has the whole window after it, and a read older than the window holds nothing, as when `yardd` stops reading the head. While a check is still running, this holds only until the wait is `[waits] ci_minutes` old, counted as `ci:<repo>` counts it; past that `ci:<repo>` names the runs, and the rule for a ticket another condition holds applies. A head whose pending checks are all queued or not yet created is judged by its events alone. A running job is judged by its activity, whatever the checks show. A claim row alone is not counted (t-1160, t-1163): a hand-run ticket, a run mark (ticket 189) or a lapsed claim leaves one with no job behind it. Nor is a ticket with a hold. Nor is one with no running job whose open wait is at its merge, caused by a merge hold (ship order), an overlapping ticket ahead or a second review's approval (t-1227; a merge hold set while the ticket still waits at CI or review does not count, that wait is not the hold's): a second review's approval waits on the reviewer: after 12 hours the repo's `second_review.role` gets one reminder card per head, which an approval or a new head resolves, and the lane and the coordinator get none; its stall clock counts from the hold's clear, which is a ticket event, and a stall already open closes when the hold is recorded; the ticket it waits behind is watched on its own. Whatever its stored wait, a ticket with no running job is not stalled while its record holds an open overlap wait (`merge.overlap_wait` with no `merge.overlap_done` after it), or while it has a merge hold or an open blocker and the merge is its next step (t-1383, D-1383-1; t-2432); a hold or blocker with CI, a review or a fix next explains no quiet. The window never starts before the end of the last recorded outage of `yardd` (t-3008; `Store::outage`): nothing ran in an outage, so a ticket silent since before it is not stalled until 45 minutes after `yardd` returns, whether its quiet is judged by its events or its running job's activity. A ticket with no running job whose open wait is `lane_cap` on a connected host with no lane and no job slot free is not stalled either (t-2774): it waits on that host's capacity, not on a job that died. The window then counts from when a lane on that host frees, where that is later than the last ticket event, so a ticket not picked up within the window after it is stalled as before; a disconnected or unconfigured host, or one with a lane and a job slot free, is still judged by the events. A stopped ticket is not stalled: its park is with a role already. Nor is one another wait condition holds while that condition is under 45 minutes old: its alert names what it waits on, and past that the ticket is stalled too | `stall` |
| `churn:<ticket>` | Re-checked before waking: the open ticket is parked and its last two `parked` events have the same `reason` other than `workflow_edit`, and the standing park's taker is not the churn alert's sole role (an `unparked` ends the episode); the park notice names a repeated reason instead when its taker is the alert's sole role. A route naming two or more roles alerts all of them, even when one holds the park. An alert already open when this rule deploys closes on the usual re-check if no cause still holds; or 3 or more of `wait_ci.merged_main`, `wait_ci.merged_main_before_rerun` and `merge.repair_started` came after its last `wait_ci.done`, excluding those made while the repo's main was recorded red, and no job, local check or CI run on its current head is running; or the same named test failed on three successive recorded heads since the last green head, even while work runs. A repo with no main state recorded is green. A recorded decision or a role's `yard note` after the last green head acknowledges the churn through that ruling; only churn after it wakes again. Plain topic posts and activation journal lines do not count | `churn` |
| `idle:<host>` | The host's worker is connected, its lane cap has been above the lanes taken, and its job cap above the jobs in use (a host whose job cap is full can take nothing, t-1251), for 10 minutes by the reading each tick takes after its launch (a lane a merge freed and the next placement refilled raises nothing, even when it frees and refills between two watch passes; a host dropped from `[hosts]` and added back starts its clock again; t-1235), and a ticket the host may take (its marks, its repo served by the host, a host of its kind, not pinned to another host, and a free build slot when its next step runs in one: the check, a command node, or a merge waiting on a host check there; a job node needs only a lane and a job slot) has had an open `lane_cap` or `outranked` wait for 10 minutes. A paused launch writes `paused` rows, so it raises none. Both 10-minute windows remain; the condition must also survive a full dispatch tick after a claim attempt, and is re-checked before waking | `idle` |
| `merge-stall:<repo>` | The repo has a ticket ready to merge and has merged nothing for 30 minutes, counted from when such a ticket first waited or from the repo's last merge, whichever is later (t-2825). Ready means open, not stopped or held, at the merge step, with no merge hold and no open wait on a second review, a blocker, an overlapping ticket ahead, a red main, a release hold, a host check or its own checks; a gate the record still shows shut counts though its wait row has ended (an open blocker or overlap, a held `main:<repo>`, checks or a host check last waited on since CI passed, a second review due on the pushed head with no approval); a repo with an open `release:<repo>` has none. The alert names the merge lock's holder, else the ready ticket that has waited longest, and its wait. It is raised once, and closes when a merge lands or nothing is ready. A paused yard or repo raises none. The 30 minutes start when the watch first sees the repo with a ready ticket, are kept in the store across restarts, and start again after a release hold, a pause or a time with nothing ready | none: the repo's role |

Delivery (t-1281; storage in t-1282, activated in t-1283): every yardd alert to
a role waits for the fixed 10-minute clock sweep
(:00, :10 and so on), or for the shared sweep with `[roles] sweep_minutes` above
0 (roles.md section 3, "The shared sweep"), where a red main's alert is
immediate too. The exception is each alert for a merge waiting on that
role's second review, including its reminder card: it starts its own activation
at once, pulling no pending alerts forward. Owner, role and lane posts remain
immediate. The sweep rechecks pending alerts, resolves cleared causes and alerts
whose tickets closed, and queues one `alerts` activation per role with any left.
Membership is frozen; arrivals while queued or running wait for the next sweep.
At launch recheck only the frozen members, omit cleared or answered ones, and
start nothing if none remain; do not rebuild the batch. Each batch starts a new
`alerts` session, never resumed. Only a role's reply naming an alert post with
`--reply-to` counts as delivery; a general post answers none. A reply does not
resolve a condition alert, whose cause must end. On any batch end, including
failure or yardd restart, listed alerts still holding without a reply return to
the next sweep, with no retry inside the batch. A batch that ends after a
clock boundary waits for the following boundary, not a catch-up sweep for the
boundary that passed while it ran. See roles.md section 3, "Alert
sweeps", for the owning delivery rules and evidence.

One rule applies to every alert kind: an alert wakes a role only while the condition or record it reports still holds. Immediately before starting the activation, yardd re-reads condition alerts (including stall, churn and idle); if the cause cleared it resolves the alert and starts nothing. Event alerts persist the id of the park, job or finding they report: the same park must still be open, the failed job must still be the ticket's latest job with no newer job started, and a finding must still be open. Resolved alerts never start a queued activation.

One alert per condition until it clears. A condition holds no ticket, so a park cannot release it; the watch closes it, with the clearing line on its alert's topic, the first pass it no longer holds: an event on the stalled ticket, a stop or a close, a green head or a different park reason, a lane taken. A watch with nothing holding writes nothing and starts no activation, so it is never an activation that ended badly. Quota pacing is not watched: the spend brake holds a ticket at a cap.

## Cost

- The engine: the fold walks a table where it now matches an enum. The 30 rules of contracts.md keep their code and move under a node type.
- `yard job end`: one route, one table, form validation. Each brief loses its format section and gains four lines.
- Sessions: a resumed fix reads the session's context from cache or pays one cache write. A fresh fix job today reads the brief, the diff and then the files it needs again, at full price each time. Which is cheaper per ticket is the second measure.
- A new failure: a session resumed with a wrong idea keeps it. The reviewer, always fresh, and the verifier, which resumes only a reviewer and only for a small fix, are the guard, and `yard session reset` is the remedy.

## Contract changes

- spec.md 4.4: the step list is the default pipeline; "Each step is a fresh model job" and the fix-job sentence are replaced by section 4.
- `src/conductor/event.rs`: `command.done`, `command.failed`; `job.ended` {`job`, `outcome`, `handoff`}; `check.done` gains `receipt`; `job.model_picked` gains `session` and `why`.
- contracts.md: the rules every event shares say each node event gains `node` and `outcome`; "How the position is derived" opens with the walk of the graph.
- contracts.md, Migrations: `handoffs`, `check_receipts`; `sessions.kind` gains `lane`.
- identities.md section 2: `job end` for a lane on its own job, and a new identity, the reviewer job's token, which permits `job end` on its own job and `slot run` for it, and nothing else (DECISION-797-1); `pipeline show` for every identity; `check forget` and `pipeline check` for a role.
- parks.md: reasons `question` and `pipeline_changed`. identities.md: `ticket place` for a role. contracts.md: `ticket.placed`.
- descriptions.md: the PR's description is built from `changed`, `check`, `left_out` and `weakened` of the newest author handoff.
- review-rounds.md sections 1c and 3: the claim lines and `EVIDENCE` blocks become form fields; the limits are unchanged.
- roles.md section 10: the sessions table gains the `lane` row.
- `yard.example.toml`: `[pipeline]`, `[forms]`; `[service] tick_secs` (section 7).
- Splitting a big ticket (t-955): repos.md `split_lines`; parks.md reason `too_big`; contracts.md `ticket.split`, `ticket.whole` and the git port's `branch_lines`.
- A verify resuming its reviewer (t-1086): the git port's `lines_between`.
- A decision post minting a `D-` id (t-1231): contracts.md, Migrations: `decisions.post` (migration `202612201200_decision_posts`).
- A moved line counted once (t-1151): repos.md `split_lines`; parks.md reason `too_big`; contracts.md `too_big`'s `seen` and the git port's `moved_lines`.
- The watch (t-1148): `[alerts]` gains `stall`, `churn` and `idle`; console-api.md's table of condition routes gains their rows.

## Decided

1. The pipeline is nodes, outcomes and edges in config, with what happens inside a node owned by its type. Rejected: fine-grained nodes; edge expressions; scripted nodes for now.
2. Every cycle is bounded by a `limit`. Load refuses a pipeline whose edges reach a merge without passed CI and an approving review, and the merge node checks both itself.
3. A job ends with `yard job end`, an outcome and a form. Nothing is parsed from its text. An author job has a third outcome, `question`.
4. The handoff form is written at every job end. Reviewers read the fields a PR description would hold and no others.
5. One author session per lane, resumed by every author node. A new one starts only when the old cannot be resumed. Reviewers are always fresh; a verify resumes its reviewer for a fix of no more than 200 lines in the files that reviewer's findings name, never for `second_review`.
6. After a compaction the brief is put back, not a handoff.
7. The local check is yard's step. A pass leaves a receipt keyed by tree, command, tools and host, good for a few days; a failure resumes the author; exit 75 with matching slot evidence waits, a refusal parks, and another unmatched exit 75 is a lost-check rerun.
8. What no event reports, `yardd` watches with no model session (D-1148-1): a stall, churn, idle lanes and a repo that stops merging, each raised as a condition alert only while it holds. No timer wakes a role. Rejected: a coordinator activation every 30 minutes; a watch of quota pacing.
