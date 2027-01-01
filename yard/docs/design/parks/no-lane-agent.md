## 3. No lane agent

Why:
- A recurring mechanical repair belongs in the conductor (spec 4.4), not a lane agent; a job that never reached a model is started again.
- What is left after those is judgement: is the ticket still wanted, is the finding right, is the tool broken.
  That is a role's work, and a role already has the ticket's history, its decisions and its lessons in its brief.
  A lane agent would start with none of them.
- A session whose task is "repair whatever is wrong" has no done-when and no check, which is the kind of job that runs long (review-rounds.md, Evidence).

What a role does with a park, all of it existing commands:

| Move | Command |
|---|---|
| Send the lane back with guidance | `yard unpark <ticket> --note <text>` (#109): the note reaches the next job's brief and the PR body |
| Settle a question or a finding | `yard answer` (releases a `questions` park; `yard unpark` refuses one and names `yard answer`, since the questions would stay unanswered and it would park again at once), `yard settle` (releases a `round_limit` or `surveyor` park when no open finding is left, a `finding_stuck` park when no stuck finding is left, a `spec_gap` park when no unanswered `spec_gap` finding is left), `yard unpark --ruling`. On a `spec_gap` park the one command that rules is `yard unpark <ticket> --ruling <text>`, and its alert names it: the ruling decides every gap the park names, a `surveyor` hold on one included, the findings stay open for the fix, and no `yard settle` follows (t-616) |
| Send the lane to repair with a ruling | `yard unpark <ticket> --ruling <text>` on a park where a check ran and failed, or on a `merge_conflict` park; section 3a says what runs. A plain `yard unpark` runs as before |
| Run a failed check again: the host failed it, not the change | `yard unpark <ticket> --recheck`, with or without `--ruling`, on a `job_failed` park at the check step, or a `host_fit` park there when a `check.failed` stands on the head: the check runs again before any repair; a pass goes on, a failure sends the lane to repair. Refused on any other park, naming its reason and step. Section 3a |
| Lift a brake | `yard unpark` for `round_limit`, `spend.stopped` and `no_progress`. An unpark of a `round_limit` park is the acknowledgement: the ticket runs its next round, and every later one, with no `yard ack` (`yard ack` alone leaves the ticket stopped). Where the pipeline's `fix` limit sets `per_unpark`, one unpark (or `yard ack`) admits that many rounds and the ticket parks `round_limit` again before the next; where it sets `max_round`, the ticket parks `round_limit` before any round past it, and an unpark, a ruling or `yard ack` of that park is refused: the alert and the refusal say to close the ticket, split it, or raise `max_round` (pipeline.md section 1, t-1199); the refusal reads the `max_round` in force now, so raising it in config releases a park recorded under the old one. yard's own repo sets neither key |
| Give up | `yard ticket close` |
| Change what the ticket says | `yard unpark --ruling <text> --body <file>` (review-rounds.md section 1g) |
| Hand it to another role | `yard park move <ticket> --to <role> --ruling <text>` (`--why` is its older name; a role must give it, console-api.md "A ruling"): appends `park.moved`, recorded on the ticket's Activity with the new taker and the reason, and writes a new notice to that role |

Rules for every taker:

| Rule | Detail |
|---|---|
| Unparking sets no order | `yard unpark` returns the ticket to the ready list. When it runs, and where, stays the dispatcher's and the roles' (`yard caps`, priorities) |
| The park is a lane's only way to ask | A job asks through its result (a question, `blocked`), which parks. A role answers with the commands above, never by another channel, so the answer is in the record the next job's brief is built from |

What a role does to a ticket that is not parked.
A job is one run with one brief, so nothing reaches it mid-run; these act between jobs:

| Move | Command |
|---|---|
| Leave guidance for the next job | `yard note <ticket> --text <text> [--replaces <note>]`: a `ticket` decision post (roles.md section 2b), so it is in every later brief's Amendments. It is addressed to the ticket's taker when the ticket is parked, and otherwise to the caller's own role, so nobody is woken. `--replaces` withdraws an earlier note that was wrong, and briefs then leave the withdrawn one out |
| Stop a job that is going wrong | `yard job cancel <ticket> --why <text>` (another name for `yard job stop`), then a note; the ticket parks `stopped` for the ticket's repo's role (or the role whose `parks` list holds `stopped`), which gets a notice with the reason unless it stopped the job itself |
| Run it on another host | `yard ticket mark <ticket> host:<name>` (identities.md section 3), the command that already sets the mark. On a ticket not yet placed that is all it takes. A placed ticket runs only on the host its `placed` event names (worker.md section 5), so the mark then moves the placement, by the rules below |
| Hold it for another ticket or PR | `yard ticket block <ticket> --by <ticket>`: a blocker edge, removed with `yard ticket unblock <ticket> --by <ticket>`. A hold that is a guess is still an edge, with the reason in a note |

Saving work after each job.
A commit that exists on one host only is lost when that host is, and cannot follow the ticket to another.
Pushing the lane's branch after every job would fix that and start a CI run each time, on a repo whose CI takes most of an hour.
So:

| Rule | Detail |
|---|---|
| Where it goes | After every job, whatever its end (succeeded, failed, stopped, timed out), the conductor pushes the work to `refs/yard/wip/<branch>`. A ref outside `refs/heads/` and `refs/tags/` is not a branch: it moves no PR and starts no workflow |
| A save GitHub refuses | GitHub refuses a push whose commits edit a workflow file, to any ref. A save refused only for that is kept on the yardd host as `refs/yard/kept/<branch>` in yardd's clone, as a held workflow push keeps its head: a worker sends yardd the commit as a git bundle. Nothing is pushed to GitHub and no token gains a permission. It is recorded as `wip.saved` with `kept: true`. This also applies to a save after yard merges main: the kept save includes any work set aside before the merge, and its record is atomic with the merge event, after the last job that is not a reviewer's. If keeping fails, the merge is reset and is not recorded. For an unpublished review, behaviour review or verify of that newest kept head, yardd sends the review worker a bundle; the worker fetches the base and reviews only the ordered commit. A missing kept ref, broken bundle or different commit is a host error, never a finding, and the worker does not fetch the sha from GitHub instead (ci-throughput.md section 2). A save that fails for another reason is not kept |
| A parked merge repair | When a repair ends without a merge commit, yard resets to the pre-merge head only after saving its work. If the save fails, for a refused workflow push or any other reason, the worktree and any open merge stay on that host with the unsaved work; they must not be reset merely to restart. A plain unpark sends the existing merge to a new repair job, including for a ticket already parked with `MERGE_HEAD` present. Its original main commit is used even if main has moved; the job receives the worktree and index as left. Since already-resolved paths cannot safely be distinguished from unsaved work, the resumed merge lists no paths for automatic generated-file replacement. Before accepting its repair or recovering a saved repair for a placed check, yard reconstructs the conflicting paths from that merge's parents and checks the non-generated files for leftover conflict markers, without replacing any files. When the save succeeds, yard resets as before and merges main again on unpark. An unsaved worktree cannot safely move to another host |
| A diagnosis's test | The build step saves the commit it makes of a diagnosis's test the same way, before the build job starts, recorded after the last job that is not a reviewer's (review-rounds.md, section 2e) |
| Uncommitted work | A job that ends with a dirty worktree and no commit by the conductor (a failed or stopped job) has its files saved too: the conductor writes the worktree's tree, untracked files included and ignored files left out, as one commit on top of the head, through a temporary index that starts from the worktree's own (so a file the job force-added past `.gitignore` is kept), and pushes that. A succeeded build or fix is saved after the conductor commits what it left, so the saved commit is the one `build.done` or `fix.done` records. The worktree, its index and the branch do not move. A review, behaviour review or verify job is the exception: its dirty files are discarded, not saved, and no save follows it (pipeline.md section 1, the `review` node; D-640-1) |
| Starting from a saved commit | A job on another host checks out the last real commit and lays the saved tree over it as uncommitted changes, so the lane sees what the last job left. The re-rooting of worker.md section 7 makes the worktree clean on the last real commit and keeps the save aside, in the worktree's git directory; the save is laid over at the start of the next job that writes the worktree (build, fix, diagnose, questions or a repair), never at a step yardd runs itself, so yardd's merge of main at `wait_ci` never meets the restored files (t-747, D-747-1). The ticket's position does not change. When main was merged in between, the save's own change is merged onto the new head, conflicts left in the files for the job; a file git cannot mark (a binary file, or one main deleted) keeps main's bytes and the save's beside it as `<path>.yard-saved`, and a file the save deleted that main changed keeps main's with a note beside it as `<path>.yard-saved-deleted`, so no saved work is dropped. A save kept at a yardd step stays kept across yardd's own merge and push of main and a later move: the pushed head need not descend from the save when the save's parent is an ancestor of it, and the new host keeps the save aside again. A merge of main left unresolved (a repair job's start) keeps its index. A save still has one parent, for older workers. It records `Yard-Merge-Main: <sha>` only when rebuilding the original merge with the original HEAD and `refs/remotes/origin/<main>` labels and `merge.conflictStyle=merge` gives exactly its `AUTO_MERGE` tree. The job's own work is the difference between that tree and the save: all restores, including a save made with an earlier save pending, merge that difference onto the current files. A clean new merge uses HEAD; an unfinished merge uses its new `AUTO_MERGE` tree, never HEAD. Clean results go in place without changing the repair's index (so a half-resolved file comes back in place when main has not touched it again). A conflict during an unfinished merge keeps the new merge's file and puts the saved raw bytes beside it as `<path>.yard-saved`, or a deletion note as `<path>.yard-saved-deleted`; it never nests conflict markers. Untouched old conflicts take the new merge's content, even if main advances or clears them. Saves without the trailer, or whose original merge cannot be rebuilt, retain the conservative old restore with copies. Yard records each copy's path and blob in the worktree's git directory, and carries matching copies in saves as `Yard-Beside: <blob> <path>` trailers (paths are JSON strings). The repair job takes any missing work from those copies, then deletes them. After a succeeded repair passes lineage and marker checks, and before checking for uncommitted changes, yard moves any recorded copy still untracked and byte-identical to its recorded blob into `yard-set-aside/<blob>/<path>` in the worktree's git directory, where a person can read it. Edited copies, tracked files and unrecorded user files still count as changes and park the ticket; yard neither ignores suffixes nor filters them from `changed`. For either restore, copies and deletion notes for paths under `.github/workflows/` instead go under `.github/yard-saved-workflows/`, preserving the workflow-relative path and suffix; if that name is occupied in either tree or in the merge worktree, including by a file in place of the directory, yard uses the first free numbered directory `.github/yard-saved-workflows.N/`. They are saved like other work, without making the save a workflow edit. Copies elsewhere keep their existing names, and actual workflow edits still get the refused-save rule below (t-2720). The kept marker is written with the clean worktree before that worktree takes its path, so a reroot that stopped partway is redone, never taken for finished; a marker that cannot be read is an error, not "no save"; a restore that stopped after the index reset is finished by the next one without losing the files. This applies whether or not the host already has the ticket's local branch, an imported ticket's branch (made from the remote one before the worktree) included; the saved head must descend from the local branch and from the remote branch it pushes to |
| The branch | Pushed at the push step only, after the local check, as today. CI runs once per checked head |
| Who reads the saved ref | A job that starts on another host, and the re-rooting of worker.md section 7. A clone does not bring such a ref, so the runner fetches `refs/yard/wip/<branch>` by name. It starts from the saved head when that descends from the branch's head, and from the branch's head otherwise: ancestry decides, not dates. When the newest `wip.saved` has `kept: true`, the start is that commit, not the wip ref: yardd sends it to the worker that makes the worktree, so a lost or left host loses nothing that was kept. A later save that is pushed replaces it as the start |
| A save is proved, not assumed | After a push that succeeds the conductor appends `wip.saved` with the commit it pushed. A push that fails appends `wip.failed` with git's error, is not a job failure, and the ticket goes on. The record goes in the same transaction as the job's end and its outcome (contracts.md, Conductor rule 11), so a job whose outcome could not be written stays unfinished and is adopted, not run again; a build or fix whose commit fails is saved as dirty work and left unfinished. A save commit is told from an ordinary commit with the same subject by a `Yard-Wip: saved` trailer and its single parent. A crash between the push and the record leaves neither, which reads as not saved. A refused save that cannot be kept either appends `wip.failed` with git's error and `kept_error` |
| Who can read it | Anyone who can read the repo, as with a pushed branch. A saved head can hold half-finished work |
| Name | The ref is named for the ticket's own branch (`yard/t-<id>`), not for an imported remote branch it tracks |
| Removed | With the remote branch, after merge or close: the ref under the ticket's own branch name is deleted, whichever remote branch was. When it holds a save commit the last pushed head does not hold, no job laid it over, and yardd records `after_merge.save_unused` once, before the ref is deleted, which Activity shows as "<id> saved work <sha> was not used" (no post: console-api.md, What `yardd` posts; t-697) (a failed lookup stops the close and the ref stays; the lookup also answers on a worker host after its worktree is removed): CI, review and the merge judged the pushed head, never the save (D-747-1). The kept ref in yardd's clone is deleted at the same time |

A rewritten pushed head (t-798).
A job that amends or rebases a commit already on the remote branch leaves a head the push step can never push as a fast-forward, and a role cannot repair it without git in the lane's worktree.
Seen on t-233: a fix job amended a pushed merge, adding eight lines, and three passes failed.

| Rule | Detail |
|---|---|
| The briefs | The build and fix briefs gain one line: "Add new commits. Never amend or rebase a commit that is already on the remote branch." |
| When the push step rebuilds | The remote branch's head, as the push step reads it, is not an ancestor of the head to push, and it is the head this ticket last pushed, so no one else has pushed since. The conductor hands the push that commit, and the push rebuilds only on a remote head equal to it: a head another lane's fetch brought into the clone's tracking ref is not it, and the lease is taken on it, never on whatever was fetched. The lane's worktree held that head or a descendant of it, so the job's tree is its answer to it |
| How | The conductor writes one commit in the lane's worktree with `git commit-tree`, which runs no hook: the tree, message and author of the head to push, with the remote head as its only parent. The order is fixed (D-798-2): it pushes that commit with a lease on the remote head, then appends `push.rebuilt` with the head it replaced, the remote head and the new commit, then moves the local branch to it with `git update-ref`; the worktree's files and index do not change. A push that fails leaves the branch and the record as they were, so the next pass retries |
| A stop after the push | A stop after the push and before `push.rebuilt` leaves the remote head a commit on the ticket's last push with the tree of the recorded head; the next pass appends `push.rebuilt` for it and moves the branch, not `worktree.moved`, so the check and reviews hold. A stop after `push.rebuilt` and before the move leaves the branch at the replaced head, and the next pass moves it. A worktree head that is already such a commit is recorded the same way |
| The check | Not run again: the new commit's tree is the tree the local check passed, and a receipt is for a tree (pipeline.md) |
| A head beside the remote head (t-894) | The head (a worktree's, or a saved head the export pushes, t-918) does not descend from the remote head but has the same first parent: a job amended the pushed commit. Only the first parents are compared, since an amended merge of main may have a newer main as its second (D-894-1). Whoever pushed the remote head, the push writes one commit with the head's tree, message and author and the remote head then the head as its parents, pushes it as a fast-forward and records it with `push.rebuilt` as above. Nothing is force-pushed |
| Someone else pushed | The remote head is not the one this ticket last pushed and not beside the head: the ticket parks `head_moved`, as today, and its `seen` names both commits |
| A ticket already stranded | `yard unpark` with no ruling. The next push step rebuilds the head; no role runs git (t-233) |

Moving a placed ticket.
A lapsed claim never sends a lane elsewhere, so that two hosts cannot work one ticket.
Two things move one: a role's mark, by the rules below, and `yardd` after a long wait for a lane or a build slot, by the same rules (Moved after a lane wait, after this table):

| Rule | Detail |
|---|---|
| When it is allowed | The ticket has no job running or pending, parked or not. A role that wants to move a running ticket cancels its job first (`yard job cancel`). A ticket parked `workflow_edit` (a held push or a held close) is not moved: the commit it holds is on the old host, and the refusal names `yard park bundle`. Moving a ticket parked `environment` to a host that can build it is the main use |
| What is written | `placement.moved` (`from`, `to`, `by`, `saved`) in the same transaction that sets the mark and releases the old host's claim. `admit` reads the newest of `placed` and `placement.moved`. `saved` is the saved commit the new host may start from, or `none` when no job of the ticket has ended. With `--from-branch` it is what the record shows saved, read from the record alone: `branch` when the ticket's branch was pushed (a `push.done` or `head.adopted`, or an imported ticket's own branch); else the commit of the newest `wip.saved`, even one older than the last job; else `none`. A move that gives work up carries `after_job`, the last job it gave up. In every case the old host's worktree is no longer the ticket's |
| A parked ticket | The move does not end the park: it stays open with its taker, and the ticket's Activity gets one line, "Moved from <from> to <to> by <who>". The unpark then runs the next job on the new host |
| Unsaved work | The move goes ahead only when a `wip.saved` follows the ticket's last job's end in the record. Anything else, a `wip.failed`, no record at all, or a `wip.saved` older than the last job, means the saved ref may be stale, and the move is refused saying so. "No record at all" refuses only when a job has ended and left nothing: when no job of the ticket has ended, the move goes ahead without `--from-branch`, and `placement.moved` records `saved: "none"`. The test is what the record shows, because the old host may be down and cannot be asked. `--from-branch` gives up the unsaved work, not work the record shows saved. With the branch pushed, the move records `branch` and starts from the branch's head: until a `wip.saved` follows that move, the new host does not read the wip ref, and its local ticket branch, if it kept one, is reset to the branch's head, so unpublished commits on it are dropped. A later move with no save between records `branch` again, so a save from before the give-up is never valid again. With nothing pushed, the move records the newest `wip.saved` commit, and the new host starts from that commit itself, not from the wip ref, which a save the record never saw (a push that reported failure, an event not committed) may have moved past it: only the later jobs' unsaved work is lost. With no save either, it records `none`, and the new host starts fresh from the branch's initial base and does not park (t-396). Each of these holds only while no job has ended since: the move carries `after_job`, the last job it gave up, a later move with no job ended between records the same start again with no `--from-branch`, and a job after that needs its own `wip.saved` or `--from-branch` |
| The old host | Its worktree is no longer the ticket's. The worker removes it when it next registers, for every ticket moved off that host and not placed on it now (the ticket is not closed), and a job it reports for the ticket after the move is stopped and its result dropped. A ticket moved back to a host that holds such a worktree has it removed before the pass re-roots it, so it never runs against the old files |
| The new host | Makes its worktree from the saved head, as below. A move that gave work up (`after_job`) resets a local ticket branch the host kept from an earlier stay to the start the move recorded (the saved commit, or the branch's head), and drops it for `saved: "none"` with nothing pushed, so the work given up never comes back with a move away and back. A ticket moved with `saved: "none"` has no work to restore: with no branch pushed either, its worktree starts fresh from the branch's initial base and the ticket does not park |
| Two moves at once | The source is read again inside the move's transaction. A move whose source is no longer the ticket's placement is refused, writes nothing and leaves the other move's claim alone |

Moved after a lane wait.
A placed ticket that parks gives up its lane (contracts.md, the lane cap), and after the unpark waits for one on the host it is placed on, however many lanes other hosts have free.
A priority does not shorten that wait: the ticket already ranks `placed` above unstarted work (order.md section 3), and what it lacks is a lane.
Measured over Dec 8 to 14: of 1,187 idle hours on tickets with a pull request open over 6 hours, about 1,000 were spent waiting for a lane on the ticket's own host, 16 were `outranked`, and 684 of the 719 measured `lane_cap` hours began at an unpark.
Waits over an hour had a median of 3.8 hours.
So `yardd` moves such a ticket to a host with a free lane.
A ticket whose next job waits for a job slot on a full host (`job_cap`) is moved by the same rule and the same setting: to an operator, waiting for a lane and waiting for a job slot on its host are one wait (D-1009-1; seen Dec 17, a ticket waited 2 hours on a host at 8 of 8 jobs while another had 0 of 7):

| Rule | Detail |
|---|---|
| Which tickets | A placed ticket with no host mark and no job running or pending, that is not parked, held or blocked, and whose open `ticket_waits` row (worker.md section 6b) is `lane_cap` or `job_cap` with cause `placed`, on its placed host, open for at least `service.lane_wait_move_secs` (settings.md; default 1800, and 0 turns the move off). A host mark is a role's choice of host, so a marked ticket is never moved this way. A ticket with an active build-slot wait (`slot_waits.since_ms` set, section 1) is not moved by this wait, even if lane admission has replaced its displayed wait with `lane_cap` or `job_cap`: it moves only by the build-slot rule below this table |
| Where it goes | Another connected host that lists the ticket's repo (`capacity.repos`), takes the ticket by the claim rules of identities.md section 3 (so an `only_marked` host, which takes only tickets marked for it, is never a target), has a lane free once its own placed tickets that can run this tick have theirs, has a job slot free under its job cap (worker.md section 6a) after the moves this tick made to it, and is not refusing on memory, disk, CPU or tools (worker.md section 6b, `memory`, `disk`, `cpu`, `no_tools`). Of those, the one with the most free lanes, ties in config order, as worker.md section 6 places a ready ticket. With none, the ticket keeps waiting and the next tick looks again |
| Saved work | Only a move that would go ahead without `--from-branch` by the Unsaved work row above: a `wip.saved` follows the last job's end, or no job of the ticket has ended. `yardd` never gives work up. A ticket it cannot move for this keeps waiting where it is, and its wait row's `detail` says `not moved: no save after the last job` |
| What is written | `placement.moved` as for a mark, with `by: "yardd"` and `why: "lane_wait"`, in one transaction with the release of every claim on the ticket. No mark is set, so a later wait may move the ticket again |
| On the new host | The dispatcher claims the ticket there and starts its job in the same tick, ahead of unstarted tickets (order.md section 3, `placed`), so the lane it moved for is not taken by fresh work first |
| The old host | Its worktree stops being the ticket's, as for a mark. A connected old host is sent `remove_worktree` once the move is written, not at its next registration: a host that stays connected may not register again for days, and a worktree's build output runs to gigabytes |
| What a move costs | The new host's first check of the ticket. A ticket's first passing check on a host took a median of 9.8 minutes on yardd's host against 4.9 for its later ones, and 7.7 against 4.3 on the Mac (Dec 10 to 14, from `check.started`, so slot queueing is left out). About 5 extra minutes, well under the default wait of 30 |
| Moving back | Only by the same rule, after another full wait on the new host. Each move needs `service.lane_wait_move_secs` of waiting first, so a ticket cannot bounce between hosts faster than that |
| Where it shows | The move's `placement.moved` event, which names both hosts unredacted: the ticket page lists it with the ticket's events, as `yard ticket show` does. `yardd` posts no line of it: a report goes to Activity, never a post (console-api.md, What `yardd` posts; t-697) |

A long build-slot wait moves a ticket too (t-2804).
The two-hour rule of section 1 (t-2716) only allows a lane over the cap on the ticket's own host and leaves the slot order alone, so a ticket behind one busy host's slots stayed there however free other hosts were (Dec 27 to 28: seven unmarked tickets waited overnight behind a one-slot host while two others had ten slots).
So `yardd` moves it, whatever `service.lane_wait_move_secs` says:

| Rule | Detail |
|---|---|
| Which tickets | An active build-slot wait two hours old or more, by the age and constant of t-2716 (section 1), and everything else in the Which tickets row above: no host mark, no job running or pending, not parked, held or blocked, its host up. A marked ticket never moves. A job that waits for the review worker's slot does not move its ticket. The longest wait goes first |
| Where it goes | As above, and only to a host whose build-slot queue per slot is shorter than the one it leaves, the shortest first. The queue is the tickets that hold a place in the host's slot order, those the store has in an active build-slot wait there (a wait outlives the place across a restart; one for the review worker's slot is not the host's), and the builds waiting there with no ticket, each ticket counted once; the queue left counts the ticket itself. A host with no slot has the longest queue. With none shorter, it stays |
| Saved work | As above: unsaved work stays, and the wait row says `not moved: no save after the last job` |
| The wait's age | Kept: the new host's slot order ranks the ticket from its first unserved ask, even one older than the `yardd` process, and `slot_waits.since_ms` is set back by that age. A restart of `yardd` forgets the places in the slot order: each tick gives an active build-slot wait with none, moved or not, a place of the age `since_ms` gives. Any recorded move, by host mark too, ends the ticket's place on the host it left, so its wait counts in one host's queue only |
| How often | Not within two hours of the ticket's last `placement.moved` |
| What is written | `placement.moved` with `by: "yardd"` and `why: "slot_wait"`. The new and old hosts are handled as above |

First placement counts the same queue: among the connected hosts that could take a ready unmarked ticket, one with a free lane comes first, then the shortest build-slot queue per slot, then the most free lanes, then config order.

Rejected:
- Raising the priority of a ticket whose pull request has been open more than some hours.
  The ticket already ranks first on its host.
  A higher priority would still wait for that host's lane.
- Letting an unparked ticket outrank fresh work for its host's next lane.
  It already does under `placed`, and `outranked` was 16 of the 1,000 hours.
- Keeping a parked ticket's lane until its unpark.
  A park can last days, and a lane held through it does no work.
- A cap on open pull requests.
  The waiting is for lanes, not caused by how many pull requests are open, and a cap also stops work a free host could do.
- Moving at the unpark, with no wait.
  A move costs about 5 minutes of check, and the old host's lane may free sooner than that.

Moved for a host's own work (t-2908).
Ordinary tickets already on a host with work of its own would otherwise keep taking its lanes and build slots for every later fix and check.
"Ordinary", "work of its own" and the hosts covered are as in order.md section 3, "Ordinary work on a host with work of its own":

| Rule | Detail |
|---|---|
| When | A covered host has work of its own of at least the ticket's effective priority waiting for a lane, job slot or build slot (a host check's included). Work only running or ready does not move anyone. There is no wait: `service.lane_wait_move_secs` sets no delay here, and 0, which turns the lane-wait move off, leaves this one on. A launch pause turns it off |
| Which tickets | An open ordinary ticket placed there, claimed or ready, with no host mark, not parked, held or blocked. An active build-slot wait (section 1) does not keep it there: the move ends that wait, keeping its count, and the step runs on the new host. A review worker's slot wait stands, since the move does not change where the review runs. An effective-urgent ticket and a red main's fix are not moved |
| When it moves | Before its next job or check. A running job or check is never stopped: the ticket's pass starts nothing after it, and a later tick moves the ticket |
| Where it goes, saved work | As for a lane wait above: only to a host that would take it now, and only when no work would be given up. With no such host, or no save, it stays and carries on |
| What is written | As for a lane wait, with `why: "own_work"` |
| Moving back | Not while the host has work of its own: order.md section 3 keeps ordinary tickets from being placed or moved there |

UNVERIFIED: that an installation token with `contents` write may push to a ref under `refs/yard/`, and that no workflow starts for it.
No ruleset can target such a ref, and a workflow whose `push` trigger filters on `branches` cannot match it; a workflow with a bare `on: push` is the open case.
Both are settled by hand on the scratch repo before the rule is relied on: push a saved ref with the token, list it with `git/matching-refs/yard/wip/`, and find no run for its commit.

Not yet done: the by-hand check above.
The build of the saved ref could not run it, because it needs the agents App's installation token.
The code saves to the ref, and a worktree made with no local branch starts from it; until this check passes, neither has run against GitHub.

Work a lane cannot do is split at filing.
A ticket whose work needs something no lane has parks, and a role then does the step itself, often in minutes: t-738 asked a lane to hide the owner's running app through System Events, which waits on an Accessibility grant only the owner can give, and t-622 ran on yardd's host when its figures had to come from the Mac.
Each such park costs a lane run and a role's turn.
So whoever files a ticket checks its work against this table first:

| The work needs | At filing |
|---|---|
| macOS, a window, or figures from the Mac | The `host:mac` mark from the start: `yard ticket new --host <name>`, with the refusals of `yard ticket mark` (identities.md section 3). A Mac lane runs in the owner's login session, so it can open windows; yardd's host has no display |
| A step on the keep list: a permission grant such as Accessibility or Screen Recording, sudo on the Mac, a login, hardware, spend | That step is not in the ticket. It goes to the owner on a card. When the lane's part needs the step done first, the ticket is held (`yard ticket hold`) until it is |
| Driving the owner's running app, or reading figures from it | A ticket that gives the app its own way to do it, a flag or a command, so a lane drives a copy it starts itself (t-763) |
| A role's own access: box sudo under a ratified decision, a measurement on a running host | The role does it, and files a ticket only for code that follows from it |
| A person's judgement: does it look right, is it smooth | The lane makes what is judged (a screenshot, a recording, figures) and a Done-when box names it. The judgement goes to the owner on a card |

The test for the filer: every Done-when box is one a lane can check on the host the ticket is marked for.
A box that cannot be written that way marks a split.
A park that turns out to be one of these rows is split the same way by its taker, not unparked with a note.

Rejected:
- Host capabilities (`mac`, `gui`, `owner_present`) in place of the host mark.
  With one Mac, `mac` and `gui` name the same host `host:mac` names, and `owner_present` names a step no lane should wait on.
  Capabilities come back when a second Mac or a second host with a display joins.
- `yardd` refusing a ticket whose text names a keep-list step.
  Tickets that only discuss sudo or a grant would be refused too; the filer's check is the rule.

A park that needs code no lane can write, such as a fix to yard itself, becomes a ticket the role files, with the parked ticket blocked on it.

### Tickets no lane works

Some tickets are worked by roles, not lanes: an eval run, say, whose evidence is the deliverable and which closes with that evidence's pull request (ticket 378).
`yard ticket mark <ticket> run` (a role or admin; it needs `yardd`) marks one, and `run --clear` removes the mark.
Each appends `ticket.run_marked` {`by`, `cleared`}, its own event, so readers of `ticket.marked` keep reading host marks only.
The ticket carries `run_mark`; `yard ticket show` prints `run: closed by hand, no lane` and `GET /api/tickets/<id>` shows `run: true`.

| Rule | Detail |
|---|---|
| Never placed, never given a job | A marked ticket is off the ready list, whatever its blockers or parks. The dispatcher never places it, and `Store::claim`, `admit` and the build gate refuse it, so no pass or job starts: build, fix, review, verify, merge or CI repair |
| Every way a job starts | `yard run <t>`, `yard run --host`, `yard claim` and `yard --direct` are refused too, writing nothing, with "t-N is marked run: roles work it by hand; clear the mark to start a job (`yard ticket mark t-N run --clear`)". The way out for a role is `--clear`, which leaves an event; there is no second door past the mark |
| Setting it | Refused while a job of the ticket is running or pending, naming the job: cancel it first, as with a move. With no such job it is accepted whatever else the ticket holds, and in the same transaction its claim and lane are released, its open wait row ends and it leaves its place on the ready list. A park stays open and on the board; `yard unpark` then records the unpark and starts nothing. The worktree and branch are left as they are |
| Clearing it | `--clear` puts the ticket back on the ready list under the ordinary rules; nothing is restored |
| Closed by hand | `yard ticket close` works on a marked ticket as on any other: the dispatcher's close pass runs, past the mark, but `yard run` is refused even with a close pending. Nothing else closes it |

UNVERIFIED: that a role activation clears a `job_failed` or `ci_failed` park as often as a session in the worktree would.
The measure is in section 5.

### 3a. A ruling on a failed check or a merge conflict

`yard unpark --ruling` on these two parks starts a repair job, not a bare rerun of the check, so the ruling reaches a job that can act on it.
The rule: an unpark that carries a ruling always starts a model job that receives it.
The job's brief names the park it answers (its `seq`, reason, step and `seen`) and holds the ruling's text.
A plain `yard unpark` with no ruling does what it did: the check reruns, or the merge is tried again.
The one thing that takes back a ruled repair still to start is a `yard ticket place <ticket> check` after the ruling: the check runs first, and the ruling stays in the amendments for the repair of a new failure (t-1463, D-1463-1; pipeline.md, "How the position is derived").

| Park | What a ruling starts |
|---|---|
| `job_failed` at the check step, where the local check ran and failed: a repair that changed nothing, or a rerun that failed again after a plain unpark | The check repair, on the job that made the head, with the failed check's log. A rerun that failed again names its own log, so a ruling after it repairs the newest failure |
| `job_failed` at the check step with no failure recorded: the check failed again after its repair, or timed out or ran to no result | The check repair, on the job that made the head, with the park's log. A ruling is never spent on a job with no prompt, so it never reruns the check bare (t-912). A `yard ticket place` at the job's node before the ruled unpark starts the same job (so does the ruled unpark after a placement at `check` made while parked) |
| `merge_conflict`, past the claim | Current main is merged on top of the branch as it stands, an earlier repaired merge included. No reset: a pushed merge is never rewritten or force-pushed. A conflict starts the merge repair; a clean merge starts no repair and goes to the check. A conflict only in `generated` files, whose regenerate command already failed, goes to a fix job with the ruling, the generated paths and the park naming the failed command, not to the command again (t-912) |
| `merge_conflict` at the claim | As a plain unpark: nothing of the ticket is in the worktree, so the claim's merge is tried again |

When the merge finds current main already in the branch (nothing to merge), the ruling still reaches a repair:
- If the park reported a failed check on that head (a repaired merge that failed its check), the check repair starts on the branch as it stands, with the ruling and the park in its brief.
  The check does not run first: it already failed.
- If no check has failed on that head, the check runs first.
  A failure then starts the check repair with the ruling in its brief (the ruled check goes to the repair even on a repaired merge, which a plain check failure there parks on).
  A pass goes on to the next step; if GitHub still reports the PR as conflicting there, the ticket waits and reads it again, and does not park.
- If the check already passed on that head, the check runs again, as above: a failure starts the check repair with the ruling, and a pass goes on to the next step, as above.
  A ruling here never parks `merge_conflict` again.

A PR closed without merging parks `pr_closed` first, as any closed PR does; the owed merge does not run.
The ruling is recorded as a decision either way, so the next job's brief carries it.
The base rerun is unchanged: whether it should compare against the branch's merge base is its own ticket.

A check the host failed, not the change (t-335).
A failed check is not always the change's: a broken tool on the host (t-332's cache server) fails every check, and a repair job then finds nothing to change.
Two rules:

- `yard unpark <ticket> --recheck` on a `job_failed` park at the check step, or a `host_fit` park at that step with `check.failed` standing on the head, runs the ticket's own local check again first, with no repair job.
  A failed host check moves the ticket to that host, where its local check covers the host check (repos.md section 2).
  A pass goes on to push.
  A failure sends the job that made the head to repair it, as a first failure does: it is not parked as a plain unpark's rerun is (a head no build or fix job made gets no repair: its `check.failed` is recorded and it parks, so a ruling on that park starts a fix job, t-711).
  Rerunning a check is a claim that the host, not the change, failed it, so the role makes it explicitly; a plain unpark does what the table above says.
  With `--ruling` (or `--note`) the check still runs first: a pass goes on and the ruling is recorded, unused; a failure starts the repair with the ruling in its brief.
  On any other park `--recheck` is refused, and the refusal names the park's reason and step.
  A lane may not recheck its own ticket.
- A repair job that leaves the head where it was (it says the check passes and changes nothing) is recorded as `check.unchanged`, and the check runs again on that head before the ticket parks.
  A pass goes on to push.
  A failure parks `job_failed` as before, saying the repair changed nothing, with the new check's log and the one the repair was sent; it does not go back to repair, since the repair job just said there was nothing to change.
  This check is part of that repair's round and adds no park of its own; the one park it may end in counts as any park does.

A `group`'s check has no repair job (pipeline.md section 1, "Groups"; D-1738-1).
For it:

- A failed check with no finding open goes to a check-only fix.
  When the check still fails after two in a row, the ticket parks `job_failed` at the check step for the repo's role, `seen` naming the failed tests.
  A passed check, a fix that is a review round, or an unpark starts the count again; a merge of main does not.
  A repaired merge of main and a head no job made end here too, not in `merge_conflict` or a park at once.
- A plain unpark runs the check again on the same head, and a failure goes to a check-only fix, not to a park.
  A ruled unpark starts the fix with the ruling.
- A fix that leaves the head where it was after a failed check, with findings or without, keeps the `check.unchanged` rule above: the check runs once more on that head, a pass goes on, and a failure parks `job_failed` at once, saying the fix changed nothing.
  It does not wait for a second check-only fix.

### 3b. A `workflow_edit` park: sending the change back, and closing the ticket

identities.md gives a `workflow_edit` park one way out: a grant holder pushes the branch and unparks.
Two cases had none.

The change should not be made.
The taker reads the workflow edit and rules that the ticket must not change the workflow, or must change it differently.
Nothing has been pushed, so the unpark is refused today (the remote head is not the park's head), and the ticket can only be closed.

| Unpark of a `workflow_edit` park | The remote branch's head | What happens |
|---|---|---|
| Plain | Equals the head the park recorded | As identities.md: `yardd` records `Pushed` and goes on |
| With `--ruling` | Equals the head the park recorded | As the plain unpark: `yardd` records `Pushed` and goes on. The ruling is recorded as the unpark's reason, never a send-back: the change is already pushed, and a fix job would not undo it. A role that pushed the head unparks in one command, bare or with a ruling (t-1061; t-618 refused this, which left a role no accepted form) |
| With `--ruling` | Is what it was when the ticket parked (nothing pushed) | A fix job starts on the job that made the head, with the ruling and the park's `paths` in its brief. Its commit goes to the local check and then to the push step, which compares again: no workflow change pushes as any head does, and a workflow change parks `workflow_edit` again |
| Plain | Is what it was when the ticket parked | Refused, naming both shas, as today |
| Either | Anything else | Refused, naming the three shas: someone pushed a commit that is not the parked head |

- `push.held` gains `remote`: the remote branch's head as `yardd` read it for the compare, or null when the branch was absent.
  "What it was when the ticket parked" is that value, so the rule survives a restart and sees a push made between the park and the unpark.
  A `push.held` from before this field is read as unknown: a ruling on it is refused, saying to close the ticket or push.
- The branch head is read before opening the write transaction; the park and held push are checked again in the transaction.
  If the ticket's event history changed during the read, the unpark is refused and can be tried again.
  The same applies to a ruling or answer that releases the park and to a held close.
- The table covers a held push.
  On a `workflow_edit` park that `yard ticket close` opened, `yard unpark --ruling` is refused and the park is unchanged: a close has no builder and no branch head to send a change back to.
  The refusal names the two ways on: push the change to `refs/yard/closed/<ticket>`, or `yard park move` the park to a role that can.
  Rejected: a plain unpark, whose save would be refused; and a fix job, which reopens work the close ended.
- A role's bare `yard unpark` of a `workflow_edit` park needs no reason (console-api.md, "A ruling"): it records the push the role made, and is refused while the held head is not on the remote (t-1061).
  A held close's park (below) is exempt only once the close's commit is on `refs/yard/closed/<ticket>`: its unpark checks nothing, so before that a role gives a reason as for any park.
- The ruling may come from any taker.
  It needs no `workflows` token, because it pushes nothing.
  When the owner is the taker, the owner moves the park to a role with the reason, as for any ruling (section 2).
- A branch behind main on a workflow (pipeline.md, "What stays the engine's", `publish`; DECISION-t-1170-1).
  GitHub compares a new branch with main's tip, so a branch that forked before main changed a workflow, and never touched it, is refused without `workflows`, though the blob compare finds no edit of its own (t-1157 parked so, `push.held` with no question).
  Before a first push the push step merges main into such a branch, and a clean merge keeps its reviews (conductor-holes.md section 1).
  A merge that conflicts starts the merge repair that any conflict with main gets, and no push is held (DECISION-t-1456-1, t-1456; this replaces DECISION-t-1170-1 for a conflict).
  A first push GitHub refuses for want of `workflows` on a branch that edits no workflow merges main the same way, though the read before it saw nothing behind.
  A held push parks only when GitHub still refuses once main is in the branch.
  Its `seen` begins "GitHub refuses a new branch that is behind main on <path>; the branch does not edit it."
  and goes on as any held push's, with `push.held`'s `paths` the behind files and no question.
  Rejected: widening any token so the push goes through; the grant stays the only way a workflow change reaches GitHub.
- The fix job is one round on its own grant.
  It does not count against the review's round limit: no review asked for it.
- A `permissions:` question to the owner that the park opened stays in Needs you until answered or withdrawn.
  When a new held head asks a `permissions:` question, or the next push holds no `permissions:` change, `yardd` resolves earlier unanswered questions as withdrawn in the same transaction.
  Approval of the current question is not replaced by later approvals of other held-push `permissions:` questions, but a later non-approval or owner answer recorded in session still replaces it.
  Approval of another question never approves the current one.

Rejected: the taker edits the branch by hand and pushes.
It works, and it is how a holder fixes a one-line mistake.
But a role with no grant cannot push at all, and a role's hand edit skips the local check.

Closing the ticket.
`ticket close` saves the worktree to `refs/yard/closed/<ticket>` before anything is removed (identities.md (Closing a ticket saves its work)).
GitHub refuses a push that adds a workflow change to any ref, that one included, from a token without `workflows`.
So a ticket parked `workflow_edit` could not be closed: the save failed, and the ticket parked `job_failed` for the closer, who cannot fix it.

| Step | Rule |
|---|---|
| Before the save's push | `yardd` runs the push step's compare on the commit to be saved, against the remote branch's head and the base branch |
| No work of its own | When the snapshot tree matches its newest main ancestor, nothing is pushed or named as saved work |
| No workflow change | The save uses current main's versions of workflows the ticket did not change, without moving the branch or worktree, and is pushed |
| A workflow change | `yardd` does not try the push. The ticket parks `workflow_edit` for that reason's taker, with `seen` naming `refs/yard/closed/<ticket>`, the commit and the paths, and the commit kept in `yardd`'s clone as `refs/yard/parked/closed/<ticket>` with the push from there (D-816-1); when the clone could not keep it, `seen` names `yard park bundle` instead. The close request stands |
| The taker's move | Push the commit `seen` names to that ref with a `workflows` token, then `yard unpark`. `yardd` then saves again with its own token, as any retried close does: once the workflow change is on the remote, GitHub accepts a later commit that holds the same change from a token without `workflows`, so the save need not be the commit the taker pushed. An accepted save appends `close.saved` and the close goes on. A refused one leaves the park, with GitHub's message |
| A refusal GitHub gives anyway | A save refused for want of `workflows` that the compare did not foresee parks the same way, with GitHub's message in `seen` |

- A `permissions:` change asks the owner nothing here.
  A ref under `refs/yard/closed/` is not a branch, starts no workflow and merges nowhere.
- Getting the commit.
  The commit a taker must push may exist on the lane's host only: the job-end save was refused for the same reason, and a close's commit holds uncommitted files.
  A role does not run git in a lane's clone (identities.md section 5).
  So `yard park bundle <ticket> --out <file>`, for the taker of a `workflow_edit` park, has the runner write a git bundle holding one ref, the park's commit (the held head, or the close's saved commit), as the push step does for the worker (identities.md section 5).
  The taker fetches the bundle into its own clone and pushes from there.
  The command prints the commit and the ref to push it to.
  This serves the plain `workflow_edit` park too, where the held head has the same problem: a lane on a remote host holds the head in its own clone only, since its wip save is refused too, so the held push's `seen` names `yard park bundle <ticket> --out <file>` before the push and never tells anyone to run git in the lane's worktree (t-822).
  While roles run as `yardd`'s own user, their sessions reach the socket as `admin`, so `admin` may bundle any `workflow_edit` park and `park.bundled` records `admin` with the park's taker beside it; for a role that has a live token bound to a uid of its own, only the taker may (identities.md section 5).
- Seen on the first such close: the push to `refs/yard/closed/` was refused in the words GitHub uses for a branch, and after one push of the change by a holder of `workflows`, the App's push of a later commit holding the same change was accepted.
  Not tried: a later commit that edits the workflow again; a fresh refusal is expected, and parks as the last row says.
- The job-end save to `refs/yard/wip/<branch>` is unchanged: a refused save appends `wip.failed` and the ticket goes on.
  A ticket with a workflow change therefore cannot move hosts until the branch is pushed, which the refused move already says.
- The held head in `yardd`'s clone (D-816-1, t-816).
  When the push step parks `workflow_edit`, `yardd` keeps the held head in its own clone as `refs/yard/parked/<branch>`.
  On a remote worker, the worker sends the head as a git bundle over its connection to `yardd`, which fetches it into that ref; nothing goes to GitHub.
  The park's `seen` names the ref, the head's sha and the push that ends the park: `git -C <yardd's clone> push origin refs/yard/parked/<branch>:refs/heads/<branch>`, run on `yardd`'s host by a role whose credential has `workflows`, then `yard unpark`.
  The path and the refspec in that command are shell-quoted, since a role copies it and a branch name may hold `$(...)`
  or a space.
  `yardd` deletes the ref when the branch is pushed at that head (an approved unpark records `push.done` itself, so the next step after it drops the ref), and when the ticket merges or closes.
  A bundle that leaves out the base branch is tried first; when `yardd`'s clone lacks that base, it fetches the remote's heads and tries the same bundle again, and only then asks for the whole history (a worker message is capped, so that last resort fails on a large repo and appends `parked_save.failed`).
  A close's park (below) keeps its commit the same way, as `refs/yard/parked/closed/<ticket>`, and the taker pushes it to `refs/yard/closed/<ticket>` from `yardd`'s host; `yardd` deletes that ref when the close completes.
  A head that does not reach the clone appends `parked_save.failed` (`commit`, `branch`, `error`) and the park stands, with `seen` naming `yard park bundle` instead.
  Rejected: pushing the head to a ref on GitHub, which GitHub refuses for the same reason it refuses the branch.

Rejected: dropping the workflow paths from the saved commit, always or by a flag on `ticket close`.
Always loses work without anyone choosing to.
A flag would let an install with no grant holder close such a ticket without the owner's push; that install is the temporary one, and the flag would outlive it.

Rejected: keeping the save in `yardd`'s clone only.
A ref on one host is lost with the host, which is what the save is for.

Where roles share `yardd`'s account.
A role's session that runs under `yardd`'s own uid is `admin` to `yardd`, and `admin` never carries `workflows` (identities.md section 5).
On such an install, a role given the grant in config (`may = ["workflows"]`) takes `workflow_edit` parks and makes the pushes above by hand with its own GitHub credential, as identities.md section 5 gives (D-WFP-1).
With no role given it, every `workflow_edit` park goes to the owner, and those pushes are the owner's.
Once each role runs under its own user, `gh-token --workflows` serves the grant and the hand route ends.

### 3c. A ruled move to another model

`yard unpark <ticket> --model <model>` on a park that models.md, section 3, lists takes a ruling too, with `--ruling` or `--ruling-file`.
A role moves a stopped ticket to a stronger model and gives its guidance in one command.
The move is one unpark and one `unparked` event: it pins the model at the parked step, and it records the ruling as a role decision, so the next job's brief carries the ruling as it does from an unpark with no model.
The entry is checked before anything is written.
A model on no list of the parked step is refused with `the list rule`, naming the entries the list holds.
A model of an author's family, where the family rule bars it, is refused with `the family rule`, naming the entries that would work or saying that none can run.
A refused move writes neither the pin nor the ruling.
A move with no ruling is as before.
