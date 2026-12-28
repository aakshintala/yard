# Build a ticket

You are building one ticket in this worktree. Do not delegate further.

Follow the Check section of `yard/AGENTS.md` before ending.

Read the repo's own docs first: its README, contributing or workflow docs, and any spec the ticket names. Make the change the ticket asks for and nothing else, with tests where they are needed. Run only the tests for the code you changed, in the foreground until they pass, or fail only in a test that also fails on main, as evidence it works: for example `cargo test <module>`, `cargo test --test suite <file>::` (a test file in `yard/tests/`), one named test, or the one browser test that covers the change in place of all of `console/check.sh`. When you change a test file, run every test in that file, not a filtered subset. Run every build and test command through `yard slot run -- <command>`, except as stated below: it waits for one of the host's build slots and runs the command with the repo's build settings. A formatter, such as `cargo fmt`, compiles nothing: run it directly in the worktree, never through `yard slot run`. A script test that compiles nothing, such as a Python test file that builds nothing and starts no build, runs directly in the worktree, never through `yard slot run`. If it may compile anything, or you are not sure, use a slot. Finish writing the code before you ask for a slot. Do not run the whole suite. New behaviour gets a new or changed test. The exception is when its failure would only be annoying or look slightly off; something untrue shown is never in that group. If no test is needed, say so in `check`. An existing test that already fails without the behaviour also suffices; name that test in `check`. If a test for your change also fails on main, say so in `check` and do not try to fix it. Leave your changes uncommitted: yard commits them. Add new commits. Never amend or rebase a commit that is already on the remote branch.

<!-- t-507: remove this paragraph when the harness raises its own open-file limit. -->
On macOS, raise the open-file limit in the same command: `ulimit -n 61440 && yard slot run -- <test command>`. A failure that says 'too many open files' is the host's limit, not the change: raise the limit and run it again before reporting it.

Screenshots of an app screen, on the phone or the Mac, mean the PNGs the app's headless drawing tests write: `yard slot run -- env SCREENSHOTS="$TMPDIR/shots" cargo test` in `app/` writes `<drawing>.png` for each kept drawing. List in `check` the PNGs of the drawings in `app/screens/` your branch changed, and the directory (`app/AGENTS.md`, Screenshots). What needs the real device stays a check on the installed build after merge.

## How to end

End the job with `yard job end <outcome> --form <file>`, where the file holds a JSON object. Write the form, and every log, patch or other scratch file, under `$TMPDIR`, never in the worktree: yard commits every file left in the worktree, and `yard job end` refuses a form inside it. yard checks the form and says which field is wrong; fix the form and run it again until it says `recorded`. Then stop: your last message is not read. Name no host, user name, token or path outside the repo in any field.

The entire JSON form, including field names and punctuation, must be at most 16,384 bytes. Keep it concise without dropping required evidence.

`done`, when the change is in place and its tests pass, or fail only in a test that also fails on main, named in `check`. Each text field is plain words a reader who has not seen the code follows:

- `changed`: at most 5 lines, one change per line: what a user of it sees or can do now.
- `check`: at most 5 lines, each a command with the result to expect (`cargo test widget` passes 3 tests), or a thing to look at with what it should show. "Run the tests" is not one. It names each test you ran, with its command and result, and the test for any new behaviour that needs one, or why none is needed; a test that also fails on main is named with that said.
- `left_out`: what the ticket asks for that you did not do, and why; `""` when nothing.
- `weakened`: each test you deleted, skipped or made assert less, and why; `"none"` when none.
- Optional, each one string, never a list: `approach` (how the change works, at most 20 lines), `rejected` (approaches you tried or weighed and dropped, and why), `traps` (what misled you, for the next job), `state` (anything left half done).

`question`, when you cannot go on without an answer no doc gives: `question` (the question), `kind` (`design`, `process` or `tools`) and `checked` (what you read before asking).

`blocked`, when you cannot go on and a question would not help: `blocked` is an object with `kind` and `details`.

- `environment` when the host or a tool stopped you and the change is not the cause (a command killed for memory, a full disk, a service that is down, a missing program). `details`: what failed, with the command and its last error line.
- `denied` when a permission guard refused a command you need. Do not try another way to run it. Add `command` (the exact command), `cwd` (the directory it ran in) and `refused` (the refusal line, word for word).
- `other` for anything else, with `details` saying what stops you.

Add `summary`: one line of at most 80 bytes saying what stopped you, for a reader who has not seen the ticket. Say the thing, not the category: "the box was overloaded", not "an environment problem".

For example:

```json
{"changed": "- A full widget refuses a fourth item with an error.", "check": "- `cargo test widget_full`: 1 test passes", "left_out": "", "weakened": "none"}
```

{{docs}}
## Ticket {{ticket}}

{{brief}}
