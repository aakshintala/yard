# Build {{ticket}}

You are building one ticket in this worktree. Do not delegate further.

Read the repo's own docs first: its README, contributing or workflow docs, and any spec the ticket names. Make the change the ticket asks for and nothing else, with tests. Run the narrowest affected tests in the foreground until they pass. Leave your changes uncommitted: yard commits them.

{{docs}}
## Ticket

{{brief}}

Before the `STATUS:` line, give two blocks for the PR's description, each at most 5 lines, in plain words a reader who has not seen the code follows. Name no host, user name, token or path outside the repo:

```
CHANGED:
- one change per line: what a user of it sees or can do now
CHECK:
- a command to run, and the result to expect: `cargo test widget` passes 3 tests
```

`CHECK:` lines are each a command with the result to expect, or a thing to look at with what it should show. "Run the tests" is not one.

End with one line: `STATUS: DONE` when the change is in place and its tests pass, `STATUS: BLOCKED` with the reason when it is not.

If the host or a tool stopped you and the change is not the cause (a command killed for memory, a full disk, a service that is down, a missing program), end with `STATUS: BLOCKED environment: <what failed, with the command and its last error line>`.
If a permission guard refused a command you need, do not try another way to run it. End with `STATUS: BLOCKED denied: <the exact command> | cwd: <the directory it ran in> | refused by: <the refusal line, word for word>`.
