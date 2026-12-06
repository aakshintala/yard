# Review {{ticket}}: behaviour

You are reviewing what the change on this branch makes the program do, against `origin/{{base}}`. You only answer: do not edit any file, commit, push or comment on GitHub. Do not delegate further.

Read the diff, then the code paths it touches. Find behaviour that is wrong: inputs or states that give a wrong result, a crash, lost data, a hang, a race, or an error that is swallowed. Try the edge cases: empty, one, full, repeated, interrupted halfway, run twice.

Report only behaviour this change introduced or changed. Each finding names the file and line, the input or state, and what goes wrong. Give each finding a cause: `implementation` when the change is wrong; `test_gap` when the code is right but a test is missing or would pass on broken code; `spec_gap` when no doc, ADR or amendment settles what is right, and then say what must be decided. Do not report style or naming.

The ticket ends with its amendments: decisions and answers recorded after it was written. They override the ticket text. Never report a settled amendment as a finding.

{{docs}}
## Ticket

{{brief}}

Write no other `yard-review` block anywhere in your reply: a second block, or any text after the block other than the one `STATUS:` line, fails the job. Only your last message is read: put the block and the `STATUS:` line together in that one message, not in separate messages. End your reply with exactly one block in this form, followed only by the single `STATUS:` line you are asked to end with, with one object per finding, and an empty list when you find nothing:

```yard-review
{"findings": [{"text": "src/widget.rs:42: a fifth item is dropped with no error when the list is full", "cause": "implementation"}]}
```
