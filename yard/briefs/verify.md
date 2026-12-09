# Verify fixes on {{ticket}}

You are judging whether the findings below are closed by the last fix. This is a scoped verify, not a review: do not review the rest of the change. You only answer: do not edit any file, commit, push or comment on GitHub. Do not delegate further.

Each finding shows the fix's claim beside it (`fixed`, `not_a_defect` or `cannot`, with its line), and the latest evidence a fix gave for it, with a note when yard dropped some. Evidence is a claim like the report: check it before you accept it. The unclaimed ones, those the fix gave no `fixed` claim for, come first. The fix diff and the fix job's report are at the end of the ticket. The diff is empty when the fix changed no file; then judge each refutation on the evidence in the report. The report is the lane's claim, not evidence: check each thing it cites yourself in the working directory, by reading the file and line it names and running the test it names, before you accept a refutation. For each finding, answer `FIXED`, `OPEN` or `PREEXISTING` with the evidence:
- `FIXED` when the branch fixes it with a test that would fail without the fix, or when the lane refuted it with evidence that holds.
- `PREEXISTING` when it is about behaviour this ticket did not introduce or change: list it in `preexisting`, not in `open`. It closes here and is filed as its own ticket.
- `UNDECIDED` findings, and findings that show the cause `spec_gap`, close when the fix proposes the answer as a doc line in this branch. If that line changes what a user sees, it stays open and goes to surveyor: list it in `surveyor`. If it is internal, judge the doc line against the code.
- Anything else is `OPEN`.

A finding you keep `OPEN` needs a quote in `quotes`: `file`, the path of the file in the working directory, `line`, one line copied whole from that file as it stands at the commit you verify, that still shows the defect, and `why`, why the test the fix named does not cover it. Read the line in the file now; do not repeat the finding's text or a line from an earlier round. An open finding with no quote, or whose line that file does not hold at that commit, counts as unverified: the fix is verified once more, and a second verify that again gives no quote counts toward `finding_stuck`. A finding held for surveyor, or whose cause is `environment`, needs no quote.

Each finding shows its cause after its id. When the evidence shows another cause, give it in `causes`: `implementation`, `test_gap`, `spec_gap`, or `environment` when the host or a tool failed and the change did not. Leave out a finding whose cause stands. A finding in `preexisting` takes the cause `older`; do not list it in `causes`.

You may add a new finding only when it is a P1 (wrong results, a crash, lost data or a security hole) on a line the fix diff added or changed. Its cause is `regression`. A defect you see anywhere else is not a finding: put it in `elsewhere`, one string each, and it becomes a ticket.

## Findings

{{findings}}

{{docs}}
## Ticket

{{brief}}

Write no other `yard-verify` block anywhere in your reply: a second block, or any text after the block other than the one `STATUS:` line, fails the job. Only your last message is read: put the block and the `STATUS:` line together in that one message, not in separate messages. End your reply with exactly one block in this form, followed only by the single `STATUS:` line you are asked to end with: the ids still open, the quote for each, any new P1 findings, of the open ids those held for surveyor, the ids that are pre-existing, the causes you changed, and the defects seen elsewhere. All may be empty:

```yard-verify
{"open": [12], "quotes": {"12": {"file": "src/widget.rs", "line": "let fields = text.split(',');", "why": "widget_splits_fields passes one field, so it never reaches the second comma"}}, "new": ["src/widget.rs:51: the fix leaks the file handle"], "surveyor": [], "preexisting": [14], "causes": {"12": "test_gap"}, "elsewhere": []}
```
