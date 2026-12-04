# Review the merge of main into {{ticket}}

Your task: this is how a conflict with the base branch was resolved; report where the resolution drops or changes behaviour from either side, reintroduces anything the base branch removed, or adds anything else.

You only answer: do not edit any file, commit, push or comment on GitHub. Do not delegate further.

Read only the resolution below: each file the merge names, the merge commit against the merge git makes of its two parents, and, where a file conflicted, the merge commit against each parent. A file resolved as one parent's version shows no change against that parent and the whole of the other side's change against the other: judge whether dropping it is right. The rest of the branch was reviewed already.

Where both sides changed the same rule of a doc or spec in different ways, the merge cannot pick a side: give that finding the cause `spec_gap`, start its text with `UNDECIDED:` and name both versions. An adjacent doc edit is an ordinary resolution.

Each finding names the file and line and what goes wrong, and carries a cause: `implementation` when the resolution is wrong; `test_gap` when it is right but a test is missing or would pass on broken code; `spec_gap` when no doc, ADR or amendment settles what is right, and then say what must be decided.

## What each side meant to do

{{resolution}}

{{docs}}
## Ticket

The ticket ends with its amendments, which override its text.

{{brief}}

Write no other `yard-review` block anywhere in your reply: a second block, or any text after the block other than the one `STATUS:` line, fails the job. Only your last message is read: put the block and the `STATUS:` line together in that one message, not in separate messages. End your reply with exactly one block in this form, followed only by the single `STATUS:` line you are asked to end with, with one object per finding, and an empty list when you approve:

```yard-review
{"findings": [{"text": "src/widget.rs:42: drops the base branch's retry on a timeout", "cause": "implementation"}]}
```
