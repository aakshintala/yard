## 2. Every park has one taker

The `parked` event gains `for`: who takes it, a role in every case but the one the table marks.
The conductor does not choose it; the store call that appends `parked` fills it by the rule below, so every park, whoever writes it, has one.

Every repo names the role that owns it, `[repos.<name>] role` (repos.md section 2); config load fails when a repo has none, or names a role that is not configured, and names the repo.
One role per repo (the 12-19 ruling), so a park goes to the ticket's repo's role (D-1064-1):

1. A fixed route: a `question` to the role `[questions]` names for its kind (pipeline.md section 2), `host_fit` (models.md (A host that cannot run a ticket's steps)) to the role `[alerts] host` names, and `workflow_edit` to the `workflows` grant's first holder, since that is a permission, not a choice of role.
2. For `spec_gap`, the role that filed the ticket, while that role is still the repo's role.
3. A role whose `parks` list (roles.md section 1) holds the reason.
4. Otherwise the repo's role.
   A ticket on a repo no config lists goes to `owner`.

The `parks` lists keep today's routing on deploy, and come out when the roles merge.
The triage role (`[repos.<name>.import] triage`, `[console] triage`) decides no park: it only triages imported issues, and defaults to the repo's role.

| Reason | Taker | What it asks |
|---|---|---|
| `questions` | The repo's role | The questions step found what the ticket does not settle |
| `question` (pipeline.md (A job ends through a tool)) | `[questions]`'s role for the question's `kind` (`design`, `process`, `tools`); with none set, as any reason | The role that owns the kind of answer. `yard park move` hands it on when it is another's |
| `pipeline_changed` (pipeline.md, P7) | The repo's role | The ticket's last node is gone from its pipeline: a role places it at a node with `yard ticket place`, under a decision |
| `spec_gap` (review-rounds.md) | The role that filed the ticket while it is the repo's role; otherwise as any reason | The filer knows what was meant |
| `surveyor` (records from before review-rounds.md) | The repo's role | |
| `no_ci_job` (review-rounds.md) | The repo's role | Waiving a proof is a judgement about the ticket |
| `cause_not_found` (review-rounds.md) | The repo's role | Whether to rule on the cause, diagnose again or close is a judgement about the ticket |
| `too_big` (pipeline.md, "Splitting a big ticket"; t-955) | The repo's role | At PR open the branch changes over twice `split_lines`, a moved line counted once. `seen` holds the size, how many moved lines it counted once, and the biggest paths. The role splits the ticket with `yard ticket close <ticket> --split <json>` (pipeline.md), or rules it whole with `yard unpark --ruling`; that ruling records `ticket.whole` and the PR opens. Only that role may rule it |
| `plan_review` (pipeline.md, section 1, the plan step; t-1260) | The repo's role | A `park` node with this reason, after `plan_verify`, reached once verify passes; its `when` skips it for other tickets. A planned stop, not a failure. `seen` holds `plan_verify`'s last result and the plan as posted. The role accepts with a plain `yard unpark`, which needs no `--why` here (the walk takes `released`, to `build`), rules with `yard unpark --ruling` (the ruling is carried in the build brief), splits with `yard ticket close <ticket> --split <json>` as at `too_big`, only the park's taker, or replans with `yard ticket place <ticket> plan --decision <D>` (the planner's next brief carries the decision). Its stale alert uses `[parks] stale_hours`, as every park's does |
| `pr_closed` | The repo's role | Whether the ticket still stands |
| `nothing_built` (#124) | The repo's role | The ticket is done already, or says too little to build |
| `job_failed` | The repo's role | A lane that cannot go on |
| `finding_stuck` (review-rounds.md, #141) | The repo's role | A finding two verifies left open: the lane cannot go on |
| `ci_failed` | The repo's role | The same. It parks after yardd's own CI fix round (repos.md, `rerun_failed_checks`): when the round's head fails CI again, the fix job says the failure is not the change's, or no failed check is an Actions job. Or on a shared failure: a failing test also failed in the last 6 hours on another ticket's unrelated head in the same repo, and `seen` names the tests and tickets. A history read that fails on three consecutive passes also parks with the read error (repos.md, CI failure history comparisons) |
| `merge_conflict` | The repo's role | A merge repair failed: the job failed, left uncommitted changes, made no merge commit or left markers, or the repaired merge fails the local check after the one repair it sends the lane's last build or fix (in a `group`, that ends in `job_failed`, section 3a); `seen` names the way. Or the conflict was at the claim step, the one place that gets no repair (contracts.md, Conductor). Every conflict elsewhere is repaired, with no cap; the taker also gets a `report` at a ticket's third repair and every third after |
| `merge_refused` | The repo's role | |
| `head_moved` | The repo's role | Someone pushed to the lane's branch |
| `round_limit` | The repo's role | A brake |
| `no_progress` | The repo's role | A brake: repeated equivalent events or checks of the same head reach the configured limit. A close request following other work starts a new repeated-event run and clears the same-head-check run; selection checks the resulting counters before selecting after-merge. A close is not blocked merely by the old run |
| `no_issue` (repos.md section 2) | The repo's role | The repo's `pr_title` or `commit_message` names `{issue}` and the ticket has no linked issue; `seen` names the ticket and the key. The taker gives the ticket an issue or has the key changed, then unparks |
| `branch_missing` (move.md section 4) | The repo's role | The ticket's branch is gone from the remote. `seen` names it; the taker pushes it back and unparks, or closes the ticket |
| `spend.stopped` | The repo's role | A brake: the ticket's cost passed eight times the upper median cost of its repo's merged tickets of the same effective tier, or of all its repo's merged tickets when fewer than 3 share its tier (`median_of` `tier` or `all`, `median_tier` naming the tier). It catches a ticket costing far more than its peers; a ticket that keeps looping parks through `round_limit` and `no_progress`. A job with no cost recorded counts at the median cost of the repo's jobs of its step and the tier it ran under, else of its step, else $0; the payload's `estimated_jobs` and `jobs_at_zero` count those jobs (models.md section 3). After an unpark the brake is armed again: it stops the ticket once more when its cost passes its cost at the last `spend.stopped` plus the same limit, so each unpark grants one more limit's worth and no more (t-350 ran $257 past one unpark; DECISION-spend-1). The record is `spend.stopped`, not `parked`; it gets a taker and a topic the same way |
| `stopped` (console-api.md, the stop-lane button) | The repo's role | Someone stopped the job by hand; `seen` names who. A role whose `parks` list holds `stopped` takes it, as for any reason; with none, the repo's role. The stop's `report` goes to the same role, and none is sent when that role is the stopper. A stopped merge repair is not a failed one: after the unpark a new fix job carries on with the merge of main the stopped job left (in a worktree made again since, which holds no merge in progress, main is merged again first), and only a repair that fails by itself parks `merge_conflict`. If the stopped or blocked job already committed the merge and unpark adopted it, the new job's result is judged against the head before that merge, so an unchanged resolution is accepted and receives the usual merge-resolution review. |
| `ci_missing` | The repo's role | CI did not start: tooling. `seen` says why, below |
| `environment` (review-rounds.md) | The repo's role | The host or a tool failed, not the change |
| `denied` | The repo's role | A guard refused a command the job needed. Rules below. A refused command the job does not need does not park: the job carries on, says so in `left_out` (build, fix) or `traps` (diagnose, merge), and ends as it otherwise would (briefs, `denied` rule). A build or fix also records a refused final format, lint or scan in `left_out` and ends as otherwise: the local check runs it on the new head. This includes a final lint refused in this job or an earlier one when repairing a lint failure. Repo-required final lint is allowed in a build slot |
| `pass_failed` | The repo's role | The conductor itself failed three times: a defect in yard or its host |
| `host_lost` (worker.md) | The repo's role | A host failed, not the change: `yard host forget` gave up the host the ticket was placed on, and its worktree with it |
| `ready_failed` (move.md (Draft pull requests)) | The repo's role | GitHub would not mark a draft PR ready at the merge step: it refused (403, 404, 422), or an error that may clear failed again after one retry. `seen` holds GitHub's status and message. Usually the App's installation lacks `pull_requests: write`, which `yard doctor` reports; widening it is the owner's |
| `merge_workflow` (t-909) | The repo's role | A PR that edits `.github/workflows/` passed every gate, and GitHub refused the App's merge with 403: the App lacks `workflows`, and is never given it. It parks at once, with no retry. `seen` names the PR, GitHub's message and the hand merge with the head pinned (`gh pr merge <pr> --repo <repo> --<method> --match-head-commit <head>`). Next: merge the PR by hand so, then unpark. The unpark runs the merge pass again, with no path of its own: a merged PR finishes as any merged PR does, and one still open meets the 403 and parks `merge_workflow` again. The owner is not the taker |
| `workflow_edit` (identities.md) | The first role in config order that holds the `workflows` grant; `owner` when none does | Only a holder can push the change; with no holder, only the owner can |

A job stopped by yard or a role parks once as `stopped`, with who, why and any `--until`, even with unsaved work and when the job ends before the stop command records `job.stopped`; a failed stop records no `job.stopped` and does not make the job park `stopped`.

Every default taker is the ticket's repo's role, `[repos.<name>] role` (roles.md section 1, Areas), whatever the park's reason, unless a role's `parks` list holds the reason (section 2's order); the chief of staff, which runs with `activations = false`, takes none by default.

Amended: owner 2026-12-19, one role per repo.
Default takers that named a scheduling, design, tooling or triage role now name the repo's role or the chief of staff.

Before a deploy of this routing the coordinator runs `yard --config <yard.toml> config check` with the new build against the live `yard.toml`.
The command reads that file and nothing else: no yardd, token or store, so it runs before the deploy on a config the running service has not loaded.
For each repo it compares each reason's taker with where the reason went before the repo's role: the role `[questions]` named for a question's kind (else the kind's own role), the role whose `parks` list held the reason (never for `spec_gap` or `host_fit`, which the old code did not read it for), else the old default, where `too_big` and a `spec_gap` of no role filer went to the repo's `[repos.<name>.import] triage`, else `[console] triage`.
A `spec_gap` and a `questions` park are compared once per configured filer, and a `question` once per kind, because their route turns on them; a line names that case.
It prints each route that differs and exits 1 when any does (D-1064-3).
After them it lists, for each repo, the role that takes its tickets' `stall` and `churn` alerts, for each of those `[alerts]` keys that is unset (t-1598); these lines never change the exit code.
A `spec_gap` filed by a role that does not own the repo, and that no `parks` list names, is a difference by design: it no longer goes to the filer (review-rounds.md section 1d).
The coordinator logs on the ticket that no other route differs, and a difference blocks the deploy.

Three reasons get more than a taker:

| Reason | Rule |
|---|---|
| `ci_missing` | Before parking, the conductor reads why no check exists on the head. A PR that GitHub reports conflicting with its base gets no run, so it is not parked: it goes straight to the merge of main and its repair, at the CI wait and at the merge step, and only a failed repair parks `merge_conflict`. An unknown `mergeable` is read again on the next pass; once the no-check window expires, the conductor tests the pushed head against freshly fetched main, and a conflict goes to the merge of main instead of parking (`pipeline.md`). Otherwise `seen` is one of `no workflow run was created for <sha>` or `every changed path is ignored by the workflows`, so its taker can pass the second to the ticket's repo's role in one move. The second is said only when every workflow's `paths` or `paths-ignore` filter is read and drops every path the branch changes; a filter that lets one path through, a workflow with an unfiltered trigger, or a file the conductor cannot read all give the first |
| `environment` | A job's result may say the host or a tool stopped it, with the evidence (the result block gains `blocked: {kind: "environment", text}`), and a verify may give a finding the cause `environment` (review-rounds.md). Either parks here with no fix round. A local check or command that refuses to start also parks here at once, quoting its refusal and recording one `check.lost` (pipeline.md, A check that could not run). A plain `yard unpark` after the repair runs the step again; for a merge repair a new fix job gets either a fresh merge of main or the open merge left when its work could not be saved (section 3). A merge of main that git refuses for the worktree's own files (local changes or untracked files it would overwrite) parks here too, with git's message and the files it lists, and the worktree is left as it is; a plain unpark after it is cleaned tries the merge again (D-762-1) |
| `denied` | Fiber's reviewer refusing the last `yard job end` call with no form recorded also parks here, without a retry; `seen` gives the command's first line, excluding the form, and the reason verbatim. A job's result may say a guard refused a command (`blocked: {kind: "denied", command, text}`); the park's `seen` records the `command`. The taker changes the brief, rules that the job does not need the command, or, when the refusal is wrong and the command is not kept for the owner, overrides it (identities.md (A false refusal is overridden by a ratified decision)). An override is a team decision on the ticket, recorded by one role and ratified by another (never a lane, never itself), whose text holds the park's recorded command masked as a role's post, byte for byte; it covers that refusal and the same command refused again on the same ticket, word for word, and never a kind of command. `yard unpark <ticket> --override --decision <D-ticket-n>` is accepted only when such a decision exists, and is refused otherwise, naming what is missing: a decision on another ticket, an unratified or self-ratified one, a ratifier who is not a role, a text that differs from the masked command by a byte. yardd masks the command on the park record for comparison, never one the caller gives. The retry carries that original recorded command, never the decision text. The job's next brief carries the decision, its ratification and the command, and tells the job to run that command once, word for word. Refused again by the job told to retry it, the ticket parks `denied` again with `refused_twice: true`; that park takes only `--override --ran` from a role, since the one retry is spent: a bare `yard unpark` and `yard unpark --ruling` are refused too, and the owner's own unpark is not. A later job refused the same command is a first refusal again. Under the same decision, the role that made it or the one that ratified it may then do what the command would have done, itself, when its own standing instructions allow it to run a command another session was refused (where they do not, the park is moved to the owner): a push of the ticket's own branch or wip ref that is not forced, after reading the diff, changing no workflow file; `gh pr create`, `gh pr ready` or `gh pr comment` on the ticket's own PR, with any body file read first; or a `yard` command. Never a merge, a `git fetch` (that goes to the job's retry or the owner), a build, a test, a script or anything else that runs code the job wrote, a kill, or a read or write outside the worktree; any other command goes to the owner. The role never runs anything with the lane's worktree or clone as its directory or git directory (section 3's isolation rule in identities.md): a push is made from the role's own clone, fetching the commit by hash from `refs/yard/wip/<branch>` and pushing that hash to the ticket's branch; the `gh` and `yard` commands are run word for word from outside the worktree, with absolute paths. `yard unpark <ticket> --override --decision <D> --ran [--ran-as <text>]` then records `override.ran` {`command`, `ran` (what the role ran, from `--ran-as`, when a push from its own clone differs from the job's words; recorded as given, never checked), `by`, `decision`} before `unparked`, and the job goes on without running it; the `unparked` carries the override, so the next brief says which role ran the command and tells the job not to run it. A role may take this path at the first refusal when the job has no way to run the command. yardd accepts `--ran` only from the decider or the ratifier and only for what it can check exactly: one simple command (no `&&`, `\|\|`, `;`, `\|`, `&`, backticks, `$(`, redirects or `cd`, and no `$`, `~`, `*`, `?`, `[`, `{`, `(`, `!` or word-initial `#` outside single quotes: the shell would build arguments yardd cannot see) that is a `git push` to the ticket's repo's remote (`origin`) of exactly one refspec to the ticket's branch or wip ref, with no option but `-u`, `--set-upstream`, `-q`, `--quiet`, `-v`, `--verbose`, `--porcelain` and `--no-recurse-submodules`, spelled exactly (so never `-f`, `--force`, `--force-with-lease`, `--mirror`, `--delete`, `--all`, `--tags`, `--follow-tags` or `--recurse-submodules`, which can add refs) and no `+` refspec, and whose commits (committed ones only: an uncommitted file is not pushed) (those of the refspec's source that main lacks, each read on its own) yardd can read and none change a `.github/workflows/` file; or `gh pr create --head <the ticket's branch>`, `gh pr ready` or `gh pr comment` naming the ticket's PR or branch, with `--repo` or `-R` naming the ticket's repo (required: without it gh takes the repository of the role's own directory, which yardd cannot see), and with options spelled exactly, `--flag value` or `--flag=value` (a value joined to a short flag, `-Hx`, or a cluster, `-dRx`, is refused). Everything else it refuses, and the role files a card for the owner. When the role is refused too, that is final: the park is moved to the owner with the command and both refusals. The second false refusal of the same command by the same guard, on any ticket, files a ticket on the guard; the acting role files it (yardd records the refusal line verbatim and matches nothing across tickets). An override is never: the command reworded, split or wrapped to get past the guard; a command kept for the owner; a command run for the job with no ratified decision naming it; an edit that makes the guard allow more, which is the owner's. Making a guard refuse more is a role's. A command only the owner may allow becomes a `question` to the owner from the taker. Jobs do not push; the conductor does (contracts.md), so a refused push is usually a brief that should not have asked for one |

A denied stop takes its command from the completed, redacted harness record, not from the job's form; the form only selects among multiple refused calls.
The park preserves every line and matches the whole command for decisions and retries, while older single-line parks retain their existing interpretation.
A refused ending shown only by its first line is unverified: the omitted form cannot be authorized as though that line were the whole call.
If the record cannot establish a unique command, a secret was removed, or a home-directory replacement is ambiguous, the park retains the form's text but marks it unverified and refuses an override with the reason.
A verified `~` in a recorded command means the job user's home directory; the retry brief tells the job to write that directory out in full.
The taker may request `yard park correct-denial <ticket>` on an open denied park: yardd recovers the call from its job's transcript on the job host and checks it against the stored event, without taking command text from the caller.
Missing or insufficient evidence refuses correction with a reason, and no transcript text is sent, stored or logged on failure.

Overriding a `denied` park.
`yardd` checks only what it can check exactly, and refuses when it cannot check.
The rest of the rule is policy for the roles, in the `denied` row above and identities.md (A false refusal is overridden by a ratified decision).

| Rule | Detail |
|---|---|
| The decision | `--override --decision <D-name>` is required. `yardd` accepts it only when the decision is recorded on this ticket, is ratified by a role other than the one that recorded it (never a lane), and its text contains the park's recorded `command` masked as a role's post, byte for byte. A linked decision post must have been posted major and ratified by its addressee, and must not be objected, retracted or replaced; earlier ratification replies count without a new post. A minor decision promoted by a later ratification is not enough. Legacy ratified team decisions remain accepted. A park with no recorded `command`, an empty one, or one that masks to an empty string takes no override: an empty string is in every text. The command masked for comparison is the one on the park record, never one the caller supplies; the retry carries the original recorded command, never the decision text. There is no lookup of the newest matching decision and no structured field for the command |
| Refused twice | "Twice" is twice in a row for one job's command. A later job on the ticket refused the same command is a first refusal again and may use the same decision. A `refused_twice` park accepts only `--override --ran`; a plain `--override` is refused, since the one retry is spent |
| The guard | `yardd` records the second refusal with the refusal line verbatim and does nothing more: it does not match guards across tickets or map a guard to a repo. The acting role files the ticket on the guard |
| `--ran` | `yardd` reads the park's recorded command and refuses it unless it is one simple command: no `&&`, `\|\|`, `;`, `\|`, `&`, backticks, `$(`, redirects or `cd`. Then by its argv: `git push` only to the ticket's branch or `refs/yard/wip/<branch>`, on the ticket's repo's remote, with exactly one refspec and no `-f`, `--force`, `--force-with-lease`, `--mirror`, `--delete`, `--all`, `--tags` or `+` refspec, and refused when the commits to be pushed (those of the refspec's source that main lacks, each read on its own, so an edit a later commit reverts is seen) touch `.github/workflows/` or when `yardd` cannot read those commits to check; `gh pr create`, `ready` or `comment` only for the ticket's own branch or pull request, in the ticket's repo, with a `-R` or `--repo` naming the ticket's repo required (gh otherwise takes the repository of the role's own directory, which `yardd` cannot see) and one naming another repo refused. Every other command is refused. This is narrower than the rule the roles work under, on purpose: `yardd` allows what it can verify, and a role files a card for the rest. `--ran` records which role ran it, and is never recorded or shown as an owner answer |

How a job says it.
The briefs that end with a `STATUS:` line (`build.md`, `fix.md`, `merge.md`, `check-repair.md`, `diagnose.md`) gain, word for word:

An author job ends through `yard job end` (pipeline.md (A job ends through a tool)), and these are the `blocked` field of its form, of kind `environment` or `denied` with `details`, and for `denied` `command`, `cwd` and `refused`, each required.
The text below is the earlier form, a `STATUS:` line.

> If the host or a tool stopped you and the change is not the cause (a command killed for memory, a full disk, a service that is down, a missing program), end with `STATUS: BLOCKED environment: <what failed, with the command and its last error line>`.
> If a permission guard refused a command you need, do not try another way to run it. End with `STATUS: BLOCKED denied: <the exact command> | cwd: <the directory it ran in> | refused by: <the refusal line, word for word>`.

The conductor reads the first word after `BLOCKED`: `environment:` or `denied:` gives the `blocked` result of that kind, with the rest of the line as `text`.
A `denied:` line is split on the labelled markers ` | cwd: ` and ` | refused by: `, at the last occurrence of each, so a pipe inside the command survives, into `command`, `cwd` and `refused`.
A `denied:` line missing a part parks `denied` with the whole line in `text` and the parts it did give; it never falls to `job_failed`.
Any other `STATUS: BLOCKED` line is a failed job, as today.

What the conductor adds.
The taker should not have to ask, so the park's `seen` also carries what yard already knows: the host, the job's id, its model with the family and provider the job's row records, the worktree path, the head and the job log's path.
The job row does not record the harness (config's `harness` is read by the `not-harness` mark only, move.md section 9), so `seen` names none until it does.
An `environment` park adds a reading of the host that ran the job, taken by that host when the job's result is read, not by yardd: available memory, free swap, and free disk on the filesystem of the lane worktrees.
A worker's reading is the worker's; a result from a host that sends none says `not read`.
A build killed for memory prints no error of its own, and the reading is then the only evidence.
An `environment` park raised by a verify finding has a `seen` of one line per finding in `spec_gap`'s form (review-rounds.md section 1d), then all of the above: the host, the verify job's id, its model with family and provider, the worktree path, the head, the job log's path and the host reading.
The taker does not have to search the store for the machine or the log.

When the owner is the taker.
A `workflow_edit` park with no grant holder, and any park moved to `owner`, has its notice in the owner's Needs you.
Two console writes end it, both signed (identities.md section 4):

| Write | Effect |
|---|---|
| `POST /api/tickets/{id}/unpark` with `{"note": "..."}` or `{}` | `yard unpark` by `owner`, with the note when given |
| `POST /api/tickets/{id}/park-move` with `{"to": "<role>", "why": "..."}` | `yard park move` by `owner` |

A ruling, a new ticket body or a model choice stays a role's: the owner who wants one moves the park to the role with the reason.

A role's `parks` list in config (roles.md section 1) moves a reason to that role ahead of the repo's role, for every repo; when two roles list one reason, config load fails naming both.
So a reason is never on two lists.

When `parked` is appended, in the same transaction, `yardd` writes the park's notice to the taker (console-api.md, A stop's notice).
A park opens no thread:

| Field | Value |
|---|---|
| Kind | `park`, a new post kind, from `yardd` to the taker, in no thread |
| Headline and body | A card by console-api.md (One rule for every card to the owner), for every taker: the headline, body and next step of console-api.md (A stop's notice). The notice goes to the taker only, so it names no one it waits on. To the owner it adds who moved it, why and when. Ordinarily it offers "Let it continue" (the unpark write) and "Hand to a role" (the park-move write), each with its effect. A held workflow push or close offers workflow-specific controls instead: a held push may be sent back without the workflow change, while a held push with an unknown head or a held close cannot be sent back; each offers a hand to a role. To a role it gives the stop's actual next step as its action line. |
| Detail | `posts.detail`, under "Show the detail": the ticket's id, the reason, the step, `seen`, the log paths, how many times this ticket has parked with this reason, who moved it and why, and the commands that end it (`yard unpark`, `yard answer`, `yard settle`, `yard ticket close`). `yard ticket show` and `yard read` print the body, a blank line, then the detail |
| Ended | By `unparked` or `close.requested`, by a move, by a park again with another reason, or when the ticket closes. The notice is in no thread, so nothing is closed or resolved on it; a park thread written before parks opened none is resolved by `yardd` when its park ends, with an `event` naming who ended it. `yard settle` appends `unparked` when it leaves no open finding on a `round_limit` or `surveyor` park, or no stuck finding on a `finding_stuck` park, or no unanswered `spec_gap` finding on a `spec_gap` park; it releases no other park and no `spend.stopped`. No other end is accepted. `yard close` is gone (t-695), and the socket refuses `yard resolve --by yardd` |

So Needs you and `yard status` answer "what is stuck and on whom" with no new view, and a role's activation on a park (roles.md section 3) has the notice as its subject from the start.
With `[roles] sweep_minutes` above 0 a stop waits for the taker's shared sweep, unless its ticket is urgent, its reason is `denied`, or the owner's own action caused the stop (roles.md section 3, "The shared sweep"; t-2203).
A long role session gets the notice through `yard wait`, like any post.

`yard status` lists parked tickets with reason, taker and age (#182).
`parked` keeps its meaning, the ids this host holds; a new key `parks` lists every parked ticket as `{ticket, reason, taker, since, unparks}`, `unparks` being the trigger of a stop's `--until`, or null.
`GET /api/status` returns the whole `yard status` payload, to any reader but a job's token (`console-api.md`, "Every read wants a reader").

Backfill: the migration that adds the `park` kind gives every ticket that is stopped (its last `parked` or `spend.stopped` has no `unparked` or `close.requested` after it, so a later ack or tier change leaves it stopped, as the dispatcher reads it) a taker by the default table (`filed_by` where the table says so, the ticket's repo's role when it is NULL) and a `park` post, then a topic, whose body carries the step, `seen`, logs, count and commands as park topics did before `posts.detail` (such a topic is drawn as written; no migration moves its fields to a detail), so every park has a taker.
The migration cannot read the config, so the first open that has it sets each backfilled post's taker from the roles' `parks` lists and the `workflows` grant (`workflow_edit` goes to the first holder, or to `owner` with none).
It resolves stale park threads first and routes only still-open backfilled roots; settled roots keep their written body and do not add work to later opens (t-2978).

A second `parked` with the same reason while the park stands keeps the park and the taker and writes no post: the event, on the ticket's Activity, records the new `seen`, and the existing notice's detail names the repeated reason.
A new notice after an intervening release also names the repeat when the preceding park had the same reason.
A different reason writes a new notice, taker recomputed.
A role whose `parks` list changed in between uses `yard park move`.
A `park.moved` event changes who takes the park, not what the ticket last did: every check that the last record is a given park (`yard settle`, `yard adopt`, a lane's own unpark, the status group) looks past it, and `yard answer` reads the open park as `yard unpark` does, the last stop with no release after it, so the two never disagree on a moved park (t-1073).
`since` is the time of the first of the run of `parked` events with the reason the park has now, so a repeat does not reset the age.

A reminder's `notice.sent` records delivery on Activity, not a change in the ticket's work, so those same last-record checks look past it too (t-3203).

**A role's own stop.**
A park a role made by its own `yard job stop` or `yard lane stop` starts no run of that role from that park, by any route: as its taker, by a `wake_on` entry or by a commitment.
The role made the event, so it has nothing to learn from it.
The park is recorded, shown and counted as any other, and keeps its taker.
A one-shot commitment of the role that the park matches closes as done with the text `met by your own stop`, and writes no due post; a repeating one stays open and counts no fire.
Other roles' `wake_on` entries and commitments fire as usual, and another role's stop, and the owner's, start the taker as usual.
A `park.moved` ends this, also when it moves the park back to the role that stopped it: it writes the new taker its notice, as for any park, and a `stopped` park the conductor repeats after the move for the job stopped before it is not that role's own stop.
The `parked` event names the role in `stopped_by`.
Its stale alert has its own limit (section 4).
Decided D-1470-1, 2 and 7, and D-1473-1.

**A stop can say when to unpark.**
`yard job stop <ticket> --why <text> --until <trigger>` takes a one-shot trigger of roles.md section 2a, except `ticket:<id>:ci_ended`, `main:<owner>/<name>:green:<sha>` and `run:<owner>/<name>:<run id>:ended`, from any role; the owner's and `admin`'s are refused, and `yard lane stop` has no `--until`.
When the trigger fires, `yardd` unparks the ticket at the stopped step, with `by` `yardd` and `<trigger> fired` as the reason, and starts no run.

| Case | Rule |
|---|---|
| Refused | The command stops nothing and says which: a trigger that has happened or can no longer happen, a repeating form, `post:due`, `topic:<id>:closed` of a topic the owner started, any trigger on the stopped ticket, one of its jobs, or a topic, question or alert about it, and `host:<name>:free` of a host that is not configured (naming the hosts that are) |
| What fires it | What happens after the command checks the trigger, also while it is still stopping the jobs. A `ticket:<id>:job_ended`, `deploy:done` or `host:<name>:free` is recorded as it happens, never read from a time. `post:<kind>` is a post to the stopping role or to `all`, and never the stop's own park notice |
| The taker | A stop by a role that is not the taker starts the taker as any stop does, and the trigger still unparks. The taker acting on the park first (section 4, an action) drops the trigger, and so does any other release of the park, or a later stop of the ticket for another reason |
| It can no longer fire | The ticket stays parked and the taker is started, also when it is the stopping role: a ticket it waits on closed without what it waits for, its question was resolved with no answer, its host left the config, or `yardd` refused the unpark. The taker gets a post that says why |
| Another stop | A new `--until` replaces the pending one, and the output names the replaced one. A tick judges the trigger pending when it acts, not an earlier snapshot: a replaced trigger cannot unpark the ticket or end its replacement. A stop without `--until` keeps it, and the output says the ticket still unparks when it fires |
| A move | `yard park move` drops the trigger, says so in its output, records it on `park.moved` as `dropped_until`, and starts the new taker, which decides |
| Where it shows | `unparks when <trigger>` on the park's line in `yard status` and `yard ticket show`, and `park.unparks` in the console's ticket read |

The trigger is kept in the store, and `yardd` reads it on each tick, so a restart changes nothing.
The command writes it down before it stops anything, and it takes effect in the same write as the first `job.stopped`: no interruption leaves a recorded stop without its trigger.
A command cut off before that write has recorded neither, and is run again; the row it leaves waits for nothing and is deleted at a later `--until`, once a day old.
Decided D-1470-1, 3 to 6, and D-1474-1.

Rejected: an `alert` to one operating role for every park (the first form of #182).
That role would forward most of them, and Needs you would not show who has it.
Rejected: the conductor choosing the taker.
The routing would then be code in each step, and a new park reason could ship with none.
