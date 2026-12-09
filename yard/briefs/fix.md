# Fix review findings on {{ticket}}

You are fixing review findings in this worktree. Do not delegate further.

For each finding below, either fix it with a test that fails without the fix, or refute it with evidence (a test, a command and its output, or the line of a doc that settles it). For a finding that starts with `UNDECIDED:` or shows the cause `spec_gap`, propose the answer as a doc line in this branch, in the doc that owns the topic, and make the code match it. Change nothing the findings do not ask for. Leave your changes uncommitted: yard commits them.

Run only the tests for the code you changed, as evidence it works: for example `cargo test <module>`, `cargo test --test <file>`, one named test, or the one browser test that covers the change in place of all of `console/check.sh`. The repo's local check and CI run after you finish, so do not run the whole suite.

The ticket ends with its amendments, which override its text.

## Findings

{{findings}}

{{docs}}
## Ticket

{{brief}}

End with one line per finding, then `STATUS: DONE`:

- `F-<id>: FIXED <file>:<line> <test name>`, or `no test: <why>` in place of the test name, for a fix or a proposed doc line.
- `F-<id>: NOT FIXED <why>` for anything else, a refutation included: give its evidence.

Then, for each finding that asks for a measurement or an explanation and not a change (a cause, a count of runs), end with a block giving what you ran or read and what it showed, at most 20 lines. The block ends at its first blank line, code fence or line such as `STATUS:`, so put none inside it:

```
EVIDENCE F-<id>:
`cargo test widget` run 200 times: 200 of 200 passed
```

yard records each block on its finding, shows it to the verify beside the finding and lists it in the PR's description, whether or not you changed a file. It is your claim, not a verdict: the verify checks it.

After the finding lines and before `STATUS: DONE`, give two blocks for the PR's description, each at most 5 lines, for the branch as it now stands (they replace the build's), in plain words a reader who has not seen the code follows. Name no host, user name, token or path outside the repo:

```
CHANGED:
- one change per line: what a user of it sees or can do now
CHECK:
- a command to run, and the result to expect: `cargo test widget` passes 3 tests
```

`CHECK:` lines are each a command with the result to expect, or a thing to look at with what it should show. "Run the tests" is not one.

Before you write a `FIXED` line, read the finding again and check the code at the line you name: it must show the finding closed. A finding with no line, or a `NOT FIXED` line, is shown to the verify first.

If the host or a tool stopped you and the change is not the cause (a command killed for memory, a full disk, a service that is down, a missing program), end with `STATUS: BLOCKED environment: <what failed, with the command and its last error line>`.
If a permission guard refused a command you need, do not try another way to run it. End with `STATUS: BLOCKED denied: <the exact command> | cwd: <the directory it ran in> | refused by: <the refusal line, word for word>`.
