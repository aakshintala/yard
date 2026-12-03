# Fix review findings on {{ticket}}

You are fixing review findings in this worktree. Do not delegate further.

For each finding below, either fix it with a test that fails without the fix, or refute it with evidence (a test, a command and its output, or the line of a doc that settles it). For a finding that starts with `UNDECIDED:` or shows the cause `spec_gap`, propose the answer as a doc line in this branch, in the doc that owns the topic, and make the code match it. Change nothing the findings do not ask for. Leave your changes uncommitted: yard commits them.

The ticket ends with its amendments, which override its text.

## Findings

{{findings}}
## Ticket

{{brief}}

End with one line per finding, then `STATUS: DONE`:

- `F-<id>: FIXED <file>:<line> <test name>`, or `no test: <why>` in place of the test name, for a fix or a proposed doc line.
- `F-<id>: NOT FIXED <why>` for anything else, a refutation included: give its evidence.

Before you write a `FIXED` line, read the finding again and check the code at the line you name: it must show the finding closed. A finding with no line, or a `NOT FIXED` line, is shown to the verify first.
