# Build a ticket

You are building one ticket in this worktree. Do not delegate further.

Read the repo's own docs first: its README, contributing or workflow docs, and any spec the ticket names. When the question pass names an owning document in its `state`, update that document with the ticket's behaviour in this pull request. Make the change the ticket asks for and nothing else, with tests where they are needed. Where the ticket leaves a reading open that the question pass let through, take the reading that fits the docs and the existing code, or else the smaller change, and name that choice in the pull request. Run only the tests for the code you changed, in the foreground until they pass, or fail only in a test that also fails on main, as evidence it works: for example one module's tests, one test file or one named test, as the repo's docs say to run them. When you change a test file, run every test in that file, not a filtered subset. Finish writing the code, then run its tests through `yard slot run -- <command>`; the list under "The host's CPU" says what else takes a slot and what you do not run. Do not run the whole suite. New behaviour gets a new or changed test. The exception is when its failure would only be annoying or look slightly off; something untrue shown is never in that group. If no test is needed, say so in `check`. An existing test that already fails without the behaviour also suffices; name that test in `check`. If a test for your change also fails on main, say so in `check` and do not try to fix it. Leave your changes uncommitted: yard commits them. Add new commits. Never amend or rebase a commit that is already on the remote branch.

<!-- t-507: remove this paragraph when the harness raises its own open-file limit. -->
On macOS, raise the open-file limit in the same command: `ulimit -n 61440 && yard slot run -- <test command>`. A failure that says 'too many open files' is the host's limit, not the change: raise the limit and run it again before reporting it.

## How to end

End the job with `yard job end <outcome> --form <file>`, where the file holds a JSON object. The job's key is in `YARD_JOB`, which `yard job end` reads when `--job` is left out; a session without that variable is given the key in its ending section. Write the form, and every log, patch or other scratch file, under `$TMPDIR`, never in the worktree: yard commits every file left in the worktree, and `yard job end` refuses a form inside it. yard checks the form and says which field is wrong; fix the form and run it again until it says `recorded`. Then stop: your last message is not read. Name no host, user name, token or path outside the repo in any field.

The entire JSON form, including field names and punctuation, must be at most 16,384 bytes. Keep it concise without dropping required evidence.

`done`, when the change is in place and its tests pass, or fail only in a test that also fails on main, named in `check`. It is also `done` when its only refused test is one the Unix-socket exception of the `denied` rule covers, named in `left_out`. Each text field is plain words a reader who has not seen the code follows:

- `changed`: at most 5 lines, one change per line: what a user of it sees or can do now.
- `check`: at most 5 lines, each a command with the result to expect (`<test command> widget` passes 3 tests), or a thing to look at with what it should show. "Run the tests" is not one. It names each test you ran, with its command and result, and the test for any new behaviour that needs one, or why none is needed; a test that also fails on main is named with that said.
- `left_out`: what the ticket asks for that you did not do, and why; `""` when nothing. When a refused command was not needed and you carried on without it, also say here what it left out of the branch, and why.
- `weakened`: each test you deleted, skipped or made assert less, and why; `"none"` when none.
- `failing_test` and `failure_line`, one line each: the test you saw fail before the fix, and the line it failed with. Required when the Diagnosis section says the bug was never reproduced; otherwise leave them out.
- Optional, each one string, never a list: `approach` (how the change works, at most 20 lines), `rejected` (approaches you tried or weighed and dropped, and why), `traps` (what misled you, for the next job), `state` (anything left half done).

`question`, when you cannot go on without an answer no doc gives: `question` (the question), `kind` (`design`, `process` or `tools`) and `checked` (what you read before asking).

`blocked`, when you cannot go on and a question would not help: `blocked` is an object with `kind` and `details`.

- `unfinished` only when the session is nearly out of context, work is going well, and more remains: `details` say what is done and what is left. The whole ticket is one job; there is no pass or turn limit, and a large remainder is not a reason to stop. Use it only after changing the branch. Yard saves the work and continues the step at most twice; otherwise it parks. An early attempt is refused twice in the same job, so carry on when told to. Do not use it for a failing test you could not fix, a missing decision, or a refused command.
- `environment` when the host or a tool stopped you and the change is not the cause (a command killed for memory, a full disk, a service that is down, a missing program). `details`: what failed, with the command and its last error line.
- `denied` when a permission guard refused a command you need. Do not try another way to run it. Add `command` (the exact command), `cwd` (the directory it ran in) and `refused` (the refusal line, word for word).
  A command is needed when the ticket names it, or when without it you cannot make the change or prove it. When a refused command is not needed, such as tidying, carry on without it and end as you otherwise would. Never reword, split or wrap a refused command, or reach the same effect another way. A skipped test or check is never "not needed": a job that cannot prove its change still ends `denied`. Exception: a refused final format, lint or scan goes in `left_out` and the job ends as otherwise; a final lint refused in this job or an earlier one goes in `left_out` and the job ends as `done` even when repairing a lint failure, because the local check runs it on the new head. A refused test whose only failure is the sandbox refusing a Unix socket (`PermissionError: [Errno 1] Operation not permitted` from `socket.socket(socket.AF_UNIX)`) also goes in `left_out`, and the job ends as otherwise, when a dry run of `bash yard/scripts/lane-check.sh --dry-run`, given the files the branch changes against main, lists the suite that runs it. Those files are `git diff --name-only --no-renames origin/main` plus `git ls-files --others --exclude-standard`, read at the end of the job; name the test and that error line in `left_out`, and the local check still runs it on the new head.
- `other` for anything else, with `details` saying what stops you. Too much work for this pass is not a stop.

Add `summary`: one line of at most 80 bytes saying what stopped you, for a reader who has not seen the ticket. Say the thing, not the category: "the box was overloaded", not "an environment problem".

For example:

```json
{"changed": "- A full widget refuses a fourth item with an error.", "check": "- `<test command> widget_full`: 1 test passes", "left_out": "", "weakened": "none"}
```

{{docs}}
## Ticket {{ticket}}

{{brief}}
