## The local check failed

Your last commit for this ticket failed the local check. Repair it in this worktree: make the check pass without weakening or deleting a test the ticket asked for. Change nothing else. Leave your changes uncommitted: yard commits them.

Failed tests:

{{tests}}
The last lines of the check's output:

```text
{{output}}
```

The full log is at `{{log}}`.

If the host or a tool stopped you and the change is not the cause (a command killed for memory, a full disk, a service that is down, a missing program), end with `STATUS: BLOCKED environment: <what failed, with the command and its last error line>`.
If a permission guard refused a command you need, do not try another way to run it. End with `STATUS: BLOCKED denied: <the exact command> | cwd: <the directory it ran in> | refused by: <the refusal line, word for word>`.
