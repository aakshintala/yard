# Parks: who takes each one

Status: proposal, 2026-12-03. Changes spec 4.4 ("Any other park gets a lane agent") and the lines listed in "Contract changes". Items marked UNVERIFIED are claims nobody has checked.

## The problem

A park is how the conductor leaves the common path: it stops, writes a `parked` record and waits for `unparked`. Three documents say who acts on it, and they disagree:

| Source | Who takes a park | State |
|---|---|---|
| spec 4.4 | A lane agent, "a model session started to handle a parked ticket", for every park that does not wait on an edge | Not built, not designed |
| roles.md section 1 | The role whose `parks` list holds the reason, through an activation (R5) | Designed, not built; a reason on no list goes to nobody |
| In practice | The build coordinator, who reads `yard status` or the console and unparks by hand | How every park so far was cleared |

A park is a record on the ticket and nothing else: no post, and `yard status` does not list parked tickets (issue #182). A stopped factory looks the same as an idle one.

Yard is sized for a project that merges about 30 tickets a day. At that volume a park nobody hears about is a lane held for hours, and a condition that parks every waiting ticket at once (a GitHub outage, a host that drops off the network) stops the factory until someone unparks each one by hand.

## What this design sets

1. A condition that clears by itself is a wait, never a park (section 1).
2. Every park has one taker, a role, recorded on the park and asked on the board (section 2).
3. There is no lane agent. The taker is a role, and a role sends a lane back to work with `yard unpark --note` (section 3).
4. A park nobody acts on reaches the owner once, after a set time (section 4).

## 1. Waits and parks

The rule for the conductor and for every new failure it learns to see:

| The condition | Is |
|---|---|
| Clears with no change to the ticket, its branch or a decision: a GitHub outage, a rate limit, a host whose worker is not connected, CI still running, a red main | A wait. It holds no build slot, is retried on the dispatcher's tick, and does not count toward `pass_failed` |
| Needs someone to change the ticket, its branch, a document or a decision | A park |

A job that did not finish is retried once before the ticket parks (DECISION-pipeline-3, D-546-1). Two cases share one retry per job kind and commit:

| Case | Rule |
|---|---|
| Ended its turn with no result recorded (`no_result`) | As before: a fresh job with the brief unchanged, plus what the first job left uncommitted |
| Cut short (`cut`): a model job whose supervisor or host went with no end recorded (the job's `exit` is `lost`: a restart, a lost worker), or whose harness process was killed with no result line while its supervisor lived (the record says `cut`) | The same: a fresh job in a new session, even on a `continue` node, with the same brief and the same note about uncommitted work. The note is added on every runner, with the way to end only where jobs end through `yard job end` |

The retry is logged as `job.retried` with the first job's id and its rule. A second cut or no-result on the same commit, in either order, parks `job_failed` as today. A timeout, a stop, a harness that reported an error or a limit, and a check or command job are not cuts and keep their own rules; `check.lost` is unchanged.

Built or filed: a GitHub 5xx or transport error waits (#189); a refused merge waits up to its cap (#189); a host with no connected worker waits (#175); a main whose CI is still running is not red (#164, #171).

A wait has no end, so one that lasts needs a voice. `yardd` keeps one record per condition, not per ticket: `github`, `host:<name>`, `main:<repo>` and `ci:<repo>`, a host's guards, `host:<name>:disk` and `host:<name>:memory` (repos.md section 5), and `host:<name>:harness`, a ticket marked for the host whose step has no harness entry the host can run (D-164-1). While the host's worker is not connected, the wait ends on the tick its ticket loses the host mark or a `not-harness` mark it waited under, which `yardd` reads from its own state, but sends no harness alert, since entries cannot be read: worker.md's alert that the host is down is the voice (D-164-2, D-341-1). The first three open when the first pass waits on them. `ci:<repo>` opens when a ticket of the repo has waited on one head's checks for `[waits] ci_minutes` (default 60), counted from the step that began the wait, not from the push, since CI running for less than that is the common path; it closes when no ticket of the repo is past that time.

| Rule | Detail |
|---|---|
| Opened | When the first pass waits on the condition. A `host:<name>` condition counts every open ticket placed on the host, whether or not its claim is live; a `main:<repo>` condition counts the tickets the red main actually holds: those held at their merge and those waiting `main_red` (order.md section 4), not the ticket marked as main's fix, nor one blocked for another reason. A red main holds no start, so a start is not in the set. The count, the alert's ticket total and the `yard status` row all use that set, since the total is what the urgency of the fix rests on |
| Alert | One `alert` post to the condition's role once it has been open `[waits] alert_after_minutes` (default 30; `ci:<repo>` alerts when it opens): switchyard for `github` and `ci:<repo>`, flywheel for `main:<repo>`, and the role `[alerts] host` names for `host:<name>:disk`, `host:<name>:memory` and `host:<name>:harness`. `host:<name>` raises no alert of its own: worker.md section 5's alert that the host is down, raised after `host_alert_secs` and sent to `[alerts] host`, is the one alert for a dead host (D-341-1). The `github` alert goes to flywheel as well, which paces lanes through an outage. The post lists how many tickets wait on it; a `main:<repo>` alert names each failed check, its run and the platform it runs on, and a `ci:<repo>` alert the runs that are stuck. An alert that names them waits until `yardd` has read them: a failed read is tried again at the next tick or pass, and the alert is posted once, with them. A brief names a red main's failed checks whether or not a condition is open. It is not repeated |
| Closed | When a pass that waited on it gets past it (a `github` or `github:<repo>` outage ends when one of its holders' passes gets past it, since GitHub has then answered); a ticket that is parked or closed no longer waits, so it stops holding any condition at the next tick; for `ci:<repo>`, when no ticket of the repo is still past the threshold, so the last one to clear closes it, not the first. A condition that closes before its alert posts nothing. One that closes after it has `yardd` close the alert's topic with a `closed` post saying it cleared and after how long. An `alert` from `yardd` to a role is the root of a topic (console-api.md Amendment 15), so the role can reply on it; `yardd` closes it when the condition ends, so nothing is left open |
| Shown | `yard status` and `GET /api/status` list open conditions with their age and ticket count |

Two more conditions alert a role, once per condition, closed with the clearing line when they end. A GitHub outage on one repo is `github:<repo>`, and alerts the role `[alerts] github_repo` names after `[waits] alert_after_minutes`. A required check queued over an hour is `ci-queued:<repo>`; it alerts the role `[alerts] ci_queued` names, beside the `ci:<repo>` alert. Neither goes to `owner` unless console-api.md Amendment 15 sends it on. A stored row under the outage's old name is read as `github:<repo>`; no migration rewrites it.

A red main that lasts is work, not waiting. The `main:<repo>` alert is flywheel's cue to file the ticket that fixes main, with the check and run from the alert; tickets go on waiting until main is green or the repo's `main_checks` (repos.md) stop counting that check.

Rejected: a park after a wait has lasted too long. It turns one outage into one park per waiting ticket, each needing an unpark, which is the failure this section removes.

## 2. Every park has one taker

The `parked` event gains `for`: who takes it, a role in every case but the one the table marks. The conductor does not choose it; the store call that appends `parked` fills it from the table below, so every park, whoever writes it, has one.

| Reason | Taker | Why that role |
|---|---|---|
| `questions` | The role that filed the ticket; surveyor when no role did | The filer knows what was meant |
| `question` (pipeline.md, P3) | By the question's `kind`: `design` surveyor, `process` flywheel, `tools` switchyard | The role that owns the kind of answer. `yard park move` hands it on when it is another's |
| `spec_gap` (review-rounds.md) | The role that filed the ticket; when no role did, the repo's `import.triage` role, and surveyor when that is unset | The same |
| `surveyor` (records from before review-rounds.md) | surveyor | |
| `no_ci_job` (review-rounds.md) | surveyor | Waiving a proof is a judgement about the ticket |
| `cause_not_found` (review-rounds.md) | surveyor | Whether to rule on the cause, diagnose again or close is a judgement about the ticket |
| `pr_closed` | surveyor | Whether the ticket still stands |
| `nothing_built` (#124) | surveyor | The ticket is done already, or says too little to build |
| `job_failed` | flywheel | A lane that cannot go on |
| `finding_stuck` (review-rounds.md, #141) | flywheel | A finding two verifies left open: the lane cannot go on |
| `ci_failed` | flywheel | The same |
| `merge_conflict` | flywheel | A merge repair failed: the job failed, left uncommitted changes, made no merge commit or left markers, or the repaired merge fails the local check after the one repair it sends the lane's last build or fix (D-241-1); `seen` names the way. Or the conflict was at the claim step, the one place that gets no repair (contracts.md, Conductor). Every conflict elsewhere is repaired, with no cap; the taker also gets a `report` at a ticket's third repair and every third after |
| `merge_refused` | flywheel | |
| `head_moved` | flywheel | Someone pushed to the lane's branch |
| `round_limit` | flywheel | A brake |
| `no_progress` | flywheel | A brake |
| `branch_missing` (move.md section 4) | flywheel | The ticket's branch is gone from the remote. `seen` names it; the taker pushes it back and unparks, or closes the ticket |
| `spend.stopped` | flywheel | A brake: the ticket's cost passed eight times the upper median cost of its repo's merged tickets of the same effective tier, or of all its repo's merged tickets when fewer than 3 share its tier (`median_of` `tier` or `all`, `median_tier` naming the tier; D-547-1). It catches a ticket costing far more than its peers; a ticket that keeps looping parks through `round_limit` and `no_progress`. A job with no cost recorded counts at the median cost of the repo's jobs of its step and the tier it ran under, else of its step, else $0; the payload's `estimated_jobs` and `jobs_at_zero` count those jobs (models.md section 3). The record is `spend.stopped`, not `parked`; it gets a taker and a topic the same way |
| `stopped` (console-api.md, the stop-lane button) | flywheel | Someone stopped the job by hand; `seen` names who. A role whose `parks` list holds `stopped` takes it, as for any reason; with none, flywheel. The stop's `report` goes to the same role, and none is sent when that role is the stopper |
| `ci_missing` | switchyard | CI did not start: tooling. `seen` says why, below |
| `environment` (review-rounds.md) | switchyard | The host or a tool failed, not the change |
| `denied` | switchyard | A guard refused a command the job needed. Rules below |
| `pass_failed` | switchyard | The conductor itself failed three times: a defect in yard or its host |
| `host_lost` (worker.md) | switchyard | A host failed, not the change: `yard host forget` gave up the host the ticket was placed on, and its worktree with it |
| `ready_failed` (move.md, "Draft pull requests") | switchyard | GitHub would not mark a draft PR ready at the merge step: it refused (403, 404, 422), or an error that may clear failed again after one retry. `seen` holds GitHub's status and message. Usually the App's installation lacks `pull_requests: write`, which `yard doctor` reports; widening it is the owner's |
| `workflow_edit` (identities.md) | The first role in config order that holds the `workflows` grant; `owner` when none does | Only a holder can push the change; with no holder, only the owner can |

Three reasons get more than a taker:

| Reason | Rule |
|---|---|
| `ci_missing` | Before parking, the conductor reads why no check exists on the head. A PR that conflicts with its base parks `merge_conflict`, as today. Otherwise `seen` is one of `no workflow run was created for <sha>` or `every changed path is ignored by the workflows`, so switchyard can pass the second to surveyor in one move. The second is said only when every workflow's `paths` or `paths-ignore` filter is read and drops every path the branch changes; a filter that lets one path through, a workflow with an unfiltered trigger, or a file the conductor cannot read all give the first |
| `environment` | A job's result may say the host or a tool stopped it, with the evidence (the result block gains `blocked: {kind: "environment", text}`), and a verify may give a finding the cause `environment` (review-rounds.md). Either parks here with no fix round. A plain `yard unpark` after the repair runs the step again; for a merge repair that is a new merge of main and a new fix job, since the worktree is put back at the head before and the park ends the repair, as `merge_conflict` does |
| `denied` | A job's result may say a guard refused a command (`blocked: {kind: "denied", command, text}`); the park's `seen` records the `command`. The taker changes the brief, rules that the job does not need the command, or, when the refusal is wrong and the command is not kept for the owner, overrides it (identities.md section 1 and ticket 18). An override is a team decision on the ticket, recorded by one role and ratified by another (never a lane, never itself), whose text holds the park's recorded command byte for byte; it covers that refusal and the same command refused again on the same ticket, word for word, and never a kind of command. `yard unpark <ticket> --override --decision <D-ticket-n>` is accepted only when such a decision exists, and is refused otherwise, naming what is missing: a decision on another ticket, an unratified or self-ratified one, a ratifier who is not a role, a text that differs from the command by a byte. yardd checks the command on the park record, never one the caller gives. The job's next brief carries the decision, its ratification and the command, and tells the job to run that command once, word for word. Refused again by the job told to retry it, the ticket parks `denied` again with `refused_twice: true`; that park takes only `--override --ran` from a role, since the one retry is spent: a bare `yard unpark` and `yard unpark --ruling` are refused too, and the owner's own unpark is not. A later job refused the same command is a first refusal again. Under the same decision, the role that made it or the one that ratified it may then do what the command would have done, itself, when its own standing instructions allow it to run a command another session was refused (where they do not, the park is moved to the owner): a push of the ticket's own branch or wip ref that is not forced, after reading the diff, changing no workflow file; `gh pr create`, `gh pr ready` or `gh pr comment` on the ticket's own PR, with any body file read first; or a `yard` command. Never a merge, a `git fetch` (that goes to the job's retry or the owner), a build, a test, a script or anything else that runs code the job wrote, a kill, or a read or write outside the worktree; any other command goes to the owner. The role never runs anything with the lane's worktree or clone as its directory or git directory (section 3's isolation rule in identities.md): a push is made from the role's own clone, fetching the commit by hash from `refs/yard/wip/<branch>` and pushing that hash to the ticket's branch; the `gh` and `yard` commands are run word for word from outside the worktree, with absolute paths. `yard unpark <ticket> --override --decision <D> --ran [--ran-as <text>]` then records `override.ran` {`command`, `ran` (what the role ran, from `--ran-as`, when a push from its own clone differs from the job's words; recorded as given, never checked), `by`, `decision`} before `unparked`, and the job goes on without running it; the `unparked` carries the override, so the next brief says which role ran the command and tells the job not to run it. A role may take this path at the first refusal when the job has no way to run the command. yardd accepts `--ran` only from the decider or the ratifier and only for what it can check exactly (D-142-1): one simple command (no `&&`, `\|\|`, `;`, `\|`, `&`, backticks, `$(`, redirects or `cd`, and no `$`, `~`, `*`, `?`, `[`, `{`, `(`, `!` or word-initial `#` outside single quotes: the shell would build arguments yardd cannot see) that is a `git push` to the ticket's repo's remote (`origin`) of exactly one refspec to the ticket's branch or wip ref, with no option but `-u`, `--set-upstream`, `-q`, `--quiet`, `-v`, `--verbose`, `--porcelain` and `--no-recurse-submodules`, spelled exactly (so never `-f`, `--force`, `--force-with-lease`, `--mirror`, `--delete`, `--all`, `--tags`, `--follow-tags` or `--recurse-submodules`, which can add refs) and no `+` refspec, and whose commits (committed ones only: an uncommitted file is not pushed) (those of the refspec's source that main lacks, each read on its own) yardd can read and none change a `.github/workflows/` file; or `gh pr create --head <the ticket's branch>`, `gh pr ready` or `gh pr comment` naming the ticket's PR or branch, with `--repo` or `-R` naming the ticket's repo (required: without it gh takes the repository of the role's own directory, which yardd cannot see), and with options spelled exactly, `--flag value` or `--flag=value` (a value joined to a short flag, `-Hx`, or a cluster, `-dRx`, is refused). Everything else it refuses, and the role files a card for the owner. When the role is refused too, that is final: the park is moved to the owner with the command and both refusals. The second false refusal of the same command by the same guard, on any ticket, files a ticket on the guard; the acting role files it (yardd records the refusal line verbatim and matches nothing across tickets). An override is never: the command reworded, split or wrapped to get past the guard; a command kept for the owner; a command run for the job with no ratified decision naming it; an edit that makes the guard allow more, which is the owner's. Making a guard refuse more is a role's. A command only the owner may allow becomes a `question` to the owner from the taker. Jobs do not push; the conductor does (contracts.md), so a refused push is usually a brief that should not have asked for one |

Overriding a `denied` park. `yardd` checks only what it can check exactly, and refuses when it cannot check. The rest of the rule is policy for the roles, in the `denied` row above and identities.md ticket 18.

| Rule | Detail |
|---|---|
| The decision | `--override --decision <D-name>` is required. `yardd` accepts it only when the decision is recorded on this ticket, is ratified by a role other than the one that recorded it (never a lane), and its text contains the park's recorded `command` byte for byte. A park with no recorded `command`, or an empty one, takes no override: an empty string is in every text. The command checked is the one on the park record, never one the caller supplies. There is no lookup of the newest matching decision and no structured field for the command |
| Refused twice | "Twice" is twice in a row for one job's command. A later job on the ticket refused the same command is a first refusal again and may use the same decision. A `refused_twice` park accepts only `--override --ran`; a plain `--override` is refused, since the one retry is spent |
| The guard | `yardd` records the second refusal with the refusal line verbatim and does nothing more: it does not match guards across tickets or map a guard to a repo. The acting role files the ticket on the guard |
| `--ran` | `yardd` reads the park's recorded command and refuses it unless it is one simple command: no `&&`, `\|\|`, `;`, `\|`, `&`, backticks, `$(`, redirects or `cd`. Then by its argv: `git push` only to the ticket's branch or `refs/yard/wip/<branch>`, on the ticket's repo's remote, with exactly one refspec and no `-f`, `--force`, `--force-with-lease`, `--mirror`, `--delete`, `--all`, `--tags` or `+` refspec, and refused when the commits to be pushed (those of the refspec's source that main lacks, each read on its own, so an edit a later commit reverts is seen) touch `.github/workflows/` or when `yardd` cannot read those commits to check; `gh pr create`, `ready` or `comment` only for the ticket's own branch or pull request, in the ticket's repo, with a `-R` or `--repo` naming the ticket's repo required (gh otherwise takes the repository of the role's own directory, which `yardd` cannot see) and one naming another repo refused. Every other command is refused. This is narrower than the rule the roles work under, on purpose: `yardd` allows what it can verify, and a role files a card for the rest. `--ran` records which role ran it, and is never recorded or shown as an owner answer |

How a job says it. The briefs that end with a `STATUS:` line (`build.md`, `fix.md`, `merge.md`, `check-repair.md`, `diagnose.md`) gain, word for word:

Amended by pipeline.md, P3: an author job now ends through `yard job end`, and these become the `blocked` field of its form, of kind `environment` or `denied` with `details`, and for `denied` `command`, `cwd` and `refused`, each required. The text below is the form it replaced.

> If the host or a tool stopped you and the change is not the cause (a command killed for memory, a full disk, a service that is down, a missing program), end with `STATUS: BLOCKED environment: <what failed, with the command and its last error line>`.
> If a permission guard refused a command you need, do not try another way to run it. End with `STATUS: BLOCKED denied: <the exact command> | cwd: <the directory it ran in> | refused by: <the refusal line, word for word>`.

The conductor reads the first word after `BLOCKED`: `environment:` or `denied:` gives the `blocked` result of that kind, with the rest of the line as `text`. A `denied:` line is split on the labelled markers ` | cwd: ` and ` | refused by: `, at the last occurrence of each, so a pipe inside the command survives, into `command`, `cwd` and `refused`. A `denied:` line missing a part parks `denied` with the whole line in `text` and the parts it did give; it never falls to `job_failed`. Any other `STATUS: BLOCKED` line is a failed job, as today.

What the conductor adds. The taker should not have to ask, so the park's `seen` also carries what yard already knows: the host, the job's id, its model with the family and provider the job's row records, the worktree path, the head and the job log's path. The job row does not record the harness (config's `harness` is read by the `not-harness` mark only, move.md section 9), so `seen` names none until it does. An `environment` park adds a reading of the host that ran the job, taken by that host when the job's result is read, not by yardd: available memory, free swap, and free disk on the filesystem of the lane worktrees. A worker's reading is the worker's; a result from a host that sends none says `not read`. A build killed for memory prints no error of its own, and the reading is then the only evidence. An `environment` park raised by a verify finding has a `seen` of one line per finding in `spec_gap`'s form (review-rounds.md section 1d), then all of the above: the host, the verify job's id, its model with family and provider, the worktree path, the head, the job log's path and the host reading. The taker, switchyard, does not have to search the store for the machine or the log (D-157-1).

When the owner is the taker. A `workflow_edit` park with no grant holder, and any park moved to `owner`, has its topic on the console like every topic the owner owes. Two console writes end it, both signed (identities.md section 4):

| Write | Effect |
|---|---|
| `POST /api/tickets/{id}/unpark` with `{"note": "..."}` or `{}` | `yard unpark` by `owner`, with the note when given |
| `POST /api/tickets/{id}/park-move` with `{"to": "<role>", "why": "..."}` | `yard park move` by `owner` |

A reply in the topic is a session write, as for any topic. A ruling, a new ticket body or a model choice stays a role's: the owner who wants one moves the park to the role with the reason.

The table is the default. A role's `parks` list in config (roles.md section 1) moves a reason to that role; when two roles list one reason, config load fails naming both. So a reason is never on no list and never on two.

When `parked` is appended, in the same transaction, `yardd` opens a topic to the taker:

| Field | Value |
|---|---|
| Kind | `park`, a new post kind, from `yardd` to the taker |
| Headline and body | A card by console-api.md Amendment (14), for every taker: the first line "<Title> (<id>) is stopped: <the reason's headline>", then whom it waits on. To the owner it adds who moved it, why and when, and the two controls "Let it continue" (the unpark write) and "Hand to a role" (the park-move write), each with its effect; to a role it says "Nothing is needed from you: <role> has it." |
| Detail | `posts.detail`, under "Show the detail": the ticket's id, the reason, the step, `seen`, the log paths, how many times this ticket has parked with this reason, who moved it and why, and the commands that end it (`yard unpark`, `yard answer`, `yard settle`, `yard close`). A reply saying `seen` changed carries the new `seen` in its detail. `yard ticket show` and `yard read` print the body, a blank line, then the detail |
| Owes | The taker, until the ticket is unparked or closed, whoever replies in the topic |
| Closed | By `yardd`, in the transaction that appends `unparked` or `close.requested`, with a `closed` post naming who did it; or when the park moves or parks again with another reason, or when the ticket closes. `yard settle` appends `unparked` when it leaves no open finding on a `round_limit` or `surveyor` park, or no stuck finding on a `finding_stuck` park (D-129-1), or no unanswered `spec_gap` finding on a `spec_gap` park; it releases no other park and no `spend.stopped`. No other close is accepted, `yard close` included, and the socket refuses `yard close --by yardd` |

So the board's "who owes" answers "what is stuck and on whom" with no new view, and a role's activation on a park (roles.md R5) has a topic as its subject from the start. Before R5 is built, the topic reaches a long role session through `yard wait`, like any post.

`yard status` lists parked tickets with reason, taker and age (#182). `parked` keeps its meaning, the ids this host holds; a new key `parks` lists every parked ticket as `{ticket, reason, taker, since}`. `GET /api/status` returns the whole `yard status` payload, to a signed-in session only (D-45-1).

Backfill: the migration that adds the `park` kind gives every ticket that is stopped (its last `parked` or `spend.stopped` has no `unparked` or `close.requested` after it, so a later ack or tier change leaves it stopped, as the dispatcher reads it) a taker by the default table (`filed_by` where the table says so, surveyor when it is NULL) and an open `park` topic whose body carries the step, `seen`, logs, count and commands as park topics did before `posts.detail` (such a topic is drawn as written; no migration moves its fields to a detail), so every park has a taker and something for `unparked` to close (D-45-1). The migration cannot read the config, so the first open that has it sets each backfilled topic's taker from the roles' `parks` lists and the `workflows` grant (`workflow_edit` goes to the first holder, or to `owner` with none).

A second `parked` with the same reason while the park's topic is open keeps the topic and the taker; when `seen` changed, the new `seen` is posted as a reply in it. A different reason closes the topic and opens a new one, taker recomputed. A role whose `parks` list changed in between uses `yard park move` (D-45-1). A `park.moved` event changes who takes the park, not what the ticket last did: every check that the last record is a given park (`yard answer`, `yard settle`, `yard adopt`, a lane's own unpark, the status group) looks past it. `since` is the time of the first of the run of `parked` events with the reason the park has now, so a repeat does not reset the age.

Rejected: an `alert` to flywheel for every park (the first form of #182). Flywheel would forward most of them, and the board would not show who owes. Rejected: the conductor choosing the taker. The routing would then be code in each step, and a new park reason could ship with none.

## 3. No lane agent

Spec 4.4 gave every park that does not wait on an edge to a lane agent: a model session that "repairs the situation and reruns the conductor, or escalates to the roles". It is removed, with its glossary line.

Why:
- A repair that recurs and is mechanical belongs in the conductor (spec 4.4's own rule), and the ones seen so far went there: a merge conflict goes back to the lane (every time, once conductor-holes.md ticket H4 is built), a failed check merges main before a rerun, a job that never reached a model is started again.
- What is left after those is judgement: is the ticket still wanted, is the finding right, is the tool broken. That is a role's work, and a role already has the ticket's history, its decisions and its lessons in its brief. A lane agent would start with none of them.
- A session whose task is "repair whatever is wrong" has no done-when and no check, which is the kind of job that runs long (review-rounds.md, Evidence).

What a role does with a park, all of it existing commands:

| Move | Command |
|---|---|
| Send the lane back with guidance | `yard unpark <ticket> --note <text>` (#109): the note reaches the next job's brief and the PR body |
| Settle a question or a finding | `yard answer` (releases a `questions` park), `yard settle` (releases a `round_limit` or `surveyor` park when no open finding is left, a `finding_stuck` park when no stuck finding is left, a `spec_gap` park when no unanswered `spec_gap` finding is left), `yard unpark --ruling` |
| Send the lane to repair with a ruling | `yard unpark <ticket> --ruling <text>` on a park where a check ran and failed, or on a `merge_conflict` park; section 3a says what runs. A plain `yard unpark` runs as before |
| Run a failed check again: the host failed it, not the change | `yard unpark <ticket> --recheck`, with or without `--ruling`, on a `job_failed` park at the check step: the check runs again before any repair; a pass goes on to push, a failure sends the lane to repair. Refused on any other park, naming its reason and step. Section 3a |
| Lift a brake | `yard unpark` for `round_limit`, `spend.stopped` and `no_progress`. An unpark of a `round_limit` park is the acknowledgement: the ticket runs its next round, and every later one, with no `yard ack` (`yard ack` alone leaves the ticket stopped) |
| Give up | `yard close` |
| Change what the ticket says | `yard unpark --ruling <text> --body <file>` (review-rounds.md section 1g) |
| Hand it to another role | `yard park move <ticket> --to <role> --why <text>`: appends `park.moved`, closes the park's topic with a `closed` post from `yardd` that names the new taker and the reason, and opens a new `park` topic to that role whose body adds the old topic's id. A topic stays between two names, as the board requires |

Rules for every taker:

| Rule | Detail |
|---|---|
| Unparking sets no order | `yard unpark` returns the ticket to the ready list. When it runs, and where, stays the dispatcher's and the roles' (`yard caps`, priorities) |
| The park is a lane's only way to ask | A job asks through its result (a question, `blocked`), which parks. A role answers on the park's topic or with the commands above, never by another channel, so the answer is in the record the next job's brief is built from |

What a role does to a ticket that is not parked. A job is one run with one brief, so nothing reaches it mid-run; these act between jobs:

| Move | Command |
|---|---|
| Leave guidance for the next job | `yard note <ticket> --text <text> [--replaces <note>]`: a `ticket` decision post (roles.md section 2b), so it is in every later brief's Amendments. It is addressed to the ticket's taker when the ticket is parked, and otherwise to the caller's own role, so nobody is woken. `--replaces` withdraws an earlier note that was wrong, and briefs then leave the withdrawn one out |
| Stop a job that is going wrong | `yard job cancel <ticket> --why <text>` (another name for `yard job stop`), then a note; the ticket parks `stopped` for flywheel (or the role whose `parks` list holds `stopped`), which gets a `report` with the reason unless it stopped the job itself |
| Run it on another host | `yard ticket mark <ticket> host:<name>` (identities.md section 3), the command that already sets the mark. On a ticket not yet placed that is all it takes. A placed ticket runs only on the host its `placed` event names (worker.md section 5), so the mark then moves the placement, by the rules below |
| Hold it for another ticket or PR | `yard ticket block <ticket> --on <ticket>`: a blocker edge, removed with `--remove`. A hold that is a guess is still an edge, with the reason in a note |

Saving work after each job. A commit that exists on one host only is lost when that host is, and cannot follow the ticket to another. Pushing the lane's branch after every job would fix that and start a CI run each time, on a repo whose CI takes most of an hour. So:

| Rule | Detail |
|---|---|
| Where it goes | After every job, whatever its end (succeeded, failed, stopped, timed out), the conductor pushes the work to `refs/yard/wip/<branch>`. A ref outside `refs/heads/` and `refs/tags/` is not a branch: it moves no PR and starts no workflow |
| Uncommitted work | A job that ends with a dirty worktree and no commit by the conductor (a failed or stopped job) has its files saved too: the conductor writes the worktree's tree, untracked files included and ignored files left out, as one commit on top of the head, through a temporary index that starts from the worktree's own (so a file the job force-added past `.gitignore` is kept), and pushes that. A succeeded build or fix is saved after the conductor commits what it left, so the saved commit is the one `build.done` or `fix.done` records. The worktree, its index and the branch do not move |
| Starting from a saved commit | A job on another host checks out the last real commit and lays the saved tree over it as uncommitted changes, so the lane sees what the last job left. The worktree is made beside its path and moved into place once the files are over it, so a crash never leaves the real path half restored. This applies whether or not the host already has the ticket's local branch, an imported ticket's branch (made from the remote one before the worktree) included; the saved head must descend from the local branch and from the remote branch it pushes to |
| The branch | Pushed at the push step only, after the local check, as today. CI runs once per checked head |
| Who reads the saved ref | A job that starts on another host, and the re-rooting of worker.md section 7. A clone does not bring such a ref, so the runner fetches `refs/yard/wip/<branch>` by name. It starts from the saved head when that descends from the branch's head, and from the branch's head otherwise: ancestry decides, not dates |
| A save is proved, not assumed | After a push that succeeds the conductor appends `wip.saved` with the commit it pushed. A push that fails appends `wip.failed` with git's error, is not a job failure, and the ticket goes on. The record goes in the same transaction as the job's end and its outcome (contracts.md, Conductor rule 11), so a job whose outcome could not be written stays unfinished and is adopted, not run again; a build or fix whose commit fails is saved as dirty work and left unfinished. A save commit is told from an ordinary commit with the same subject by a `Yard-Wip: saved` trailer and its single parent. A crash between the push and the record leaves neither, which reads as not saved. One known cause of a failed push: an App token without the `workflows` permission is refused any push whose commits touch `.github/workflows/`, to any ref |
| Who can read it | Anyone who can read the repo, as with a pushed branch. A saved head can hold half-finished work |
| Name | The ref is named for the ticket's own branch (`yard/t-<id>`), not for an imported remote branch it tracks |
| Removed | With the remote branch, after merge or close: the ref under the ticket's own branch name is deleted, whichever remote branch was |

Moving a placed ticket. Today nothing moves one: a lapsed claim never sends a lane elsewhere, so that two hosts cannot work one ticket. A role's mark is the one thing that does:

| Rule | Detail |
|---|---|
| When it is allowed | The ticket has no job running or pending, parked or not (D-199-1). A role that wants to move a running ticket cancels its job first (`yard job cancel`). A ticket parked `workflow_edit` (a held push or a held close) is not moved: the commit it holds is on the old host, and the refusal names `yard park bundle`. Moving a ticket parked `environment` to a host that can build it is the main use |
| What is written | `placement.moved` (`from`, `to`, `by`, `saved`) in the same transaction that sets the mark and releases the old host's claim. `admit` reads the newest of `placed` and `placement.moved`. `saved` is the saved commit the new host may start from, or `none` when no job of the ticket has ended. With `--from-branch` it is what the record shows saved, read from the record alone (D-396-1): `branch` when the ticket's branch was pushed (a `push.done` or `head.adopted`, or an imported ticket's own branch); else the commit of the newest `wip.saved`, even one older than the last job; else `none`. A move that gives work up carries `after_job`, the last job it gave up. In every case the old host's worktree is no longer the ticket's |
| A parked ticket | The move does not end the park: it stays open with its taker and its topic, which gets one line, "Moved from <from> to <to> by <who>". The unpark then runs the next job on the new host |
| Unsaved work | The move goes ahead only when a `wip.saved` follows the ticket's last job's end in the record. Anything else, a `wip.failed`, no record at all, or a `wip.saved` older than the last job, means the saved ref may be stale, and the move is refused saying so. "No record at all" refuses only when a job has ended and left nothing: when no job of the ticket has ended, the move goes ahead without `--from-branch`, and `placement.moved` records `saved: "none"`. The test is what the record shows, because the old host may be down and cannot be asked. `--from-branch` gives up the unsaved work, not work the record shows saved. With the branch pushed, the move records `branch` and starts from the branch's head: until a `wip.saved` follows that move, the new host does not read the wip ref, and its local ticket branch, if it kept one, is reset to the branch's head, so unpublished commits on it are dropped. A later move with no save between records `branch` again, so a save from before the give-up is never valid again. With nothing pushed, the move records the newest `wip.saved` commit, and the new host starts from that commit itself, not from the wip ref, which a save the record never saw (a push that reported failure, an event not committed) may have moved past it: only the later jobs' unsaved work is lost. With no save either, it records `none`, and the new host starts fresh from the branch's initial base and does not park (t-396). Each of these holds only while no job has ended since: the move carries `after_job`, the last job it gave up, a later move with no job ended between records the same start again with no `--from-branch`, and a job after that needs its own `wip.saved` or `--from-branch` |
| The old host | Its worktree is no longer the ticket's. The worker removes it when it next registers, for every ticket moved off that host and not placed on it now (the ticket is not closed), and a job it reports for the ticket after the move is stopped and its result dropped. A ticket moved back to a host that holds such a worktree has it removed before the pass re-roots it, so it never runs against the old files |
| The new host | Makes its worktree from the saved head, as below. A move that gave work up (`after_job`) resets a local ticket branch the host kept from an earlier stay to the start the move recorded (the saved commit, or the branch's head), and drops it for `saved: "none"` with nothing pushed, so the work given up never comes back with a move away and back. A ticket moved with `saved: "none"` has no work to restore: with no branch pushed either, its worktree starts fresh from the branch's initial base and the ticket does not park |
| Two moves at once | The source is read again inside the move's transaction. A move whose source is no longer the ticket's placement is refused, writes nothing and leaves the other move's claim alone |

UNVERIFIED: that an installation token with `contents` write may push to a ref under `refs/yard/`, and that no workflow starts for it. No ruleset can target such a ref, and a workflow whose `push` trigger filters on `branches` cannot match it; a workflow with a bare `on: push` is the open case. P5 settles both by hand on the scratch repo before the rule is relied on: push a saved ref with the token, list it with `git/matching-refs/yard/wip/`, and find no run for its commit.

Not yet done: the by-hand check above. P5's build could not run it, because it needs the agents App's installation token. The code saves to the ref, and a worktree made with no local branch starts from it; until this check passes, neither has run against GitHub.

A ticket that can run only on some hosts is not a park: it carries the `host:<name>` mark from the start, set by whoever files it or by flywheel.

A park that needs code no lane can write, such as a fix to yard itself, becomes a ticket the role files, with the parked ticket blocked on it.

### Tickets no lane works

Some tickets are worked by roles, not lanes: an eval run, say, whose evidence is the deliverable and which closes with that evidence's pull request (ticket 378). `yard ticket mark <ticket> run` (a role or admin; it needs `yardd`) marks one, and `run --clear` removes the mark. Each appends `ticket.run_marked` {`by`, `cleared`}, its own event, so readers of `ticket.marked` keep reading host marks only. The ticket carries `run_mark`; `yard ticket show` prints `run: closed by hand, no lane` and `GET /api/tickets/<id>` shows `run: true`.

| Rule | Detail |
|---|---|
| Never placed, never given a job | A marked ticket is off the ready list, whatever its blockers or parks. The dispatcher never places it, and `Store::claim`, `admit` and the build gate refuse it, so no pass or job starts: build, fix, review, verify, merge or CI repair |
| Every way a job starts | `yard run <t>`, `yard run --host`, `yard claim` and `yard --direct` are refused too, writing nothing, with "t-N is marked run: roles work it by hand; clear the mark to start a job (`yard ticket mark t-N run --clear`)". The way out for a role is `--clear`, which leaves an event; there is no second door past the mark (D-378-1) |
| Setting it | Refused while a job of the ticket is running or pending, naming the job: cancel it first, as with a move. With no such job it is accepted whatever else the ticket holds, and in the same transaction its claim and lane are released, its open wait row ends and it leaves its place on the ready list. A park stays open and on the board; `yard unpark` then records the unpark and starts nothing. The worktree and branch are left as they are |
| Clearing it | `--clear` puts the ticket back on the ready list under the ordinary rules; nothing is restored |
| Closed by hand | `yard ticket close` works on a marked ticket as on any other: the dispatcher's close pass runs, past the mark, but `yard run` is refused even with a close pending. Nothing else closes it |

UNVERIFIED: that a role activation clears a `job_failed` or `ci_failed` park as often as a session in the worktree would. The measure is in section 5.

### 3a. A ruling on a failed check or a merge conflict (D-239-1, D-239-2, D-239-4)

`yard unpark --ruling` on these two parks starts a repair job, not a bare rerun of the check, so the ruling reaches a job that can act on it. The job's brief names the park it answers (its `seq`, reason, step and `seen`) and holds the ruling's text. A plain `yard unpark` with no ruling does what it did: the check reruns, or the merge is tried again.

| Park | What a ruling starts |
|---|---|
| `job_failed` at the check step, where the local check ran and failed: a repair that changed nothing, or a rerun that failed again after a plain unpark | The check repair, on the job that made the head, with the failed check's log. A rerun that failed again names its own log, so a ruling after it repairs the newest failure |
| `job_failed` at the check step, where the check was lost, timed out or never ran (no failed log) | The check runs again, as a plain unpark does: there is nothing for a repair to read |
| `merge_conflict`, past the claim | Current main is merged on top of the branch as it stands, an earlier repaired merge included. No reset: a pushed merge is never rewritten or force-pushed. A conflict starts the merge repair; a clean merge starts no repair and goes to the check |
| `merge_conflict` at the claim | As a plain unpark: nothing of the ticket is in the worktree, so the claim's merge is tried again |

When the merge finds current main already in the branch (nothing to merge), the ruling still reaches a repair:
- If the park reported a failed check on that head (a repaired merge that failed its check), the check repair starts on the branch as it stands, with the ruling and the park in its brief. The check does not run first: it already failed.
- If no check has failed on that head, the check runs first. A failure then starts the check repair with the ruling in its brief (the ruled check goes to the repair even on a repaired merge, which a plain check failure there parks on). A pass goes on to the next step; if GitHub still reports the PR as conflicting there, the ticket waits and reads it again, and does not park (D-244-1).
- If the check already passed on that head, the check runs again, as above: a failure starts the check repair with the ruling, and a pass goes on to the next step, as above. A ruling here never parks `merge_conflict` again (D-239-4, D-244-1).

A PR closed without merging parks `pr_closed` first, as any closed PR does; the owed merge does not run. The ruling is recorded as a decision either way, so the next job's brief carries it. The base rerun is unchanged: whether it should compare against the branch's merge base is its own ticket.

A check the host failed, not the change (t-335, D-335-1). A failed check is not always the change's: a broken tool on the host (t-332's cache server) fails every check, and a repair job then finds nothing to change. Two rules:

- `yard unpark <ticket> --recheck` on a `job_failed` park at the check step runs the check again first, with no repair job. A pass goes on to push. A failure sends the job that made the head to repair it, as a first failure does: it is not parked as a plain unpark's rerun is (a head no build or fix job made gets no repair, as today). Rerunning a check is a claim that the host, not the change, failed it, so the role makes it explicitly; a plain unpark does what the table above says. With `--ruling` (or `--note`) the check still runs first: a pass goes on and the ruling is recorded, unused; a failure starts the repair with the ruling in its brief. On any other park `--recheck` is refused, and the refusal names the park's reason and step. A lane may not recheck its own ticket.
- A repair job that leaves the head where it was (it says the check passes and changes nothing) is recorded as `check.unchanged`, and the check runs again on that head before the ticket parks. A pass goes on to push. A failure parks `job_failed` as before, saying the repair changed nothing, with the new check's log and the one the repair was sent; it does not go back to repair, since the repair job just said there was nothing to change. This check is part of that repair's round and adds no park of its own; the one park it may end in counts as any park does.

### 3b. A `workflow_edit` park: sending the change back, and closing the ticket

identities.md gives a `workflow_edit` park one way out: a grant holder pushes the branch and unparks. Two cases had none.

The change should not be made. The taker reads the workflow edit and rules that the ticket must not change the workflow, or must change it differently. Nothing has been pushed, so the unpark is refused today (the remote head is not the park's head), and the ticket can only be closed.

| Unpark of a `workflow_edit` park | The remote branch's head | What happens |
|---|---|---|
| Plain, or with a ruling | Equals the head the park recorded | As identities.md: `yardd` records `Pushed` and goes on. A ruling is recorded as a decision |
| With `--ruling` | Is what it was when the ticket parked (nothing pushed) | A fix job starts on the job that made the head, with the ruling and the park's `paths` in its brief. Its commit goes to the local check and then to the push step, which compares again: no workflow change pushes as any head does, and a workflow change parks `workflow_edit` again |
| Plain | Is what it was when the ticket parked | Refused, naming both shas, as today |
| Either | Anything else | Refused, naming the three shas: someone pushed a commit that is not the parked head |

- `push.held` gains `remote`: the remote branch's head as `yardd` read it for the compare, or null when the branch was absent. "What it was when the ticket parked" is that value, so the rule survives a restart and sees a push made between the park and the unpark. A `push.held` from before this field is read as unknown: a ruling on it is refused, saying to close the ticket or push.
- The table covers a held push. On a `workflow_edit` park that `yard ticket close` opened, `yard unpark --ruling` is refused and the park is unchanged: a close has no builder and no branch head to send a change back to. The refusal names the two ways on: push the change to `refs/yard/closed/<ticket>`, or `yard park move` the park to a role that can (D-262-1). Rejected: a plain unpark, whose save would be refused; and a fix job, which reopens work the close ended.
- The ruling may come from any taker. It needs no `workflows` token, because it pushes nothing. When the owner is the taker, the owner moves the park to a role with the reason, as for any ruling (section 2).
- The fix job is one round on its own grant. It does not count against the review's round limit: no review asked for it.
- A `permissions:` question to the owner that the park opened stays open while the park does. When the next push of that ticket holds no `permissions:` change, `yardd` closes the question with a `closed` post saying the change was withdrawn. An approving answer recorded before that is not carried to a later park: a later `permissions:` change asks again.

Rejected: the taker edits the branch by hand and pushes. It works, and it is how a holder fixes a one-line mistake. But a role with no grant cannot push at all, and a role's hand edit skips the local check.

Closing the ticket. `ticket close` saves the worktree to `refs/yard/closed/<ticket>` before anything is removed (identities.md, ticket 17). GitHub refuses a push that adds a workflow change to any ref, that one included, from a token without `workflows`. So a ticket parked `workflow_edit` could not be closed: the save failed, and the ticket parked `job_failed` for the closer, who cannot fix it.

| Step | Rule |
|---|---|
| Before the save's push | `yardd` runs the push step's compare on the commit to be saved, against the remote branch's head and the base branch |
| No workflow change | The save is pushed as today |
| A workflow change | `yardd` does not try the push. The ticket parks `workflow_edit` for that reason's taker, with `seen` naming `refs/yard/closed/<ticket>`, the commit and the paths. The close request stands |
| The taker's move | Push the commit `seen` names to that ref with a `workflows` token, then `yard unpark`. `yardd` then saves again with its own token, as any retried close does: once the workflow change is on the remote, GitHub accepts a later commit that holds the same change from a token without `workflows`, so the save need not be the commit the taker pushed. An accepted save appends `close.saved` and the close goes on. A refused one leaves the park, with GitHub's message |
| A refusal GitHub gives anyway | A save refused for want of `workflows` that the compare did not foresee parks the same way, with GitHub's message in `seen` |

- A `permissions:` change asks the owner nothing here. A ref under `refs/yard/closed/` is not a branch, starts no workflow and merges nowhere.
- Getting the commit. The commit a taker must push may exist on the lane's host only: the job-end save was refused for the same reason, and a close's commit holds uncommitted files. A role does not run git in a lane's clone (identities.md section 5). So `yard park bundle <ticket> --out <file>`, for the taker of a `workflow_edit` park, has the runner write a git bundle holding one ref, the park's commit (the held head, or the close's saved commit), as the push step does for the worker (identities.md, ticket 16). The taker fetches the bundle into its own clone and pushes from there. The command prints the commit and the ref to push it to. This serves the plain `workflow_edit` park too, where the held head has the same problem. While roles run as `yardd`'s own user, their sessions reach the socket as `admin`, so `admin` may bundle any `workflow_edit` park and `park.bundled` records `admin` with the park's taker beside it; for a role that has a live token bound to a uid of its own, only the taker may (identities.md section 5, D-419-1).
- Seen on the first such close: the push to `refs/yard/closed/` was refused in the words GitHub uses for a branch, and after one push of the change by a holder of `workflows`, the App's push of a later commit holding the same change was accepted. Not tried: a later commit that edits the workflow again; a fresh refusal is expected, and parks as the last row says.
- The job-end save to `refs/yard/wip/<branch>` is unchanged: a refused save appends `wip.failed` and the ticket goes on. A ticket with a workflow change therefore cannot move hosts until the branch is pushed, which the refused move already says.

Rejected: dropping the workflow paths from the saved commit, always or by a flag on `ticket close`. Always loses work without anyone choosing to. A flag would let an install with no grant holder close such a ticket without the owner's push; that install is the temporary one, and the flag would outlive it.

Rejected: keeping the save in `yardd`'s clone only. A ref on one host is lost with the host, which is what the save is for.

Where roles share `yardd`'s account. A role's session that runs under `yardd`'s own uid is `admin` to `yardd`, and `admin` never carries `workflows` (identities.md section 5). On such an install, a role given the grant in config (`may = ["workflows"]`) takes `workflow_edit` parks and makes the pushes above by hand with its own GitHub credential, as identities.md section 5 gives (D-WFP-1). With no role given it, every `workflow_edit` park goes to the owner, and those pushes are the owner's. Once each role runs under its own user, `gh-token --workflows` serves the grant and the hand route ends.

## 4. A park nobody acts on

| Rule | Detail |
|---|---|
| Stale | A park whose taker has not acted on it for `[parks] stale_hours` (default 4, at least 1). An action is a post in the park's topic, or a record on the ticket the taker wrote (an unpark, answer, move or ruling), since the topic opened; the clock starts when the topic opens. Measured by action, not by posts alone, so the rule holds when the board no longer gives a park a thread |
| The owner's park | A park whose taker is `owner` is skipped: it is already in the owner's Needs you, and the absent test means nothing for the owner (D-149-1) |
| A moved park | A `park.moved` opens a new topic to the new taker, which starts a fresh clock and allows a fresh alert: the new taker can sit on it too. So the alert is once per taker, bounded by the number of moves (D-149-1) |
| A taker that is not there | The limit is `[parks] absent_minutes` (default 30) while the taker has no running activation and no connected `yard wait`. A taker is connected while a `yard wait --for <taker>` call is open, and for 60 seconds after one returns. A `yard wait` that is retrying after `yardd` restarted is not connected. A taker that is working gets the 4 hours; one that is gone is reported at once |
| What happens | One `alert` post to `owner`, naming the ticket, the reason, the taker and the age. Not repeated for that park while its taker stays the same |
| With activations (R5) | An activation on a park that ends unsettled twice already posts its alert (roles.md section 3; console-api.md Amendment 15 says who gets it); the stale rule covers a taker that never started |
| A parked ticket and its lane | A parked ticket does not take a lane (#131), so a stale park costs a ticket's time and no capacity |

## 5. What to measure

`GET /api/rounds` (review-rounds.md) gains, over its window:

| Field | Meaning |
|---|---|
| `parks[]` | Per reason, most first: `{reason, count, median_secs, p90_secs, repeat_share}`. Every park that began in the window, on a merged ticket or not (by park time, as `description_notes`). A park runs from the `parked` record that stops the ticket to its `unparked`, `close.requested` or the `after_merge.done` that closes it (a ticket may close while parked); a repeated `parked` record while it is already parked is the same park. A `spend.stopped` begins no park here: it is a brake, and `unassisted` counts it. An open park is counted and runs to now. A repeat is a park whose ticket has an earlier, ended park with the same reason, at any time; `repeat_share` is repeats over count, in whole percent as `by_cause`. Durations are whole seconds, nearest rank |
| `park_moves[]` | Per reason and pair of roles: how often `yard park move` sent it from the first to the second. A reason that mostly moves gets a new default taker |
| `waits[]` | Per condition, longest open first: `{condition, opened, open_secs, peak_tickets}`: times opened, total time open in whole seconds, most tickets held at once. A span counts in the window it opened in, whole: its full time open and its own peak, even past the window's end. A span that opened before the window does not count, and nothing is clipped, so a peak is never one from before the window (D-158-4) |
| `waits_from` | Where the wait record starts for this window: the latest of the window's start, the time `condition_spans` was added and the time the daily delete last cut at. Time before it is not counted |
| `unassisted` | `{count, total}`: tickets merged with no park and no hand between claim and merge, of all merged in the window. The System tab prints "1 of 3" |

`unassisted` is the number the project exists to raise. It is reported on the System tab beside the rounds table, with `parks[]` and `waits[]` under it.

Waits are recorded in a table `condition_spans` (D-158-1, option (a)): `condition`, `opened_at`, `closed_at`, `peak_tickets`. A row is written when a condition opens, in the transaction that opens it; its peak is raised whenever its holders are written while it is open; `closed_at` is set when it closes. A condition open when the table was added gets a row with the time it opened, and the report cuts it at `waits_from`. Rejected: (b), counting from the open `conditions` rows, which drops every closed condition. Closed rows are deleted once a day when they closed more than `[store] wait_days` ago, and the delete's cut is kept in `condition_spans_cut` (one row, only moving forward, as `held_from` does in worker.md section 6b); `waits_from` is the latest of the window's start, the time the table was added and that cut. Neither `ticket_waits` nor the setting is built yet, so P4 runs the delete itself with the default, 90 days, as a constant; when `[store] wait_days` lands it replaces the constant and the delete joins `ticket_waits`'s.

Assisted (D-158-1). A merged ticket is assisted when, between its first `claim.done` and its `merge.done`, it has a stop, or a record a person or role wrote that changes what the pipeline does with it. A record that only orders or labels it does not count.

| Counts as a hand | Does not count |
|---|---|
| `parked`, `spend.stopped` (a stop) | `rounds.acknowledged` |
| A decision post on the ticket by a role (`yard note`), or a decision recorded on it (`yard decide`), which the next brief carries: a post or a row, with no event | A decision post by `yardd`, or one whose reach is `repo` |
| `unparked` (`yard unpark`, with or without a note or ruling) | `ticket.marked`, `ticket.not_harness`, `placement.moved` (a mark) |
| `questions.answered` (`yard answer`) | `ticket.fixes_main`, `role.mark_changed` (labels) |
| `findings.settled` (`yard settle`) | A priority, a block or unblock: these write no event on the ticket |
| `park.moved` | A reply in its topic that no job reads: a post, not a record on the ticket |
| `ticket.edited`, `ticket.body_changed` (a body edit) | Every record the conductor writes for itself: a step's `.done`, `wait_ci.rerun`, `job.retried`, `tier.raised` |
| `tier.set` (a tier change) | |
| `job.stopped` (a stop of its job) | |
| `diagnose.again` (a rerun) | |
| `head.adopted` (`yard adopt`), `override.ran` | |
| `decision.retracted` | |

A hold or release writes no event and is refused on a claimed ticket, and a steer of a running job has no record yet: each joins the left column when it gains one.

### 5a. Blocked time, by the ticket that blocks (amendment, 2026-12-07)

Waiting for another ticket to merge is not a park and is not a limit, so neither section 5 nor worker.md section 6b counts it. That time is a decision: someone cut the work as a chain. The report gives it per blocking ticket, so the chain that cost most can be cut again as parallel tickets.

The store keeps a blocker edge with no time, and removes it on `yard ticket unblock`, so the time cannot be read back today.

| Rule | Detail |
|---|---|
| What is recorded | A table `ticket_blocks`: `ticket`, `blocked_by`, `started_at`, `ended_at`. One open row for each edge whose two tickets are both open |
| When a row opens and ends | In the transaction that makes the change, not at a tick, so no time is unrecorded while `yardd` is stopped. It opens when the edge is added, at `yard ticket new` or `yard ticket block`, and only when both tickets are open: an edge to or from a closed ticket opens none. It ends when the blocking ticket closes, when the edge is removed, or when the blocked ticket closes. Adding an edge that exists opens no second row |
| Edges that exist when this is built | Each edge with both tickets open gets a row that starts at the migration. Time before it is not known and not guessed; `blocked_from` says where the record starts |
| How long rows are kept | As `ticket_waits`: `[store] wait_days` after the row ends (settings.md), deleted by the same daily delete |
| `blocked[]` on `GET /api/rounds` | Per blocking ticket, over the window: `ticket`, its title and state, `tickets` (how many it blocked), `total_secs` (the sum of its rows, cut to the window and to `blocked_from`) and `sole_secs`, cut the same way, so neither counts time whose rows may have been deleted. Ordered by `sole_secs`, longest first |
| `sole_secs` | The part of `total_secs` in which this was the blocked ticket's only open blocker, read from the rows of this table alone. It is an upper bound on what a new cut would win back, not a measure of cause: it counts an edge added to a ticket already at work, which waits on its blocker all the same (section 3, a park that becomes a ticket), and it counts time the blocked ticket was also parked, stopped for spend or held. The store keeps no history of holds, and a ticket that has not started is seldom any of the three. Rejected: recording parks and holds here too, which copies two records to refine a number read once a week |
| `blocked_from` | Where the record starts for this window: the latest of the window's start, the time the migration ran and the time the daily delete last cut at. The store keeps the last two as one mark that only moves forward, as worker.md section 6b keeps `held_from`, so an old open row or an empty table does not move it back |
| Where it is read | `GET /api/rounds`; the System tab, as a table "Blocked on a ticket" under "Where waiting went", ten rows, then a "Show all <n>" button under it when `blocked[]` has more, which opens the rest in place from the rows already read, and "Show fewer", which puts it back; no new route or view, and the open state is the page's alone, not kept (D-343-1); and `yard waits`, as a second table (worker.md W10 builds the command). Both print "since <date>" when `blocked_from` is later than the window's start, and both head the `sole_secs` column "Only blocker (upper bound)", so it is not read as exact |

Rejected: counting blocked time as a reason in `ticket_waits`. Its rows are written at a tick for a ticket that is ready; a blocked ticket is not ready, and mixing a decision in with the limits would hide which cap to move.

## Contract changes

| Where | Change |
|---|---|
| spec.md glossary | Remove "lane agent" |
| spec.md 4.4, "Leaving the common path" | Replace "Any other park gets a lane agent ..." with: every park has one taker, a role (this document); a condition that clears by itself is a wait |
| contracts.md Events, `parked` | Adds `for` |
| contracts.md Events | New `park.moved` (`from`, `to`, `by`) |
| contracts.md Board | New post kind `park`, written only by `yardd`, from `yardd` to the taker, and a topic root beside `question` and `note`. `yardd`, its author, closes the topic on `unparked`, `close.requested` or `park.moved`. The two-party rules are unchanged |
| contracts.md Service | Wait conditions, their alert and clearing note, `[waits] alert_after_minutes` and `ci_minutes`; `[parks] stale_hours` and `absent_minutes` |
| contracts.md Events, reasons | Adds `environment`, `denied` |
| contracts.md Jobs | A job's result may carry `blocked` (`kind`, `text`, `command`) |
| contracts.md Conductor | After every job the work is saved to `refs/yard/wip/<branch>`, and the branch is pushed at the push step only; `ci_missing` records its cause; a conflicting PR with no checks parks `merge_conflict` |
| contracts.md CLI | `yard note`; `yard ticket mark` and `yard ticket block` exist |
| contracts.md Events | New `placement.moved` (`from`, `to`, `by`), `wip.saved` (`commit`), `wip.failed` (`error`) |
| worker.md section 5 | A ticket runs on the host its newest `placed` or `placement.moved` names |
| briefs | `build.md`, `fix.md`, `merge.md`, `check-repair.md`, `diagnose.md` gain the `STATUS: BLOCKED` forms of section 2 |
| console-api.md | `POST /api/tickets/{id}/unpark`, `POST /api/tickets/{id}/park-move` |
| contracts.md Events, `push.held` | Adds `remote` |
| contracts.md CLI | `yard park bundle <ticket> --out <file>` |
| contracts.md Conductor | `yard unpark --ruling` on a `workflow_edit` park with nothing pushed starts a fix job; a close whose saved commit changes a workflow parks `workflow_edit` |
| identities.md section 5, the `workflows` permission | Points here for the two cases |
| roles.md section 1, `parks` | A reason on no role's list takes the default of section 2; two roles listing one reason fail config load |

## Tickets

Each is filed by the coordinator. #182 is replaced by P1 and P2; #131 and #175 stand as filed.

### P1. A park has a taker and a topic

Depends on: review-rounds.md RR4 for `tickets.filed_by`, or P1 adds that column and `yard ticket new` sets it when RR4 has not merged.

Done when:
- [ ] The store call that appends `parked` or `spend.stopped` sets `for` from section 2's table and the roles' `parks` lists, and opens a `park` topic to that role in the same transaction; `unparked` and `close.requested` close it.
- [ ] Config load fails when two roles list one reason, naming both.
- [ ] `yard park move <ticket> --to <role> --why <text>` appends `park.moved`, closes the topic and opens a new one to the new taker; refused for a ticket that is not parked.
- [ ] `yard status` and `GET /api/status` list parked tickets with reason, taker and age.
- [ ] `contracts.md` and `spec.md` carry the lines above; the glossary's "lane agent" is gone.
- [ ] Tests: each reason in the table, `finding_stuck` included, parks to its default taker; `workflow_edit` goes to the first grant holder in config order of two, and to `owner` with none; a reason on a role's list goes to that role; a ticket filed by flywheel with a `questions` park goes to flywheel; unpark closes the topic.

### P2. Wait conditions and their one alert

Depends on: #175.

Done when:
- [ ] `yardd` keeps a record per condition (`github`, `host:<name>`, `main:<repo>`, `ci:<repo>`), opened and closed as in section 1.
- [ ] One `alert` to the condition's role after `[waits] alert_after_minutes`, with the count of tickets waiting; a condition that closes after its alert writes the clearing line, and one that closes before it writes nothing. (The line was a `note` as built; console-api.md Amendment 15 and its ticket 50 make it the `closed` post of the alert's topic.)
- [ ] `ci_queued` (a required check queued over one hour) and `ci_outage` (the adapter reports an outage for `[waits] alert_after_minutes`) each alert once per condition and clear when it ends. (They alerted `owner` as built; console-api.md Amendment 15 and its ticket 50 send them to a role.) D-148-1: these are `ci-queued:<repo>` and `github:<repo>`; `ci:<repo>` means only a ticket's head-checks wait, and a queued check over an hour also alerts switchyard through it.
- [ ] `yard status` and `GET /api/status` list open conditions.
- [ ] Part 8 of an activation's brief (roles.md section 6) lists each open condition, and a red main's failed checks as the `main:<repo>` alert names them.
- [ ] Tests on the fake clock and fake `GitHub`: twenty tickets waiting on an outage for an hour give one alert and no park, and its end one clearing line; an outage of ten minutes gives no post; a ticket waiting 61 minutes on one head's checks opens `ci:<repo>` with its alert.

### P3. A stale park reaches the owner

Depends on: P1.

Done when:
- [ ] A park with no post from its taker for `[parks] stale_hours` posts one `alert` to `owner`; a `park.moved` restarts the clock.
- [ ] `[parks] absent_minutes` applies while the taker has no running activation and no connected waiter, as section 4 defines connected.
- [ ] Test on the fake clock: one alert at 4 hours, none at 8; none when the taker posted at 3; a park whose taker has no waiter alerts the owner after 30 minutes, and one whose taker is connected does not.

### P4. Parks, waits and unassisted merges in the rounds report

Depends on: P1, P2, review-rounds.md RR6.

Done when:
- [ ] `GET /api/rounds` returns `parks[]`, `waits[]` and `unassisted` as in section 5, and the System tab shows them.
- [ ] Test: a store with three merged tickets, one parked once and one unparked by a role's note, gives `unassisted` 1 of 3; a fourth, stopped by `spend.stopped` and unparked, is not counted as unassisted.

### P5. Moves on a ticket that is not parked; `environment` and `denied`

Depends on: P1; roles.md R2 for decision posts with `--replaces`.

Done when:
- [ ] `yard note` exists as section 3 gives it; a replaced note is left out of later briefs. `yard ticket mark` and `yard ticket block` are the existing commands.
- [ ] The five briefs carry section 2's text, and the two `STATUS: BLOCKED` forms parse to `blocked`, a `denied:` line missing a part included, as section 2 gives; any other `STATUS: BLOCKED` line is `job_failed` as today. An `environment` park's `seen` holds the host reading and the job log's path; a `denied` park's holds `command`, `cwd` and `refused`.
- [ ] After every job the conductor pushes the head to `refs/yard/wip/<branch>`; a failed or stopped job's dirty worktree is saved as one commit on top of the head without moving the worktree, its index or the branch, and a job on another host starts with those files uncommitted; a save that succeeds appends `wip.saved` with its commit and one that fails appends `wip.failed` and fails no job; the runner fetches the saved ref by name and uses it only when it descends from the branch's head; the branch itself is pushed only at the push step. After merge or close the ref is deleted with the branch.
- [ ] A job result with `blocked` parks `environment` or `denied` to switchyard with no fix round and no check; `ci_missing` carries its cause in `seen`, and a conflicting PR parks `merge_conflict` in its place.
- [ ] `[parks] absent_minutes` exists with its default and its config-load check, and is documented; nothing reads it until P3, which owns the stale-park alert on both its paths.
- [ ] `GET /api/rounds` returns `park_moves[]`.
- [ ] Tests: a note replaced by a second appears once in the next brief; a ticket marked for another host starts its next job from the head saved under `refs/yard/wip/`, and no CI run starts for a job-end push on the fake `GitHub`; a `blocked` result of each kind parks to switchyard and starts no fix job.
- [ ] By hand on the scratch repo, before the saved ref is relied on, with the result written into this document: the agents App's installation token pushes `refs/yard/wip/<branch>`; `git/matching-refs/yard/wip/` lists it; no workflow run exists for its commit, with one workflow in the repo that has a bare `on: push`.
- [ ] `yard ticket mark <ticket> host:<name>` on a placed ticket follows the table "Moving a placed ticket". Tests: refused while a job runs; refused after `wip.failed`, refused when the last job's end has no `wip.saved` after it (a crash after the push), refused when the only `wip.saved` is older than the last job, and each allowed with `--from-branch`; after a move the old host is offered nothing for the ticket and its late job result is dropped; the new host starts from the saved head.

### P6. A `workflow_edit` park can send the change back, and its ticket can close

Depends on: identities.md ticket 11 (merged) and ticket 17's close save (merged).

Done when:
- [ ] `yard unpark --ruling` on a `workflow_edit` park follows the first table of section 3b. Tests: each of its four rows; the fix job's brief holds the ruling and the paths; a fix that removes the change pushes with the conductor's token; a fix that keeps it parks again; the round is not counted against the review's limit.
- [ ] `push.held` records `remote`. Tests: after a restart a ruling still starts the fix job; a commit pushed between the park and the unpark that is not the held head is refused naming three shas; a branch absent at the park and still absent counts as nothing pushed; a `push.held` without the field refuses a ruling.
- [ ] `yard park bundle <ticket> --out <file>` writes a bundle with one ref at the park's commit, for the park's taker only, for a held push and for a held close; it works when no remote ref holds the commit and when the close's commit includes an untracked file; a ticket not parked `workflow_edit` is refused (tests).
- [ ] A `permissions:` question the park opened is closed by `yardd` when the ticket's next push holds no `permissions:` change, and an earlier approving answer does not satisfy a later park (tests).
- [ ] `ticket close` on a ticket whose saved commit changes a workflow parks `workflow_edit` without trying the push; an unpark after the taker's push to `refs/yard/closed/<ticket>` saves again with `yardd`'s token, records `close.saved` and finishes the close, when the worktree changed since the taker's push included; an unpark whose save is refused leaves the park with the refusal in `seen` (tests on the fake `GitHub`, which refuses a workflow change the remote does not hold and accepts one it does).
- [ ] A save GitHub refuses for want of `workflows` parks `workflow_edit` with the message in `seen` (test).
- [ ] contracts.md and identities.md are amended in the same PR.

### P7. Blocked time by blocking ticket

Depends on: P4, worker.md W10.

Done when:
- [ ] `ticket_blocks` is written as section 5a gives, in the transaction of each change (tests: an edge added at `ticket new` and by `ticket block`; ended by the blocker's close, by `ticket unblock` and by the blocked ticket's close; an edge added twice makes one row; an edge added with either ticket closed makes none).
- [ ] The migration opens a row for each edge with both tickets open and none for an edge with a closed ticket (test).
- [ ] `GET /api/rounds` returns `blocked[]` and `blocked_from`; `sole_secs` leaves out time with a second open blocker (test: a ticket blocked by two tickets, one closing before the other, gives the second its sole time only from the first's close). `blocked_from` does not move back for an old open row, an empty table or a `wait_days` raised after rows were deleted (tests).
- [ ] Rows are pruned by `[store] wait_days`, and no total counts time before `blocked_from` (test: an open edge older than the kept time, whose second blocker's row was deleted, gets no sole time from before the cut).
- [ ] The System tab shows "Blocked on a ticket", and `yard waits` prints the table; both print "since <date>" when `blocked_from` is later than the window's start; `--json` carries `blocked[]` and `blocked_from`. The `sole_secs` column is headed "Only blocker (upper bound)" in both.
- [ ] contracts.md and console-api.md are amended in the same PR; contracts.md gives `store.wait_days` its range, 1 to 90.
