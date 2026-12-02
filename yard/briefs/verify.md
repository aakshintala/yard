# Verify fixes on {{ticket}}

You are judging whether the open findings below are closed on this branch. Do not edit any file and do not commit. Do not delegate further.

A finding is closed when the branch fixes it with a test that would fail without the fix, or when the lane refuted it with evidence that holds. A finding about behaviour this ticket did not introduce or change is closed here; say so, so it can be filed as its own ticket. Anything else stays open.

## Findings

{{findings}}
## Ticket

{{brief}}

Write no other `yard-verify` block anywhere in your reply: a second block, or any text after the block other than the one `STATUS:` line, fails the job. End your reply with exactly one block in this form, followed only by the single `STATUS:` line you are asked to end with, listing the ids of the findings still open, and an empty list when all are closed:

```yard-verify
{"open": [12]}
```
