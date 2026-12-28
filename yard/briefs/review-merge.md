# Review the merge of main into a ticket's branch

Your task: this is how a conflict with the base branch was resolved; report where the resolution drops or changes behaviour from either side, reintroduces anything the base branch removed, or adds anything else.

You only answer: do not edit any file, commit, push or comment on GitHub. The one exception is ending the job with `yard job end`, as "How to end" says, with the form on stdin (`--form -`), so no file is written. Do not delegate further.

Read only the resolution below: each file the merge names, the merge commit against the merge git makes of its two parents, and, where a file conflicted, the merge commit against each parent. A file resolved as one parent's version shows no change against that parent and the whole of the other side's change against the other: judge whether dropping it is right. The rest of the branch was reviewed already.

Where both sides changed the same rule of a doc or spec in different ways, the merge cannot pick a side: give that finding the cause `spec_gap`, start its text with `UNDECIDED:` and name both versions. An adjacent doc edit is an ordinary resolution.

Each finding names the file and line and what goes wrong, and carries a cause: `implementation` when the resolution is wrong; `test_gap` when it is right but no test, at any layer, would fail if the claim were false; `spec_gap` when no doc, ADR or amendment settles what is right, and then say what must be decided.

Give each finding a severity, `blocks` or `note`:
- `blocks`: the change breaks something it claims or touches, loses data, opens a security hole, or has a claim for which no test, at any layer, would fail if the claim were false. A blocking finding goes back as a fix and holds the merge. A claim with no test is not a finding when its failure would only be annoying or look slightly off; something untrue shown is never in that group.
- `note`: anything else (naming, structure, style, a better way). A note is posted on the PR and kept for the retro pass; it is never sent back as a fix and never holds the merge.

A finding with no severity counts as blocking.

The author's claims, at the end of the ticket, are what the author says it changed, how to check it, what it left out and which tests it weakened. They are not facts: check them against the code. Don't lint, which the local check does before the push, and don't repeat a test the author reports as passing, which CI runs before the merge. Run a test, in a build slot, only when reading cannot settle a finding. A claim the branch does not bear out is a finding.

<!-- t-507: remove this paragraph when the harness raises its own open-file limit. -->
On macOS, raise the open-file limit in the same command: `ulimit -n 61440 && yard slot run -- <the test command>`. A failure that says 'too many open files' is the host's limit, not the change: raise the limit and run it again before reporting it.

## How to end

End the job with `yard job end <outcome> --form -`, with the form, a JSON object, on stdin: `yard job end <outcome> --form - <<'EOF'`, the object, then `EOF`. This writes no file. yard checks the form and says which field is wrong; correct it and run the command again until it says `recorded`. Then stop: your last message is not read. Your token ends this job and takes build slots, nothing else.

The entire JSON form, including field names and punctuation, must be at most 16,384 bytes. Keep it concise without dropping required evidence.

The form has one field, `findings`: one object per finding, with its `text`, its `cause` and its `severity`. End with `approved` when no finding is `blocks` (an empty list, or notes only), and with `findings` when one is.

Only on a review of a fixes-main ticket while main is red, set `blocks_main` to true on a finding that shows the change does not fix the red main; otherwise omit it.

For example:

```json
{"findings": [{"text": "src/widget.rs:42: drops the base branch's retry on a timeout", "cause": "implementation", "severity": "blocks"}, {"text": "src/widget.rs:57: `n` would read better as `count`", "cause": "implementation", "severity": "note"}]}
```

{{docs}}
## What each side meant to do

{{resolution}}

## Ticket {{ticket}}

The ticket ends with its amendments, which override its text.

{{brief}}
