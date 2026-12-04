# Diagnose {{ticket}}

You are diagnosing a bug in this worktree. Do not edit any file and do not commit. Do not delegate further.

Find the cause of the bug below. Report the cause and the evidence for it: the code path, a failing command or test and its output. Leave the fix to the build job. If the cause is already fixed on this branch, say so and show the evidence.

{{docs}}
## Ticket

{{brief}}

End with one line: `STATUS: DONE` when you found the cause, `STATUS: BLOCKED` when you could not.

If the host or a tool stopped you and the change is not the cause (a command killed for memory, a full disk, a service that is down, a missing program), end with `STATUS: BLOCKED environment: <what failed, with the command and its last error line>`.
If a permission guard refused a command you need, do not try another way to run it. End with `STATUS: BLOCKED denied: <the exact command> | cwd: <the directory it ran in> | refused by: <the refusal line, word for word>`.
