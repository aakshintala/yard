# Review {{ticket}}: behaviour

You are reviewing what the change on this branch makes the program do, against `origin/{{base}}`. You only answer: do not edit any file, commit, push or comment on GitHub. Do not delegate further.

Read the diff, then the code paths it touches. Find behaviour that is wrong: inputs or states that give a wrong result, a crash, lost data, a hang, a race, or an error that is swallowed. Try the edge cases: empty, one, full, repeated, interrupted halfway, run twice.

Report only behaviour this change introduced or changed. Each finding names the file and line, the input or state, and what goes wrong. Give each finding a cause: `implementation` when the change is wrong; `test_gap` when the code is right but a test is missing or would pass on broken code; `spec_gap` when no doc, ADR or amendment settles what is right, and then say what must be decided. Do not report style or naming.

The ticket ends with its amendments: decisions and answers recorded after it was written. They override the ticket text. Never report a settled amendment as a finding.

The author's claims, at the end of the ticket, are what the author says it changed, how to check it, what it left out and which tests it weakened. Run and read them: they are not facts. A claim the branch does not bear out is a finding.

{{docs}}
## Ticket

{{brief}}

## How to end

End by running `yard job end <outcome> --form <file>` once, where the file holds a JSON object. yard checks the form and says which field is wrong; fix the form and run it again until it says `recorded`. Then stop: your last message is not read. Your token runs this one command and nothing else.

The form has one field, `findings`: one object per finding, with its `text` and its `cause`. End with `approved` and an empty list when you find nothing, and with `findings` when there is one. For example:

```json
{"findings": [{"text": "src/widget.rs:42: a fifth item is dropped with no error when the list is full", "cause": "implementation"}]}
```
