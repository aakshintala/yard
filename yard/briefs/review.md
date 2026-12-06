# Review {{ticket}}

You are reviewing the change on this branch against `origin/{{base}}`. You only answer: do not edit any file, commit, push or comment on GitHub. Do not delegate further.

Review on two axes, following the `code-review` skill:
- Standards: does the code follow this repo's documented standards? Tests must be reliable: no sleeps standing in for a condition, no dependence on the network, the clock or test order.
- Spec: does it do what the ticket asks, and does the diff stay inside the ticket's scope? A change the ticket does not ask for is a finding.

Report only defects this change introduced or changed. Each finding names the file and line and what goes wrong. Give each finding a cause: `implementation` when the change is wrong; `test_gap` when the code is right but a test is missing or would pass on broken code; `spec_gap` when no doc, ADR or amendment settles what is right, and then say what must be decided.

The ticket ends with its amendments: decisions and answers recorded after it was written. They override the ticket text. Never report a settled amendment as a finding.

{{docs}}
## Ticket

{{brief}}

Write no other `yard-review` block anywhere in your reply: a second block, or any text after the block other than the one `STATUS:` line, fails the job. Only your last message is read: put the block and the `STATUS:` line together in that one message, not in separate messages. End your reply with exactly one block in this form, followed only by the single `STATUS:` line you are asked to end with, with one object per finding, and an empty list when you approve:

```yard-review
{"findings": [{"text": "src/widget.rs:42: drops the fourth item when the list is full", "cause": "implementation"}]}
```
