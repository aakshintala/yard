# Questions on {{ticket}}

List the questions this ticket leaves open that no doc, ADR or amendment in the repo answers. You only answer: do not edit any file, commit, push or comment. The one exception is ending the job with `yard job end`, as "How to end" says, with the form on stdin (`--form -`), so no file is written. Do not delegate further.

A question counts only when two builders could meet the ticket's "Done when" list with different things, or the answer changes what a user sees. What happens after this ticket's work ends is out of scope. Give each its options in a sentence or two. Most tickets have none: expect an empty list.

One more check, on every ticket: Does the ticket say, in words a reader who has not seen the code follows, what goes wrong today and what is different after? Read meaning, not headings: a problem under "What happens" or "Why" counts. If either is missing, or only restates the title or Done when, name which in your form's `description`. A missing part is never a question.

Last, estimate the change's size: lines added plus deleted against main, not counting the repo's generated files, lockfiles (`Cargo.lock`, `package-lock.json`, `yarn.lock`, `pnpm-lock.yaml`) or `*.snap` snapshots; a moved file counts only the lines it changes. Over the repo's `split_lines` (800 unless the repo sets it), end with a split instead: 2 or 3 slices, in the order they land. Each slice stands alone and leaves main green: additive parts first, their callers after. yard files the slices as tickets, each blocked by the one before, and closes this one. A ticket whose body says it is a slice of another is never split again.

{{docs}}
## Ticket

{{brief}}

## How to end

End the job with `yard job end <outcome> --form - <<'EOF'`, then the form, a JSON object, then `EOF`. yard says which field is wrong; correct it and rerun until it says `recorded`. Then stop: your last message is not read. Name no host, user name, token or path outside the repo in any field.

`done`, with:

- `questions`: a list of the questions, each with its options; `[]` when there are none.
- `description`: `ok`, `problem`, `after` or `problem,after`: which of the two parts the ticket is missing. Default `ok`.
- `estimate`: the lines you expect the change to add plus delete, counted as above.
- `split`, only with an `estimate` over `split_lines` and no `questions`: a list of 2 or 3 slices, each an object with `title`, `body` (what the slice builds, with its own Done when) and `leaves` (what works once it merges).

`question`, only when this pass itself needs an answer no doc gives (one about the ticket goes in `questions`): `question`, `kind` (`design`, `process` or `tools`) and `checked` (what you read).

`blocked`, when you cannot go on and a question would not help: `blocked` is an object with `kind` and `details`.

- `environment` when the host or a tool stopped you, not the change (a command killed for memory, a full disk). `details`: the failed command and its last error line.
- `denied` when a permission guard refused a command you need. Do not try another way to run it. Add `command` (exact), `cwd` and `refused` (the refusal line, word for word).
- `other` for anything else, with `details` saying what stops you.

Add `summary`: one line of at most 80 bytes saying what stopped you, for a reader who has not seen the ticket. Say the thing, not the category: "the box was overloaded", not "an environment problem".

For example:

```json
{"questions": ["Does a full widget refuse a fifth item or drop it? The spec says neither."], "description": "ok", "estimate": 120}
```

A split:

```json
{"questions": [], "estimate": 1200, "split": [{"title": "Store widget limits", "body": "Add the limits table and its reads. Done when: the store tests pass.", "leaves": "main as before; nothing reads the table yet"}, {"title": "Refuse a fifth widget", "body": "The add step reads the limit. Done when: a fifth add is refused.", "leaves": "the limit enforced"}]}
```
