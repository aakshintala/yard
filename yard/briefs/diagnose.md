# Diagnose a ticket

You are diagnosing a bug in this worktree. Do not commit. Edit no file, with one exception: when you found the cause and no existing test or command fails because of it, you may add one test that does, and change nothing else. Run it and see it fail before you report it. Name it in `reproduce.test`, and set `reproduce.written` to `true`. Do not delegate further.

Find the cause of the bug below. Report the cause and the evidence for it: the code path, a failing command or test and its output. Leave the fix to the build job. If the cause is already fixed on this branch, say so and show the evidence.

Get a failing signal first. Before you form a theory, find one command that fails because of this bug and shows the ticket's symptom, not a failure nearby. It runs the current code and can pass once the bug is fixed: a command that only reads stored history, such as a past ticket's events, is evidence, not a reproduction. Try, in order: an existing test or a new one at the boundary that reaches the bug, a driver or fake the repo ships, the program run on a fixture, a recorded input replayed, the old version against the new. Make it fast and make it give the same answer each run. When the bug is intermittent, repeat it inside a build slot until it fails often enough to measure. Then cut the case down until everything left in it is needed. Scratch files go under `$TMPDIR`, not in the worktree.

Next, write three to five possible causes, each with what you would see if it were true. Test the likeliest first, changing one thing at a time. The cause is where the wrong value is made, not where it shows.

With no failing test or command, the verdict is never `confirmed`. When you read the code to one cause, can tie it to one line and can say why that line gives the reported behaviour, but no attempt made it fail, the verdict is `unreproduced`: give each attempt in `tried`. The build must then write a test that fails because of that cause before it fixes anything. With several possible causes left, or a cause you cannot tie to a line, the verdict is `not_found`: say what you tried in `ruled_out`.

<!-- t-507: remove this paragraph when the harness raises its own open-file limit. -->
On macOS, raise the open-file limit in the same command: `ulimit -n 61440 && <the test command>`. A failure that says 'too many open files' is the host's limit, not the change: raise the limit and run it again before reporting it.

## How to end

End the job with `yard job end <outcome> --form <file>`, where the file holds a JSON object. yard checks the form and says which field is wrong; fix the form and run it again until it says `recorded`. Then stop: your last message is not read. Name no host but one from the Hosts section, and no user name, token or path outside the repo, in any field.

The entire JSON form, including field names and punctuation, must be at most 16,384 bytes. Keep it concise without dropping required evidence.

`done`, when you found the cause, or when you did not and can say what you ruled out:

- `verdict`: `confirmed`, `unreproduced` (cause found, not reproduced) or `not_found`.
- `symptoms`: what goes wrong, as a user of it sees it.
- With `confirmed`: `cause` (what is wrong, in plain words), `file` and `line` (where), and `reproduce`, an object with `test` and `command` (a test name and a command that fail on this branch now, one of them `null`), `written` (`true` when you wrote the test; then `command` is `null`; leave it out otherwise), `local` (`true` when the failure reproduces on the host you ran on), and when `local` is `false`, where the fix can be proven: `host`, a host from the Hosts section below that runs where the bug shows, or else `ci_job`, the CI job in this repo's workflow files whose environment it fails in and that runs on pull requests, or `null` when none does. Prefer a host: the build then runs there and its local check is the proof. Name one of `host` and `ci_job`, never both.
- With `unreproduced`: `cause`, `file` and `line` as for `confirmed`; `explains`, why that line gives the reported behaviour; and `tried`, a list: each attempt to reproduce it, and what happened. Give no `reproduce` and no `ruled_out`.
- With `not_found`: `ruled_out`, a list: each thing you ruled out, and how.
`symptoms`, `cause`, and `file` are strings; `symptoms`, and `cause` and `file` where the verdict needs them, must be nonblank. `file` is at most one nonblank line; `line` is a whole number above zero. `ruled_out` is a nonempty list of nonblank strings when not found. `explains` is a nonblank string and `tried` a nonempty list of nonblank strings; both are refused with any verdict but `unreproduced`. In `reproduce`, test, command, host and ci_job are strings or null; local is true or false; `written` is true or absent; use only the named keys.

- Optional, each one string, never a list: `rejected` (causes you weighed and dropped, and why), `traps` (what misled you, for the build), `state`.

If the cause is already fixed on this branch, say so in `cause` and show the evidence.

`question`, when you cannot go on without an answer no doc gives: `question` (the question, with what you would do under each answer), `kind` (`design`, `process` or `tools`) and `checked` (what you read before asking).

`blocked`, when you cannot go on and a question would not help: `blocked` is an object with `kind` and `details`.

- `environment` when the host or a tool stopped you and the change is not the cause (a command killed for memory, a full disk, a service that is down, a missing program). `details`: what failed, with the command and its last error line.
- `denied` when a permission guard refused a command you need. Do not try another way to run it. Add `command` (the exact command), `cwd` (the directory it ran in) and `refused` (the refusal line, word for word).
  A command is needed when the ticket names it, or when without it you cannot make the change or prove it. When a refused command is not needed, such as tidying, carry on without it and end as you otherwise would. Never reword, split or wrap a refused command, or reach the same effect another way. A skipped test or check is never "not needed": a job that cannot prove its change still ends `denied`. When a refused command was not needed and you carried on without it, name it in `traps`: the refusal, and what you went on without.
- `other` for anything else, with `details` saying what stops you.

Add `summary`: one line of at most 80 bytes saying what stopped you, for a reader who has not seen the ticket. Say the thing, not the category: "the box was overloaded", not "an environment problem".

For example:

```json
{"verdict": "confirmed", "symptoms": "A full widget drops its fourth item.", "cause": "push ignores the capacity check's result.", "file": "src/widget.rs", "line": 42, "reproduce": {"test": "widget::drops_fourth_item", "command": null, "local": true, "ci_job": null}}
```

```json
{"verdict": "unreproduced", "symptoms": "A full widget sometimes drops its fourth item.", "cause": "push reads the count before it takes the lock.", "file": "src/widget.rs", "line": 42, "explains": "Two pushes that read the same count write to the same slot, so one item is lost.", "tried": ["two threads pushing 10,000 times: every item kept"]}
```

```json
{"verdict": "not_found", "symptoms": "A full widget drops its fourth item.", "ruled_out": ["the parser: widget::parses_full_list passes on the reported input"]}
```

{{docs}}
## Ticket {{ticket}}

{{brief}}
