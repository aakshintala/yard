# Design: why a review ran long, and a confirmed cause before a bug builds

Status: proposal, 2026-12-03.
Changes the lines of `contracts.md` and `spec.md` listed in "Where this shows elsewhere".
Items marked UNVERIFIED are claims nobody has checked.

## Evidence

The rules below address review causes and confirmed diagnoses.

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
| `branch` | On a line the ticket's branch adds or changes against its merge-base with main, outside this fix round's diff: a review miss, which this fix did not cause (t-1034, D-1034-1) | `yardd`, on each `elsewhere` string of a verify that cites such a line (section 1h) |
| `spec_gap` | The ticket or a design document does not settle it | Reviewer proposes; verify confirms or changes |
| `test_gap` | The code is right; a test is missing or would pass on broken code | Reviewer proposes; verify confirms or changes |
| `environment` | The host or a tool failed, not the change: a loaded host, a missing setup step, a refused command. It needs a failed command, a host reading or a tool's error; a file and line of the change with a case that fails there is the change's | Verify. A fix or build job reports the same through its result (parks.md section 2) |
| `older` | The defect predates the change | Verify, on each finding it lists in `preexisting` (the `finding.filed` path) |
| `disputed` | The reviewer is wrong; a role settled it | `yard settle` |

A reviewer proposes only `implementation`, `spec_gap` or `test_gap`: the review brief already tells it to report only defects this change introduced, and it cannot know a fix round's effects.
A verify may change a cause to any of `implementation`, `spec_gap`, `test_gap`, `environment`, or to `older` by listing the finding in `preexisting`.
Only a settle sets `disputed`, and nothing changes a cause after it.
A ruling with `--not-a-gap` sets `implementation` (section 1f).
A role corrects a verify's cause on open findings with `yard finding cause` (section 1d).

### 1b. Identity and storage

A finding is its row in `findings`, named by `findings.id`, across every round.
Its text and line are not its identity: a finding whose line moves after a fix keeps its id, and a verify answers it by that id.
A reviewer never sees findings from an earlier review, so it cannot raise one twice; a verify that sees the same defect under a new line answers the existing id, and may not add it as `new` (section 1g).

Storage:

| Where | What | Written by |
|---|---|---|
| `findings.cause` | The current cause: one of the eight, or NULL for a finding recorded before this column | Migration `<stamp>_finding_causes.sql`: `ALTER TABLE findings ADD COLUMN cause TEXT CHECK (cause IS NULL OR cause IN ('implementation', 'regression', 'spec_gap', 'test_gap', 'environment', 'older', 'disputed'))`; `202612181400_branch_cause.sql` rebuilds the table to add `branch` |
| `review.done` | New field `causes`: one cause per id of `findings`, in the same order | `Store::record_review`, in its transaction |
| `verify.done` | New field `causes`: an object from finding id to cause, for every finding whose cause the verify set: those it changed, every id of `preexisting` (`older`), every id it added (`regression`) and every id `yardd` added from an `elsewhere` string on the branch's own lines (`branch`). Absent or empty when it changed none | `Store::record_verify`, in its transaction, with the column updates |
| `findings.settled` | New field `cause`: `disputed` | `Store::settle_findings` and `settle_findings_with_ruling`, with the column update |

The column is the current cause, for queries.
The events are the history, and they are what `position` reads, since it reads no table (contracts.md rule 4).
Both are written in one transaction, so they never disagree.
A finding with cause NULL is read as `implementation` everywhere.

`Store::record_review` takes `findings: &[(String, Cause)]` in place of `&[String]`.
`Verdict` gains `causes: &'a [(FindingId, Cause)]`.
A verify cause for a finding the store shows closed is dropped, as its `open` entry is ("Settlement is final").

### 1c. What the briefs ask, word for word

The findings a fix or verify job is sent render as `[<id>] (<cause>) <text>`.

`briefs/review.md` and `briefs/review-behaviour.md` (in `review-behaviour.md`, under "When the right behaviour is not settled") say:

> Give each finding a cause: `implementation` when the change is wrong; `test_gap` when the code is right but a test is missing or would pass on broken code; `spec_gap` when no doc, ADR or amendment settles what is right, and then say what must be decided.

Their example block:

```yard-review
{"findings": [{"text": "src/widget.rs:42: drops the fourth item when the list is full", "cause": "implementation"}]}
```

and they ask for one object per finding.
A finding that is a bare string, or has no `cause`, or a cause outside those three, fails the parse, so the job fails as a bad output does.

`briefs/verify.md`, after the bullet list:

> Each finding shows its cause after its id. When the evidence shows another cause, give it in `causes`: `implementation`, `test_gap`, `spec_gap`, or `environment` when the host or a tool failed and the change did not. An `environment` cause names its evidence in `failed`, by finding id: `command`, the command that failed, and `error`, its last error line, as a fix job's `environment` stop gives them in `details`. The form refuses `environment` without them. A finding that names a file and line of the change and a case that fails there is the change's, so its cause is `implementation`, `test_gap` or `spec_gap`, never `environment`. Leave out a finding whose cause stands. A finding in `preexisting` takes the cause `older`; do not list it in `causes`.

On a browser the host cannot start (t-662, D-662-1), it goes on:

> A browser test this host cannot run, because the browser fails to start or is killed before it reports, is CI's to check only when you have established that the pull request's CI runs it: read the workflow in `.github/workflows` and any quarantine or skip list, and name the step. A browser test CI does not run, or skips, is not CI's: its claim stays unverified here. Leave the browser part of a claim to CI and judge the rest here, running every test of the claim that needs no browser; those must still pass. A browser that will not start is not the cause `environment`: do not give it for that. Say so in that finding's `quotes`. A finding you close takes one quote: `file` and `line` the browser test's file and its `fn` line, and `why` that its browser part is left to CI because the browser does not start on this host, with the CI step. A finding that stays open keeps the quote of the remaining defect from the rule above, and its `why` adds that the browser part is left to CI; never replace that quote with the browser test's.

A verify on the Mac host could not start Chrome under the job sandbox and parked as `environment` for a test CI runs anyway (t-279, t-350).
So CI must run it: yard's Linux `check` job (on a pull request, its `tests` jobs) runs the file viewer's browser test with `YARD_REQUIRE_BROWSERS=1`, so a browser missing there fails CI rather than skipping.
The `cargo nextest run` step runs it with the rest of the suite.
If its entry file in `scripts/quarantine/` skips it as a flake, a step of its own must run it by name, and the entry file and that step go together.
The verify form keeps every quote it was given, a closed finding's too, so the note is on record though only an open finding's quote reaches the next fix.

On new findings it says:

> You may add a new finding only when it is a P1 (wrong results, a crash, lost data or a security hole) on a line the fix diff added or changed. Its cause is `regression`. A defect you see anywhere else is not a finding of yours: put it in `elsewhere`, one string each, citing its `<path>:<line>`. On a line this ticket's branch adds or changes against its merge-base with main, yard keeps it on this ticket as an open finding with cause `branch`, for the next fix round; only one in code main already has becomes a ticket.

Its example block:

```yard-verify
{"open": [12], "new": ["src/widget.rs:51: the fix leaks the file handle"], "surveyor": [], "preexisting": [14], "causes": {"12": "test_gap"}, "elsewhere": []}
```

`causes` and `elsewhere` may be absent.
A verify that names in `causes` a finding id it was not sent fails the job, as an unknown id in `open` does (#14).
The findings it was sent are those it was started with, recorded on its job (`jobs.sent_findings`, t-1529): one settled while it runs is still answered by its id, the settlement stands, and the form is recorded and read as any other.
The migration that added the column fills it for a verify in flight then: the findings open and those settled since its brief was built, or since its form when that was already recorded.

`yard settle` sets `disputed` on every finding it closes: a settle closes a finding with no fix, which is a ruling that the finding is wrong.
Its ruling text is recorded as the `role` decision.

### 1d. What reads the cause: the round rule

A `spec_gap` finding parks the ticket at once.
Fix rounds cannot repair a ticket: a fix job given an unsettled question either guesses, which a later review contests, or refutes, which the verify cannot judge.

| Item | Value |
|---|---|
| Park reason | `spec_gap`, new in `ParkReason` |
| When | The position would start a fix or merge and an open finding has cause `spec_gap` (from the last `review.done` or `verify.done` cause for it) that no `unparked` since names in `findings` |
| Step | `fix`, before the fix job starts: the park is not a round |
| `seen` | `spec gap for <role>: [<id>] <first line of text>`, one per finding |
| Who is asked | The role that filed the ticket, from the new column `tickets.filed_by` (migration `<stamp>_ticket_filed_by.sql`, NULL for tickets filed before it). `yard ticket new` sets it from the actor. When it is NULL, `owner`, `yardd` or not a configured role, the ticket's repo's role (`[repos.<name>] role`) is asked, as owner of triage (spec 4.2; parks.md section 2; amended: owner 2026-12-19, one role per repo) |
| How it is asked | A `park` activation of that role (roles.md section 3), whatever its `parks` list holds: `spec_gap` ignores a `parks` override when the park's taker is chosen. Until activations exist, `yardd` posts an `alert` from `yardd` to that role with the ticket and the `seen` text |

The role's moves:

| Move | Command | Effect |
|---|---|---|
| Rule | `yard unpark <ticket> --ruling <text> [--doc <path>]` | Records `<text>` as a `role` decision (`D-<ticket>-<n>`) and appends `unparked` with `ruling` (the decision's name) and `findings` (the `spec_gap` ids it answers), in one transaction. The finding stays open with cause `spec_gap`; the next fix job gets the decision in its Amendments and implements it, and the verify closes it as usual. The ruling decides the finding: a `surveyor` hold a verify put on it is answered too, now and after any later verify, so the fix step fixes it and parks no `surveyor` asking again (t-616). On a `finding_stuck` park, where a ruled gap's fix was verified open twice, the ruling closes the stuck `spec_gap` findings as `yard settle` does (`findings.settled` with cause `disputed` and the ruling, before `unparked`): a verify reads the finding's own text and would keep it open and park again (t-1059). The alert names this command as the one that rules |
| The reviewer is wrong | `yard settle <ticket> <finding> --ruling <why>` (needs #85; `--text` is its older name) | Closes the finding as `disputed`; when no unanswered `spec_gap` finding is left, it also releases the park |
| The ticket is wrong | `yard ticket close <ticket> --note <why>` | The ticket closes; the role files the corrected ticket |

`UNDECIDED:` findings.
Every finding the review would have started with `UNDECIDED:` is a `spec_gap` finding, so the doc-line path of spec 4.5 and contracts.md Reviews is not reached by new findings.
A lane's proposed doc line would be a ruling no role made; the `spec_gap` park asks for a ruling a role records.
The `surveyor` field of `verify.done`, `ParkReason::Surveyor` and the `UNDECIDED:` prefix stay readable for records from before this design, and are removed in a later ticket once no open ticket holds one.
Internal `spec_gap` findings park too, so there is one path.

An `environment` finding parks at once too, with reason `environment`, for the tooling role (parks.md section 2), except when every open finding is `environment` and the verify's own recorded slot timeout is `full`: that verify waits and runs again as parks.md section 1 says.
Its `seen` is one line per finding in `spec_gap`'s form, each followed by `  failed: <command>: <last error line>` from the verify's `failed`, and the park's notice names that command; then what parks.md section 2 gives every `environment` park.
No fix job is sent a finding the change did not cause.
When one verify leaves both a `spec_gap` finding and an `environment` finding open, the ticket parks `environment` first; the verify that the plain `yard unpark` runs after the repair decides whether a `spec_gap` finding still stands, and only then does the ticket park `spec_gap` for its taker: a verify that ran on a broken host is no ground to ask the filer, and a park has one taker.
After the repair a plain `yard unpark` runs the verify again, which closes the finding or gives it another cause.
That verify may leave the finding open as `environment` and omit it from `causes`, so the runner takes the host reading for any verify that leaves a finding open, and the repeated park shows it.
A ruling given on an `environment` park (`yard unpark --ruling`) answers the repair and names no `spec_gap` finding in `findings`: the verify that runs next decides whether a gap still stands.
The verify the unpark runs again takes the place of the one that ran on the broken host, and its verdict is undone once: an unpark of a replacement verify that ended blocked undoes nothing more.
A verify result that gives `environment` with no failed command (an old brief, or a form bypassed) is no evidence the host failed (t-819, D-819-1): yardd drops that cause, so the finding keeps its earlier one, needs no quote, and goes to a fix job, and that verify does not count it toward `finding_stuck`.
A finding whose earlier cause is `environment` takes `implementation` instead when that verify named it `environment` with no command, even if an earlier verify gave one: the refused result is to be fixed, and the earlier command does not keep a refused cause standing.
It takes `implementation` too when that verify left its cause out as one that stands and no verify ever gave it a command (one from before this rule), since it holds no evidence to park on.
The conductor gives that cause in the verify's `causes`, so the store, the event and the fold agree, and a later verify that gives `environment` with a command is a change from it and parks.
The `failed` entries of a refused finding are dropped with their causes, so a malformed result never replaces the command an earlier verify gave in the `failed` record.
A command may hold backticks itself: the entry is evidence when some "`:" splits it into a non-empty command and a non-empty error. The unpark's undo of the replaced verify's count reaches only the findings that verify counted. The form joins a command or error that spans lines into one line at its line breaks and keeps the spaces inside each line, which may sit in a quoted argument, so the notice and `seen` name the command that ran.

A verify can tag a code defect `environment` when nothing on the host failed (t-569).
Unparking it would park it again, since the open findings keep the cause, so the role corrects the cause instead: `yard finding cause <id>... <cause> --decision D-<ticket>-<n>` (or `--text <why>`, recorded as a `role` decision) gives the open findings of one ticket another cause a verify may give, and appends `findings.cause_set` {`findings`, `cause`, `by`, `ruling`}.
When the ticket's open park is `environment` and no open finding has that cause after it, `unparked` with that decision as its `ruling` follows in the same transaction.
The verify's verdict stands, so the fix runs on the corrected findings, not the verify again (t-757).

The round alert at 4 and `round_limit` at 6 apply as usual, and so does #141's `finding_stuck`.

#### One review round for the fix of a red main

A finding that does not bear on whether a change fixes main does not keep main red for another round.
While a ticket carries `fixes_main` (order.md section 4) and its repo's main is red:

- Its review brief says so and names main's failing checks.
  The reviewer sets `"blocks_main": true` on a finding that says the change does not fix that failure.
  The verify confirms or refutes findings as usual and does not change the flag on a finding it was sent; its brief says main is red too, and it gives a `new` finding as `{"text", "blocks_main": true}` when the new defect leaves that failure unfixed (t-683).
  Nothing reads a finding's text.
- After every review and every scoped verify of the ticket, each open finding without `blocks_main` is closed as `deferred`: the conductor files a follow-up ticket for it, with the parent's milestone and a body that names the finding, records the ticket's id on the finding (`findings.follow_up`), and appends `finding.deferred` {`finding`, `ticket`}.
  A deferred finding counts no review miss: it was right.
  A `spec_gap` finding is deferred the same way unless it has `blocks_main`, in which case it parks as section 1d says.
- Only `blocks_main` findings go to a fix round.
  A verify's new `regression` finding without `blocks_main` is deferred too; one with it goes to a fix round.
  The round alert and `round_limit` cap the rounds here too.
- No finding is deferred while an open one has the cause `environment`: that verify runs again.

When main is green, or the mark is cleared, the normal rounds apply to whatever is open; what was deferred stays deferred.
Nothing here skips CI: the PR still passes the required checks.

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

New `GET /api/rounds?days=<n>` (default 7, at most 90; above 90 is refused with 400): over the tickets whose `merge.done` is in the last `n` days.
Yard is sized for a project that merges about 30 tickets a day, so 7 days is about 200 tickets.

| Field | Type | Meaning |
|---|---|---|
| `tickets` | integer | Tickets counted |
| `per_ticket[]` | `{rounds, tickets}` | Tickets by fix-round count, buckets `0`, `1`, `2`, `3`, `4+`, as the Evidence table |
| `by_cause[]` | `{cause, rounds, share}` | Fix rounds by cause, `rounds` a number with one decimal place, and each cause's share of all fix rounds in the window, `share` in whole percent |
| `description_notes[]` | `{filer, notes}` | Missing-part notes sent in the window (`descriptions.md`, section 3), per filer as the ticket stores it, most first. Over the window by note time, not by merge |

A fix round's causes: a round whose fix job was sent `n` findings gives 1/`n` of a round to the cause, at the time the store is read, of each.
A round sent two `implementation` findings and one `test_gap` finding counts as two thirds of a round of `implementation` and one third of `test_gap`.
There is no `mixed` row: the Evidence used one for its ten hand-read tickets, and at a few hundred rounds a week a catch-all row would hide what to fix.
The System or Activity tab shows `by_cause` as one table; layout follows console-api.md's rules.

### 1f. What reads the cause: the roles design's misses

A `spec_gap` finding is a miss for the question pass when the pass ran on the ticket, and a miss for the filer when a role filed the ticket: the pass did not ask, and the filer did not settle it in the text.

roles.md section 9's `misses` table gains three columns and one kind:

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
| `against` `tickets.filed_by` | `tickets.filed_by` is a configured role. When it is NULL, `owner`, `yardd` or not a role, no filer row is written: the repo's role, asked as the fallback, did not file the ticket, and the owner's misses are not counted |

A ruling that only points at a document line that already settled the question is not a gap: the review gave the finding the wrong cause.
`yard unpark <ticket> --ruling <text> --doc <path> --not-a-gap` says so:

| Rule | Detail |
|---|---|
| Refused, writing nothing | Without `--doc`; on a park other than `spec_gap`; or when `<path>` is not a file on the repo's base branch (the new `Git::exists_on_base(repo, path)`, which fetches first), so the line was there before the ticket's change |
| Cause | Each finding it names takes cause `implementation`, in the column and as `causes` on `unparked`, in the ruling's transaction. The finding stays open; the fix job gets the ruling, with the document, in its Amendments |
| Misses | No row against `questions` or the filer. One row per finding with `against` `review`, `by` the role ruling and `why` the decision's name |
| Record | `unparked` carries `not_a_gap: true` |

The self-improvement run (roles.md section 4) lists the role's `--not-a-gap` rulings of the period with its misses, so a role that uses the flag to clear its own misses is seen.
The `review` misses are counted per day on the System tab beside the `questions` ones.

The asked role is never charged as such: it is charged only when it is also the filer.
A settle (`disputed`) or a close writes none: the gap was not real, or the ticket goes away.
The self-improvement run (roles.md section 4) reads the role's `spec_gap` misses with its other misses.
The `questions` misses are counted per day on the console's System tab beside the question pass's hit rate, which the conductor already logs (spec 4.5).

### 1g. A decision made mid-review reaches every later job

Every model job's brief is the ticket's title and body, then `## Amendments` listing every settled decision `D-<ticket>-<n>` (`Conductor::brief` in `drive.rs`).
`yard answer` and `yard settle` record a `role` decision in the same transaction as their event, and a `role` decision is settled when recorded.
So a ruling given through either command reaches every later fix, review and verify brief of the ticket.

A ruling given on the board, as a `decision` post or a reply in a topic, and acted on by a bare `yard unpark` would reach no later brief: the post is not a row in `decisions`, and `unparked` carries only `by`.

So `yard unpark` takes `--ruling <text>` and `--doc <path>`.
With `--ruling`, it records a `role` decision and appends `unparked` with `ruling` in one transaction, as `yard answer` does.
It is required on a `spec_gap`, `cause_not_found` or `no_ci_job` park, where unparking means a role ruled; on other parks it is optional, since an unpark after a host repair or a merge conflict resolved by hand rules on nothing.
A `decision` post stays a board record; its charter-level meaning is roles.md's, not the conductor's.

A ruling that changes what the ticket asks changes the ticket.
Rulings left beside an unchanged body were read by one job and missed by the next, and a filer's own done-when line can be the thing that is wrong.
`yard unpark --ruling <text> --body <file>` replaces the ticket's body with the file's text in the ruling's transaction and appends `ticket.body_changed` with the old body, the ruling's decision name and `by`.
Every later build, fix, review and verify brief is built from the new body, and the ruling still appears in Amendments as the reason.
`--body` without `--ruling` is refused: the body of a ticket in flight changes only with a recorded reason.

### 1h. New findings each round

| A scoped verify may | Cause |
|---|---|
| Answer each finding it was sent: closed, `open`, `preexisting`, held for surveyor (old records only), and change its cause (section 1c) | As given |
| Add a P1 on a line the fix diff added or changed | `regression` |
| After a CI fix or check repair: add a P1 on a line the CI fix or repair added, changed or deleted | `regression` |
| After a CI fix or check repair: add a change that gets the check or CI to pass by weakening, skipping or deleting a test or check, or by hiding the failure instead of fixing its cause, on a line the CI fix or repair added, changed or deleted, unless the ticket or a recorded decision asks for it. It blocks the merge | `regression` |
| Name, in `elsewhere`, a defect on a line the ticket's branch adds or changes against its merge-base, outside the fix diff | `branch`: `yardd` adds it as an open, blocking finding on this ticket, files no ticket, and it goes to the next fix round under `round_limit` like any open finding. It counts as a review miss. On a red-main fix (section 1d) it is deferred as a follow-up ticket like any finding without `blocks_main` |

| A scoped verify may not | Where it goes |
|---|---|
| Add a finding in code the fix did not touch | `elsewhere`; `yardd` files each entry in code main already has as a ticket with `Store::file_once` and appends the new event `sighting.filed` {`text`, `ticket`}, in the verify's transaction. It joins no round |
| Add a finding below P1 in the fix diff | Not reported, by the P1 rule of contracts.md Reviews |
| Re-raise a sent finding under a new line | Answers the existing id |

### 1i. Two reviews of one head and node

A review job can run twice on one head: a job retried after it failed or was lost, or a node run again with nothing between.
For one head and one review node (and one review kind), the newest completed review's findings are the open set from that review.
A finding that only an earlier review at that head and node raised is closed with the state `superseded` (`findings.state`) when the newer `review.done` is recorded, in its transaction.
A superseded finding counts no review miss, and no verify reopens or counts it.
A finding the newer review also raised cannot happen (a review raises new ids), so every earlier finding still open is superseded; one a verify or settle already closed keeps its state.

A review of another head supersedes nothing: a head change already runs every review again (`clear_reviews`), and the old head's findings stay open until a verify judges them.
Nor does a review at another node or of another kind at the same head: each node's findings are its own.
Nor does a review close a finding raised before a `ticket.placed`: findings open at a placement stay open until a fix and its verify, or a settle, close them (t-1773).

The store closes the findings in `Store::record_review`; the position fold reads the same rule from the `review.done` events (`Facts::supersede`), so no new event is written.

### 1j. A severity on each finding (t-554)

The reviewer gives each finding a severity, beside its cause:

- `blocks`: the change breaks something it claims or touches, loses data, opens a security hole, or has a claim for which no test at any layer would fail if the claim were false;
- `note`: anything else (naming, structure, style, a better way).

A finding with no severity counts as blocking.
Only blocking findings become fix work and hold the merge.
A note goes on the PR and never into a fix round: it is kept in the store with the ticket for the retro pass to find patterns in.

| Field | Meaning | Written by |
|---|---|---|
| Form field `severity` on each object of a review's `findings` | `blocks` or `note`; absent means `blocks`. Any other value is refused by `yard job end` | The `review`, `review-behaviour` and `review-merge` briefs, which define the two classes word for word as above |
| `findings.severity` | `blocks`, `note`, or NULL on a finding recorded before this column, which reads as `blocks` | Migration `202612131500_finding_severity.sql`: `ALTER TABLE findings ADD COLUMN severity TEXT CHECK (severity IS NULL OR severity IN ('blocks', 'note'))`. A verify's new finding (section 1h) is `blocks` |
| `findings.state` `noted` | A note. Never `open`, so no fix is sent it, no verify answers it, no merge waits on it and no review miss counts it | `Store::record_review_marked`, in the review's transaction |
| `review.done` `findings` | The blocking findings' ids only. A review whose findings are all notes ends `approved` | As before |

Posting (D-554-1): when a review pass's output is in, and before the review is recorded (so a stop after the record cannot lose the post), the conductor posts one summary comment on the PR listing that pass's new notes, each with its file and line as the reviewer wrote them.
A pass with no new note posts nothing.
A note is skipped only when an earlier notes comment on this PR already lists it with the same text (which names the file and line): what is on the PR decides, not what the store holds, so a note whose post failed, or that was recorded before the PR existed, is posted by the next pass that repeats it.
The comment carries the marker `<!-- yard:review-notes <review job id> -->`, so a retried post edits its comment instead of adding one.
A note is never a review thread to resolve and never blocks the merge; a post that fails is logged and fails no step.
A review that runs before the ticket has a PR posts nothing then; its notes stay in the store, and when `publish` opens the PR it posts them there, one comment per review job under that job's marker, skipping a note the PR already lists, before the PR is recorded as open (ci-throughput.md section 2).
So notes made before the PR appear on it once.

Counting: `yard query` reads `reviews` and `findings`, so findings count by severity and step:

```sql
SELECT reviews.kind, COALESCE(findings.severity, 'blocks') AS severity, count(*)
FROM findings JOIN reviews ON reviews.id = findings.review_id GROUP BY 1, 2
```

## 2. A confirmed cause before a bug ticket builds

### 2a. The diagnosis verdict

The diagnosis gives its verdict in its form through `yard job end` (pipeline.md (The handoff form)): `verdict` `confirmed`, `unreproduced` or `not_found`, and `symptoms`; `cause`, `file`, `line` and `reproduce` for a confirmed cause, `cause`, `file`, `line`, `explains` and `tried` for one found and not reproduced ("A cause with no reproduction" below), and `ruled_out` for one not found, with the checks below.
The brief text and block below give the fields in block form.

`briefs/diagnose.md` ends:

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

The brief grows by about 120 words, to about 210.
No test caps it.

How the conductor reads it: `JobOutput::Diagnosis` parses the block as `review` and `verify` output is parsed (one fenced block, then at most one `STATUS:` line).
A confirmed verdict with no `file`, no `line`, no `local` (absent or null: the verdict does not assert a location the diagnosis did not establish), or both `test` and `command` NULL fails the parse; so does a not-found verdict with an empty `ruled_out`.
A failed parse fails the job, which parks with `job_failed`.

How it is recorded: `diagnose.done` gains `verdict` (`confirmed`, `unreproduced` or `not_found`), `file`, `line`, `test`, `command`, `local`, `ci_job`, `cause`, `explains`, `tried` and `ruled_out`, each absent where the verdict has none.
A `diagnose.done` with no `verdict` (records from before this design) is read as `confirmed`, so nothing in flight parks.
The build brief's diagnosis section (`with_diagnosis` in `drive.rs`) quotes the file, line and reproduction ahead of the report path, and the build brief adds: "The reproduction above must pass when you are done; keep it as a test."

A cause with no reproduction.
A diagnosis can find the cause by reading and still have nothing that fails now, because no test covers the code.
A confirmed verdict still needs a reproduction that fails on this branch now, and the diagnose job may write that test (section 2e).
When no attempt made the bug fail, the verdict is `unreproduced`, shown to readers as "cause found, not reproduced" (t-3075).
It needs `symptoms`, `cause`, `file` and `line` as a confirmed one does, `explains` (why that line gives the reported behaviour) and `tried` (each attempt to reproduce it and what happened, at least one).
`reproduce` and `ruled_out` are refused with it, and `explains` and `tried` with the other two.
With several possible causes left, or a cause that cannot be tied to a line, the verdict is `not_found`.
An `unreproduced` ticket goes on to the build with no park: a role sent 40 of the 52 tickets that stopped this way in three days on to build, and 36 of those merged.
The build brief quotes the cause, file, line, `explains` and `tried` and says the bug was never reproduced; the build must then make a test fail before it fixes anything (section 2e).
A yardd from before this verdict cannot be assumed to read it: from the first `unreproduced` record on, check that the older yardd can read the records before a rollback past this change.

A defect whose cause a role has already confirmed before filing is filed as a `task`, with the cause and a failing test as the first done-when item, not as a `bug`.
`bug` means the cause is not yet known.

### 2b. `CAUSE NOT FOUND` parks

| Item | Value |
|---|---|
| Park reason | `cause_not_found`, new in `ParkReason` |
| When | The last `diagnose.done` has verdict `not_found` and no `unparked` with a `ruling`, no `diagnose.again` and no `capture.filed` follows it |
| Step | `diagnose` |
| `seen` | `no cause found; ruled out: <ruled_out joined by " \| ">` |
| Who | The roles whose `parks` list holds `cause_not_found`; the ticket's repo's role when none does |

The role's moves:

| Move | Command | Effect |
|---|---|---|
| Answer with the cause | `yard unpark <ticket> --ruling "<file>:<line>: <cause>; reproduce with <test or command>"` | Records the `role` decision and `unparked` with `ruling`. The position takes the ruling as the diagnosis and goes to build; the build brief carries it in its Amendments |
| Run the diagnosis once more on the deep list | `yard diagnose again <ticket> --by <role>` | Appends `diagnose.again` {`by`} and `unparked` in one transaction. The position runs `diagnose` again; `drive.rs` picks the model from the `deep` tier's list of the `diagnose` step, walked by models.md section 3. Refused, writing nothing, when the record already holds a `diagnose.again`. Also refused, writing nothing, when `diagnose` is one list for every tier or its `deep` list equals the list the first job used; the refusal says that no deep diagnose list is configured and names the two ways on: configure `[models.diagnose]` by tier, or use one of the park's other two moves. A second `not_found` parks again, and then only the other two moves remain |
| Capture more evidence | `yard ticket capture <ticket> --title <text> --summary <line> --body-file <path> --by <role>` | Files an internal capture ticket and holds this one until the next sighting, then diagnoses again on the list the first diagnosis used (move.md section 4a). Does not use up `diagnose.again` |
| Close | `yard ticket close <ticket> --note <why>` | The ticket closes |

Spec 4.4 says the conductor "does not go up a rung on failure (#2)".
That stays: the conductor never raises a model by itself.
`diagnose.again` is a role's move, once per ticket.

### 2c. A bug that reproduces only where the local check does not run

The diagnosis says so with `local: false`, and names where the fix is proven: `host`, a host in yardd's `[hosts]` that serves the repo and runs where the bug shows (for this repo's macOS bugs, the Mac), or else `ci_job`, the CI check that runs where it fails, by the name GitHub shows for its check run (for this repo, `check-macos`, which runs on a timer and by hand, not on pull requests: `gh workflow run yard-macos.yml --ref <ticket branch>` puts its check run on the PR's head, and until then the ticket parks `no_ci_job` as absent).
The diagnose brief lists the hosts a ticket may be marked for, each with the OS its worker reports (`mac`, `linux`, or `OS not known` for a host not connected yet), and asks for one of them over a CI job, since a job that runs only on main proves nothing on the pull request (t-823).
It names at most one of the two; `yard job end` refuses `host` with `ci_job` or with `local: true`.

| Case | What the conductor does |
|---|---|
| `local: false`, `ci_job` named | Builds as usual. At the CI wait, once every check has completed with none failed, the check run named `ci_job` must have completed with conclusion `success`; a commit status of that name proves nothing, and where several check runs bear the name, one `success` is enough. `skipped` and `neutral` count as not failed for the CI wait (contracts.md), but they prove nothing, so a read with no check named `ci_job`, or one whose conclusion is not `success`, parks with `no_ci_job` at `wait_ci`, `seen` `the fix's proof, CI job <ci_job>, did not succeed on <7-char sha> (<conclusion or "absent">)`. Otherwise `wait_ci.done`: the named job's `success` is the proof. A job that runs only after merge, or only on another branch, is absent from the PR's head, so it parks here: the proof must be a job that runs on the pull request |
| `local: false`, `host` named | The conductor marks the ticket `host:<host>`, as `yard ticket mark` does and with its refusals, in the transaction that records `diagnose.done`, and moves its placement there when it is placed elsewhere. A host in `[hosts]` that is not connected counts: the ticket waits under the `host:<host>` hold until it connects, since an asleep Mac should delay the fix, not park it. The build then runs on that host, where the reproduction is local, and the local check there is the proof: no CI job is required |
| `local: false`, `host` named, not marked | The mark is refused (the host is not in `[hosts]`, does not list the repo, or takes only marked tickets and the ticket's text came from outside the team), or a role's hand mark names another host, which a diagnosis does not replace. Parks with `no_ci_job` at `diagnose`, `seen` `reproduces only where the local check does not run; the diagnosis names host <host>, and <ticket> was not marked for it: <why>`; for a hand mark, `<why>` names the marked host. A role fixes the cause, marks the ticket by hand and unparks with `--waive-proof`, or names a job. A hand mark that already names `<host>` changes nothing: the ticket builds there |
| `local: false`, `host` named, mark changed after | The local check on the diagnosed host is the proof, so it must run there: when the ticket's mark no longer names that host (a role cleared or changed it) at the check, the ticket parks `no_ci_job` at `check`, `seen` `the diagnosis proves the fix by the local check on host <host>, and the ticket is <not marked for any host\|marked host:<other>> now`, before a check runs elsewhere. `--ci-job` or `--waive-proof` rules on it |
| `local: false`, `ci_job` null | The repo has no job that runs where the bug shows. Parks with `no_ci_job` at `diagnose`, `seen` `reproduces only <where>; no CI job runs there` |

`no_ci_job` is a new `ParkReason`.
Who: the roles whose `parks` list holds it; the ticket's repo's role, owner of the ticket, when none does: one of the two moves, waiving the proof, is a judgement about the ticket.
Moves, each an explicit flag, never parsed from ruling text:

| Move | Command | Effect |
|---|---|---|
| Name the job | `yard unpark <ticket> --ruling <text> --ci-job <name>` | Refused, writing nothing, unless `<name>` matches `[A-Za-z0-9._ -]+` and is at most 100 bytes. Appends `unparked` with `ci_job`; the position reads it as the ticket's `ci_job` from then on. Add the job to the workflow first (its own ticket) |
| Waive the proof | `yard unpark <ticket> --ruling <why the fix may merge unproven> --waive-proof` | Appends `unparked` with `waive_proof: true`; the requirement is cleared for this ticket |
| Close | `yard ticket close` | The ticket closes |

On a `no_ci_job` park, `yard unpark` refuses to run unless exactly one of `--ci-job` and `--waive-proof` is given.
A plain `--ruling` alone changes nothing about the proof.
`--ci-job` and `--waive-proof` on any other park are refused.

The wait itself needs nothing new: the CI wait already blocks until every check on the pushed head completes, and a required job is one of them.
The new rule only refuses to treat a green read without that job as proof.

A CI failure only in a repo's `mac_checks` uses the same mark and move before its fix job, and parks `ci_failed` with no connected Mac host (repos.md section 2, `mac_checks`; t-940).

**In a repo with `no_ci`** (code-hosts.md section 4; D-1994-1; **not built**) there is no CI job to name, and the rest of this section stands:

| Diagnosis | Proof |
|---|---|
| `local: true` | The reproduction, kept as a test, passes in yard's own check on the fixed head |
| `local: false`, `host` named | The same, on that host |
| `local: false`, no `host` | Parks `no_ci_job` at `diagnose`. The moves are to waive the proof with a reason, or to close |
| `ci_job` given | `yard job end` refuses the form: "This repo has no CI: name a `host`, or leave both empty". `yard unpark --ci-job` is refused the same way. The diagnosis brief for such a repo does not offer one |

A repo whose own check runs nothing (`check = "true"`) would pass with the bug still there.
There yard runs the diagnosis's `command` once itself, on the head to be merged, as it runs a check: on the diagnosed host, in a build slot, before the first push.
It records `proof.done` {`command`, `head`, `host`, `exit`, `log`}.
An exit other than 0 is a failed check and goes to the fix job.
The run is good for that head and for one a merge of main leaves with a byte-identical diff (move.md, the carry rule); any other new head runs it again.
The merge step refuses a bug's head with no such record and no waiver.

A diagnosis there must give a `command` that fails on the bug and exits 0 without it; `yard job end` refuses one with `command` empty.

### 2d. The question pass for a `task` ticket

The predictors from Evidence, and where each is answered:

| Predictor | Answered by |
|---|---|
| An unconfirmed cause | Section 2a, for bugs. A `task` has no cause to confirm |
| A bug that shows only on a platform the gate does not run | Section 2c |
| A change to test seams or the gate's own rules | `[repos.<name>] deep_paths` raises the review and verify tier (`tier.raised`) when configured for those paths, not the build or fix tier; no question |
| New behaviour the area's document does not cover | The question pass names the owning document for the build, below |
| A fix mixed with the check that proves it | The question pass, below |

A new file `briefs/questions-task.md`, added by `prepare` to the question brief of a `task` ticket only, just before its `## How to end`, so it stays in the static text ahead of the ticket (t-1079).
It holds the stop rules, which every question brief shares in short form in `briefs/questions.md`:

> ### When a question may stop this ticket
>
> A question here stops the ticket until a role answers it, so ask only what the builder must not decide. List a question only when one of these holds:
> - The ticket contradicts itself or a design document, and following one side would break what the other promises. Quote both lines.
> - The answer would weaken a permission, a security check or a review rule, or could lose data that can't be recovered.
> - The answer changes what a user sees, two readings are equally likely, and no doc, decision or similar feature in the repo favours one.
> - The ticket says its design must be agreed first. Quote that line.
>
> Leave out every other question, even if two builders could do it differently. The builder takes the reading that fits the docs and the existing code, or else the smaller change, and says so in the pull request, where the review checks it. In particular, never ask: which document owns the behaviour, whether a document must describe it first, or whether the design needs its own ticket; whether to split a fix from the test, fake, helper or check it changes; or how to test something, what an internal name, format or log looks like, or how wide a "Done when" item is meant when its words allow a sensible reading.
>
> When the ticket states a behaviour, name the behaviour and its owning document in the form's `state` for the build.

The stop rules replace the earlier "two builders could meet the Done when list differently" test: a question stops the ticket only when a builder must not decide it.
A stated behaviour is not a question: its owning document is named in the form's `state`, and the build updates that document in the same pull request, rather than waiting for a separate design.
The one exception is a ticket whose own text says its design must be agreed first, which still stops.
The build brief (`briefs/build.md`) tells the builder to take the reading that fits the docs and the code, or else the smaller change, and to name that choice in the pull request.
A fresh author session receives that handoff (pipeline.md section 3), and a resumed session retains it.

The model reads both files, so the cap that matters is the assembled brief's.
For a `task` ticket it is under 600 words around the ticket; for a `bug` or `sweep` ticket it is under 250.
The question pass runs on every ticket, so every word is paid on every claim.
The test `the_question_brief_is_short` builds the brief as `prepare` does for each kind and counts the words around the ticket.
Each hit is an ordinary question: it parks with `questions` and is settled with `yard answer`, so no new park reason.

### 2e. A diagnosis that writes its reproduction

A cause found by reading, such as a restart window, a GC race or a fallback path, often has no test that covers it.
So the diagnose job may add one test, and only a test: a new test function, in a test file or a test module, and no change to any other code.
It runs the test, sees it fail on this branch, and names it in `reproduce.test`.
It commits nothing.

`briefs/diagnose.md` says:

> Do not commit. Edit no file, with one exception: when you found the cause and no existing test or command fails because of it, you may add one test that does, and change nothing else. Run it and see it fail before you report it. Name it in `reproduce.test`, and set `reproduce.written` to `true`.

The form (pipeline.md (The handoff form), which holds the reproduction as a `reproduce` object) gains `reproduce.written`, `true` or absent.
With `written`, `test` is required and `command` must be `null`.

What the conductor does with it.
After a `confirmed` verdict with `written`, the conductor reads the worktree's diff against the branch head, untracked files included (it marks them with `git add -N` first), since the test is often a new file:
- An empty diff fails the parse: the job said it wrote a test and did not.
- A diff of more than 200 lines fails the parse.
  One test is never that long.
- Otherwise the diff is recorded on `diagnose.done` as `test_patch`, and the job's wip save (parks.md section 3, `save_wip`) pushes it to `refs/yard/wip/<branch>`, so a worktree made later on another host starts with the test.
  The diagnose step makes this save.
- When that save fails (`wip.failed`), the diagnosis fails the parse too: the test would not reach another host, and a failed save with no `test_patch` recorded is the same loss.

The build brief's diagnosis section quotes `test_patch` and says: "The diagnosis wrote this test and saw it fail.
Keep it and make it pass; do not weaken it.
It is committed already, by itself: your fix goes on top."

**The test is committed by itself.**
A repo's CI may require a bug's first commit to fail without the fix, as Fiber's does, so yard commits `test_patch` alone before the build starts, in every repo, with no setting (t-1532).
The message is `Test for t-<n>: fails until the fix`.
The build step does this on the host that runs the build, and the commit is pushed with the branch.
- Before the build starts, the commit is also pushed to `refs/yard/wip/<branch>` and recorded as `wip.saved` after the last job (parks.md section 3), so a build moved to another host starts from it.
  It does not go to the branch itself yet: that is pushed at the push step only, after the check.
  A pass that died before this save is made good by the next one.
  A save that fails is recorded as `wip.failed` and the build goes on: `diagnose.done` holds the patch, so a host without the commit makes it again.
- On a branch with no commits of its own it is the first commit after the merge base: it comes before the build's merge of main and before `build.baseline` (pipeline.md).
  Later merges of main keep the branch's line as first parent.
- On a branch with commits already (a second diagnosis, or a build that ran again) it goes on top.
  History is never rewritten or force-pushed.
- When the patch is already committed, nothing is added, even where the build has since edited the test.
- When it does not apply, the ticket parks `job_failed` with git's reason, and no build starts without the test.

**When the diagnosis wrote no test**, a ticket with kind `bug` or label `bug` follows the same rule (D-1532-1, t-2676).
This includes a build with no diagnosis and a diagnosis ending `not_found`.
A test-only task without the bug kind or label is not on this path.
As with a diagnosis-written test, the request applies in every repo without a setting; a repo's CI decides whether it needs a red commit.

| The diagnosis gave | The author's brief |
|---|---|
| A `test` already in the repo | Says it already fails, and asks for no commit of a test alone |
| A cause not reproduced (`unreproduced`) | Asks for a failing test in a commit of its own before any fix, quotes the cause, `explains` and `tried`, and says to end `blocked` with no fix when no test can be made to fail |
| Only a `command`, no verdict, `not_found`, or no diagnosis | Asks for a failing test in a commit of its own before any fix, quoting the command when present as the way to see the bug: a command that shows a bug says nothing about whether a test could |

The build gets this request whether or not a diagnosis ran.
A fix job gets the same request when no diagnosis `test` or `test_patch` exists and the branch head is its merge base with main: the branch has no commit of its own yet.
A branch that already has commits gets no such request in a fix job; its first commit cannot change, and history is never rewritten.
The request overrides the build or fix brief's instruction to leave changes uncommitted for this one commit only.
The author commits only the new failing test and any seam it needs, then leaves the fix for Yard's later commit.
Yard does not inspect that commit or check that it fails; the repo's CI does.

If an existing test already reproduces the bug, the author makes no test-only commit, even when no diagnosis named it.
The author may also decide that no test can show the bug.
It then makes no test commit, and never an empty one or one of a test that passes without the fix.
It says why in one or two sentences on a line of its form's `left_out` that starts `Why no test:`, which the PR body shows under "Why no test" (section 4).
Neither exception stops or parks a ticket for lack of a test commit.
The review reads that reason as it reads any claim.
Yard checks none of this; the repo's CI does.

**A bug never reproduced** (verdict `unreproduced`) has no such way out, in a build or a fix job, whatever the ticket's kind (t-3075).
A test that passes before the fix counts as no failing test.
When no test can be made to fail, or it can fail only on another host, the job makes no fix and ends `blocked` with what it tried, and the ticket parks `job_failed` for the repo's role as any blocked build does.
The build's `done` form names the test in `failing_test` and the line it failed with before the fix in `failure_line`; `yard job end` refuses it without them, under a repo's own configured form too.
It also refuses a `Why no test:` line in the `left_out` of a build or a fix.
Both hold while that diagnosis stands: a new diagnosis, a capture or a reopened ticket ends them.
The PR body says the bug was never reproduced, where the cause was read and which test failed before the fix (descriptions.md, section 4); the review reads that as it reads any claim.

What it does not check.
The conductor does not check that the diff touches only tests: in a repo whose tests sit beside the code (Rust's `#[cfg(test)]` modules), a path rule cannot tell them apart.
The review reads the test with the fix, as it reads any test, and the brief's rule stands.

## 3. A fix job's evidence (#144)

A finding can ask for a measurement or an explanation and not a change: a cause, a count of runs.
A fix job that measures changes no file and makes no commit, and the PR body is built from commits, decisions and notes, so without a block its evidence would reach nothing.
The fix brief asks for a block per such finding, after the `F-<id>:` lines:

The fix gives its claims and its evidence in its form through `yard job end` (pipeline.md (The handoff form)): `claims`, one per finding, `fixed`, `not_a_defect` or `cannot` with one line, and `evidence`, keyed `F-<id>`, at most 20 lines each, which `yard job end` refuses past that.
The block below gives the evidence in block form.

```
EVIDENCE F-<id>:
what the job ran or read, and what it showed
```

At most 20 lines; it ends at the first blank line, code fence, next `EVIDENCE` header or labelled line (`F-3:`, `CHANGED:`, `STATUS:`).
`EVIDENCE <id>:` with a bare id is read the same.

The conductor reads it leniently and says what it did.
Each case is recorded on the fix job's `fix.done` as `evidence_notes` (finding id and case), and the verify brief shows the note beside the finding:

| Case | What is kept |
|---|---|
| `repeated`: more than one block for a finding | The last |
| `not_sent`: a block for a finding the job was not sent | Nothing |
| `cut`: more than 20 lines | The first 19, then `(cut)` as the 20th |
| `empty`: no text | Nothing: an empty block is no evidence |

Each kept block is appended as `finding.evidence` {`job`, `finding`, `text`} in `fix.done`'s transaction, whether or not the job made a commit.
The latest per finding is shown in two places: the PR body's `## Evidence` section, and beside the finding in the next verify brief.
A fix with no commit is not pushed, so the conductor sets the PR body again before that verify.

Evidence is the fix job's claim, not a verdict.
The verify checks it as it checks a refutation, and only a verify closes a finding.

A fix that changes no file and gives no evidence goes on to verify, with an empty diff and its report.
Nothing new parks on it.

A fix sent no finding has no `F-<id>` to key its evidence by: a role placed the ticket at fix under a decision with none open (t-1237).
Its form gives `evidence` as one text instead, at most 20 lines, which `yard job end` refuses past that.
It is appended as `fix.evidence` {`job`, `text`} in `fix.done`'s transaction, commit or none.
The latest is listed in the PR body's `## Evidence` section as "For the fix, from fix job N", and shown under the next verify brief's fix report.

That verify is sent no finding, so it has no id to name.
Its brief names the decision that placed the ticket, with its text, and the verify judges the fix against it.
It gives `findings` as `{}` and ends `approved` when the fix does what the decision asked.
When the fix falls short, it gives each shortfall in `new` and ends `findings`, and each one opens as a finding for the next fix.
When it names an id anyway, the form refuses the id and says what to give instead.

A CI fix that changes a head the reviews had read owes a verify too, before the ticket is pushed or merged (contracts.md Reviews): `yard/briefs/fix-ci.md` forbids the job to weaken a test the ticket asked for, and nobody else reads that diff.
Its brief states the two items of section 1h's table, and gives the failed checks the CI fix answers and that job's handoff (`changed`, `check`, `left_out`, `weakened`).
The verify does not judge the whole ticket again: the reviews approved it.

- No review fix was waiting: it is sent no finding, its diff runs from the head before the CI fix, and its "No finding was sent" section says to give `findings` as `{}`.
- A review fix was still waiting on its verify: one verify judges both, from that fix's base.
  It answers that fix's findings as usual, and the two items apply to the CI fix's lines.
- A placed fix with no finding was still waiting: it is judged against its placing decision as above, and the two items apply to the CI fix's lines.

A fix whose commit is the first on the ticket's record gets no verify: a ticket brought in with its work done and placed at fix has no commit before that fix to diff from.
No review has read an earlier head either, so the reviews read the whole change, that fix included, with the placing decision in their amendments.
A finding of theirs goes straight to a fix, whose verify runs from the first fix's commit.
This is read from the record as it stands and not recorded at the placement, so a ticket already placed goes on after a plain unpark (t-1696).

## What is not built

No plan step separate from the ticket.
A plan step adds a job and a review before every build.
The evidence does not pay for it: a wrong ticket or plan was rarely the main cause of rounds, and where it mattered it showed up as a ruling, which the `spec_gap` park asks for at round 0.
The tickets that landed in 1 or 2 rounds had a quoted doc line, a named file and line and a stated cause, which the question pass and the diagnosis verdict require without a separate step.

What evidence would justify one: over 7 days of merged tickets, `spec_gap` above 25% of fix rounds on `GET /api/rounds`, or a `spec_gap` park on more than 1 ticket in 5, after the question-pass checks of section 2d have run for those 7 days.

Also not built: no automatic model raise (section 2b), no cause on a `questions` park (a question is not a finding), no backfill of causes for findings recorded before the column.

## Cost

Brief sizes are measured from `briefs/*.md`, at about 1.3 tokens per word.
UNVERIFIED: the ratio per model.

| Addition | Per | Extra input tokens | Extra output tokens |
|---|---|---|---|
| Cause sentence and object block in `review.md` and `review-behaviour.md` | Each first review (2 jobs) | About 2 × 60 = 120 | About 8 per finding |
| Causes and `elsewhere` in `verify.md`; `(<cause>)` on each finding sent | Each verify | About 90, plus 3 per finding | About 5 per changed cause |
| `(<cause>)` on each finding sent to a fix | Each fix | 3 per finding | None |
| Diagnosis verdict in `diagnose.md` | Each `bug` ticket | About 160 | About 60 |
| Reproduction lines in the build brief | Each `bug` ticket | About 50 | None |
| `questions-task.md` | Each `task` ticket | About 400 | Only when it asks |
| `spec_gap` park | Each ticket that has one | One role activation, at most about 20k tokens of brief (roles.md section 6) | The ruling |
| `diagnose.again` | Each one a role chooses | One more diagnose job on a larger model | |

For a `task` ticket with no `spec_gap`, two findings and one round, that is about 120 + 16 + 95 + 6 + 100 ≈ 340 tokens.
A `spec_gap` park costs one activation and saves the fix rounds the Evidence shows a late ruling costs; the round's own cost is not measured yet (the spend brake counts tokens per ticket, not per round).
UNVERIFIED: that a `spec_gap` park saves more than its activation costs.
`GET /api/rounds` measures it after 7 days.

## Where this shows elsewhere

Each line of `contracts.md` or `spec.md` this design changes:

| Where | Line | Change |
|---|---|---|
| `src/conductor/event.rs` | `review.done` | Adds `causes` |
| `src/conductor/event.rs` | `verify.done` | Adds `causes` |
| `src/conductor/event.rs` | `findings.settled` | Adds `cause` (`disputed`) |
| `src/conductor/event.rs` | new | `findings.cause_set` {`findings`, `cause`, `by`, `ruling`} (t-757) |
| `src/conductor/event.rs` | new | `sighting.filed` {`text`, `ticket`} |
| `src/conductor/event.rs` | `unparked` | Adds `ruling` (decision name) and `findings` (ids), each absent when none; `not_a_gap` and `causes`, absent when none; `ci_job` and `waive_proof`, absent when none |
| `src/ports/git/mod.rs` | new | `Git::exists_on_base(repo, path)` |
| `src/conductor/event.rs` | `diagnose.done` | Adds `verdict`, `file`, `line`, `test`, `command`, `local`, `ci_job`, `ruled_out` |
| `src/conductor/event.rs` | `diagnose.done` | Adds `host` and `host_refused` (t-823) |
| `values/src/values/event.rs` | `diagnose.done` | Adds the verdict `unreproduced`, with `cause`, `explains` and `tried` (t-3075) |
| `src/conductor/event.rs` | new | `diagnose.again` {`by`} |
| contracts.md, the `reason` values | `reason` list | Adds `spec_gap`, `cause_not_found`, `no_ci_job` |
| `src/conductor/event.rs` | `ticket.body_changed` | New: `old`, `ruling`, `by` |
| contracts.md Reviews | Causes | Adds `environment`; such a finding parks `environment` (parks.md) |
| contracts.md Reviews | "may add only a new P1 that the fix diff introduces" | "on a line the fix diff added or changed, cause `regression`; anything else goes in `elsewhere` and becomes a ticket" |
| contracts.md Reviews | "An `UNDECIDED` finding closes by a doc line the fix proposes..." and the `#19` line | Prefixed: "For findings recorded before finding causes:"; new findings use `spec_gap` (section 1d) |
| spec 4.5 | "An `UNDECIDED` row closes when the lane proposes the answer as a doc line..." | Replaced by: "A `spec_gap` finding parks for the role that filed the ticket, which rules with `yard unpark --ruling`" |
| spec 4.4 | "does not go up a rung on failure (#2)" | Adds: "A role may run a bug's diagnosis once more on the `deep` list of the `diagnose` step (`yard diagnose again`)" |
| spec 4.4 step 2 | "one diagnosis job whose report the build reads" | Adds: "It ends with `CAUSE CONFIRMED`, a cause found and not reproduced, or `CAUSE NOT FOUND`; only not found parks" |
| `src/conductor/event.rs` | new | `finding.deferred` {`finding`, `ticket`} |
| `src/conductor/event.rs` | new | `fix.evidence` {`job`, `text`}: a fix's free evidence when it was sent no finding (section 3, t-1237) |
| contracts.md Store | `findings` | Adds `follow_up`, the ticket a deferred finding was filed as |
| contracts.md Reviews | Branch-added `elsewhere` strings | Adds: such a string is an open finding with cause `branch` (t-1034) |
| console-api.md | `findings[].cause` | Adds `branch` (t-1034) |
| contracts.md Reviews | "Every finding blocks." | Each finding carries a severity (section 1j); only a blocking finding goes to a fix and holds the merge; a note is posted on the PR |
| `src/conductor/event.rs` | `review.done` `findings` | The blocking findings' ids only |
| contracts.md Store, yard query | Tables `yard query` reads | Adds `reviews` and `findings` |
| spec 4.5 | "Every finding blocks" | "Every blocking finding blocks"; a note is posted on the PR, never a fix |
| `src/conductor/event.rs` | new | `proof.done` {`command`, `head`, `host`, `exit`, `log`} (t-1994; not built) |

## Old amendment numbers

| Old amendment | Now in |
|---|---|
| Amendment 2026-12-12: one review round for the fix of a red main | Section 1d, "One review round for the fix of a red main"; "Where this shows elsewhere", `finding.deferred` and `findings.follow_up` |
