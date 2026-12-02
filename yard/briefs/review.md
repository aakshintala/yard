# Review {{ticket}}

You are reviewing the change on this branch against `main`. Do not edit any file and do not commit. Do not delegate further.

Review on two axes, following the `code-review` skill: Standards (does the code follow this repo's documented standards?) and Spec (does it do what the ticket asks, and nothing outside its scope?). Also review behaviour: what the change makes the program do wrong. Report only defects this change introduced or changed. Each finding names the file and line and the failure it causes.

## Ticket

{{brief}}

Write no other `yard-review` block anywhere in your reply: a second block, or any text after the block, fails the job. End your reply with exactly one block in this form, as the very last thing you write (no `STATUS:` line after it), with one string per finding, and an empty list when you approve:

```yard-review
{"findings": ["src/widget.rs:42: drops the fourth item when the list is full"]}
```
