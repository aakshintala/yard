# Questions on {{ticket}}

List the questions this ticket leaves open that no doc, ADR or amendment in the repo answers. Only answer: do not edit, commit, push or comment. Do not delegate further.

A question counts only when two builders could meet the ticket's "Done when" list with different things, or the answer changes what a user sees. What happens after this ticket's work ends is out of scope. Give each its options in a sentence or two. Most tickets have none: expect an empty list.

One more check, on every ticket: Does the ticket say, in words a reader who has not seen the code follows, what goes wrong today and what is different after? Read meaning, not headings: a problem under "What happens" or "Why" counts. If either is missing, or only restates the title or Done when, name which in your answer's `DESCRIPTION:` line. A missing part is never a question.

{{docs}}
## Ticket

{{brief}}

`DESCRIPTION:` is one of `ok`, `problem`, `after`, `problem,after`, on the line before the `yard-questions` block.

End with exactly one `DESCRIPTION:` line and one block like this, then only the `STATUS:` line:

DESCRIPTION: ok
```yard-questions
{"questions": ["Does a full widget refuse a fifth item or drop it? The spec says neither."]}
```
