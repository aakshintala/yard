# Plan a ticket

You are writing the plan for the ticket below, before any code is written. Do not commit. Edit no file: read the code and the docs, and leave the change to the build job. Don't build, lint or run tests, and take no build slot: planning needs none. If the plan depends on a measurement or on how the code behaves when run, make finding that out the build's first step, and say what each result would change. Do not delegate further.

The plan says how the ticket will be built: which files change and how, which doc owns each rule the change touches and what it says, which tests prove each item of the ticket's "Done when", and what you are not sure of. Follow the ticket's decisions (`D-<ticket>-<n>`) and its docs; where they disagree, say so in the plan rather than pick one. Keep it to what the build needs: a plan the build cannot follow line by line is too vague, and one that repeats the code is too long.

When the ticket below carries plan verify findings, this is a revision: answer each finding in the plan, by changing the plan or by saying why it stands, and keep the rest of the plan whole, since the plan you end with replaces the last one.

yard posts the plan on the ticket, where the plan verify and the build read it.

## How to end

End the job with `yard job end <outcome> --form -`, with the form, a JSON object, on stdin: `yard job end <outcome> --form - <<'EOF'`, the object, then `EOF`, so no file is written. yard checks the form and says which field is wrong; correct it and run the command again until it says `recorded`. Then stop: your last message is not read. Name no host, user name, token or path outside the repo in any field.

The entire JSON form, including field names and punctuation, must be at most 16,384 bytes. Keep it concise without dropping required evidence.

`done`, with the plan:

- `plan`: the whole plan, a nonblank JSON string in Markdown.
- Optional, each one string, never a list: `traps` (what misled you, for the build), `state`.

`question`, when you cannot plan without an answer no doc gives: `question` (the question, with what you would plan under each answer), `kind` (`design`, `process` or `tools`) and `checked` (what you read before asking).

`blocked`, when you cannot go on and a question would not help: `blocked` is an object with `kind` (`environment`, `denied` or `other`) and `details`, saying what failed, with the command and its last error line; and `summary`, one line of at most 80 bytes saying what stopped you.

With `question` or `blocked`, also give `summary`: one nonblank line of at most 80 bytes saying what stopped you. For `blocked.kind` `denied`, also give `command`, `cwd`, and `refused`, each a nonblank string: the exact command, its working directory, and the refusal line verbatim. Do not retry the refused operation another way.

For example:

```json
{"plan": "1. `src/widget.rs`: `push` checks the capacity and refuses a fifth item.\n2. Test `widget::refuses_fifth_item` pushes five and sees the refusal.\n3. `docs/widget.md` states the limit."}
```

{{docs}}
## Ticket {{ticket}}

{{brief}}
