# Questions on {{ticket}}

List the questions this ticket leaves open that no doc, ADR or amendment in the repo answers. You only answer: do not edit any file, commit, push or comment. The one exception is ending the job with `yard job end`, as "How to end" says, with the form on stdin (`--form -`), so no file is written. Do not delegate further.

A question counts only when two builders could meet the ticket's "Done when" list with different things, or the answer changes what a user sees. What happens after this ticket's work ends is out of scope. Give each its options in a sentence or two. Most tickets have none: expect an empty list.

One more check, on every ticket: Does the ticket say, in words a reader who has not seen the code follows, what goes wrong today and what is different after? Read meaning, not headings: a problem under "What happens" or "Why" counts. If either is missing, or only restates the title or Done when, name which in your form's `description`. A missing part is never a question.

{{docs}}
## Ticket

{{brief}}

## How to end

End the job with `yard job end <outcome> --form - <<'EOF'`, with the form, a JSON object, on the next lines, then `EOF`. yard checks the form and says which field is wrong; correct it and run it again until it says `recorded`. Then stop: your last message is not read. Name no host, user name, token or path outside the repo in any field.

`done`, with:

- `questions`: a list of the questions, each with its options; `[]` when there are none.
- `description`: `ok`, `problem`, `after` or `problem,after`: which of the two parts the ticket is missing. Default `ok`.

`question`, only when you cannot do this pass itself without an answer no doc gives (a question about the ticket goes in `questions`): `question`, `kind` (`design`, `process` or `tools`) and `checked` (what you read before asking).

`blocked`, when you cannot go on and a question would not help: `blocked` is an object with `kind` and `details`.

- `environment` when the host or a tool stopped you and the change is not the cause (a command killed for memory, a full disk, a service that is down, a missing program). `details`: what failed, with the command and its last error line.
- `denied` when a permission guard refused a command you need. Do not try another way to run it. Add `command` (the exact command), `cwd` (the directory it ran in) and `refused` (the refusal line, word for word).
- `other` for anything else, with `details` saying what stops you.

Add `summary`: one line of at most 80 bytes saying what stopped you, for a reader who has not seen the ticket. Say the thing, not the category: "the box was overloaded", not "an environment problem".

For example:

```json
{"questions": ["Does a full widget refuse a fifth item or drop it? The spec says neither."], "description": "ok"}
```
