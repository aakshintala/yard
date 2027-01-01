## 2. A job ends through a tool

A job ends its work by running one command, with the lane token it already holds:

```
yard job end done     --form <file>
yard job end question --form <file>
yard job end blocked  --form <file>
```

The form is a JSON file whose fields section 3 gives.
`yardd` checks it against the node's form and either stores it and answers `recorded`, or refuses with one line per fault ("`changed`: 7 lines, at most 5").
The job corrects the file and runs the command again.
The command is refused for any job but the caller's own.
After the first `recorded`, an identical repeat for the same job, outcome and JSON form (after the same leak scan used when storing it) returns the recorded handoff without another write; a different outcome or form is refused.

When the job's turn ends, the supervisor reads the result:

| The turn ended and | The node's outcome |
|---|---|
| `yard job end` was recorded | The outcome it named |
| No form was recorded, and Fiber's reviewer denied the last `yard job end` call | Park `denied` without a retry. `seen` gives the command's first line, not the form, and the reviewer's reason verbatim; another command's refusal does not count |
| It was not, and the harness reports no error | yard retries the job once (`job.retried`, rule `no_result`): the next turn is told that the last one recorded no result and to end with `yard job end`. If that turn also records none, the ticket parks `job_failed` with "no result recorded" |
| The harness failed | As today: `job.retried` by its rule, or `job_failed` |
| Its job dir or `exit` file is missing when `yardd` reads it, and no supervisor runs it | Lost (D-883-1): it counts toward no failure limit, the pass ends, and the node runs again with a new job (worker.md section 5) |

The outcomes of an author-side job:

- `done`: the work is finished.
  The next node runs.
- `question`: the job cannot go on without an answer that no doc gives.
  The form holds `question`, with what the job would do under each answer; `kind`, which routes the park: to the role `[questions]` names for it, else to a role whose `parks` lists `question`, else to the ticket's repo's role (`[repos.<name>] role`; amended: owner 2026-12-19, one role per repo).
  The kinds are `design`, `process` and `tools`; `[questions]` cannot add one, and naming another, or a role that is not configured, fails config load; and `checked`, the docs and lines the job read before asking, which is required.
  The ticket parks with reason `question`.
  A role that finds the question is another's, or the owner's, moves it with `yard park move`.
  The answer is a decision on the ticket.
  By default the unpark resumes the same session with it (section 4) and the node runs again; `yard answer --then <node>` sends the ticket to an earlier `job` node of its pipeline instead, as when an answer shows the diagnosis was wrong.
  Today a job in this position either guesses or ends `BLOCKED`, and a fresh job starts over.
- `blocked`: the job cannot go on and no answer would help: a guard refused a command the job needs, the host failed, main is red.
  A refused command the job does not need (tidying, say) does not end `blocked`: the job carries on without it, names what it left out in `left_out` (build, fix, repair) or `traps` (diagnose, merge), and ends as it otherwise would.
  A skipped test or check is never "not needed": a job that cannot prove its change ends `denied`.
  Exception: a build or fix records a refused final format, lint or scan in `left_out` and ends as otherwise; a final lint refused in this job or an earlier one goes in `left_out` and the job ends as `done` even when repairing a lint failure, because the local check runs it on the new head (parks.md, `denied`). A refused test whose only failure is the sandbox refusing a Unix socket also goes in `left_out`, when a dry run of the local check on the branch's files lists its suite (t-3445).
  The form's `blocked` field holds the kind (`denied`, `environment`, `flake`, `main_red`, `other`) and its details, which today are text after `STATUS: BLOCKED`.
  A `denied` also gives `command`, `cwd` and `refused`, each required, as today's `STATUS: BLOCKED denied:` line does.
  The park reasons are today's.
- A merge repair likewise records a refused final format, lint or scan, including one refused in an earlier job of the session, in `traps`, commits the merge and ends as otherwise.
  A refused test still ends `denied`, except one whose only failure is the sandbox refusing a Unix socket when a dry run of the local check, given the files the merged head changes against main, lists the suite that runs it: the merge names the test and its error line in `traps` and commits, and the local check runs it on the merged head (t-3445); the local check runs lint on the merged code before push (t-2954).
- Both `question` and `blocked` also take `summary`, required: one line of at most 80 bytes saying what stopped the job, which leads the stop's notice (console-api.md, "A stop's notice").
  A blank one, one over 80 bytes and one holding a newline are refused with the rule.

A review job ends the same way, `yard job end approved` or `findings`, and so does a verify, whose form lists each finding it was sent as closed or open; both carry their findings in the form in place of the `yard-review` and `yard-verify` blocks.
It does not hold the review worker's token, which stays with the worker (identities.md).
At a reviewer job's launch `yardd` mints a job token, as it mints a lane token: it permits `job end` for that one job and `slot run` for that job on its host (repos.md), and nothing else, and it dies when the job ends.
A verify judging a `test_gap` or regression finding runs the test it names through `slot run`, as a lane does; the command copies nothing back, since a reviewer job does not write its worktree.

What is removed, as each brief moves: the `STATUS:` line and its parser, the `CHANGED:` and `CHECK:` blocks, the per-finding lines, the `EVIDENCE` blocks, and the two review blocks.
The retry of a job that "ended done" with an unusable result goes with them.
So does the harness's `STATUS:` instruction for a job that ends through `yard job end`: its prompt does not ask for the line, and a line it writes anyway is not read.
Its harness exit decides only whether it ended clean; a clean end with no form recorded is `no_result` (parks.md), never done (harness.md section 1, D-642-1).

Reason: a refused form is corrected in the same session in seconds, where a mis-formatted last message costs a job.
And a third outcome, the question, needs a structured result to carry it.

Rejected: a schema passed to the harness for its final message.
Only some harnesses take one, and it cannot refuse and ask again.
Rejected: an MCP server in every job for this one call.
A command works in every harness that runs a shell, and each job already has the CLI and a token.

### Why a job failed

A ticket job that ends `failed` records a short reason in `jobs.reason`; one that succeeds leaves it NULL (t-1094).
`Store::finish_job_using` writes it with the end, taking the first that applies:

- The job ended by form: the outcome it named (`question`, `findings`, ...), or `blocked: <kind>` for a `blocked` form (`blocked: environment`, `blocked: denied`, `blocked: flake`, `blocked: main_red`, `blocked: other`).
  A `STATUS: BLOCKED` line from a job that has no form gives `blocked: environment` or `blocked: denied`.
- How the harness or command ended, as the job runner reports it in `Usage.failure`: `timeout` (past the job's limit), `exit <n>` (the harness or check command exited with code n), `signal` (it died with no exit code), `cut` (the harness died with no result line: a kill, an out-of-memory stop), `idle` or `tool_idle` (the supervisor stopped a silent session), `limit` (the harness hit a usage limit), `harness error` (it exited clean but reported an error), `lost` (the job dir or `exit` file was gone) or `stopped`.
- A Fiber hub connection failure records `helper connection: <error>` instead of `signal`; the error is redacted before it is recorded.
  A failed-job park also shows that error, including when a retry or context note is present.
- What `yardd` wrote when it ended the job itself, by the log's first word: `lost` (a worker or job lost), `stopped` (`yard stop`, a cancel), `discarded`, `not started` (a dispatch that never started).
- Otherwise `no_result`: the job ended with no form and nothing above.

So `yard query "select reason, count(*) from jobs where state='failed' group by reason"` tells a review that found problems (`findings`) from one that crashed.
A helper job's reason is the one `yard job` gives it, else this one.

## 3. The handoff form

The form a job submits with `yard job end` is its handoff: what it did, how to check it, and what the next session needs to carry on.
It is written at every job end, whatever the outcome, and stored in `handoffs` (`job`, `ticket`, `node`, `outcome`, `form` as JSON, `at`).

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

A reviewer and a verifier are sent `changed`, `check`, `left_out` and `weakened`, with `failing_test` and `failure_line` where the handoff gives them, and for a bug `symptoms`, `cause` and `verdict`, beside the ticket and every decision on it in full, as today.
`changed`, `check`, `left_out` and `weakened` are required of `build`, `fix` and `repair` alike and describe the whole branch, so the newest author handoff always holds all four.
The review briefs say what they are: the author's claims, to be run and checked, not facts.
A `weakened` that says `none` on a diff that adds an ignore attribute is a finding.
They are never sent `approach`, `rejected`, `traps` or `state`.
Those are the author's account of its own reasoning, and a reviewer that reads why the author thinks the change is right reviews the argument and not the code.
What a PR's description would say is what a reviewer may read.

A fresh author session (section 4) is sent the newest handoff of each earlier author node of the ticket, whole.

`approach`, `rejected`, `traps` and `state` are strings, and a job may give each as a list of strings instead (t-2520): yard joins the items with newlines, checks the joined string against the field's limits and stores that string, so every reader gets a string.
An empty list is an empty string.
A list holding anything but strings is refused, as is a list in any other text field.

Forms are config beside the pipeline: `[forms.<name>]` lists each field with `required`, `max_lines` or `max_bytes`, and `readers` (`pr`, `reviewer`, `author`, `role`).
The shipped forms are the table above.
Every text field passes the leak scan before it is stored, and a JSON form over 16,384 bytes is refused.
Each job's form brief states that total limit and its applicable field shapes, so jobs can submit a valid handoff without discovering the rules by refusal (t-2738).

Reason for writing it at every job end: the form is the record of the work whether or not a later session reads it, it is the only thing a fresh session has when the old one cannot be resumed, and a job cannot know at its end which of those will happen.

Rejected: asking for the handoff only when a fresh start is known to be coming.
The old session must then be resumed just to write it, which pays for the whole context once more, and cannot be done at all when the session's model is out of quota.
Rejected: free text.
The fields with readers other than the next author cannot be cut out of prose reliably.

## 4. A lane's session continues

### The rule

A lane has one author session per ticket.
It starts with the first author node that runs and is resumed by every later author node of the ticket, as the session-age rule below allows.
The table `sessions` (roles.md section 10) gains kind `lane` with the ticket as its key and no role.

This is the rule roles.md gives a role's session, applied to a lane, and it replaces spec 4.4's "A fix job gets the findings and the diff, not a resumed builder context."

A node's `session` setting is one of two values:

| `session` | What the node's job runs in |
|---|---|
| `continue` | The lane's author session, resumed. The default for `job` nodes |
| `fresh` | A new session that ends with the job and is never resumed |

`review` nodes take no setting: a review is always fresh, and its verify resumes the reviewer only under the limits of "Reviewers" below.
A `plan_verify` node's job is always fresh too, whatever its `session` says or defaults to: it neither resumes the lane's session, which is the planner's, nor prefers that session's model.
The shipped pipeline sets `continue` on `questions`, `diagnose`, `build`, `repair` and `fix`: the question pass starts the lane's author session, diagnose or build resumes it, and an answered question resumes it too, each as the session-age rule below allows (t-1083).
Rejected: `fresh` on `questions`, the earlier setting, because the work has no shape yet.
Diagnose or build then read again the ticket, docs and code the question pass had just read, 20,000 to 60,000 tokens a ticket (DECISION-tokens-1).

A `continue` node starts a new session, which then becomes the lane's author session, only when the old one cannot be resumed:

- The session-age rule (below) says fresh: the model picked for the node is not the session's model, or its harness is not the session's harness (a session is one model's), `why` `model` or `harness`; or the session is past its harness's cache TTL with a transcript over the limit, `why` `size`.
- The lane's host or the worktree's path changed (`worktree.rerooted`).
  The session's file is on the host that ran it, and a harness finds a session by the directory it ran in.
- The harness refuses the resume.
- A role or the owner ran `yard session reset` on it (roles.md section 10), naming the session `S-<n>` or the ticket `t-<n>`.
  A ticket with no lane session yet, or a closed one, has none to reset: the command exits non-zero with one line and records nothing (D-703-1).
- The job is the retry of one that was cut short (`job.retried` rule `cut`, parks.md section 1) and the harness cannot resume the cut job's session (a killed process or a lost worker can leave none behind): it starts new with the full brief, `why` `cut`.
  A cut retry whose session can be resumed resumes it, under the rules above, and is sent what is new, the note about uncommitted work with it, as a no-result retry is (t-1085: a fresh start re-reads 50-150k tokens the session already held).
- The job is the retry of one whose context filled up ("A context that fills up" below): `why` `context`.

The new session's prompt is the node's brief in full, with the newest handoff of each earlier author node.
`job.model_picked` gains `session` (`resumed`, `new`, `fresh`) and, when a `continue` node started new, `why`.

Model picking changes in one way.
For a `continue` node whose list holds the session's model, that model is picked while it has quota, ahead of the list's order.
A session is given up for a better-placed model only when its own cannot run.

Session files.
A lane's session file must outlast the waits between its jobs, so the harness layer sets each harness's own retention to no less than `[jobs] session_keep_days` (default 60) where the harness has such a setting; a file gone sooner is the third cause above.
Claude Code's setting, `cleanupPeriodDays`, is given to each author job with `--settings`.
A harness that refuses a resume only after its job started (the session file is gone) fails that job with its text; yard retries it once as a new session from the handoffs, recorded `job.retried` with rule `session_refused`.
After-merge deletes the ticket's session files on its host with the worktree; Fiber keeps its sessions in its hub, so after-merge asks the hub on that host for the exited sessions whose workspace is the worktree, archived ones included, and deletes each through it.
A cascade that would reach a session of another workspace deletes nothing for that session, and a stopped hub that still holds sessions for the worktree is an error to retry, not a finished cleanup.
The session log (harness.md section 3) is the record that is kept.

### The session-age rule

One function, `session_age::decide` (`src/session_age.rs`), decides resume or fresh for every session yard resumes: a lane's author session here and a role's session (roles.md section 10).
It is given the session's last turn (its model, harness, when it ended and its transcript size) and the next turn's model and harness, and checks in this order:

1. A different model or harness from the last turn: fresh.
   Effort is part of a recorded model, so a role's session with another effort starts fresh, except in a covered owner thread, where the model comparison leaves effort out and a change of effort alone keeps the conversation (roles.md section 10, "The owner's pick").
   Lane sessions also compare the model without effort, as before.
   The harness comparison still applies.
2. Inside the harness's cache TTL, measured from the end of the session's last turn: resume, whatever the size.
   The TTL is `[harness.<name>] cache_ttl_minutes`; unset, claude is 60; fiber and grok 30; antigravity and any unknown harness 5.
   For a role's session whose last activation recorded `prompt_cache` `5m` (roles.md section 1) the TTL is 5 minutes, not the harness's, whatever the role sets now; one that recorded `1h`, as every Claude Code activation of a role without the key does, keeps the harness's.
3. Past the TTL: resume when the transcript is under the session's limit: `[jobs] resume_max_tokens` (default 100,000) for a lane's author session, `[jobs] role_resume_max_tokens` (default 40,000) for a role's session (roles.md section 10).
   A lane between the two limits resumes; a role between them starts fresh.
4. Past the TTL and over the limit: a fresh session sent a handoff, the session's own final text whole and the PR's unsettled findings (the ticket's open findings), in place of the 1,500-byte tail an earlier activation's final text is otherwise cut to.
   A role's brief leaves that tail out when the handoff carries the same text whole, so it is not sent twice (roles.md section 3, "A returning subject").
   A lane's new session already carries the newest form of each earlier author node whole and adds the findings.

A covered owner thread with `owner_threads.prompt_cache` set instead uses the harness's own TTL for step 2 even when the preceding run recorded `5m`; the recorded setting still describes the actual cache.
This exception does not apply when that key is absent, or to any other session.

Why: a resume inside the cache's lifetime reads the context at about a tenth of the price of a fresh session re-reading the ticket, docs and code; past it the whole context is written again, which still costs less than a fresh read for a small transcript and more for a large one.

What is recorded per session (`sessions`): `last_ended_at`, when its last turn ended, now kept for lane sessions too; `transcript_tokens`, the context the harness reported for the last turn; and `transcript_estimated`, 1 when the harness reported none and the size is the run log's bytes over 4.
A resumed run's estimate is added to the session's earlier one, and a reported context replaces it.
A new lane session clears all three.

A last turn of no known time counts as past the TTL.
A transcript of no known size (a session from before sizes were kept, or a run whose log could not be read) is resumed: only a size known to be over the limit costs the session its transcript.

### What a resumed node is sent

A resumed session already holds the ticket, the code it read and what it did.
Its prompt is short:

1. One line naming the node and what is asked: "Fix the findings below", "The local check failed", "Your question is answered".
2. What is new since the session's last prompt: decisions on the ticket, the ticket's body if it was edited, notes to the lane.
3. The node's own input: the open findings with their causes, or the failed tests and the last 200 lines of the check's log, or the conflicted files.
4. The lines on how to end, with the node's form.

A fix job is not sent the diff.
It wrote it.

### Skills

A `job` or `review` node may name skills from the owner's pack with `skills`; which job takes them, the pin and the brief are in skills.md, "Skills of pipeline jobs".

### Compaction

A long ticket fills the session.
roles.md section 10 settled the approach for roles, and it holds here: compaction is not the loss; losing what was compacted away without putting the fixed state back is.

- `[pipeline.<name>.<node>] compact_window_tokens` on a job node sets the window the harness compacts at, as roles.md's does for a role.
  Default 150,000; config load refuses a value below 100,000 or a non-integer, naming the key.
  A resumed job receives its node's value, subject to the harness limitation below.
- After a compaction the harness layer reports `compacted` (harness.md section 3), and yard puts the brief back into a session that no longer holds it (harness.md section 1): the ticket's id, title, body and done-when list, every decision on the ticket, and the open findings.
  It does not put a handoff back.
  The summary the compaction wrote already covers what a handoff would say, and the brief is the part a summary may not paraphrase.

| Harness | Result |
|---|---|
| Claude Code 2.1.337 | Compacts at once. A session of four turns, 269,613 tokens, resumed with `CLAUDE_CODE_AUTO_COMPACT_WINDOW=100000` compacted before its first turn (`compact_boundary`, trigger `auto`, 269,613 to 6,792 tokens), and that turn read 24,320 tokens. A session that is one message of 269,000 tokens tried and failed (`compact_result: failed`) and the turn ran on the whole context: a compaction keeps the newest exchange, and there was nothing older. Claude Code takes no window under 100,000 |
| Fiber 0.0.0 (390de50) | Compacts at once. Fiber's window is `compaction.tokens`, a token count (it also compacts at `compaction.window_fraction`, 0.7 of the model's context by default, whichever comes first; yard leaves the fraction at Fiber's default, so a window over what the model holds compacts at 0.7 of it). A session of four turns, about 150,700 tokens on `opencode-go/muse-spark-1.3-contributor`, resumed with `fiber ask --resume -c compaction.tokens=100000` compacted before its first request (`compaction_started`, trigger `auto`; `compaction_completed`, `tokens_before` 140,383), and the turn's two requests then read 757 and 6,039 tokens. yard's Fiber driver gives a new session the node's `compact_window_tokens` as `compaction.tokens` in the hub's `start` overrides. Fiber's hub resumes a session with no overrides, so a resume uses Fiber's own window until aakshintala/fiber#6379 is on the lane hosts |

Rejected: a fresh session from the handoff at every phase.
It is the cheapest prompt and throws away exactly what a fix needs: what the builder tried.
Rejected: a fresh session whenever the cache has expired.
A small transcript is cheaper written again than read fresh, so the session-age rule (above) goes fresh past the TTL only over the session's limit: `resume_max_tokens` for a lane, `role_resume_max_tokens` for a role.
Rejected: no compaction limit short of the model's own.
Cost per turn grows with the context, and a fix is many short turns.

### A context that fills up

A job whose reads fill its context faster than compaction can empty it dies with Claude Code's error "Autocompact is thrashing: the context refilled to the limit within 3 turns of the previous compact, 3 times in a row."
(t-1430 job 28388, t-1500 job 28880).
yard knows it by the words "Autocompact is thrashing" in the job's `stderr`.
It does not read the job's text for them: that is a model's words, which may quote the error.

It covers every job that writes code: build, fix and merge repair.
Such a job is tried once more, without a role, logged as `job.retried` with rule `context_full`:

- The retry starts a new session (`why` `context`), since the old one is what filled up.
  On a `fresh` node it is `fresh` with the same `why`, and never becomes the lane's session.
- The worktree stays as the dead job left it; nothing uncommitted is thrown away.
- Its brief ends with fixed reading limits, put back after a compaction too, on a `continue` and a `fresh` node alike: at most 200 lines per call; one file per call, never several large reads at once; at most 6,000 bytes printed by every search, command and test; each part's code and tests written before reading for the next; and `git status` and the diff read first.
- The output is capped by writing it to a file, keeping the command's exit status and printing the file's end.
  Rejected: a pipe into `head -c 6000`, which reports `head`'s success for a failed test and can stop the command once the cap is reached.

It is one retry per step, not per commit: a job of the kind that does its work, or an unpark, starts the count again.
It spends no other automatic retry, and no other retry runs on top of it, whatever way it fails.
If it fails, the ticket parks as that job would (`job_failed`, or `merge_conflict` for a merge repair), and `seen` says that the context filled up, whether it filled it again or failed another way.

A failed job's park (`job_failed`, or a merge repair's) names the log that has content: `stderr` in place of an empty text, and both when the context filled up beside some text.

The limits are in the retry's brief only, not in every build brief: every brief would pay for the text (P-11529).
If more than three tickets hit this in any 7 days, design looks again at one line in the build brief.

### Reviewers

A reviewer never resumes an author's session and no author resumes a reviewer's.
A full review, a re-review and every `second_review` node are new sessions, sent the earlier findings as today.
Independence from the author is the point of the step, and a reviewer's context holds only its reading of the diff.

One reviewer session is resumed: the verify after a fix resumes the session of the reviewer that raised the findings (t-1086).
That reviewer is the newest review or verify job of the verify's node.
The verify resumes it when all of these hold, and otherwise starts fresh with the full verify brief, as before:

- The node is not a `second_review` node.
  A review by another model family stays fresh.
- The fix's diff since the reviewed head (`Git::lines_between`, the fix's base to the head, as `git diff --numstat -M`) changes no more than 200 lines, added and deleted together.
- Every file the diff touches is named by an open finding of that same reviewer.
  A finding another reviewer raised does not count: the resumed reviewer knows only what it looked at, so a file new to it goes fresh.
  A finding that names no file (a missing test, say) counts as naming every file, so while one is open only the 200-line limit applies (D-1086-1).
  A finding names a file by its path from any root, or by its name.
- The session-age rule allows it: the same model and harness, inside the TTL or under `resume_max_tokens`, with the reviewer job's run log as the transcript size.
  A session over the limit is not handed off; the verify goes fresh.
- The harness can resume the reviewer's job.
  A resume the harness refuses retries once as a fresh verify (`session_refused`).
  Fiber's hub refusing the `model` command a resumed session is sent to set its thinking level (`hub rejected model`) is such a refusal; the retry is the same round, since rounds count fixes (t-1165).
  A resumed session whose job ran at the same model and effort is sent no `model` command: Fiber refuses one naming the session's reviewer model.

The resumed verify is sent the verify's ask, "check each finding below, and review this diff itself for new problems", then the brief from the author's claims on: the builder's claims per finding, the fix's diff since the reviewed head (the `git diff` of the fix, as a fresh verify gets it), the fix report and the findings.
`job.model_picked` records `session` `resumed`, or `fresh` with `why` naming the rule that sent it fresh: `second_review`, `fix_size`, `fix_files`, `refused`, `harness`, `size`, a session-age reason, or `no_reviewer`, `no_fix`, `fix_unread` when there was nothing to resume or measure.
A verify is not the lane's author session and changes nothing in `sessions`.

Why: a fresh verify reads the docs, the ticket, the claims and the diff again, two or three fresh sessions per fix round; the reviewer that raised the findings already holds them.
The two limits keep the resumed reviewer on what it read: a large fix, or one that reaches a file it never looked at, is a new change and gets a fresh reading.
