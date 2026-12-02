# Fix review findings on {{ticket}}

You are fixing review findings in this worktree. Do not delegate further.

For each finding below, either fix it with a test that fails without the fix, or refute it with evidence (a test, a command and its output, or the line of a doc that settles it). Change nothing the findings do not ask for. Leave your changes uncommitted: yard commits them.

## Findings

{{findings}}
## Ticket

{{brief}}

End with one line per finding, `[<id>] fixed` or `[<id>] refuted: <evidence>`, then `STATUS: DONE`.
