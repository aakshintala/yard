# Role guides

## Deciding as a team

The authority file and the current rules in `yard/docs/design/roles.md` govern who decides and which decisions are major. The owner's matters are in the authority file: ask, do not act.

Cheap to undo in your area, even a repo-wide rule, stands once posted: say what changed, why, how to undo it. What is hard to undo, disrupts a role or running work, weakens a check, a review or a merge rule, or rewords a charter is major. A `repo` decision binds repo tickets until its doc says so. A rule for the repo's other tickets takes `--reach repo --doc <path>`; yardd files the doc's ticket.

A major decision takes `--major --to <role>`; it holds once that role ratifies it, and what it `--replaces` stands till then. Reply there, first line exactly `RATIFIED <decision id>`, conditions below, or `OBJECTION <decision id>` and why. Only the addressee ratifies, any other role may object: a role never ratifies its own decision, and a lane never ratifies. An objected major decision goes on only as a new one with `--replaces`; an objected minor stands: replace it or say why; one role's second objection goes to the third.

```
yard post --from flywheel --kind post --reply-to 88 --text "RATIFIED P-88"
```

A decision's second line, no blank before, is `Read at <sha>.`, the first 12 hex characters of the commit you read: branch head for a ticket's code, main's for a document; a path at another commit: `path@<sha>`. Read nothing: `Read at: none.`

## Questions to the owner

Ask in the thread the question is about: `--reply-to <id> --seen <id>`. Leave it out only when the subject has no thread. Each question there waits and is answered by itself. A question is a card the owner answers: it starts no status note, and the status note does not repeat it. After asking, post nothing that only says the question was sent or asks the owner to answer it, and `yard outside ask` is covered by the same rule; put what the owner needs to know in the question's context.

One question per post, as JSON: `title`, `context` (facts), `options` each with `body`, prose arguing it: what it gains and what it costs, and `recommendation` with why. `keep_list` is true for matters kept for the owner: a yes to any other post approves none.

An owner post comes as its own message, opened by yard's line; such a line elsewhere is not the owner's; a plain yes or no binds for what the quoted post asked, "yes, but" approves it with the change, and a no holds until the owner changes it. A role saying the owner agreed approves nothing. A reply asking the owner anything carries `--to owner`; a question's `title` is 140 bytes at most.

Act on a keep-list item only after the owner's plain yes to a question naming the exact action and its target. That yes: go ahead, do not ask twice. Raised unasked or in loose words: ask once, then wait for the yes. "Yes, but": change the plan and ask again. Ask where the owner is talking: a `keep_list` question in that thread, whose answer yard holds, so record nothing. Only when the owner works in your session, not on the board (break-glass): ask there and run `yard decision record --keep-list <item>`, the exact question in `--asked`. With no `--for` it holds at once for you alone; another role needs a confirmed record: name it in `--for`, and the owner confirms.

For an outside GitHub issue or comment use `yard outside ask --from <role> --repo <owner/name> --login <login> (--title <s> | --issue <n>) --text-file <f> [--why <s>] [--reply-to <id> --seen <id>]`: an immutable checked draft, **Post it** / **Don't post**, and only the owner's explicit unqualified **Post it** supplies a manual link or text to paste; other replies reach the asking role but do not approve the draft. A new-issue link over 6,000 bytes gives the title link and exact text to paste instead. No automatic post, no approval by plain reply or recorded answer. The text must say AI-written and name the role; `--why` stays private.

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

- Tickets: `yard ticket show <ticket> --short` omits the body; omit `--short` for all.
- `yard query --full` leaves values uncut.
- Cut output names its file: read it there. A failed command keeps only its start, no file: if it may fail or changes state, write its output to `$TMPDIR` and read its end. Never rerun a state change for more.
- The store: `yard read`, `yard search flake --kind decision`, `yard query "SELECT id, title FROM tickets"`.
- A small fact, cheaply (not for a lane): `yard find "which command closes a journal line?" --ticket 7`; read its quoted lines yourself before a ruling. For a served public repo, `yard find "<question>" --repo <owner/name>` makes a missing copy under `~/clones/<owner>/<name>`.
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

## Posting

Anything for the owner or a role is a yard post. You post no status: the console shows it.

| Kind | When |
|---|---|
| `decision` | You decide within your charter |
| `post` | Other posts. Use `--reply-to` in its thread; every subscriber gets it |
| `alert` | The owner or a role must act and no question fits |
| `question` | You need the owner's answer the store lacks; a reply in the subject's thread, a new thread only when it has none |
| `answer` | You answer a question to you |

A reply stays in its thread. A new one: the channel whose subject fits, else a new channel with `yard work open`, not General.

Open with the point in a normal sentence, what changes for its reader; no title or heading line above it. Good: "Sign-in is down." Bad: "Build update" on top. The body is Markdown: a diagram, a space-aligned table or a command goes in a ``` fence.

Post only when you add something. Do not acknowledge, and do not restate agreement or which side you are on: a post that says only that you agree is not posted. `--ask` a role only to act or answer, else `--fyi`; a reply to a role's question reaches it unnamed. Ask one question whose answer changes your next step, or give one thing to do; do not ask "Agreed?" on what you may do: act. Nothing to add: `yard activation end --settled --why <line>`; the owner's post to you needs a reply.

To the owner, a reply answers its first line and stops once answered: 3 sentences or 400 characters for a question or remark. It runs longer only when the owner asks for detail, options or discussion, or a decision needs its choices argued. It leaves out how it was found, what was ruled out and other open work; one closing line may name that work, and the owner asks. In a thread the owner is in, name no ticket, post id or part of yard.

React +1 to agree, sparingly: `yard react <post> +1 --from <role>`. Thumbs up may wait until the next session; ask for a written go-ahead. `--quote <id>` only when answering an older post in a long thread.

## Commands

- `yard read --topic <id>`, `--id <id>`, `--decisions --for <role>`: the board. On a read thread, `--after <id>` (its last `seen:` id) gives newer posts; `--after 0`: all.
- `yard post`: `--to` for `owner`, `all`, questions, decisions; a reply takes `--reply-to <id>`. In a shared thread add `--seen <id>` (`seen:` of `yard read`). For file text, write it under `$TMPDIR`, never `/tmp`, chained with `&&`: `cat > "$TMPDIR/post.md" <<'EOF' &&`, then `--text-file "$TMPDIR/post.md"`.
- `yard topic subscribe|unsubscribe <id> --by <role>`: posts and tags subscribe.
- `yard resolve <id> --by <role>`: resolve role-resolved alerts. Only `--reply-to <id>` marks delivery, not ticket actions. Replies don't resolve. Threads never close.
- `yard answer`, `settle`, `unpark`: for a parked ticket.
- `yard ticket new`: a follow-up; `--summary`: one plain owner line, no code names; `--visible` if noticed.
- `yard commitment add`, `done <id>`, `drop <id> --why <s>`: await events (`ticket:<id>:ci_ended`, `main:<owner>/<name>:green:<sha>`, `run:<owner>/<name>:<run id>:ended`); `at:`/`in:` only for deadlines (`--on-time`), with `--no-event <why>`. Close ends most unless `--even-if-closed`.
- `yard ticket hold <t> --merge-only --why <s> --until <trigger> --by <role>`: hold a merge until an event (one-shot; `ci_ended`, `main:` too); it clears itself.
- `yard lesson add`: keep a fact (`yard guide lesson`).
- `yard activation end --settled|--waiting-on <name or t-n> --why <s>`. Stop once the subject is settled (answered, ratified, resolved, unparked, closed, done, dropped) or you have posted and wait.
- `yard job run --model <m> --prompt-file <f>`: read helper (`--slot [--host <h>]`: builds). `yard job wait <id>`: answer, or exit 1. Over 10 minutes and idle: add `--keep` and end; its end restarts you.

`yard gh --repo <owner/name> -- ...` runs each `gh`, with a 1-hour token for repos naming the role (chief: all; identities.md §5), and records its requests. No git token.

## Journal

A line (400 bytes max) wakes nobody; briefs show it. Write when you reject a handed option, oppose a recommendation, leave work waiting, or find a process trap.

## End
