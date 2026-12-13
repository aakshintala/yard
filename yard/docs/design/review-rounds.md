# Design: why a review ran long, and a confirmed cause before a bug builds

Status: proposal, 2026-12-03. Changes the lines of `contracts.md` and `spec.md` listed in "Contract changes". Items marked UNVERIFIED are claims nobody has checked. What was chosen, and what was rejected, is in "Decided".

## Evidence

From 255 merged tickets of another project, run through the tooling yard replaces.

Fix rounds per ticket:

| Rounds | 0 | 1 | 2 | 3 | 4 or more |
|---|---|---|---|---|---|
| Share of tickets | 30% | 25% | 19% | 15% | 11% |

The main cause of the later rounds, in ten of the longest:

| Main cause | Tickets |
|---|---|
| An implementation defect the fix never closed | 4 |
| A fix that broke something else | 2 |
| New or shifting findings each round | 2 |
| The PR body | 1 |
| Mixed | 1 |

| Finding | What it means for this design |
|---|---|
| A wrong ticket or plan was rarely the main cause of rounds; it showed up as a ruling or a re-plan | No plan step (section "What is not built"). A gap in the ticket parks for a ruling at once (section 1d) |
| Most 3-round tickets needed a ruling, which surfaced in round 2 or 3 | The review names a `spec_gap` in round 0, so the ruling comes before the first fix, not after the second (section 1d) |
| The worst cases were rulings that never reached the ticket text | Every ruling that unparks a ticket is a decision the briefs carry (section 1f) |
| A fix that never closed its finding was the largest single cause | Ticket #140 makes the fix job claim each finding closed; ticket #141 parks a finding two verifies leave open. A cause on each finding tells the verify and the role which kind of failure it is (section 1) |
| A fix that broke something else, and findings that shift each round | A verify adds only `regression` findings in the fix diff; anything else becomes a ticket (section 1g). A finding's identity is its row id (section 1b) |
| Predictors of a long review: an unconfirmed cause; a bug that shows only on a platform the gate does not run; a change to test seams or the gate's own rules; new UI behaviour the area's document does not cover; a fix mixed with the check that proves it | A bug builds only on a confirmed cause (section 2a); a platform-only bug names the CI job that proves its fix (section 2c); the question pass asks about the last two (section 2d) |
| Tickets with a quoted doc line, a named file and line and a stated cause landed in 1 or 2 rounds | The diagnosis must name the file, the line and a failing reproduction (section 2a) |

Yard's own record so far, 14 merged tickets:

| Rounds | 0 | 1 | 2 | 5 |
|---|---|---|---|---|
| Tickets | 2 | 8 | 3 | 1 |

Yard has too few tickets for shares to mean much. What yard lacks is the record to say why its one 5-round ticket ran long: findings carry text and a state, no cause. Section 1 adds that record; the console reads it (section 1e), so the next count of causes comes from the store, not from reading transcripts.

## Fit with tickets #140 and #141

| Ticket | What it adds | How this design fits |
|---|---|---|
| #140 | The fix job ends with one line per finding, `F-<id>: FIXED <file>:<line> <test>` or `F-<id>: NOT FIXED <why>`; `fix.done` records `unclaimed` | The verify reads those claims beside each finding's cause. A `FIXED` line with `no test:` on a `test_gap` finding is the verify's cue to keep it open. Nothing here changes #140's lines |
| #141 | A finding two verifies in a row leave open parks with `finding_stuck` | Its `seen` lists each finding's cause after its id. The role's moves there gain one: a stuck finding whose cause the role judges `spec_gap` is answered as in section 1d. #141's counting by finding id is the identity rule of section 1b. When a round limit holds at the same time, the park is `finding_stuck` and its `seen` says the limit is reached too. |
| #85 | A role can settle any open finding | A settle sets `disputed` (section 1c). Before #85 lands, only findings held for surveyor can be settled, so only they can become `disputed` |

## 1. A cause on each finding

### 1a. The causes

| Cause | Meaning | Who sets it |
|---|---|---|
| `implementation` | The change is wrong | Reviewer proposes; verify confirms or changes |
| `regression` | A fix round broke it | Verify, on each new finding it adds |
| `spec_gap` | The ticket or a design document does not settle it | Reviewer proposes; verify confirms or changes |
| `test_gap` | The code is right; a test is missing or would pass on broken code | Reviewer proposes; verify confirms or changes |
| `environment` | The host or a tool failed, not the change: a loaded host, a missing setup step, a refused command | Verify. A fix or build job reports the same through its result (parks.md section 2) |
| `older` | The defect predates the change | Verify, on each finding it lists in `preexisting` (today's `finding.filed` path) |
| `disputed` | The reviewer is wrong; a role settled it | `yard settle` |

A reviewer proposes only `implementation`, `spec_gap` or `test_gap`: the review brief already tells it to report only defects this change introduced, and it cannot know a fix round's effects. A verify may change a cause to any of `implementation`, `spec_gap`, `test_gap`, `environment`, or to `older` by listing the finding in `preexisting`. Only a settle sets `disputed`, and nothing changes a cause after it. A ruling with `--not-a-gap` sets `implementation` (section 1f).

### 1b. Identity and storage

A finding is its row in `findings`, named by `findings.id`, across every round. Its text and line are not its identity: a finding whose line moves after a fix keeps its id, and a verify answers it by that id. A reviewer never sees findings from an earlier review, so it cannot raise one twice; a verify that sees the same defect under a new line answers the existing id, and may not add it as `new` (section 1g).

Storage:

| Where | What | Written by |
|---|---|---|
| `findings.cause` | The current cause: one of the seven, or NULL for a finding recorded before this column | Migration `<stamp>_finding_causes.sql`: `ALTER TABLE findings ADD COLUMN cause TEXT CHECK (cause IS NULL OR cause IN ('implementation', 'regression', 'spec_gap', 'test_gap', 'environment', 'older', 'disputed'))` |
| `review.done` | New field `causes`: one cause per id of `findings`, in the same order | `Store::record_review`, in its transaction |
| `verify.done` | New field `causes`: an object from finding id to cause, for every finding whose cause the verify set: those it changed, every id of `preexisting` (`older`) and every id it added (`regression`). Absent or empty when it changed none | `Store::record_verify`, in its transaction, with the column updates |
| `findings.settled` | New field `cause`: `disputed` | `Store::settle_findings` and `settle_findings_with_ruling`, with the column update |

The column is the current cause, for queries. The events are the history, and they are what `position` reads, since it reads no table (contracts.md rule 4). Both are written in one transaction, so they never disagree. A finding with cause NULL is read as `implementation` everywhere.

`Store::record_review` takes `findings: &[(String, Cause)]` in place of `&[String]`. `Verdict` gains `causes: &'a [(FindingId, Cause)]`. A verify cause for a finding the store shows closed is dropped, as its `open` entry is today ("Settlement is final").

### 1c. What the briefs ask, word for word

The findings a fix or verify job is sent render as `[<id>] (<cause>) <text>`.

`briefs/review.md` and `briefs/review-behaviour.md`: the sentence "When the right answer is not settled by any doc, ADR or amendment, start the finding with `UNDECIDED:` and say what must be decided." (in `review-behaviour.md`, "When the right behaviour is not settled") is replaced by:

> Give each finding a cause: `implementation` when the change is wrong; `test_gap` when the code is right but a test is missing or would pass on broken code; `spec_gap` when no doc, ADR or amendment settles what is right, and then say what must be decided.

Their example block becomes:

```yard-review
{"findings": [{"text": "src/widget.rs:42: drops the fourth item when the list is full", "cause": "implementation"}]}
```

and "with one string per finding" becomes "with one object per finding". A finding that is a bare string, or has no `cause`, or a cause outside those three, fails the parse, so the job fails as a bad output does today.

`briefs/verify.md`: after the bullet list, add:

> Each finding shows its cause after its id. When the evidence shows another cause, give it in `causes`: `implementation`, `test_gap`, `spec_gap`, or `environment` when the host or a tool failed and the change did not. Leave out a finding whose cause stands. A finding in `preexisting` takes the cause `older`; do not list it in `causes`.

The sentence "You may add a new finding only when it is a P1 (wrong results, a crash, lost data or a security hole) that the fix diff itself introduces. Nothing else is new." becomes:

> You may add a new finding only when it is a P1 (wrong results, a crash, lost data or a security hole) on a line the fix diff added or changed. Its cause is `regression`. A defect you see anywhere else is not a finding: put it in `elsewhere`, one string each, and it becomes a ticket.

Its example block becomes:

```yard-verify
{"open": [12], "new": ["src/widget.rs:51: the fix leaks the file handle"], "surveyor": [], "preexisting": [14], "causes": {"12": "test_gap"}, "elsewhere": []}
```

`causes` and `elsewhere` may be absent. A verify that names in `causes` a finding id it was not sent fails the job, as an unknown id in `open` does (#14).

`yard settle` sets `disputed` on every finding it closes: a settle closes a finding with no fix, which is a ruling that the finding is wrong. Its ruling text is recorded as the `role` decision, as today.

### 1d. What reads the cause: the round rule

A `spec_gap` finding parks the ticket at once. Fix rounds cannot repair a ticket: a fix job given an unsettled question either guesses, which a later review contests, or refutes, which the verify cannot judge.

| Item | Value |
|---|---|
| Park reason | `spec_gap`, new in `ParkReason` |
| When | The position would start a fix or merge and an open finding has cause `spec_gap` (from the last `review.done` or `verify.done` cause for it) that no `unparked` since names in `findings` |
| Step | `fix`, before the fix job starts: the park is not a round |
| `seen` | `spec gap for <role>: [<id>] <first line of text>`, one per finding |
| Who is asked | The role that filed the ticket, from the new column `tickets.filed_by` (migration `<stamp>_ticket_filed_by.sql`, NULL for tickets filed before it). `yard ticket new` sets it from the actor. When it is NULL, `owner`, `yardd` or not a configured role, surveyor is asked, as owner of triage (spec 4.2) |
| How it is asked | A `park` activation of that role (roles.md section 3), whatever its `parks` list holds: `spec_gap` ignores a `parks` override when the park's taker is chosen. Until activations exist (roles.md R5), `yardd` posts an `alert` from `yardd` to that role with the ticket and the `seen` text |

The role's moves:

| Move | Command | Effect |
|---|---|---|
| Rule | `yard unpark <ticket> --ruling <text> [--doc <path>]` | Records `<text>` as a `role` decision (`D-<ticket>-<n>`) and appends `unparked` with `ruling` (the decision's name) and `findings` (the `spec_gap` ids it answers), in one transaction. The finding stays open with cause `spec_gap`; the next fix job gets the decision in its Amendments and implements it, and the verify closes it as usual |
| The reviewer is wrong | `yard settle <ticket> <finding> --text <why>` (needs #85) | Closes the finding as `disputed`; when no unanswered `spec_gap` finding is left, it also releases the park |
| The ticket is wrong | `yard ticket close <ticket> --reason <why>` | As today; the role files the corrected ticket |

`UNDECIDED:` findings. Every finding the review would have started with `UNDECIDED:` is now a `spec_gap` finding, so the doc-line path of spec 4.5 and contracts.md Reviews is not reached by new findings. A lane's proposed doc line was a ruling no role made; the `spec_gap` park replaces it with a ruling a role records. The `surveyor` field of `verify.done`, `ParkReason::Surveyor` and the `UNDECIDED:` prefix stay readable for records from before this design, and are removed in a later ticket once no open ticket holds one. Internal `spec_gap` findings park too (Decided, 1).

An `environment` finding parks at once too, with reason `environment`, for the tooling role (parks.md section 2). Its `seen` is one line per finding in `spec_gap`'s form, then what parks.md section 2 gives every `environment` park (D-157-1). No fix job is sent a finding the change did not cause. When one verify leaves both a `spec_gap` finding and an `environment` finding open, the ticket parks `environment` first; the verify that the plain `yard unpark` runs after the repair decides whether a `spec_gap` finding still stands, and only then does the ticket park `spec_gap` for its taker. Rejected: `spec_gap` first, which asks the filer about a verify that ran on a broken host. Rejected: one park for both, since a park has one taker (D-157-1). After the repair a plain `yard unpark` runs the verify again, which closes the finding or gives it another cause. That verify may leave the finding open as `environment` and omit it from `causes`, so the runner takes the host reading for any verify that leaves a finding open, and the repeated park shows it. A ruling given on an `environment` park (`yard unpark --ruling`) answers the repair and names no `spec_gap` finding in `findings`: the verify that runs next decides whether a gap still stands. The verify the unpark runs again takes the place of the one that ran on the broken host, and its verdict is undone once: an unpark of a replacement verify that ended blocked undoes nothing more.

The round alert at 4 and `round_limit` at 6 are unchanged. #141's `finding_stuck` is unchanged.

### 1e. What reads the cause: the console

`GET /api/tickets/{id}` gains:

| Field | Type | Meaning | Source |
|---|---|---|---|
| `rounds` | integer | Fix rounds so far | `position()`'s round count |
| `findings[].id` | integer | Finding id | findings.id |
| `findings[].cause` | string | Current cause; `implementation` for NULL | findings.cause |
| `findings[].state` | `open`, `closed` | | findings.state |
| `findings[].text` | string | First line of the finding | findings.body |
| `findings[].raised` | integer | Round it was raised in: 0 for the first review, `n` for the verify of round `n` | the event that carries its id first |
| `findings[].closed` | integer or null | Round whose verify closed it, or the round in which a settle closed it | `verify.done`, `findings.settled` |
| `round_causes[]` | `{round, causes[]}`, each of `causes[]` a `{cause, share}` | Each fix round's causes and the share of the round each takes (rule below); shares are fractions that sum to 1 | events and findings.cause |

New `GET /api/rounds?days=<n>` (default 7, at most 90): over the tickets whose `merge.done` is in the last `n` days. Yard is sized for a project that merges about 30 tickets a day, so 7 days is about 200 tickets.

| Field | Type | Meaning |
|---|---|---|
| `tickets` | integer | Tickets counted |
| `per_ticket[]` | `{rounds, tickets}` | Tickets by fix-round count, buckets `0`, `1`, `2`, `3`, `4+`, as the Evidence table |
| `by_cause[]` | `{cause, rounds, share}` | Fix rounds by cause, `rounds` a number with one decimal place, and each cause's share of all fix rounds in the window, `share` in whole percent |
| `description_notes[]` | `{filer, notes}` | Missing-part notes sent in the window (`descriptions.md`, section 3), per filer as the ticket stores it, most first. Over the window by note time, not by merge |

A fix round's causes: a round whose fix job was sent `n` findings gives 1/`n` of a round to the cause, at the time the store is read, of each. A round sent two `implementation` findings and one `test_gap` finding counts as two thirds of a round of `implementation` and one third of `test_gap`. There is no `mixed` row: the Evidence used one for its ten hand-read tickets, and at a few hundred rounds a week a catch-all row would hide what to fix. The System or Activity tab shows `by_cause` as one table; layout follows console-api.md's rules.

### 1f. What reads the cause: the roles design's misses

A `spec_gap` finding is a miss for the question pass when the pass ran on the ticket, and a miss for the filer when a role filed the ticket: the pass did not ask, and the filer did not settle it in the text.

roles.md section 9's `misses` table (ticket R2) gains three columns and one kind:

| Column | Meaning |
|---|---|
| `kind` | Adds `spec_gap` to `context` and `commitment` |
| `post_id` | Becomes nullable: NULL for a `spec_gap` miss |
| `ticket`, `finding` | The ticket and finding, for a `spec_gap` miss; NULL otherwise |
| `against` | Whom the miss counts against: a role name, `questions` for the question pass, or `review` for the review that named the finding |

`yard unpark --ruling` on a `spec_gap` park writes, in its transaction, for each finding it names, with `by` the role ruling and `why` the ruling's decision name:

| Row | Written when |
|---|---|
| `against` `questions` | The record holds a `questions.done` |
| `against` `tickets.filed_by` | `tickets.filed_by` is a configured role. When it is NULL, `owner`, `yardd` or not a role, no filer row is written: surveyor, asked as the fallback, did not file the ticket, and the owner's misses are not counted |

A ruling that only points at a document line that already settled the question is not a gap: the review gave the finding the wrong cause. `yard unpark <ticket> --ruling <text> --doc <path> --not-a-gap` says so:

| Rule | Detail |
|---|---|
| Refused, writing nothing | Without `--doc`; on a park other than `spec_gap`; or when `<path>` is not a file on the repo's base branch (the new `Git::exists_on_base(repo, path)`, which fetches first), so the line was there before the ticket's change |
| Cause | Each finding it names takes cause `implementation`, in the column and as `causes` on `unparked`, in the ruling's transaction. The finding stays open; the fix job gets the ruling, with the document, in its Amendments |
| Misses | No row against `questions` or the filer. One row per finding with `against` `review`, `by` the role ruling and `why` the decision's name |
| Record | `unparked` carries `not_a_gap: true` |

The self-improvement run (roles.md section 4) lists the role's `--not-a-gap` rulings of the period with its misses, so a role that uses the flag to clear its own misses is seen. The `review` misses are counted per day on the System tab beside the `questions` ones.

The asked role is never charged as such: it is charged only when it is also the filer. A settle (`disputed`) or a close writes none: the gap was not real, or the ticket goes away. The self-improvement run (roles.md section 4) reads the role's `spec_gap` misses with its other misses. The `questions` misses are counted per day on the console's System tab beside the question pass's hit rate, which the conductor already logs (spec 4.5).

### 1g. A decision made mid-review reaches every later job

Today: every model job's brief is the ticket's title and body, then `## Amendments` listing every settled decision `D-<ticket>-<n>` (`Conductor::brief` in `drive.rs`). `yard answer` and `yard settle` record a `role` decision in the same transaction as their event, and a `role` decision is settled when recorded. So a ruling given through either command reaches every later fix, review and verify brief of the ticket.

The gap: a ruling given on the board, as a `decision` post or a reply in a topic, and acted on by a bare `yard unpark`. The post is not a row in `decisions`, and `unparked` carries only `by`, so no later brief holds the ruling. Today a role that rules on a `job_failed`, `round_limit` or `head_moved` park does exactly this.

The fix: `yard unpark` gains `--ruling <text>` and `--doc <path>`. With `--ruling`, it records a `role` decision and appends `unparked` with `ruling` in one transaction, as `yard answer` does. It is required on a `spec_gap`, `cause_not_found` or `no_ci_job` park, where unparking means a role ruled; on other parks it is optional, since an unpark after a host repair or a merge conflict resolved by hand rules on nothing. A `decision` post stays a board record; its charter-level meaning is roles.md's, not the conductor's.

A ruling that changes what the ticket asks changes the ticket. Rulings left beside an unchanged body were read by one job and missed by the next, and a filer's own done-when line can be the thing that is wrong. `yard unpark --ruling <text> --body <file>` replaces the ticket's body with the file's text in the ruling's transaction and appends `ticket.body_changed` with the old body, the ruling's decision name and `by`. Every later build, fix, review and verify brief is built from the new body, and the ruling still appears in Amendments as the reason. `--body` without `--ruling` is refused: the body of a ticket in flight changes only with a recorded reason.

### 1h. New findings each round

| A scoped verify may | Cause |
|---|---|
| Answer each finding it was sent: closed, `open`, `preexisting`, held for surveyor (old records only), and change its cause (section 1c) | As given |
| Add a P1 on a line the fix diff added or changed | `regression` |

| A scoped verify may not | Where it goes |
|---|---|
| Add a finding in code the fix did not touch | `elsewhere`; `yardd` files each entry as a ticket with `Store::file_once` and appends the new event `sighting.filed` {`text`, `ticket`}, in the verify's transaction. It joins no round |
| Add a finding below P1 in the fix diff | Not reported. The P1 rule is today's (contracts.md Reviews) |
| Re-raise a sent finding under a new line | Answers the existing id |

### 1i. Two reviews of one head and node

A review job can run twice on one head: a job retried after it failed or was lost, or a node run again with nothing between. For one head and one review node (and one review kind), the newest completed review's findings are the open set from that review. A finding that only an earlier review at that head and node raised is closed with the state `superseded` (`findings.state`) when the newer `review.done` is recorded, in its transaction. A superseded finding counts no review miss, and no verify reopens or counts it. A finding the newer review also raised cannot happen (a review raises new ids), so every earlier finding still open is superseded; one a verify or settle already closed keeps its state.

A review of another head supersedes nothing: a head change already runs every review again (`clear_reviews`), and the old head's findings stay open until a verify judges them. Nor does a review at another node or of another kind at the same head: each node's findings are its own.

The store closes the findings in `Store::record_review`; the position fold reads the same rule from the `review.done` events (`Facts::supersede`), so no new event is written.

## 2. A confirmed cause before a bug ticket builds

### 2a. The diagnosis verdict

Amended by pipeline.md, P3: the diagnosis gives its verdict in its form through `yard job end` (`verdict` `confirmed` or `not_found`, `symptoms`, and `cause`, `file`, `line` and `reproduce` or `ruled_out`), with the same checks; the block below is the format it replaced.

`briefs/diagnose.md`: the closing sentence "End with one line: `STATUS: DONE` when you found the cause, `STATUS: BLOCKED` when you could not." is replaced by:

> End with exactly one block in one of these forms, then only the `STATUS: DONE` line. When you found the cause, give its file and line and a reproduction that fails on this branch now: a test name or a command, one of them `null`. Say whether it fails where the repo's local check runs; if it does not, name the CI job in this repo's workflow files that runs where it fails, or `null` when none does:
>
> ```yard-diagnosis
> {"verdict": "CAUSE CONFIRMED", "file": "src/widget.rs", "line": 42, "test": "widget::drops_fourth_item", "command": null, "local": true, "ci_job": null}
> ```
>
> When you did not, list what you ruled out and how:
>
> ```yard-diagnosis
> {"verdict": "CAUSE NOT FOUND", "ruled_out": ["the parser: widget::parses_full_list passes on the reported input"]}
> ```
>
> Write no other `yard-diagnosis` block. Use `STATUS: BLOCKED` only when you could not run at all.

The brief grows by about 120 words, to about 210. No test caps it.

How the conductor reads it: `JobOutput::Diagnosis` parses the block as `review` and `verify` output is parsed (one fenced block, then at most one `STATUS:` line). A confirmed verdict with no `file`, no `line`, no `local` (absent or null: the verdict does not assert a location the diagnosis did not establish), or both `test` and `command` NULL fails the parse; so does a not-found verdict with an empty `ruled_out`. A failed parse fails the job, which parks with `job_failed` as today.

How it is recorded: `diagnose.done` gains `verdict` (`confirmed` or `not_found`), `file`, `line`, `test`, `command`, `local`, `ci_job` and `ruled_out`, each absent where the verdict has none. A `diagnose.done` with no `verdict` (records from before this design) is read as `confirmed`, so nothing in flight parks. The build brief's diagnosis section (`with_diagnosis` in `drive.rs`) quotes the file, line and reproduction ahead of the report path, and the build brief adds: "The reproduction above must pass when you are done; keep it as a test."

A cause with no reproduction. A diagnosis can find the cause by reading and still have nothing that fails today, because no test covers the code. Section 2e lets the diagnose job write that test. A confirmed verdict still needs a reproduction that fails on this branch now; the job may now make one.

Until RR11 is deployed, the diagnose brief still forbids edits, so such a diagnosis fails the parse and parks `job_failed`. The taker then closes the ticket and refiles the work as a `task`, with the cause in its body and "a test that fails on main for this cause" as its first done-when item. A `task` has no diagnosis step, so the build writes the test first.

A defect whose cause a role has already confirmed before filing is filed as a `task`, with the cause and a failing test as the first done-when item, not as a `bug`. `bug` means the cause is not yet known.

### 2b. `CAUSE NOT FOUND` parks

| Item | Value |
|---|---|
| Park reason | `cause_not_found`, new in `ParkReason` |
| When | The last `diagnose.done` has verdict `not_found` and no `unparked` with a `ruling`, no `diagnose.again` and no `capture.filed` follows it |
| Step | `diagnose` |
| `seen` | `no cause found; ruled out: <ruled_out joined by " \| ">` |
| Who | The roles whose `parks` list holds `cause_not_found`; surveyor when none does |

The role's moves:

| Move | Command | Effect |
|---|---|---|
| Answer with the cause | `yard unpark <ticket> --ruling "<file>:<line>: <cause>; reproduce with <test or command>"` | Records the `role` decision and `unparked` with `ruling`. The position takes the ruling as the diagnosis and goes to build; the build brief carries it in its Amendments |
| Run the diagnosis once more on the deep list | `yard diagnose again <ticket> --by <role>` | Appends `diagnose.again` {`by`} and `unparked` in one transaction. The position runs `diagnose` again; `drive.rs` picks the model from the `deep` tier's list of the `diagnose` step, walked by models.md section 3. Refused, writing nothing, when the record already holds a `diagnose.again`. Also refused, writing nothing, when `diagnose` is one list for every tier or its `deep` list equals the list the first job used; the refusal says that no deep diagnose list is configured and names the two ways on: configure `[models.diagnose]` by tier, or use one of the park's other two moves. A second `not_found` parks again, and then only the other two moves remain (D-155-1) |
| Capture more evidence | `yard ticket capture <ticket> --title <text> --body-file <path> --by <role>` | Files an internal capture ticket and holds this one until the next sighting, then diagnoses again on the list the first diagnosis used (move.md section 4a, D-168-1). Does not use up `diagnose.again` |
| Close | `yard ticket close <ticket> --reason <why>` | As today |

Spec 4.4 says the conductor "does not go up a rung on failure (#2)". That stays: the conductor never raises a model by itself. `diagnose.again` is a role's move, once per ticket.

Rejected: the next entry of the same list, which for the default single-entry list runs the same model again. Rejected: raising the effort on the same model, which "a bigger model" does not mean and which models.md leaves to `yard unpark --model` (D-155-1).

### 2c. A bug that reproduces only where the local check does not run

The diagnosis says so with `local: false`, and `ci_job` names the CI check that runs where it fails, by the name GitHub shows for its check run (for this repo, `check-macos`).

| Case | What the conductor does |
|---|---|
| `local: false`, `ci_job` named | Builds as usual. At the CI wait, once every check has completed with none failed, the check run named `ci_job` must have completed with conclusion `success`; a commit status of that name proves nothing, and where several check runs bear the name, one `success` is enough. `skipped` and `neutral` count as not failed for the CI wait (contracts.md), but they prove nothing, so a read with no check named `ci_job`, or one whose conclusion is not `success`, parks with `no_ci_job` at `wait_ci`, `seen` `the fix's proof, CI job <ci_job>, did not succeed on <7-char sha> (<conclusion or "absent">)`. Otherwise `wait_ci.done` as today: the named job's `success` is the proof. A job that runs only after merge, or only on another branch, is absent from the PR's head, so it parks here: the proof must be a job that runs on the pull request |
| `local: false`, `ci_job` null | The repo has no job that runs where the bug shows. Parks with `no_ci_job` at `diagnose`, `seen` `reproduces only <where>; no CI job runs there` |

`no_ci_job` is a new `ParkReason`. Who: the roles whose `parks` list holds it; surveyor, owner of the ticket, when none does: one of the two moves, waiving the proof, is a judgement about the ticket. Moves, each an explicit flag, never parsed from ruling text:

| Move | Command | Effect |
|---|---|---|
| Name the job | `yard unpark <ticket> --ruling <text> --ci-job <name>` | Refused, writing nothing, unless `<name>` matches `[A-Za-z0-9._ -]+` and is at most 100 bytes. Appends `unparked` with `ci_job`; the position reads it as the ticket's `ci_job` from then on. Add the job to the workflow first (its own ticket) |
| Waive the proof | `yard unpark <ticket> --ruling <why the fix may merge unproven> --waive-proof` | Appends `unparked` with `waive_proof: true`; the requirement is cleared for this ticket |
| Close | `yard ticket close` | As today |

On a `no_ci_job` park, `yard unpark` refuses to run unless exactly one of `--ci-job` and `--waive-proof` is given. A plain `--ruling` alone changes nothing about the proof. `--ci-job` and `--waive-proof` on any other park are refused.

The wait itself needs nothing new: the CI wait already blocks until every check on the pushed head completes, and a required job is one of them. The new rule only refuses to treat a green read without that job as proof.

### 2d. The question pass for a `task` ticket

The predictors from Evidence, and where each is answered:

| Predictor | Answered by |
|---|---|
| An unconfirmed cause | Section 2a, for bugs. A `task` has no cause to confirm |
| A bug that shows only on a platform the gate does not run | Section 2c |
| A change to test seams or the gate's own rules | `[repos.<name>] deep_paths` raises the review tier (`tier.raised`) when configured for those paths; no question |
| New behaviour the area's document does not cover | The question pass, below |
| A fix mixed with the check that proves it | The question pass, below |

A new file `briefs/questions-task.md`, appended by `prepare` to the question brief of a `task` ticket only, as `check-repair.md` is appended today:

> ## Two more checks for a task
>
> Also ask a question when either holds:
> - The ticket adds or changes behaviour that no design document in the repo describes. Name the behaviour and the document that should own it.
> - The ticket fixes a defect and also changes the check that would prove the fix: a test helper, a fake, the CI workflow or a lint rule. Ask whether to split them.

The model reads both files, so the cap that matters is the assembled brief's. For a `task` ticket it becomes 200 words around the ticket, up from 120; for a `bug` or `sweep` ticket it stays 120. Why 200: today's 119 words plus the section's 73, with a few words of room. The question pass runs on every ticket, so every word is paid on every claim; 80 more words is about 105 tokens, less than the cost of one fix round it is meant to save. The test `the_question_brief_is_short` changes to build the brief as `prepare` does for each kind and count the words around the ticket: under 120 for `bug` and `sweep`, under 200 for `task`. Each hit is an ordinary question: it parks with `questions` and is settled with `yard answer`, so no new park reason.

### 2e. A diagnosis that writes its reproduction

The evidence. Section 2a let a diagnosis name only a test or command that already exists, and left a cause found by reading to be refiled as a `task` by hand. It set a trigger to reopen that: three `job_failed` parks at the diagnose step in a week whose error is the missing reproduction. There were five in three days. Each was a restart window, a GC race or a fallback path that no test covered. Refiling by hand cost a role each time, and twice a role's unpark told the job to write a test the brief forbade.

The change. The diagnose job may add one test, and only a test: a new test function, in a test file or a test module, and no change to any other code. It runs the test, sees it fail on this branch, and names it in `reproduce.test`. It commits nothing.

`briefs/diagnose.md`: "Do not edit any file and do not commit." is replaced by:

> Do not commit. Edit no file, with one exception: when you found the cause and no existing test or command fails because of it, you may add one test that does, and change nothing else. Run it and see it fail before you report it. Name it in `reproduce.test`, and set `reproduce.written` to `true`.

The form (pipeline.md P3, which replaced the flat block above with a `reproduce` object) gains `reproduce.written`, `true` or absent. With `written`, `test` is required and `command` must be `null`.

What the conductor does with it. After a `confirmed` verdict with `written`, the conductor reads the worktree's diff against the branch head, untracked files included (it marks them with `git add -N` first), since the test is often a new file:
- An empty diff fails the parse: the job said it wrote a test and did not.
- A diff of more than 200 lines fails the parse. One test is never that long.
- Otherwise the diff is recorded on `diagnose.done` as `test_patch`, and the job's wip save (parks.md section 3, `save_wip`) pushes it to `refs/yard/wip/<branch>`, so a worktree made later on another host starts with the test. If the diagnose step does not save today, this adds it.
- When that save fails (`wip.failed`), the diagnosis fails the parse too: the test would not reach another host, and a failed save with no `test_patch` recorded is the same loss.

The build brief's diagnosis section quotes `test_patch` and says: "The diagnosis wrote this test and saw it fail. Keep it and make it pass; do not weaken it." The build commits it with the fix.

What it does not check. The conductor does not check that the diff touches only tests: in a repo whose tests sit beside the code (Rust's `#[cfg(test)]` modules), a path rule cannot tell them apart. The review reads the test with the fix, as it reads any test, and the brief's rule stands.

Rejected: a third verdict that names a test to be written, with the build writing it first. That is a second path into the build with a cause no run has checked. Here the diagnosis runs the test and sees it fail before the build starts.

## 3. A fix job's evidence (#144)

A finding can ask for a measurement or an explanation and not a change: a cause, a count of runs. A fix job that measures changes no file and makes no commit, and the PR body is built from commits, decisions and notes, so its evidence reached nothing until a role pasted it into a decision. Now the fix brief asks for a block per such finding, after the `F-<id>:` lines:


Amended by pipeline.md, P3: the fix gives its claims and its evidence in its form through `yard job end`: `claims`, one per finding, `fixed`, `not_a_defect` or `cannot` with one line, and `evidence`, keyed `F-<id>`, at most 20 lines each, which `yard job end` refuses past that. The block below is the format they replaced.

```
EVIDENCE F-<id>:
what the job ran or read, and what it showed
```

At most 20 lines; it ends at the first blank line, code fence, next `EVIDENCE` header or labelled line (`F-3:`, `CHANGED:`, `STATUS:`). `EVIDENCE <id>:` with a bare id is read the same.

The conductor reads it leniently and says what it did (D-144-1). Each case is recorded on the fix job's `fix.done` as `evidence_notes` (finding id and case), and the verify brief shows the note beside the finding:

| Case | What is kept |
|---|---|
| `repeated`: more than one block for a finding | The last |
| `not_sent`: a block for a finding the job was not sent | Nothing |
| `cut`: more than 20 lines | The first 19, then `(cut)` as the 20th |
| `empty`: no text | Nothing: an empty block is no evidence |

Each kept block is appended as `finding.evidence` {`job`, `finding`, `text`} in `fix.done`'s transaction, whether or not the job made a commit. The latest per finding is shown in two places: the PR body's `## Evidence` section, and beside the finding in the next verify brief. A fix with no commit is not pushed, so the conductor sets the PR body again before that verify.

Evidence is the fix job's claim, not a verdict. The verify checks it as it checks a refutation, and only a verify closes a finding.

A fix that changes no file and gives no evidence goes on as before: to verify, with an empty diff and its report. Nothing new parks on it.

## What is not built

No plan step separate from the ticket. A plan step adds a job and a review before every build. The evidence does not pay for it: a wrong ticket or plan was rarely the main cause of rounds, and where it mattered it showed up as a ruling, which the `spec_gap` park now asks for at round 0. The tickets that landed in 1 or 2 rounds had a quoted doc line, a named file and line and a stated cause, which the question pass and the diagnosis verdict require without a separate step.

What evidence would justify one: over 7 days of merged tickets, `spec_gap` above 25% of fix rounds on `GET /api/rounds`, or a `spec_gap` park on more than 1 ticket in 5, after the question-pass checks of section 2d have run for those 7 days.

Also not built: no automatic model raise (section 2b), no cause on a `questions` park (a question is not a finding), no backfill of causes for findings recorded before the column.

## Cost

Brief sizes measured from `briefs/*.md` today, at about 1.3 tokens per word. UNVERIFIED: the ratio per model.

| Addition | Per | Extra input tokens | Extra output tokens |
|---|---|---|---|
| Cause sentence and object block in `review.md` and `review-behaviour.md` | Each first review (2 jobs) | About 2 × 60 = 120 | About 8 per finding |
| Causes and `elsewhere` in `verify.md`; `(<cause>)` on each finding sent | Each verify | About 90, plus 3 per finding | About 5 per changed cause |
| `(<cause>)` on each finding sent to a fix | Each fix | 3 per finding | None |
| Diagnosis verdict in `diagnose.md` | Each `bug` ticket | About 160 | About 60 |
| Reproduction lines in the build brief | Each `bug` ticket | About 50 | None |
| `questions-task.md` | Each `task` ticket | About 95 | Only when it asks |
| `spec_gap` park | Each ticket that has one | One role activation, at most about 20k tokens of brief (roles.md section 6) | The ruling |
| `diagnose.again` | Each one a role chooses | One more diagnose job on a larger model | |

For a `task` ticket with no `spec_gap`, two findings and one round, that is about 120 + 16 + 95 + 6 + 100 ≈ 340 tokens. A `spec_gap` park costs one activation and saves the fix rounds the Evidence shows a late ruling costs; the round's own cost is not measured yet (the spend brake counts tokens per ticket, not per round). UNVERIFIED: that a `spec_gap` park saves more than its activation costs. `GET /api/rounds` measures it after 7 days.

## Contract changes

Each line of `contracts.md` or `spec.md` this design changes, for the ticket that changes it:

| Where | Line | Change | Ticket |
|---|---|---|---|
| contracts.md Events | `review.done` | Adds `causes` | RR1 |
| contracts.md Events | `verify.done` | Adds `causes` | RR2 |
| contracts.md Events | `findings.settled` | Adds `cause` (`disputed`) | RR3 |
| contracts.md Events | new | `sighting.filed` {`text`, `ticket`} | RR2 |
| contracts.md Events | `unparked` | Adds `ruling` (decision name) and `findings` (ids), each absent when none (RR4); `not_a_gap` and `causes`, absent when none (RR5); `ci_job` and `waive_proof`, absent when none (RR8) | RR4, RR5, RR8 |
| contracts.md Module map, `src/ports/git/mod.rs` | new | `Git::exists_on_base(repo, path)` | RR5 |
| contracts.md Events | `diagnose.done` | Adds `verdict`, `file`, `line`, `test`, `command`, `local`, `ci_job`, `ruled_out` | RR7 |
| contracts.md Events | new | `diagnose.again` {`by`} | RR7 |
| contracts.md Events, reasons | `reason` list | Adds `spec_gap`, `cause_not_found`, `no_ci_job` | RR4, RR7, RR8 |
| contracts.md Events | `ticket.body_changed` | New: `old`, `ruling`, `by` | RR10 |
| contracts.md Reviews | Causes | Adds `environment`; such a finding parks `environment` (parks.md) | RR10 |
| contracts.md Reviews | "may add only a new P1 that the fix diff introduces" | "on a line the fix diff added or changed, cause `regression`; anything else goes in `elsewhere` and becomes a ticket" | RR2 |
| contracts.md Reviews | "An `UNDECIDED` finding closes by a doc line the fix proposes..." and the `#19` line | Prefixed: "For findings recorded before finding causes:"; new findings use `spec_gap` (section 1d) | RR4 |
| spec 4.5 | "An `UNDECIDED` row closes when the lane proposes the answer as a doc line..." | Replaced by: "A `spec_gap` finding parks for the role that filed the ticket, which rules with `yard unpark --ruling`" | RR4 |
| spec 4.4 | "does not go up a rung on failure (#2)" | Adds: "A role may run a bug's diagnosis once more on the `deep` list of the `diagnose` step (`yard diagnose again`)" | RR7 |
| spec 4.4 step 2 | "one diagnosis job whose report the build reads" | Adds: "It ends with `CAUSE CONFIRMED` or `CAUSE NOT FOUND`; not found parks" | RR7 |

## Decided

Each choice this design left open, what was chosen and what was rejected.

1. Internal `spec_gap` findings. Chosen: every `spec_gap` finding parks for the filer, internal or user-visible. Rejected: keeping the lane's doc-line path for findings the verify judges internal. It is cheaper on internal questions, but it keeps two paths, the `surveyor` field and the verify's user-visible judgement, and a lane's doc line is a ruling no role made.
2. A ruling that only points at a document line that already settled the question. Chosen: `--not-a-gap` (section 1f): no miss against the question pass or the filer, one against the review, and the document must exist on the base branch. Rejected: counting it as a `spec_gap` miss. The filer did settle the question, and false misses would feed the self-improvement run. Rejected: the flag with no miss at all. A wrong cause would leave no trace, and misuse of the flag would not show.
3. A fix round sent findings of several causes. Chosen: split it, 1/`n` of the round to each finding's cause (section 1e). Rejected: one `mixed` row. It compares with the Evidence's ten tickets, but when most rounds carry several findings it becomes the largest row and names nothing to fix.
4. Who takes a `no_ci_job` park by default. Chosen: surveyor. Rejected: switchyard. Adding a CI job is tooling work, but waiving the proof is a judgement about the ticket, and surveyor can hand the job's addition to the tooling role with `yard park move` (parks.md section 3).
5. The window for `GET /api/rounds`. Chosen: the last 7 days. Rejected: the last 50 merged tickets. At about 30 merges a day that is under two days.
6. A cause found by reading with no test that covers it. Chosen: the diagnose job writes one test and sees it fail (section 2e). Rejected: a `CAUSE LIKELY` verdict that leaves the test to the build, because no run checks the cause before the build; and accepting a confirmed verdict with no reproduction, because the build would have nothing that shows the fix works.

## Tickets

Build order. Each is one lane.

### RR1. A review gives each finding a cause

Done when:
- [ ] Migration `<stamp>_finding_causes.sql` adds `findings.cause` with the check of section 1b.
- [ ] `Cause` exists in `src/store/reviews.rs` with the six values; `Store::record_review` takes `(String, Cause)` per finding and writes the column; `review.done` carries `causes` in the same order as `findings`.
- [ ] `briefs/review.md` and `briefs/review-behaviour.md` carry the text of section 1c; the `yard-review` block parses objects with `text` and `cause`; a bare string, a missing cause or a cause outside `implementation`, `spec_gap`, `test_gap` fails the parse.
- [ ] Findings sent to a fix or verify job render as `[<id>] (<cause>) <text>`; NULL renders as `implementation`.
- [ ] `contracts.md` lists `causes` on `review.done`.
- [ ] Tests: a review with two findings of two causes records both; a string finding fails the job; a NULL cause renders as `implementation`.

Depends on: nothing.

### RR2. A verify confirms or changes causes, and files what it sees elsewhere

Done when:
- [ ] `briefs/verify.md` carries the text of section 1c; `causes` and `elsewhere` parse, each optional; a `causes` id not sent fails the job.
- [ ] `Store::record_verify` writes each cause change, `older` for each `preexisting` id and `regression` for each new finding, to the column, and `causes` to `verify.done`, in its transaction; a cause for a finding already closed is dropped.
- [ ] Each `elsewhere` entry is filed once with `Store::file_once` and `sighting.filed`, in the verify's transaction.
- [ ] `contracts.md` lists `causes`, `sighting.filed` and the new-finding rule of section 1h.
- [ ] Tests: a verify that changes one cause and leaves another records only the change; a new finding is `regression`; a pre-existing one is `older`; the same `elsewhere` text in two verifies files one ticket.

Depends on: RR1, #140 (both edit `verify.md`; land after it and keep its claims section).

### RR3. A settle sets `disputed`

Done when:
- [ ] `Store::settle_findings` and `settle_findings_with_ruling` set `findings.cause` to `disputed` on each finding they close and add `cause: "disputed"` to `findings.settled`.
- [ ] Tests: a settled finding reads `disputed`; a later verify naming it changes nothing.

Depends on: RR1. Settling any finding needs #85.

### RR4. A `spec_gap` finding parks for the filer, and unpark carries a ruling

Done when:
- [ ] Migration `<stamp>_ticket_filed_by.sql` adds `tickets.filed_by`; `yard ticket new` sets it from the actor.
- [ ] `ParkReason::SpecGap` exists; `position` parks with it at `fix` under the rule of section 1d, before any fix job starts, and not again for a finding an `unparked` names in `findings`.
- [ ] `yard unpark` takes `--ruling` and `--doc`; with `--ruling` it records a `role` decision and appends `unparked` with `ruling` and the open `spec_gap` ids as `findings`, in one transaction; on a `spec_gap`, `cause_not_found` or `no_ci_job` park it refuses to run without `--ruling`, writing nothing.
- [ ] Until activations exist, a `spec_gap` park posts an `alert` from `yardd` to the asked role of section 1d.
- [ ] `contracts.md` lists the reason, the `unparked` fields and the `UNDECIDED` prefix line; `spec.md` 4.5 is edited as in "Contract changes".
- [ ] Tests on `position`: review with a `spec_gap` finding parks at `fix` with round 0; after `unparked` naming it, the fix runs; a verify that changes another finding to `spec_gap` parks again naming only that one. CLI: a bare `unpark` on a `spec_gap` park is refused; with `--ruling`, the next fix brief's Amendments hold the decision.

Depends on: RR1, RR2.

### RR5. `spec_gap` misses

Done when:
- [ ] The `misses` migration of roles.md R2 (or a new one after it) has `post_id` nullable, `ticket`, `finding`, `against` (a role, `questions` or `review`), and kind `spec_gap`.
- [ ] `yard unpark --ruling` on a `spec_gap` park writes the miss rows per finding of section 1f, under its conditions, in its transaction; a settle or a close writes none.
- [ ] `Git::exists_on_base(repo, path)` exists in the trait, the live adapter and the fake. `yard unpark --ruling --doc <path> --not-a-gap` follows section 1f: refused without `--doc`, on another park, or for a path not on the base branch; each named finding takes cause `implementation`; `unparked` carries `not_a_gap` and `causes`; one miss row per finding against `review` and none against `questions` or the filer. `contracts.md` lists the fields and the method.
- [ ] Tests: `--not-a-gap` with a document on the base branch writes one `review` row per finding, no other row, and the next fix brief renders the finding as `implementation`; with a path that is only on the lane's branch it is refused, writing nothing.
- [ ] Tests: one ruling on two findings of a ticket filed by a role, with `questions.done`, writes four rows; filed by `owner`, two (`questions` only) and none against surveyor though surveyor ruled; with no `questions.done`, no `questions` rows; a refused unpark writes none.

Depends on: RR4, roles.md R2.

### RR6. Rounds and causes on the console

Done when:
- [ ] `GET /api/tickets/{id}` returns `rounds`, `findings[]` and `round_causes[]` as in section 1e; `GET /api/rounds?days=<n>` returns `tickets`, `per_ticket[]` and `by_cause[]`, a round of several causes split 1/`n` per finding.
- [ ] `docs/design/console-api.md`, the fixtures and `console/check.sh` are updated; the ticket page shows each finding's cause and round, and the System tab shows `by_cause`.
- [ ] Tests: a store with three merged tickets of 0, 1 and 3 rounds gives the right buckets and shares; a round sent two `implementation` findings and one `test_gap` finding adds 0.7 and 0.3 to those rows; a ticket merged 8 days ago is left out of the default window; `days` above 90 is refused with 400.

Depends on: RR2, RR3.

### RR7. A bug's diagnosis ends with a verdict

Done when:
- [ ] `briefs/diagnose.md` carries the text of section 2a; `JobOutput::Diagnosis` parses the `yard-diagnosis` block with the checks of section 2a.
- [ ] `diagnose.done` carries the verdict fields; a record with no `verdict` reads as confirmed.
- [ ] `ParkReason::CauseNotFound` exists; `position` parks with it at `diagnose` after a `not_found`, and goes to build after an `unparked` with `ruling`.
- [ ] `yard diagnose again <ticket> --by <role>` appends `diagnose.again` and `unparked`; refused when the record holds one already, and refused when no deep diagnose list is configured (section 2b); the next diagnose job's model comes from the `deep` tier's list of the `diagnose` step (D-155-1).
- [ ] The build brief quotes file, line and reproduction and asks that the reproduction pass.
- [ ] `contracts.md` and `spec.md` 4.4 are edited as in "Contract changes".
- [ ] Tests: confirmed goes to build; not found parks; ruling then build; again, then a second not found parks, and a second `diagnose again` is refused; `diagnose again` with `diagnose` as one list for every tier, or with a `deep` list equal to the first job's, is refused and writes nothing; a confirmed block with no reproduction fails the job.

Depends on: RR4 (`--ruling`).

### RR8. A platform-only bug waits on the CI job that proves it

Done when:
- [ ] `ParkReason::NoCiJob` exists; `position` parks with it at `diagnose` for `local: false` and `ci_job` null, and at `wait_ci` when all checks passed and none is named `ci_job`. With no role's `parks` list holding `no_ci_job`, surveyor is asked.
- [ ] `yard unpark` takes `--ci-job <name>` and `--waive-proof` as in section 2c, with the name check; on a `no_ci_job` park exactly one is required; on any other park both are refused. `unparked` carries `ci_job` or `waive_proof`.
- [ ] Tests on `position`: a green read without the named check parks; the named check `skipped` or `neutral` parks; `success` gives `wait_ci.done`; `waive_proof` clears it; `ci_job` sets it. CLI: a `--ruling` alone on a `no_ci_job` park is refused, writing nothing; a name with `;` is refused.

Depends on: RR7.

### RR9. The question pass checks a `task` ticket for the two predictors

Done when:
- [ ] `briefs/questions-task.md` holds the text of section 2d; `prepare` appends it to the question brief of a `task` ticket only.
- [ ] Tests: a `task` ticket's question brief holds the section and a `bug` ticket's does not; `the_question_brief_is_short` builds the assembled brief per kind and holds it under 200 words around the ticket for `task` and under 120 for `bug` and `sweep`.

Depends on: nothing.

### RR10. An `environment` cause, and a ruling that changes the ticket's body

Depends on: RR2, RR4; parks.md P5 for the `environment` park.

Done when:
- [ ] `briefs/verify.md` carries section 1c's text with `environment`, the verify block's parser accepts it, and the `findings.cause` constraint admits it (a new migration when RR1's has shipped).
- [ ] A verify may give a finding the cause `environment`; the position parks with `environment` before a fix job starts, and a plain `yard unpark` runs the verify again. The park's `seen` holds one line per finding in `spec_gap`'s form and what parks.md section 2 adds. A verify that leaves both a `spec_gap` and an `environment` finding open parks `environment` first, and parks `spec_gap` only if the verify after the unpark leaves one standing (D-157-1).
- [ ] `yard unpark --ruling <text> --body <file>` replaces the body and appends `ticket.body_changed` in the ruling's transaction; `--body` without `--ruling` is refused; later briefs are built from the new body.
- [ ] Tests on `position`: an `environment` finding parks and starts no fix; after `unparked` the verify runs. CLI: after a ruling with `--body`, the next review brief holds the new done-when lines and not the old ones.

### RR11. A diagnosis may write its reproduction

Section 2e.
- [ ] `briefs/diagnose.md` carries section 2e's text; the form accepts `reproduce.written`, which requires `test` and a `null` `command`.
- [ ] After a confirmed verdict with `written`, the conductor reads the worktree's diff with untracked files: an empty diff or one over 200 lines fails the parse; otherwise `diagnose.done` records `test_patch`, and a `wip.saved` follows the diagnose job.
- [ ] The build brief quotes `test_patch` with the keep-it line of section 2e.
- [ ] `contracts.md` lists `written` and `test_patch` on `diagnose.done`.
- [ ] Tests: written with a one-test diff records the patch and saves the wip; written with an empty diff fails; written as a new untracked file records it; written with a 201-line diff fails; written with a non-null `command` fails; a verdict without `written` behaves as before.

## Amendment 2026-12-12: one review round for the fix of a red main

From DECISION-trial-1, ratified by design on 12-12 (t-623, D-623-1). During the CI trial main was red for 10.4 of 11 hours, and a two-file fix for it (t-612) waited two review rounds on a finding that did not bear on whether it fixed main.

While a ticket carries `fixes_main` (order.md section 4) and its repo's main is red:

- Its review brief says so and names main's failing checks. The reviewer sets `"blocks_main": true` on a finding that says the change does not fix that failure. The verify confirms or refutes findings as today and never sets the flag. Nothing reads a finding's text.
- After every review and every scoped verify of the ticket, each open finding without `blocks_main` is closed as `deferred`: the conductor files a follow-up ticket for it, with the parent's milestone and a body that names the finding, records the ticket's id on the finding (`findings.follow_up`), and appends `finding.deferred` {`finding`, `ticket`}. A deferred finding counts no review miss: it was right. A `spec_gap` finding is deferred the same way unless it has `blocks_main`, in which case it parks as section 1d says.
- Only `blocks_main` findings go to a fix round. A verify's new `regression` findings have no flag, so they are deferred too. The round alert and `round_limit` still cap the rounds.
- No finding is deferred while an open one has the cause `environment`: that verify runs again.

When main is green, or the mark is cleared, the normal rounds apply to whatever is open; what was deferred stays deferred. Nothing here skips CI: the PR still passes the required checks.
