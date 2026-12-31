## 1. The pipeline is a graph in config

### Nodes

A pipeline is a set of named nodes.
Each node has a type.
The type fixes what the engine does there and which outcomes the node can have.
A node's config says only which node each outcome leads to, and the type's own settings.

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

The claim before the first node and the after-merge work after a `merge` node are not nodes.
Every pipeline has them, and they are not configured.

A node of type `job` names its `brief`, its `models` list (models.md), its `form` (section 3) and its `session` (section 4).
A `review` node names its brief and its kind (`code`, `behaviour`); verification uses the shipped `verify` brief.
A `command` node names its `run`, an optional `timeout_secs` and an optional `receipt`; one without `receipt = true` runs each time the walk reaches it, on a head it has passed too.
A `park` node names its `reason` (one of the park reasons) and its `released` edge.
A `group` node names its `members`.
A job's `models` names the `[models]` step whose list the job walks (`diagnose`, `build`, `review`, `behaviour`, `questions`, `fix`, `verify`); load refuses any other name.
A command that must change files, a formatter that writes, is an author job's work and not a `command` node: a build or fix job runs the repo's `format` command as it ends, before its change is committed (contracts.md, Adapters), and the node runs the formatter's check mode.

### What stays the engine's

Everything the conductor does today inside a step stays in the type, and is not expressed as nodes or edges.
A pipeline's author cannot leave it out or get it wrong.

- `wait_ci`: the rerun of failed jobs once per commit, flake and host tickets, the merge of main into a conflicting branch and its repair, `ci_missing`, `head_moved`.
  If the no-check window expires with GitHub's mergeable state still unknown, yard fetches main and tests the pushed head against it without changing the worktree: a conflict wins over `ci_missing` and goes to the merge of main; a clean result still parks `ci_missing`.
  A failed read is not a clean result.
  Where the repo sets `fix_first_pattern` (repos.md section 2), no merge of main or rerun is made for a failed job before its log is read, and a match, or a log not yet readable (the job may not be listed or finished), in a run still going waits for the run to end (t-2105).
- `check`: `check.lost`, a moved worktree, the comparison with the base that tells a repairable failure from a red main.
- `publish`: `push.held` for a workflow path, and the token it pushes with.
  A head that does not descend from the remote tip but has its first parent (a job amended a pushed commit) is pushed as a commit with the head's tree and the tip and the head as parents, recorded as the head; it is never force-pushed, and any other non-fast-forward parks (parks.md, "A rewritten pushed head", D-894-1).
  A branch behind main on a workflow: before a first push (no remote branch), when a workflow file's blob at the head equals the merge-base's but not main's tip's, the branch never touched a file main changed after it forked, and GitHub refuses to create the branch without `workflows` all the same.
  The push step merges main into the branch first, as the CI wait does, and the next pass pushes the merge; a clean merge keeps its reviews (conductor-holes.md section 1).
  When git's own merge is clean and no migration is renumbered, `workflow_merge.check_carried` carries a passed check of the pre-merge head to the merge; the PR's CI checks that head.
  A conflicting or repaired merge, or one with migration renumbering, still runs the local check.
  A merge that conflicts starts the merge repair that any conflict with main gets, and no push is held (DECISION-t-1456-1, t-1456).
  A push GitHub refuses for want of `workflows` on a branch that edits no workflow merges main the same way, even when the read before the push saw nothing behind.
  Only a push still refused once main is in the branch parks `workflow_edit` as a held push, worded "GitHub refuses a new branch that is behind main on <path>; the branch does not edit it" (parks.md section 3b; t-1170).
  No permission widens, and the branch still never pushes a workflow edit of its own.
- `review`: which job it runs.
  With no review of this node on the ticket, the full review.
  With findings of its own open and a fix not yet verified, the scoped verify of that fix (review-rounds.md), from the fix's base to the head.
  Its outcome is `approved` when no finding of the node is open and `findings` when one is.
  A changed check repair after any review keeps those readings and gets one scoped verify, even after a merge of main before a rerun.
  Consecutive repairs share the base before the first; a pending fix verify keeps its base and covers the repair too.
  Unread review nodes still run in full; an unchanged repair owes no verify.
  A full review runs again only where today's rules say so: a repaired merge past the limits of conductor-holes.md section 4, or a commit no job made.
  `finding_stuck` and the `spec_gap` and `environment` parks are raised here.
  After every review, behaviour review or verify job, whatever its end (failed and stopped included), a worktree `git status --porcelain` finds dirty is put back at the head the job judged: `git reset --hard <head>` drops a changed tracked file and `git clean -fd` deletes untracked files that are not ignored; ignored files (build output, caches) stay.
  A reviewer produces findings, not work, so its edits are discarded and the next step finds the tree clean.
  When there was anything, `worktree.reset` names the stray paths.
  In a `group` the last review running does this for all of them.
  Unlike every other job's, a reviewer's dirty files are not saved to `refs/yard/wip/<branch>`, and no save follows it: a later build resumes from that ref and would carry the strays into its work; the event's path list is the record (D-640-1).
- `fix`: a fix job answers open findings or a failing check (D-803-1).
  A fix node reached, by a placement or an unpark, with no open finding, no fix owed by a ruling and CI passed on the head starts no job: it is done, and the walk goes on to the next node (the merge, or the next review).
- `merge`: the trusted read, `merge.refused`, the hold on a red main, and the merge guard: the node merges only a head on which every required check passed, on a ticket with no open finding, where every `review` node of the pipeline is `approved` for that head.
  Otherwise it waits or sends the ticket back to the node that is not done.
  After a merge call that got no answer, no node or repair that can add commits runs until the PR's head has moved (code-hosts.md section 1, "An answer that never comes").
  The graph cannot route around it.
  With the per-repo rules of repo-policy.md (**not built**) the guard reads them from the config at the merge, not from the graph: `review = "off"` counts every reviewer node as passed, and `merge_approval = "owner"` asks for the owner's yes to the head, or to one it carries over from.
  Neither adds or removes a node.
- Every node: the claim and its lease, the wip save after each job but a review's or verify's (above), the spend brake, the stop fence, `no_progress`, and every park a failure inside a node raises (`job_failed`, `environment`, `ci_failed`).

A park raised inside a node is not an outcome.
It stops the ticket where it is, as today, and an unpark tries the node again.

Rejected: nodes small enough that the merge of main or the CI rerun are edges in the graph.
It moves the 30 rules of contracts.md into every pipeline file, where each repo can break them.

### Edges and loops

Each outcome of a node names the next node.
The graph may have cycles: a review with findings leads to a fix, and a fix leads back to the check.
Every cycle must pass through a node that carries a `limit`:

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

`limit` counts rounds: the node's jobs that ended `done`, plus one for the run about to start.
A run that ended `question` or `blocked`, was retried, or was refused before a model ran is not a round, and neither is a verify.
The run that follows an answered question is the same round as the run that asked: a round is one fix and its verify (contracts.md), counted by fixes that finished, and the alert is set again at that run's start when the round is `alert` or later.
Load refuses a `limit` whose `park` is not above its `alert`.
Starting round `alert` or any later one sets the ticket's alert.
Starting round `park` or later parks with `reason` before the node runs, unless acknowledged (`yard ack`, as today).
The values above are today's round rule (contracts.md).
A ticket's `rounds_before` counts toward the limit of the node named in `[pipeline.<name>] rounds_node`.
Load takes a `limit` only where it is enforced: on a `job` or `command` node (an `alert` only on the `fix` and `fix-ci` jobs, whose rounds raise it), with a `repair`'s fixed at `{ park = 2, reason = "job_failed" }`, and `rounds_node` must name the `fix` job; a `limit` on any other node type is refused.

The `fix` job's `limit` takes two more keys, which govern only what an acknowledgement admits and the last round (t-1199, D-1199-1).
`per_unpark` is how many rounds one acknowledgement admits, counted from the round that was next to start when it was given: an unpark of a `round_limit` park and a `yard ack` admit the same.
Unset, an acknowledgement admits every later round, today's rule.
`max_round` is the last round a ticket may start.
Starting a round past it parks with `reason` whatever was acknowledged or ruled: a ruling's owed fix round does not start past it either, and an unpark or `yard ack` of that park is refused, naming close, split or raise `max_round` (parks.md, "Lift a brake").
The park's `seen` reads `round <n> is past max_round <max>`, the words the refusal looks for.
Load refuses a `per_unpark` of 0, a `max_round` below `park`, and either key on any node but the `fix` job.
Fiber's live rule, a park before round 5, sets neither key, so one unpark or `yard ack` admits every later round:

```toml
limit = { park = 5, reason = "round_limit" }
```

yard's own pipeline sets neither, so its rule is as above.

There are no expressions and no variables.
An edge depends on one thing, the outcome.

The walk.
The position is found by walking from the start.
A node that is done is passed through along the edge of its recorded outcome, and the first node that is not done is the position.
Whether a node is done is its type's rule, and this is where the state of the ticket enters, not the edges: `check`, `command`, `publish` and `wait_ci` are done only for the branch's newest commit, and a `review` node is done by the rule above.
So after a fix the walk passes `build`, finds `check` not done on the new head, and later reaches the `review` node again, which runs its verify.
One set of edges gives both the first pass and every fix round.
In a cycle, a node's k-th visit is done only by its k-th record; a visit with no record left is the position.

One setting covers the one case of a node that some tickets skip: `when` on a `job` node makes it run only for some tickets.
Any other ticket passes through it along its `done` edge.
It takes `"bug"` (a bug), `"diagnose_first"` (a bug or a ticket marked `diagnose_first`) or `{ label = "<label>" }` (a ticket carrying that label, whatever its kind; t-1150).
Load refuses an empty label, any other word and any other key.
`"diagnose_first"` is how the diagnose step is in the default pipeline for every kind.
`when` on a `park` node takes the same values under the same rules: a ticket it does not match passes through along `released`, with no park (t-1260).
A code review node named `second_review` alone may use `when = "second_review"`: it runs under the same path and approval rules as the built-in second review (t-2309).
Load refuses that value on every other node and refuses other `when` values on reviews.

A worked example, Fiber's plan step, in Fiber's repo's own pipeline (yard's does not change).
A ticket labelled `needs-plan` is planned, its plan checked by another model family, then built; any other ticket goes straight from `questions` to `build`:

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

`plan_verify` sits after `plan`, so an unlabelled ticket passes `plan` along its `done` edge into `plan_verify`, which carries the same `when` so it is skipped too.
The `build` node sets `session = "fresh"` and needs nothing else new: a fresh author session already receives the previous handoff (`state`, `traps`; section 3), and the plan, posted on the ticket, reaches it in the ticket's brief.
`plan_verify` is an ordinary `job` node: it waits, retries, fails and parks as any job node does (D-1150-1).
A repo that wants it to go on when no other family has quota puts a fallback model at the end of its `models` list.

`plan_review` is optional: a `park` node with reason `plan_review` after `plan_verify` stops the ticket for the repo's role once verify passes, with the same `when`, so an unlabelled ticket passes it along `released` (t-1260).
Its `seen` holds `plan_verify`'s last result and the plan as posted.
Load refuses a `plan_review` park that some path from the start reaches without passing a `plan` node.
The role takes one of four actions (parks.md section 2):

- Accept: a plain `yard unpark`; the walk takes `released`, to `build`.
- Rule: `yard unpark --ruling`; the ruling is carried in the `build` brief.
- Split: `yard ticket close <ticket> --split '<json>'`, as at `too_big` (section "Splitting a big ticket").
- Replan: `yard ticket place <ticket> plan --decision <D>`; the planner runs again with the decision in its brief, then `plan_verify`, and the ticket stops at `plan_review` again.

The `plan` brief edits no file: it ends `done` with its plan in the form's `plan` field (event `plan.done`), and yard posts the plan on the ticket as a note and adds it, under `## Plan`, to the briefs of the `plan_verify` and `build` jobs after it.
The `plan-verify` brief reads the plan against the ticket and its docs and ends as a verify does: `done` when the plan holds, or `findings` with a list of them (event `plan_verify.done`).
Load refuses a `plan_verify` node without a `findings` edge back to a `plan` node (D-1198-1): the planner revises with the findings, listed in its brief under `## Plan verify findings`, and verify runs again.
The node's `limit` bounds the loop and parks `round_limit` as any other loop does; load refuses the loop without one, as it refuses any unbounded cycle.
Under `review_family = "different"` (models.md section 1), load also refuses a `plan_verify` whose list, at some tier, holds no entry of another family than one the `plan` node's list can pick (D-1431-1); the two lists may otherwise share families.
At run time, under `"different"`, the job never runs on a family a `plan` job of the ticket ran on unless it reaches the list's last entry, its fallback; under `"prefer_different"`, it takes an entry of such a family only when no other passes (models.md section 3).

Rejected: conditions written in an expression language on each edge.
An expression that reads the event log is a second fold beside the first.
Rejected: `verify` as a node of its own.
Its place in the order depends on whether a fix is unverified, which an outcome-only edge cannot say.

Rejected for now: a node written as a script (Lua or another embedded language).
A `command` node already runs any program a repo wants, with a result of pass or fail, and a script inside `yardd` would need a sandbox and an API of its own.
It is taken up when a repo needs a node that a command cannot be.

### The default pipeline

With no `[pipeline]` in config a ticket runs `default`, which is built in.
Review runs before the first push (ci-throughput.md section 2):

```
questions → diagnose (bugs) → build → check → review → publish → wait_ci → merge
                                        ↑          │ findings                │ fail
                                        ├── fix ←──┘                       │
                                        └── fix_ci ←───────────────────────┘
```

**A cancelled run** (t-2785).
A run that ends `cancelled`, such as a job past its time limit, gives no verdict, and left alone the ticket would wait for ever.
While a ticket waits on CI for its pushed head, yard looks at the newest `pull_request` run of each workflow on it.
One that ended `cancelled` has its failed and cancelled jobs rerun once, recorded as `ci.cancelled_rerun` before the request.
A merge hold does not stop it: the rerun is not the merge.
A refused or failed request leaves the run on the recorded attempt and is asked again, and is not the one rerun.
If the rerun ends `cancelled` too, the ticket parks `ci_failed`, naming the run and its jobs; an unpark allows one more rerun.
A run yard cancelled itself for a red main's fix (ci-throughput.md, section 6), a run on a head that has moved, a stopped or closed ticket, and main's runs are left as they are.
The wait shows as any other wait on CI.

A role can wait for CI to end on a ticket's head with `ticket:<id>:ci_ended`: in `wait_ci` it is told yard's verdict, and at other steps GitHub's results (roles.md section 2a, CI ending on a head).

`review` here is two nodes in a row, `code` then `behaviour`, then the `second_review` that runs only on a head touching the repo's `second_review` paths (move.md).
A role's approval of a head stands in for that review, and carries over a later merge of main that leaves the PR's diff byte-identical, recorded as `second_review.carried`; any other new commit needs a new approval (move.md, DECISION-1062-1).
A fix leads to `check` and then back to `review`, whose verify reads the fix.
After the reviews approve, `publish` pushes and opens the PR, and `wait_ci` waits on CI for that reviewed head.
`wait_ci` `fail` leads to `fix_ci`, a `job` node with brief `fix-ci` whose `done` leads back to `check` and so to the reviews again, as a `fix`'s does, with `limit = { alert = 3, park = 5, reason = "ci_failed" }`; every round counts, one that ended `blocked` with kind `flake` included (ci-throughput.md, section 3).
Inside `wait_ci` the type first reruns the failed jobs once per commit and merges main as before (a clean merge runs no local check where the repo says CI covers it: `ci_covers_check_on` and `skip_check_after_ci_failed`, repos.md section 2; t-2762): only a failure that stands after those, less the failures main's own red run names, is `fail`, recorded as `wait_ci.failed`.
A merge of main and rerun is tried at most once per failure, in every repo (t-1104, D-1104-1): wait_ci's merge records what failed on the head it merged onto (`wait_ci.merged_main_before_rerun`'s `failed`, each test a failed check's log names, or `job:<workflow>/<job>` for a check whose job's log names none; a failed log read stops the pass to be read again, and is never taken as naming no test), and a failure on a later head that names one of those again is a repeat.
A repeat is `fail` at once, with no second merge of main, and no once-per-commit rerun (failing twice is no flake), and goes to the `fix_ci` round, or to yardd's own CI fix round where the pipeline has none.
A fix or a green head between them ends the repeat, and a merge that conflicts carries the failure through its repair (`merge.repair_started`'s `failed`), so the repaired head's repeat is a repeat; a repaired merge that names no failure keeps the earlier record, and a build, a fix or a pass of CI clears it (t-1587).
A stale quarantine entry is `fail` at once too, on its first failure: a failed check's log naming `quarantine-skips: error: scripts/quarantine/<ws>/<test> names no test` is the failure `stale quarantine entry scripts/quarantine/<ws>/<test>`, which only the branch renaming or deleting the file fixes, so it gets no merge of main and no rerun (t-1252).
So is a failure a repo's `fix_first_pattern` names (repos.md section 2), such as a missed mutant: when any failed check's log has a match it is `fail` at once, on its first failure and whatever other checks failed beside it, with no merge of main and no rerun, since neither can write the test the branch lacks.
`seen` names each match, the fix is told it, and it is the failure's name in place of `job:<workflow>/<job>` (t-1770).
Any other first failure, or one main's own red covers, is merged and rerun as before.
The `fix_ci` job is sent those checks and their full available logs, so each new failing test's panic or assertion remains in the brief even when it is far from the end.
This can make the brief large; no log is invented when one is unavailable.
From round 2 it is sent the earlier rounds' handoffs, and from round 3 the rule to show the cause before any change.
A job that ends `blocked` with kind `flake` has CI's failed jobs rerun once more on the same commit (`fix_ci.flake`): a pass records `flake.seen`, a failure starts the next round, told the rerun failed.
A pipeline whose `wait_ci` has no `fail` edge parks `ci_failed`, or owes a fix after a ruling, as before; config load refuses a `fail` edge to anything but a `fix_ci` node, and a `fix-ci` node named other than `fix_ci`.

When a failure verdict is newer than the PR's checks, wait_ci may see only its synthetic, run-less `yard/ci` check.
For that check it records the verdict's unforgiven test names and failed jobs in the same identity form as a job log; `job:yard/ci` is the fallback only when the verdict names no test or job (t-1338).

A merge made for a rerun is saved to the WIP ref before its head is recorded, so relocation can restore it before any later check or push (t-1293).
If a relocation nevertheless returns to the original failed head, the recorded merge attempt still counts: the same failure goes to the fix, not another merge.

The local check before the push has the same rule (contracts.md has the whole path of a failed check).
On a branch that lacks main's head, a failed check merges main once and runs again, and what fails again on that merge goes to the repair with no second merge.
This holds when the merge conflicts and needs a repair too: `merge.repair_started` carries the local failures through the repair, including when it starts over in a new worktree.
A different failure may still merge main once.
A failed scan is named like a test, `scan:<name>`, from the line `<script>: failed: scan:<a> scan:<b>` that `repo-checks.sh` and `console/contract.sh` end with (t-1531, P-11557):

- When a scan and a test fail together, the same-head rerun runs the whole check, not just the named tests: a passing test-only rerun cannot clear the scan.
- One scan of the same name failing again after the merge is a repeat, whatever the other scans do.
- A branch that already holds main's head has nothing to merge: the failure goes straight to the repair.
- A scan main fails too is not the branch's to repair: the scans run on the base, and a failure the base has all of is handled as any failure main has (a host ticket, `check.done`), on a `fixes_main` ticket excepted.
  A format or lint failure alongside that scan remains the branch's to repair: the shared scan exempts no branch text.
- The repair's brief carries each scan's own output lines, all of them, not only its name.
- The base run has the branch's rerun script but the base's own scan scripts, so the rerun script prints the `failed:` line for each scan itself, from the scan's exit: a base older than that line still names what it fails.
- A failure that names nothing (`check`) goes to the repair, with the end of its log, when it is the third in a row on one ticket.
  A pass or a named failure starts the count again.
  `timeout` neither adds to it nor starts it again.

A review's `findings` that leads on to another review is carried to it: a later review that would approve while those findings are open does not send the ticket on to `publish`.
The merge guard takes the ticket and sends it to the fix or the verify they are owed.
The merge guard's order follows the pipeline: in one that reviews before it publishes, an unreviewed head goes to the review before an unpushed head goes to the push.

The `fail` of a `check` outside a group leads to `repair`, a `job` node on the author's session with `limit = { park = 2, reason = "job_failed" }` per head.
Its `done` leads back to `check` in the built-in pipeline.
A changed repair of a reviewed head gets one scoped verify, not full reviews; the prior approvals stand for the rest, and verify findings go to `fix`.
In a reviews-first pipeline that verify runs before the check of the new head, then `publish`; the built-in keeps its check-first order.
The verify may report a P1 on an added, changed or deleted repair line, or a repair that passes by weakening, skipping or deleting a test or check or hiding the failure (review-rounds.md section 1h).
The repair limit and a group's `check.fixed` rule do not change.

### Straight to the fix

A repo that sets `fix_before_full_check` (repos.md section 2; t-2768) sends a failed local check that is the change's to mend to the repair, or in a group to its fix, with or without findings, with no second full check first:

- Main is merged in before the job starts, also for a failure no merge mends.
  A merge with conflicts goes to the merge repair first, and the check runs on what it makes, as without the key.
  A failure that repeats one a merge was already made for is merged no second time.
- The job first runs again only what failed: the named tests, or the lint, compile or scan step.
  If that passes it changes nothing.
- A change is checked as any repair or fix is.
- No change by a repair or a check-only fix records `check.rerun_passed` and no full check runs, when the failure was named and `ci_covers_check_on` lists this host, so CI runs the parts the failed check never reached.
  Otherwise the full check runs once, as after any repair that changed nothing.
  CI must pass on the pushed head either way; reviews, approvals, the check before a merge and the check after a build are unchanged.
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

Members are `check` and `review` nodes of the same pipeline, written as their own tables with no edges.
Edges lead to the group, never to a member.
A path-gated `second_review` cannot be a group member: it uses the separate second-review dispatch.
A pipeline without `unreviewed = true` must have a review that always runs; the path-gated second review alone does not meet that requirement.
The built-in pipeline has no group.

Yard's own pipeline is `yard/deploy/pipelines/yard.toml` (t-2309, replaced by t-2764 for P-18467's one-week reviews-first trial).
It has no group: build, reviews, fix and verify until approved, check, publish.
Build, fix, CI fix and repair lead to code review; the path-gated second review's approval leads to check; check passes to publish or fails to repair.
Nodes, limits and conditions otherwise match the built-in.
Merging the file changes no live setting; yard's role makes the switch after deployment.

At a switch from the built-in, every node name remains, so no open ticket parks because of the switch.
With no later result, a build or passed check goes to the first unread review; a failed check goes to repair after any unread reviews; a changed check repair goes to its owed verify after any unread reviews; review findings finish unread reviews then go to fix; a fix or CI fix goes to its verify after any unread reviews; a push goes to the CI wait when its check and reviews stand.
Already-passed checks on the same head stand; a new repaired or fixed head gets its own check.
These are derived positions, not a migration.

`yard/deploy/pipelines/yard-one-review.toml` is an alternative: the default pipeline without the behaviour review, using the combined review brief.
It takes effect only when live settings select it for Yard's repo.

- **The walk.**
  A group is one place in the walk.
  Its members run at the same time on the same head (t-1739).
  The position is the first member not done; with every one done the group ends with one outcome.
- **The outcome.**
  `pass` when the check passed on the head and every review is `approved`, else `fail`.
  Neither a failed check nor a review's findings end the group: the other members still run, and one fix job then gets it all.
- **After the fix** the group runs again on the new head, or on the same one when the fix left it as it was: the check in full (a pass from before the fix does not count; receipts answer it as they do any check), and for each review what the `review` type runs today, the scoped verify or nothing when it stays approved.
- **Findings carried into it.**
  A group is held as a review is: with findings open from a review before it, its `pass` does not send the ticket on.
  The merge guard takes the ticket.

**Running side by side** (t-1739).
One pass, under one claim and one lane, runs every member:

- **Starting.**
  Each member starts as soon as it has a slot.
  One that waits (a build or job slot, a host that is down, a rate limit) is tried again while the others run and holds none of them back; the ticket waits only when no member runs.
  Two review nodes of one kind each have a job of their own.
  Members that would be one job take turns: two scoped verifies after a fix (one verify judges every open finding), or two reviews of a merge's resolution (one review reads it, so it also waits for a member's first review).
  A verify runs beside a full review: it is sent the findings open when it starts, and one the review raises beside it stays open, counts no `finding_stuck` round and goes to the next fix.
  A check whose head is known to meet a red main starts last, once the reviews have ended without a finding.
- **The worktree.**
  The check runs in its slot's checkout (repos.md section 3); the reviews share the lane's worktree.
  The reset after a review (D-640-1, the `review` type above) waits for the last review running, so it takes no file from under another: that one's `worktree.reset` names what all of them left.
- **A park** of one member stops no other.
  It is recorded as `member.parked`, and the ticket parks once all have ended (parks.md section 1b).
- **A stop** stops every running member, and the ticket parks `stopped` once.
  A lost claim ends the pass and leaves the jobs, as for one job.
- **A restart** takes up each member still running and starts none twice: every job started is an unfinished row in the store, and a member with one goes on from it.
- **What is shown** while they run: console-api.md, "Running members".

**A group's failed check** (t-1738, D-1738-1) has no repair of its own.
The failure is recorded (`check.failed`, with `check.compared` for the comparison with main) and the reviews still run.
What follows depends on what they left open:

- **With a finding open**, one fix job gets the open findings of every review and the failed check's tests and log.
  It is one round, for the findings; the check adds nothing.
  There is no merge of main, no wait for a red main and no park for main's failures first.
  A failure main has too is named in the brief as main's, not this ticket's to repair; when main has all of them, the fix gets the findings only.
- **With none open**, main is merged in once if it moved, whatever the comparison showed, and the group runs again; a clean merge keeps the reviews.
  A format or lint failure, a repeat of what failed before that merge, and the third failure in a row that names nothing skip the merge, since none is fixed by it.
  When main has all the failures they are handled as any failure main has (contracts.md): a wait while main is red, else a host ticket and the check done.
  Any other failure goes to a **check-only fix**: the fix node's job with the failed check and no finding.
  It is recorded as `check.fixed`, not `fix.done`, so it is no round: it moves no count, needs no acknowledgement and runs after `max_round` too.
- **The stop.**
  When the check still fails after two check-only fixes in a row, the ticket parks `job_failed` at the check step, `seen` naming the failed tests.
  A passed check, a fix that is a round, or an unpark starts that count again; a merge of main does not.
  This is the only stop for a group's check, so a repaired merge of main and a head no job made (a hand commit, a clean merge of main) get check-only fixes too, and end in `job_failed`, never `merge_conflict`.
- **A fix that changes nothing** after a failed check gets one more check on the same head: a pass goes on, a failure parks `job_failed` at once (parks.md section 3a).

`publish` is reached only with the check passed and every review approved on the head, so the check always runs again after a fix.
`check.lost`, a check that did not run and a lost lane token are handled as outside a group.
The built-in repair a group's check had before (D-1737-1) starts no more; a `check.repaired` in an older record still reads as the check's.
A group's fix is not offered the repair form's `main_red` outcome: the comparison finds main's failures.

A repo picks its pipeline with `[repos.<name>] pipeline = "<name>"`, and a pipeline may be given per ticket kind: `pipeline = { task = "default", bug = "default", sweep = "sweep" }`.
