### Splitting a big ticket

PRs of 1,000 lines and more are the pipeline's long tail: on 676 merged tickets they stayed active over a day four times as often, took three or more fix rounds 44% of the time, and needed a merge repair 71% of the time.
Every PR also pays a floor of an hour or two and about one finding, so only the tail is split (t-955, DECISION-split-1).

**Size.**
A change's size is its added plus deleted lines against the merge base, less the repo's `generated` paths and a fixed list: `Cargo.lock`, `package-lock.json`, `yarn.lock`, `pnpm-lock.yaml` and `*.snap`.
Git's rename detection, at its default threshold, finds moves: a renamed file counts only the lines it changed.
In other moves and verbatim splits of a file, each moved line counts once ("The backstop at PR open", below); a branch over the backstop for one is its park's taker's to rule whole.
One function, `conductor::split::size`, computes it from the git port's `branch_lines` and `moved_lines`.

**Merge holds on slices.**
The filing transaction also gives every slice the parent's merge hold, setter and reason, with a `ticket.merge_hold` event.
It copies the trigger and its observation window unless the trigger is about the parent, including its jobs or posts; in that case the slice has no trigger and remains held until cleared by hand.
A parent with no hold gives its slices none.
This applies to both questions and hand splits; the setter clears holds that a slice does not need (move.md, Merge holds).

**The questions step estimates it.**
The questions form's `estimate` is the lines the job expects.
Above the repo's `split_lines` (repos.md, default 800) the job ends with `split` instead of a build: 2 or 3 slices in order, each a `title`, a `body` and `leaves`, what it leaves working.
Each slice stands alone and leaves main green: additive parts first, callers after.
`yard job end` refuses a split with an estimate at or under `split_lines`, beside questions, or on a slice.
A form with no questions on any other ticket must carry an `estimate`, and over `split_lines` a split.
A form that asks questions may carry an estimate over the limit with no split: the questions park first, and `yard answer` on it sends the ticket back to the questions pass (`question.answered` with `then` set to `questions`, not `questions.answered`), so the size check runs again once they are answered.
A questions form that asks questions with no `estimate` is sent back the same way.
The questions job's docs section states the repo's `split_lines` and `generated` paths.
Closing the parent would free the tickets it blocked, so the split moves each of them to wait on the last slice, in the same transaction.
yardd files the slices in one transaction with the questions event: each a ticket of the parent's repo, kind and tier, with its priority, milestone, labels, `host:` mark and `not-harness:` marks, filed by its filer and blocked by the slice before it.
Each slice's body opens with its own `## Problem` and `## After this` (descriptions.md, sections 2 and 3: `yard job end` refuses a questions job's slice without them; a split by hand is only warned).
yardd adds the parent's problem at its end, the parent's `## Problem` section or else its prose before `Done when` (without headings), under `## The problem of the ticket this was split from`, so the slice keeps its evidence (t-1250).
It is left out when it is the same text as the slice's own, and a parent that states no problem adds none.
`ticket.split` {`parent`, `slices`, `estimate`} goes on each slice and on the parent, and the parent's close is requested with the reason "split into t-a, t-b", so its next step is the close.
A slice is never split again: its questions step skips the size check, with no depth to count.
The questions check always runs on a ticket no split filed.
Every job on a slice, including questions and build, receives the parent's full current body and every parent decision (`D-<parent>-n`) after the slice's own body, labelled as the parent's.
Brief construction reads the parent from `ticket.split` afresh, rather than copying this context at split time, so decisions recorded on the parent after the split reach later slice jobs too.
Every open slice receives a later parent decision at its next boundary, including live delivery to a running model job, just as it receives its own decisions; the decision keeps the parent's ticket id and its delivery is recorded on the slice.

**The backstop at PR open.**
Before `publish` opens the PR, a branch over twice `split_lines` parks `too_big` (parks.md) for its taker, the ticket's repo's role unless a role's `parks` lists `too_big`, its `seen` the size, how many moved lines it counted once, and the biggest paths.
A line moved between files counts once, not as a deletion plus an addition: git's move detection (`--color-moved=zebra`) marks the moved lines, and each moved removal in a counted file that matches the text of a moved addition in a counted file (paired after uncounted paths are left out, not by totals) comes off the total, so a branch that moves 1000 lines counts about 1000 (t-1151).
A deletion still counts each line, and the paths in `seen` count a move on both sides.
Slices are checked too.
The role either splits the ticket by hand or rules that it stays whole, with `yard unpark --ruling` and the reason.
That ruling records `ticket.whole` {`by`, `ruling`}, and the PR then opens; a ticket ruled whole skips the backstop from then on.
Only the park's taker or `admin` rules it, and only at that park: yardd refuses the ruling from anyone else.
A split by hand is `yard ticket close <ticket> --split '<json>'`, the JSON the questions form's `split` list (2 or 3 slices, each `title`, `body`, `leaves`).
It is one write, as a questions job's split is: the slices are filed in order, each blocked by the one before, with `ticket.split` on each slice and on the parent (`estimate` 0), so a slice is never split again by the questions step; whatever waited on the parent waits on the last slice; and the parent gets `close.requested` "split into t-a, t-b".
Only the park's taker or `admin` may, only while the ticket is parked `too_big` or `plan_review`, and `--split` takes no `--into`; a close by hand with no `--split` would release the parent's dependents before the work lands.

### Already on main

Before a build starts, yard fetches the saved-work refs named in the ticket body on the lane host, and tells the job which are gone from the remote; a missing ref does not stop the build (worker.md section 3).
Other fetch failures remain errors.

Before a fresh build starts, yard fetches and merges main into its worktree, so a blocker that merged since claim is present.
A clean merge is saved and recorded as `build.main_refreshed` with `commit`; a conflict records the starting head there and follows the normal merge repair and overlap-wait path.
This record is not a completed build: after a repair the build still runs.
The repair's prompt states whether the pre-merge head passed yard's check and whether reviews are recorded since the last review reset, from the ticket's record rather than git history.
When a branch has not yet passed its check and a build or fix still owns unfinished work, the repair may commit despite failures established to be only that unfinished work; it records those failures and their evidence for the next author.
Failures caused by the resolution remain the repair's responsibility, and a reviewed branch's repair has no such exception.
No check, review or test before final merge is skipped.
When the confirmed diagnosis wrote a test committed before this refresh, the merge repair's brief names it and says it is expected to fail until the build fixes the bug.
The repair may end `done` if that test is its only failure apart from failures in code identical to main's, naming it in `traps`; other failures block unless they meet the unfinished-work exception above.
The check after the build runs the diagnosis test normally.
After a build, or without a diagnosis-written test, the merge repair brief has no diagnosis-test instruction.
When main is already in the branch, no merge or refresh event is made.
Yard does not merge into a worktree owned by an unfinished build or between attempts sharing a baseline; it resumes that work instead.

Before a build job starts, yard commits a diagnosis's `test_patch` by itself (review-rounds.md, section 2e), so on a new branch that commit is the first one and `build.baseline` comes after it.
Before a questions job starts, yard records its starting head as `questions.start_head`.
If its `wip.saved` names a different commit, the first build uses that starting head as its baseline: work the questions job committed, or left for the pre-build refresh to commit, counts as build work.
An unchanged questions job does not make a clean refresh count as work.
A ticket edit and a `nothing_built` park do not discard the questions starting head before a completed build, so committed questions work still counts after either.
Before the first build job of a build step and ticket revision, yard records `build.baseline` with `head`, otherwise the worktree's starting head.
Its attempts share that baseline, including after an interrupted pass.
When a build ends done, yard commits any files it left changed; if it left none, its head must differ from the baseline.
Otherwise it parks `nothing_built` immediately rather than running a check or review on old work.
A commit an earlier attempt or the conductor made counts.
An older job with no baseline event keeps the former recovery rule: a clean branch ahead of main is taken as its work.
A completed build, placement, ticket edit or reopening, or a `nothing_built` park ends the baseline's scope for a subsequent build (D-1302-1).
An edit while a build job is running does not change that job's baseline, even if yard restarts and reattaches before the job finishes.
Yard reads the baseline in scope at the job's starting state; a reattached older job without a starting-state record retains the last baseline not ended by a completed build, placement, reopening or `nothing_built` park.
A later build on the edited ticket takes a fresh baseline.

A branch whose diff against main is empty has nothing to merge: main already carries its change, landed by another PR.
CI on it can only fail, since a job that scopes itself by changed paths skips, and every rerun fails the same way (t-1125).
So yard asks the git port's `already_on_main` before a head is pushed (the first build's and each merge of main's alike), and again at the `wait_ci` and rerun steps, since another PR may land the change after the push.
The port first fetches main, so a decision never rests on a stale ref, then merges main into the branch's head in memory (`git merge-tree`): when the result is main's own tree, the diff is empty, whether or not main was merged in already and whatever main did to other files.
It does not need a commit exclusive to the branch: a head that main already reaches (landed by a merge or fast-forward, not a squash) is on main.
A conflict is not on main.
The head is always one a build recorded, so a branch no build committed to is never asked.

When it says so, the ticket's close is requested by yardd with the reason `already_on_main: the branch's diff against main is empty; main carries the change in <commit>`, where `<commit>` is the first main commit since the branch left it that touches a path the branch's own commits touched and holds the branch's version of each of them (a later unrelated edit of the file is not it); with no such commit found the reason stops after "empty".
Nothing is pushed, and the close runs as any other: an open PR closes unmerged with the comment `Closed without a merge: <the reason's words after "already_on_main: ">.`, and the issue's resolution note says the same.

A test job whose own scope step skips the suite is not a failure either.
It still uploads its artifact, holding an empty report (no test, no binary), so the `yard/ci` verdict (ci-throughput.md, rule 3) reads zero tests where it would read a missing artifact.
yard.yml does so for a change to docs only, and app.yml for a change to docs only or to nothing under `app/`, `yard/` or app.yml (ci-throughput.md, section 1, "The split").
The verdict stays fail-closed: a test job that ran and uploaded nothing still fails it.

### How the position is derived

The rule is unchanged: the position is the first node the record does not show as done, walking the graph from its start.
Each event a node writes gains two fields, `node` (its name) and `outcome`.
Events keep their names by type: a `job` node with brief `build` writes `build.done`, a `review` node writes `review.done`, a `command` node writes `command.done` or `command.failed`.
An event written before this design has no `node`; the fold reads it as the default pipeline's node of that type, with the outcome its name implies.

A group writes no event of its own: its members' events place the ticket.
A result keeps its node when that node moves into a group, so a check or review done before stays done.
A `check.repaired` that reads as one with no `node` is of the group's check in a pipeline that has no node named `repair`.

The fold stays keyed on the branch's newest commit where it is today: `check`, `command`, `publish` and `wait_ci` done on an older commit are not done.

A placement drops a send-back from an earlier answer.

A pending `close.requested` comes before the walk: the position is `after_merge`, so the pass runs the close's steps and starts no job and no merge of main, on any pass, an unpark's included.
A close requested by `yardd` follows the same steps after a config reload; `yardd` is the requester, not a configured role.
If its worktree save fails, the `job_failed` park goes through normal park routing rather than being addressed to `yardd`.
A park after the request ends it only when it is the close's own (at `after_merge`) or the owner's Stop (parks.md, t-895).
A reopening ends an earlier run's close request: it cannot stop a worker or close the new run.

A change of a repo's rules (repo-policy.md section 3; **not built**) is not a change of the pipeline and never parks a ticket `pipeline_changed`: each step, and the merge, reads the rules then in force.

A pipeline changed while tickets are open: a ticket's position is derived against the pipeline as it now is.
A ticket whose last done node no longer exists parks with `pipeline_changed`, naming the node, for the ticket's repo's role.
Exception: a result from a removed review does not park when the new pipeline has an unconditional review.
The remaining reviews run if they have not read the head; their approvals still stand, and findings from the removed review go to a fix and verify along with other open findings, including findings recorded by a review that was running during the switch.
A hand placement at a removed node still parks, as does a removed non-review node or a pipeline whose only review is path-gated.
The node is matched by the name its result carries, not by its type or brief: a `job` node renamed with its brief kept no longer exists for a ticket whose last result is of it.
A result records the node the job was sent for, written with the job when it is dispatched (`jobs.producer`), so a job taken after a restart is of that node, not of what the config now names.
A result written before results carried a node (before t-530) records every build-brief node as `build`, and reads as the node named `build` (D-530-1): a config that ran a custom-named build node before then keeps that node's name until its open tickets close.
`yardd` refuses to start on a config that would park an open ticket this way and names the tickets, unless it is started with `--accept-pipeline-parks`; `yard pipeline check --against-open` gives the same list beforehand.

The remedy for such a park, and for any ticket a role must put somewhere by hand, is `yard ticket place <ticket> <node> --decision <id>`.
It is a role's command.
It appends `ticket.placed` {`node`, `by`, `decision`, `after_job`: the ticket's newest job then}, and the walk starts from that node.
It cannot make an unreviewed head merge: the merge guard reads the head, not the placement.
The placement stays the walk's start until the next one, so a placed node must read as done once its work ended after the placement: a `job` node with brief `repair` is done on the walk's first visit once a repair ended since the placement, and the walk goes on to the check's own result (t-723); a `job` node with brief `fix` is likewise done on the walk's first visit once a fix ended since the placement, and the walk goes on to the check (t-898).
Until then a placed `job` node with brief `build`, `fix` or `repair` runs its job on the walk's first visit, whatever its own rule says: a pushed head does not make a placed build done, a placed fix runs with no open finding, and a placed repair runs whatever the state of the head's check, with no failed check on a head whose check passed or has no result (t-1534).
That job's brief carries the placing decision, and any merge of main owed comes first (t-1037).
On a head with no check result the brief also says the head is not checked and carries the ticket's last failed check with the commit it ran on, or, with no failed check on record, the decision alone; a failed `command` node is not a failed check.
A placement buys one repair: when that job ends the check runs as after any repair.
A repair that dies without finishing keeps the placement, under the usual retry limits, and one blocked on a red main waits until main is not red, merges it in if it moved, and then runs.
A job from before the placement (`after_job`) is never taken for that repair, nor for a repair by a build the ticket was placed at, also when the head's check failed; one still running is waited on first, and however it ends it parks nothing and spends no retry, unless `yard job stop` stopped it; for a placement recorded without `after_job`, that is any job started up to the placement's time (P-11601, t-1534).
A check is the exception, since the code it tests is about to be replaced: a placement at a step that writes code (`build`, `fix` or `repair`; a group counts as its first member) appends `check.superseded` for each check that has not ended and ends it, waiting for a build slot or running.
Its processes are stopped, its slot goes to the next build, and it parks nothing, spends no retry and is not read as a failed check.
A check whose stop fails keeps its slot until a retry stops it.
A placement at a check or a later step stops nothing (t-1964).
A placed `job` node with brief `plan` likewise runs the planner on the walk's first visit until a plan ends since the placement, its brief carrying the decision.
A placement releases a `pipeline_changed` or `plan_review` park; it does not count as releasing a `park` node, so a replan from `plan_review` stops there again (t-1260).
A plain unpark of a `job_failed` park at the check runs the check again with no repair job, since the repair's park limit is spent.
An unpark with a ruling starts the repair with the ruling: a ruling always reaches a model job (parks.md section 3a, t-912).

A placement recorded while a repair is running still buys its own later repair: the earlier completion can record its head but cannot satisfy the placement.
The fresh check after the placed repair runs even when that repair leaves an already checked head unchanged.
If a later ruled unpark restores a failure dropped by a placement at check, the restored repair carries that later ruling (t-2245).

A placement at `check` after a no-merge-commit park recovers the successful repair's saved head when it is a clean, valid multi-merge repair and no later work replaced it; the recovered head is recorded as moved, checked and fully reviewed (t-2567).
A placement at `check` runs the check next, whatever left the earlier failure standing (a repair stopped, failed or ended blocked, or a ruled unpark that owed a repair): the role named the node (t-1463, D-1463-1).
Before that check, if the last job before the placement was an unsuccessful author and it left uncommitted edits, yard commits those edits and records `worktree.moved`, so the check and subsequent reviews read that head (t-2207, D-2207-1).
This happens at most once per placement, never during a merge or for edits left by a check; an unchanged worktree keeps its head.
A commit left unrecorded by a stopped pass is recovered as any other unrecorded head.
It drops only what came before it: the failed check, its repair, and the repair an earlier ruling owed.
A ruled unpark after the placement starts that repair as above.
An earlier ruling stays in the ticket's amendments, so if the new check fails, its repair job's brief carries it.
The repair rounds and limits are what they were, so a failure with the round's repair spent parks.
Only `yard ticket place` does this, not a host move (`placement.moved`), a plain unpark or a restart, and a placement at another node is as before.
The node is matched by the name `check`.
A placement at a member of a group starts the walk at its group, at its first member not done; one at the group's `check` after a failure so runs that check next.

A completed build clears the reviews recorded before it: after a placement at build or an answer sent to build, both code and behaviour reviews must read the new head before merge.
Open findings remain open.
A clean merge of main still carries reviews under conductor-holes.md section 4; it is not a build (t-2919).

A placement at a `review` node runs that review again in full on the current head, and then each code or behaviour review that follows it, whatever they found before (t-1773).
A review follows when the edges come to it with no `job` node between.
Placed at a group, all its reviews run again and then those after the group; placed at a member review, that one, the group's later reviews and those after the group.
The earlier reviews stand.
The walk and the merge guard read this alike, so the ticket does not merge until these reviews have ended, and a merge hold does not keep them from running.
Each runs once for one placement: a review answers every placement made before its job started, its order carries their decisions, a placement made after the pass read the record and before the job is reserved stops that job so the order is written again, and a review job begun before the placement answers none (`after_job`), so one a dead pass left behind is discarded.
Placements add up: a later one, at any node, drops no review an earlier one is still owed.
Findings already open stay open (a review run again after a placement supersedes none raised before it), a fix still waiting on its verify still gets it, and a finding of the new review goes to a fix and its verify as any does.

A verify's event carries all findings still open when it is recorded, including findings a later review raised that were not sent to that verify.
Its `unsent` field names those findings, which stay open but do not count as left open by the older verify (t-2244).
Its verdict closes only findings it was sent; a verify's own new findings count from that verify.
Records without `unsent` retain their previous counting rule.
A verify whose start is retried retains its first finding list whether or not the failed start wrote its order; settlement still stands, and the form is read against that list.

A placement at a check with no recorded commit captures the claimed worktree's current head as `worktree.moved`, then runs the check and reviews on that head (t-1895).
A placement that would start at a commit-dependent node without a recorded commit is refused before `ticket.placed`, naming the build node to use instead.
A group starts at its first member for this refusal; a check first can capture the head.

A placement at `second_review` is accepted only where that review runs: the merge step has found this head due one, not for a change to a required check, and the role has not approved the head (move.md, "A second review for named paths").
It then runs again on the head, and an approval recorded after the placement still stands in for it.
Anywhere else the placement is refused, writes nothing and gives the reason: no `second_review.due` for this head, the role's approval of it, or a required check's change, which only `yard approve` satisfies.
A placement at an earlier review does not run it again (D-1773-1).

A placement and the start of a job are ordered in the store too.
A placement after the pass reads the ticket's position but before it records a new job stops that start; the pass reads the position again.
A placement after the job was recorded leaves that job to run as before.

A placement and the start of a merge are ordered in the store, as a merge hold and that start are.
One made after the merge step read the record and before its merge call stops that merge, and the step reads the record again.
One made while the merge call is under way, or after the merge, is refused and writes no `ticket.placed`.
The merge record ends only once `merge.done` is written, so none falls between the two.

`--decision` takes a decision's `D-<ticket>-<n>` id, and only that.
Unpark rulings, answers and settles mint one, and so does a decision post on the ticket (t-1231, D-1231-1): `yard post --kind decision --ticket t-N` by a role, the owner or admin records `D-<N>-<n>`, numbered with the ticket's other decisions, and prints it beside the post's id: a line `D-<N>-<n>: this decision's id, ...`
on stderr, and `decision` in its JSON.
The post's own output stays its id alone, which callers pass on as `--reply-to`.
Minting records only: no event, no unpark, and the post's kind and delivery stay as they are.
The post carries it to briefs and running jobs as `P-<post>`, so the minted row (`decisions.post`) is not carried a second time, `yard read --decisions --by` lists the post, not the row, and the decision guard (roles.md section 5) counts the post, not the row.
`yard note` never mints one.
A `P-` id given to `place` is refused with a message naming the `D-` form, so a running ticket is sent back to a job node by posting the decision, then placing it under the `D-` id printed.

### What config load refuses

- An outcome with no edge, an edge to a node that does not exist, a node no path reaches.
- A cycle with no node that carries a `limit` with `park`.
- An edge into a `merge` node from anything but the `pass` outcome of a `wait_ci` node or the `approved` outcome of a `review` node, or the `pass` outcome of a `group` node.
- A path into a `merge` node that does not pass, after the last job node, an `approved` outcome of each `review` node the pipeline has and a `pass` outcome of a `wait_ci` node, in either order.
  A group's `pass` counts as the `approved` of each review in it.
  In a pipeline that sets `unreviewed = true`, the `wait_ci` `pass` alone.

Together these fix the order and not only the presence: on every path to a merge, passed CI and every review's approval come after the last node a model writes in.
`build → wait_ci → review → fix → merge` is refused at its last edge, and so is `build → check → review → merge`, which has no `wait_ci` `pass`.
A path is one the walk can take: one through a review's `approved` while an earlier review's `findings` is carried is not (above).
`wait_ci` changes the tree only by merging main into the branch, and that keeps conductor-holes.md section 4's rule: a clean merge keeps the reviews, a repaired one gets a `merge` review.
So the load rule counts job nodes, not merges of main.

The rules before ci-throughput.md section 2 took a merge edge only from a review's `approved`, and refused a review a path reached before a `wait_ci` `pass`.
A pipeline written in that order (`check → publish → wait_ci → review → merge`) still loads under the new rules.

The review worker reads a head not yet pushed to its branch from `refs/yard/wip/<branch>`, which the job that made it saved; the review order names the ref, and a fetched commit that is not the job's recorded head fails the job as a host error (ci-throughput.md section 2).

- `session = "continue"` on anything but a `job` node.
- A group of fewer than two members, or with no `pass` or `fail` edge.
  `members` on any other type.
- A group member that is no node, is not a `check` or `review` node, has an edge of its own, is listed twice or is in two groups.
- An edge into a group's member, or a pipeline whose first node is one.
- A `command` whose `run` is empty.
- A `park` node with reason `plan_review` that a path from the start reaches without passing a `job` node with brief `plan`.

`yard pipeline show [<name>]` prints a pipeline as a table of node, type and edges, a group with its members and each member with its group.
`yard pipeline check <file>` runs the load rules on a file and prints each refusal.

A pipeline is a rule for a whole repo.
Adding a `command`, a second review or a reordered diagnose to one a repo already runs is a minor decision unless it would stop or strand running tickets, which makes it major (roles.md (Minor and major decisions)).
Setting `unreviewed`, or taking a `review` or `wait_ci` node off a path, widens what may merge.
That is not the team's to decide: it stays the owner's, as widening any guard does.
