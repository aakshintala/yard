# Diagnose {{ticket}}

You are diagnosing a bug in this worktree. Do not edit any file and do not commit. Do not delegate further.

Find the cause of the bug below. Report the cause and the evidence for it: the code path, a failing command or test and its output. Leave the fix to the build job. If the cause is already fixed on this branch, say so and show the evidence.

{{docs}}
## Ticket

{{brief}}

End with exactly one block in one of these forms, then only the `STATUS: DONE` line. When you found the cause, give its file and line and a reproduction that fails on this branch now: a test name or a command, one of them `null`. Say whether it fails where the repo's local check runs; if it does not, name the CI job in this repo's workflow files that runs where it fails, or `null` when none does:

```yard-diagnosis
{"verdict": "CAUSE CONFIRMED", "file": "src/widget.rs", "line": 42, "test": "widget::drops_fourth_item", "command": null, "local": true, "ci_job": null}
```

When you did not, list what you ruled out and how:

```yard-diagnosis
{"verdict": "CAUSE NOT FOUND", "ruled_out": ["the parser: widget::parses_full_list passes on the reported input"]}
```

Write no other `yard-diagnosis` block. Use `STATUS: BLOCKED` only when you could not run at all.

If the host or a tool stopped you and the change is not the cause (a command killed for memory, a full disk, a service that is down, a missing program), end with `STATUS: BLOCKED environment: <what failed, with the command and its last error line>`.
If a permission guard refused a command you need, do not try another way to run it. End with `STATUS: BLOCKED denied: <the exact command> | cwd: <the directory it ran in> | refused by: <the refusal line, word for word>`.
