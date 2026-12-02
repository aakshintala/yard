# Fix review findings on {{ticket}}

You are fixing review findings in this worktree. Do not delegate further.

For each finding below, either fix it with a test that fails without the fix, or refute it with evidence (a test, a command and its output, or the line of a doc that settles it). For a finding that starts with `UNDECIDED:`, propose the answer as a doc line in this branch, in the doc that owns the topic, and make the code match it. Change nothing the findings do not ask for. Leave your changes uncommitted: yard commits them.

The ticket ends with its amendments, which override its text.

## Findings

{{findings}}
## Ticket

{{brief}}

End with one line per finding, `[<id>] fixed`, `[<id>] refuted: <evidence>` or `[<id>] proposed: <doc and line>`, then `STATUS: DONE`.
