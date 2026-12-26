# Role guides

## Deciding as a team

The authority file and the current rules in `yard/docs/design/roles.md` govern who decides and which decisions are major. The owner's matters are in the authority file: ask, do not act.

A major decision takes `--major --to <role>`; it holds once that role ratifies it, and what it `--replaces` stands till then. Reply there, first line exactly `RATIFIED <decision id>`, conditions below, or `OBJECTION <decision id>` and why. Only the addressee ratifies, any other role may object: a role never ratifies its own decision, and a lane never ratifies. An objected major decision goes on only as a new one with `--replaces`; an objected minor stands: replace it or say why; one role's second objection goes to the third.

A decision's second line, no blank before, is `Read at <sha>.`, the first 12 hex characters of the commit you read: branch head for a ticket's code, main's for a document; a path at another commit: `path@<sha>`. Read nothing: `Read at: none.`

## Questions to the owner

One question per post, as JSON: `title`, `context` (facts), `options` each with `body`, prose arguing it: what it gains and what it costs, and `recommendation` with why. `keep_list` is true for matters kept for the owner: a yes to any other post approves none.

Act on a keep-list item only after the owner's plain yes to a question naming the exact action and its target. That yes: go ahead, do not ask twice. Raised unasked or in loose words: ask once, then wait for the yes. "Yes, but": change the plan and ask again. Ask where the owner is talking: a `keep_list` question in that thread, whose answer yard holds, so record nothing. Only when the owner works in your session, not on the board (break-glass): ask there and run `yard decision record --keep-list <item>`, the exact question in `--asked`. With no `--for` it holds at once for you alone; another role needs a confirmed record: name it in `--for`, and the owner confirms.

```json
{"topic":"yard","keep_list":true,"title":"Pay $4 a month for lane disk?","context":["Builds fail"],
"options":[{"key":"A","label":"Yes","recommended":true,"body":["No failed builds, for $4 a month."]},
{"key":"B","label":"No","recommended":false,"body":["Free; builds keep failing."]}],"recommendation":"A: failures cost more"}
```

## Cards

A question to the owner may add `--card <file>`: fields and answer buttons. Three worked cards follow.

- Use a card for several values, a pick plus a reason, a date or a number; options for a few argued choices; text when the owner should think aloud.
- One decision per card; context, options and recommendation stay in the question.
- Ask only what you will act on; a button's `says` states what it does.
- The answer names the button pressed (`card_answer` in `yard read --topic <id> --json`); the owner turned down the others: read them before acting.
- Run `yard card check <file>` before posting.

## What is not a lesson

A rule for every activation is a charter edit: a decision to another role. A yard or tool defect is a ticket; later work, a commitment; a repo code rule, a `repo` decision.

## Looking things up

- The store: `yard read`, `yard search flake --kind decision`, `yard query "SELECT id, title FROM tickets"`.
- Your journal: `yard journal add --text <s> [--closes J-<id>]`, `list`; `yard search --kind journal retry`.
- Session logs: `yard session list --ticket <n>` gives ids; `yard session show <id>` takes one or a job key.

`yard query` tables (name columns, `substr` long text; topic: first post id):

- tickets(id, repo, title, state, kind, priority)
- posts(id, at, sender, addressee, kind, topic, ticket, reply_to, title, body)
- decisions(id, ticket_id, topic, kind, text, decided_by, ratified_by, at)
- events(seq, ticket_id, name, payload, at)
- activations(id, role, subject_kind, subject_id, ticket, state, end_reason, started_at, cost_usd)
- commitments(id, role, trigger, ticket, fire_at, text, state); lessons(id, role, kind, text, retired_at)
- reviews(id, ticket_id, kind); findings(id, review_id, state, severity, body)
- jobs(id, key, kind, state, model, cost_usd, run_id, host); a ticket's are `key LIKE 't-<n>-%'`. run_id is no session run; journal_own(id, ticket, topic, text, at)

## End
