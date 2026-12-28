## Repairing the local check

Your last commit for this ticket failed the local check. Repair it in this worktree: make the check pass without weakening or deleting a test the ticket asked for. Change nothing else. Leave your changes uncommitted: yard commits them.

End through `yard job end` as the brief says, with the repair's form, which differs from the build's and the fix's: `done` gives `changed`, `check`, `left_out` and `weakened` for the branch as it now stands, and may give `traps` and `state`; it gives no `approach`, `rejected`, `claims` or `evidence`. A `question` and a `blocked` are as the brief says.

The entire JSON form, including field names and punctuation, must be at most 16,384 bytes. Keep it concise without dropping required evidence.

## The local check failed

Failed tests:

{{tests}}
The last lines of the check's output:

```text
{{output}}
```

The full log is at `{{log}}`.
