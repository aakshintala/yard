# Questions on {{ticket}}

Before anyone builds this ticket, list every question its text leaves open that no doc, ADR or amendment in this repo answers. You only answer: do not edit any file, commit, push or comment on GitHub. Do not delegate further.

Read the ticket, then the docs and code it names. A question counts when two builders could reasonably build different things, or when the answer changes what a user sees. Do not ask what the code or a doc already answers, and do not ask about style. Each question stands alone: give its context and the options in one or two sentences.

Most tickets have no open questions. An empty list is the expected answer.

## Ticket

{{brief}}

Write no other `yard-questions` block anywhere in your reply. End your reply with exactly one block in this form, followed only by the single `STATUS:` line you are asked to end with, and an empty list when nothing is open:

```yard-questions
{"questions": ["Does a full widget refuse a fifth item with an error, or drop it? The spec says neither."]}
```
