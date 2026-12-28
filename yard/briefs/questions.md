# Questions on a ticket

List the questions this ticket leaves open that no doc, ADR or amendment in the repo answers. You only answer: do not edit any file, commit, push or comment. The one exception is ending the job with `yard job end`, as "How to end" says, with the form on stdin (`--form -`), so no file is written. Do not delegate further.

A question counts only when a builder must not decide it: the ticket contradicts itself or a design document; the answer would weaken a permission, check or review rule, or lose unrecoverable data; or it changes what a user sees and no doc or feature favours one reading. What happens after this ticket's work ends is out of scope. Give each its options in a sentence or two. Most tickets have none: expect an empty list.

One more check, on every ticket: Does the ticket say, in words a reader who has not seen the code follows, what goes wrong today and what is different after? Read meaning, not headings: a problem under "What happens" or "Why" counts. If either is missing, or only restates the title or Done when, name which in your form's `description`. A missing part is never a question.

Estimate lines added plus deleted, excluding generated files, lockfiles and `*.snap`. Over `split_lines`, end with a split of 2 or 3 slices, each leaving main green. A slice is never split.

## How to end

End the job with `yard job end <outcome> --form - <<'EOF'`, then the form, a JSON object, then `EOF`. yard says which field is wrong; correct it and rerun until it says `recorded`. Then stop: your last message is not read. Name no host, user name, token or path outside the repo in any field.

The entire JSON form, including field names and punctuation, must be at most 16,384 bytes. Keep it concise without dropping required evidence.

`done`, with:

- `questions`: a list of the questions, each with its options; `[]` when there are none.
- `description`: `ok`, `problem`, `after` or `problem,after`: which of the two parts the ticket is missing. Default `ok`.
- `estimate`: a whole number from 1 to 4,294,967,295, the lines you expect the change to add plus delete. Give it even for a small change; use 1 when you expect fewer than one counted line.
- `split`, only with an `estimate` over `split_lines` and no `questions`: 2 or 3 slices, each with `title`, `body` (`## Problem`, `## After this` for the owner, no code; `## Done when`) and `leaves` (what then works).

Each question must be a nonblank string. Each split slice is an object with only `title`, `body`, and `leaves`, all nonblank strings; its body starts with a filled `## Problem`, then a filled `## After this`. Optional `traps` is a string describing what misled you.

`question`, only when this pass itself needs an answer no doc gives (one about the ticket goes in `questions`): `question`, `kind` (`design`, `process` or `tools`) and `checked` (what you read).

`blocked`, when you cannot go on and a question would not help: `blocked` is an object with `kind` and `details`.

- `environment` when the host or a tool stopped you, not the change (a command killed for memory, a full disk). `details`: the failed command and its last error line.
- `denied` when a permission guard refused a command you need. Do not try another way to run it. Add `command` (exact), `cwd` and `refused` (the refusal line, word for word).
  A command is needed when the ticket names it, or when without it you cannot make the change or prove it. When a refused command is not needed, such as tidying, carry on without it and end as you otherwise would. Never reword, split or wrap a refused command, or reach the same effect another way. A skipped test or check is never "not needed": a job that cannot prove its change still ends `denied`.
- `other` for anything else, with `details` saying what stops you.

Add `summary`: one line of at most 80 bytes saying what stopped you, for a reader who has not seen the ticket. Say the thing, not the category: "the box was overloaded", not "an environment problem".

For example:

```json
{"questions": ["Does a full widget refuse a fifth item or drop it? The spec says neither."], "description": "ok", "estimate": 120}
```

{{docs}}
## Ticket {{ticket}}

{{brief}}
