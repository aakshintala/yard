## Daily app speed summaries

`POST /api/app-speed` is a session write: it requires a signed-in console client, but no additional passkey challenge.
It takes at most 16 KiB of JSON, with no unknown fields: `{"day":"YYYY-MM-DD","device":"iphone","app_version":"1.2","system_version":"18.0","figures":{"app.start_ms.median":{"value":120,"samples":10}}}`.
The device is `iphone` or `mac`; the day must be real, no later than today and at most 400 days old, and both versions are 1–32 ASCII digits or dots.
A summary has 1–128 figures; values are finite nonnegative numbers, and samples are positive 32-bit integers.
The only figure names are `app.{start_ms,content_ms,home_ms,channel_ms,thread_ms,direct_ms,system_ms}.{count,median,p95,max}`, `app.scroll.frames`, `app.scroll.over_16_7`, and those of Apple's reports: `app.cpu_ms.total`, `app.memory_bytes.peak`, `app.animation_hitch.ratio` and `app.{launch_ms,hang_ms}.{count,from_0,from_250,from_500,from_1000,from_2000,from_5000,from_9000}`.
Figures of Apple's reports describe Apple's report period, not the summary's day; [app.md](../app.md), Daily speed figures, says what each means and what Apple does not give (percentiles, a slowest, a battery percentage).
For `total`, `peak` and `ratio`, `samples` is the number of reports; for launches and hangs, it is how many there were in all.
An older service refuses a day that holds a name it does not know, and the app keeps the day and tries again until the service is updated.
These names and metadata contain no device name, title, address or identifier.
Unknown names or invalid contents are refused with 400, and a body over 16 KiB with 413; neither changes the stored day.
A successful send returns `{"ok":true,"text":"Summary taken"}` and atomically replaces the summary for the day and device kind, so resending does not count twice.
Two devices of the same kind share that key; no device identifier is stored.
The service retains these rows and metadata for 400 days and shows the figures by source and device in `yard stats speed`.
A figure with fewer than five samples is marked `few`, except `total`, `peak` and `ratio`, which are whole from one report.
Timing and peak memory figures use the existing comparison rule and floors, while counts, frame totals, total CPU time and the hitch ratio are not compared.

## Write endpoints

`POST /api/skills/set` is an owner-signed write with `{"target", "skill", "value"}`.
`target` is the settings key `roles.<role>.skills` or `pipeline.<pipeline>.<node>.skills`, and `value` is `off`, `useful` or `always`.
It changes only that skill in the effective selection, atomically preserving the others, through the same settings validation and event record as `yard set`, by `owner` with reason `Skills selection`.
An absent collection, unknown target, unknown skill being turned on, or other refused setting returns 400 without changing the selection.
A selected name missing from the collection can be turned off but cannot be changed to another on value; other missing selections remain unchanged.
A success returns `ok`, `text` and the settings `event`; it affects the next job or activation.

Every write is `POST` with `Content-Type: application/json`.
`yardd` refuses any other content type with 415, so a page on another origin cannot send one without a CORS preflight, which `yardd` never grants.
The reply is `{"ok": true, "text": "<what happened>"}` or `{"ok": false, "error": "<why>"}` with a 4xx status.
When a write cannot acquire the store lock, the reply is 503 `busy` with "Yard is busy. Please try again."; the write was not accepted and its draft stays.
The app shows `text` or `error` in a toast and refetches.
In fixtures mode the app sends nothing and shows "fixtures: nothing was sent".

The native app keeps an update-refused write pending (t-2412).
An error code `deploying`, or a 409 with the deploy refusal's text saying the deploy is not finished and nothing was done, means that request made no change.
The app keeps the exact body and files, shows "Yard is updating.
Your write is kept and will be sent automatically.", and tries again after 1, 2, 4, then at most 5 seconds between attempts until accepted.
It never treats an arbitrary 409 as an update: a stale answer, confirm or revision conflict gets its usual handling.
An accepted write is not sent again.
A lost response is not permission to retry: the existing read-back rule (A send that got no answer) still applies.
An older `yardd` that accepts posts without this refusal needs no special path.
The server-wide refusal is built (t-2413): until a deploy is kept, every console write gets that 409 before admission or any recording, uploads and sign-in included.
Reads still answer without seen or delivered marks.
The break-glass pages show the refusal and leave the owner to press again; the deleted post-and-answer page is not recreated.

The deleted post-and-answer page is not recreated.
The three break-glass pages do not resend a refused press: they show the refusal and the owner presses again (D-2412-1).

Every topic write is a post from `owner`, made under the board's rules (contracts.md, Board), so the console and `yard post` can never disagree about who may write.
`POST /api/app-reports` is no topic write of the owner's: its post is from `yardd` (The app's reports).

Outside GitHub drafts (`identities.md`, Outside GitHub drafts) are the exception to typed yes/no replies: only the explicit **Post it** option, with no added words, authorizes posting the immutable stored draft.
The normal keep-list answer protection applies.
Replies, closed questions and role-recorded answers send nothing.
Yard reports the posted link, manual fallback or uncertain-outcome warning in the same thread; the result starts the asking role.
A pending approval and send-intent/completion fences appear as service-only thread events.
A draft with an uncertain outcome is never retried automatically.

| Endpoint | Body | Effect |
|---|---|---|
| `POST /api/app-speed` | Daily app speed summary (above) | Session write: atomically replaces the day for the device kind. |
| `POST /api/topics/{id}/reply` | `{"text": "..."}` | Writes a `post` from `owner` in the thread of post `{id}`. The app sends it without a confirm sheet; an answer asks first. With `signed_writes` off, a reply of only yes or no also answers the open keep-list question it replies to, in the same transaction (identities.md section 4); `text` then says so. Takes optional `model` and `effort` (Model picks), and `skills` (skills.md, Skills on posts). Replies `{"ok": true, "text": ..., "post": <id>}` |
| `POST /api/tickets/{id}/edit` | `{"at": <revision>, "title"?: "...", "body"?: "...", "running"?: true}` | Session write: edit the open ticket as `owner`, with the CLI's title limit. Replies with `revision` and `text`; a no-op records nothing. A stale revision answers 409 `stale` with current `revision`, `title`, and `body`; a running job answers 409 `confirm` unless `running` is true, warning that the job keeps its old text. A closed ticket answers 409 `closed`. A change records one `ticket.edited` event shown in Activity. |
| `POST /api/tickets/{id}/priority` | `{"level": "urgent" or "normal" or "low", "why"?: "..."}` | Session write as `owner`; urgent needs a reason, and an owner-set level is changed only by the owner. |
| `POST /api/tickets/{id}/milestone` | `{"milestone": "<name>" or null}` | Session write; an unknown milestone is 400, never created. |
| `POST /api/tickets/{id}/labels` | `{"add": [...], "remove": [...]}` | Session write; the batch applies atomically. |
| `POST /api/tickets/{id}/hold` | `{"until": "YYYY-MM-DD"}`, `{"merge_only": true, "why": "..."}` or `{"clear": true, "confirm"?: true}` | Action write. Clearing active start or external holds first answers 409 `confirm` with their reasons, or that none was recorded; confirmed plain clear removes those holds but leaves the merge hold intact, and notifies the repo's role once if it is configured. `merge_only` with `clear` confirms and clears only the merge hold and notifies its setter if it is a configured role. A missing recipient or a refused notice does not prevent the clear. |
| `POST /api/tickets/{id}/close` | `{"reason": "wont-do" or "duplicate" or "split" or "abandoned", "text"?: "...", "into"?: "t-<n>", "confirm"?: true}` | Action write. Duplicate needs `into`. A running job or open PR first answers 409 `confirm`; confirmation requests the normal close, preserving work before removal and never merging. |
| `POST /api/tickets/{id}/comments` | `{"text": "...", "seen": <post id> or absent, "model": "auto|haiku|sonnet|opus" or absent, "effort": "auto|low|medium|high" or absent, "files": [<file id>, ...] or absent, "tags": [<role>, ...] or absent}` | A session write (Comments on a ticket): a `post` from `owner`, carrying the ticket, to the role of the ticket's repo, in the ticket's one comment thread. Replies `{"ok": true, "text": ..., "topic": <root>, "post": <id>}` |
| `POST /api/topics/{id}/model` | `{"model": "...", "effort": "..."}`, either or both | Changes the thread's pick with no post (Model picks). A session write |
| `POST /api/questions/{id}/answer` | `{"option": "A"}` | Answers a question with one of its options: writes an `answer` from `owner` to the asker whose text is the option's key and label. The role records the decision (`yard answer`), which unparks the ticket. An answer in words is a post in the thread, and only a typed yes or no is recorded as an answer (the reply row above). `{id}` naming a question inside a thread answers that question, by its own state (The board, One question's own state); any other post of a question's thread answers the root |
| `POST /api/questions/{id}/close` | `{"text": "...", "files": [<id>, ...]}` | A session write, never a signed one: it cannot approve anything. Closes a question to the owner with only a note, any that a dismiss takes: with options, with a form card, with `keep_list` or without, on a ticket or not; a recorded answer's confirm card is not one and keeps its own buttons. `text` is required and not blank, `files` optional, both under a reply's limits. One transaction writes, in this order, `yardd`'s card-resolved event "Closed by the owner with a note" and the owner's `post`, a reply to the question addressed to its asker; if either fails neither is written. What it does to the thread and whom it starts: Kinds, `question`. Replies `{"ok": true, "text": "Closed with a note", "post": <post id>}`; 400 for a blank note, 404 for no such post or one that is not a question to the owner, 409 for a question already answered, dismissed, withdrawn or closed, and then nothing is written, so the same write sent twice writes one post. For a question inside a thread the event settles that question alone (The board, One question's own state) |
| `POST /api/roles/{name}/notes` | `{"text": "..."}` | Writes a `post` from `owner` to `{name}`, which opens a thread; an alias of `POST /api/topics` with `to`. Replies `{"ok": true, "text": ..., "topic": <id>}` |
| `POST /api/topics` | `{"text": "...", "work": "<slug>" or null, "to": "<role>", a list of roles, or null, "tags": [], "continues": <topic id> or null}` | Starts a thread (The board, The owner as a participant). `to` with `work` is refused with 400, and an unknown role is 400 with nothing written. Takes optional `model` and `effort` (Model picks). `continues` names a thread the owner can read: it is stored as the new root's `reply_to`, the plain pointer a root may carry, and an `event` in the old thread says where it continues. `skills` is an optional list of pack skill names for the thread to follow (skills.md, Skills on posts), taken too by its reply and by `POST /api/tickets/{id}/comments`; an unknown name, more than 5, or no `[skills]` is 422 with the cause, and nothing is written |
| `POST /api/topics/{id}/reply` | `{"text": "...", "reply_to": <post id> or null, "tags": [], "seen": <post id>, "to": <role> or null}` | `reply_to` names the post the reply quotes, a post in the same thread, else 400. `to` is sent only inside a Direct conversation, as the thread's `direct_role`; `yardd` stores any post in a standing topic as addressed to its role whatever `to` says, so an old client's reply with no `to` is narrowed too (t-1147), and a `to` on a reply in any other thread is refused. `seen` is the newest post of the thread the owner had read, as `yard post --seen` (contracts.md, Board). While the thread holds a later post that is not an `event` and not the owner's own, 409 `{"error": "stale", "newer": [...], "seen": <newest id>}`, `newer` the posts after `seen` in the JSON shape of `yard read --topic`, and nothing is written. A `seen` that names no post or one in another thread is 400. The console does not send `seen` yet |
| `POST /api/app-reports` | `{"id": "...", "text": "..."}` | The app's report of how it ended: a thread from `yardd`, not from the owner (The app's reports). A session write. Replies `{"ok": true, "text": "Report taken", "topic": <id>}`; 400 for an empty `id` or one over 64 bytes, an empty `text` or any other field; 409 while `[console] app_reports` is not set |
| `POST /api/topics/{id}/place` | `{"work": "<slug>"}` or `{"general": true}` | `yard topic place` by `owner` |
| `POST /api/topics/{id}/title` | `{"title": "..."}` | `yard topic rename` by `owner`. 400 `title` when empty, over 120 bytes or more than one line |
| `POST /api/posts/{id}/edit` | `{"at": <revision>, "text": "..."}` | Replaces only the owner's eligible post text. Session write; Post edits defines protection, conflicts and history |
| `POST /api/topics/{id}/subscribe`, `POST /api/topics/{id}/unsubscribe` | `{}` | `yard topic subscribe` and `yard topic unsubscribe` by `owner` (The board, Subscriptions). Unsubscribing a thread the owner is not subscribed to changes nothing |
| `POST /api/topics/{id}/seen` | `{"post": <post id>}`, with or without `"mark": <number>` | Records the owner's last look at the thread in `reads`. The post only moves forward: a lower id is accepted and leaves it. `mark` is the `mark` of the thread read the sender shows when the thread is opened, and the write clears an unread mark numbered up to it, so a mark made after that read stays. A look that is no opening, such as a post read on screen, sends 0 and clears no mark. With no `mark`, as an older app sends, the write clears the mark, even when the post does not move. 400 for a post not in the thread, 404 for no such thread. A session write |
| `POST /api/topics/{id}/unread` | none | Marks the thread unread for the owner (The board, Unread). `{id}` is any post in the thread; a message's id, or a post's in its thread, inside a Direct conversation marks that message's thread. A thread with no `reads` row gets one, the owner is not subscribed, and a repeat changes nothing. No notification, role start or event. No body is needed; an empty JSON object is taken. 404 for no such thread, 409 (`standing`) for a standing topic. A session write |
| `POST /api/seen?in=<work slug, "general" or "role:<name>">` | none | Marks every thread the owner is subscribed to, and every thread marked unread, in that channel or role's page read: each one's `reads` row moves to its newest post, under the same only-forward rule, and its unread mark is cleared. Returns `{"marked": <n>}`, `n` the threads whose `reads` row moved (it was behind the newest post, or the thread was unread, a marked one included), so a repeat call returns 0 (D-937-1). Several marked threads inside a Direct conversation each count, and the rest of the conversation counts one when anything else in it was unread. No body is needed; an empty JSON object is taken. 400 with no `in`, 404 for no such channel or role. A session write |
| `POST /api/seen?in=inbox` | `{"through": <post id>}`, with or without `"mark": <number>` | Recent's "Mark all read" (t-1521). `through` is the newest post id the sender's `GET /api/inbox` read held. Marks every thread in the owner's Unread list (`GET /api/inbox`, `unread`) as it stands when the write runs, not only those the sender had loaded, Direct conversations and the threads inside them included, in one transaction: each one's `reads` row moves to its newest post at or before `through`, under the same only-forward rule. A thread in `needs` is not touched, and no question or alert is dismissed or changed. `through` limits posts only: a later post stays unread. `mark` is the Inbox read's `mark`: each listed thread's unread mark numbered up to it is cleared and the thread counted in `n`, followed or not, and a mark made after that read stays; with no `mark`, as an older app sends, every mark on a listed thread is cleared. Every reaction on a marked thread is cleared up to the write, whenever it came, as a channel's Mark all read and opening a thread do; so a thread unread only for a reaction clears, and one with a later post keeps the post unread and loses its reaction mark (D-1521-1). Returns `{"marked": <n>}`, `n` the threads whose `reads` row moved or whose reaction or unread mark cleared, so a repeat call returns 0; threads inside a Direct conversation count as in the row above. 400 with no `through`, or one past the newest post. In a store that holds a channel with the slug `inbox`, opened before that slug was refused, the write with no body or an empty object is that channel's Mark all read, as the row above has it; with `through` it is the Inbox's. A session write |
| `POST /api/works` | `{"name": "...", "scope": "...", "answers": "role"}` | Opens a channel by `owner`. Both name and scope are nonblank single lines of at most 140 bytes; the name supplies the slug. Optional `answers` names a configured role or is null. A legacy `keeper` is ignored. Session write; 400 for invalid fields, 409 for a taken name or slug; refusal writes nothing |
| `POST /api/works/{slug}` | any of `{"name": "...", "scope": "...", "answers": "role"}` | Edits a channel by `owner` ("Channels", Editing and names). `answers` names a configured role or is null to clear it. Omitted fields stay; a legacy `keeper` is ignored, including when it is the only field. Session write; 404 for an unknown channel, 400 `general` for General, 409 for a taken name. Replies `{"ok": true, "text": ..., "slug": ..., "staying": 0}` |
| `POST /api/works/{slug}/hidden` | `{"hidden": true}` or `false` | `yard work hide` or `show` by `owner`. A session write: 404 for an unknown work, 400 `general` for General |
| `POST /api/decisions/{id}/retract` | `{}` | A session write. `{id}` is the name of an owner answer a role recorded in session (`D-<ticket>-<n>`, or `D-P<topic>-<n>`): it stops counting, `decision.retracted` is appended, a ticket it unparked that has not merged is parked again on `questions`, and the recording role gets an `alert` (identities.md, section 4a). Replies `{"ok": true, "text": ..., "reparked": <ticket> or null}`; 404 for no such decision, 409 for one that is not such a record or is already retracted |
| `POST /api/decisions/{id}/confirm` | `{}` | A signed write, of the tier of an answer to a keep-list question (identities.md section 4). `{id}` names a `pending` owner answer a role recorded in session: `decision.confirmed` is appended, it approves its keep-list item from then, and each `--for` role gets its `alert` (identities.md section 4a). An answer to a ticket's question also releases the park it answered, when the ticket is still on it. Replies `{"ok": true, "text": ..., "state": ...}`; 404 for no such decision, 409 for one that is not such a record or is not `pending` |
| `POST /api/decisions/{id}/end` | `{}`, or `{"why": "..."}` | A session write. `{id}` names an owner answer a role recorded in session that holds: `decision.ended` is appended with the owner as actor and `why` (by default "the owner ended it", true from the console or the app), and it stops holding; nothing is parked (identities.md section 4a). Replies `{"ok": true, "text": ..., "state": "ended"}`; 404 for no such decision, 409 for one that is not such a record or does not hold (a `replaced` record included, which `yard decision end` takes) |
| `POST /api/needs-you/dismiss` | `{"topics": [<topic id>, ...]}` | A session write. Dismisses each alert or question named (Needs you, Dismiss): for an alert one `event` from `owner` in its thread, for a question `yardd`'s card-resolved event "Dismissed by the owner" and no answer. 400 when `topics` is empty, or names a post that is neither an alert or question root addressed to `owner` nor a question to `owner` inside a thread, and then nothing is written. A question inside a thread is dismissed alone (The board, One question's own state). A topic already dismissed, answered or resolved is accepted and changes nothing. Replies `{"ok": true, "text": "Dismissed <n> alerts", "dismissed": <n>}`, `<n>` counting those that left Needs you (a question counts as an alert in the text). Writes no button post: the events record it |
| `POST /api/actions/pause` | `{}` or `{"reason": "..."}` | Pauses launching (memory), holding the reason when given: one line, at most 200 bytes, else 400 |
| `POST /api/actions/resume` | `{}` or `{"confirm": true}` | Resumes launching. Answers 409 `confirm` while the pause holds a reason or a base branch is red, unless the body confirms; checked against the state at the press, not what the page last loaded |
| `POST /api/actions/restart-role` | `{"role": "..."}` | Stops every running activation of the role, including its kept helpers, and queues each subject once after its job stops. A session that has already answered its owner in the subject's thread is not queued again, nor is one whose subject's thread has a live attached session (roles.md section 8). Queued activations are left alone. 404 for an unknown role, 409 `<role> has nothing running` for an idle role. Confirm sheet: "Stops the role's running sessions and starts their unfinished work again. Nothing on the board is lost. Lanes keep running." |
| `POST /api/actions/restart-workers` | `{}` | Sends `restart` (worker.md, section 2) to the worker of every connected host, yardd's host's own included; each re-execs itself and its jobs keep running. A host that is not connected is named in the 200 `text` and does not fail the press. A worker that drops between the press's read and the send is named there as `not reached`. The press's one post is written after the sends and names the hosts that took the restart and, apart, those not reached; it is not written when none took it, and if writing it fails the 200 `text` says the press was not recorded. The confirm sheet says jobs keep running |
| `POST /api/actions/stop-lane` | `{"ticket": "t-<n>", "why": "..."}` | The whole-lane stop, which is a stop like `yard job stop`: `why` is required (400 when blank), and the worktree's head and the paths of its uncommitted files are read first. It records `job.stopped` for each job of the ticket that has not ended, with `why`, the head and the paths, and sends the role that takes the `stopped` park (the ticket's repo's role unless a `parks` list holds `stopped`) a notice with the reason from `owner`. Then it parks with reason `stopped` (for that role) a ticket that holds a live claim and is not parked, then cancels its running job, when one runs, through the job runner; a ticket waiting on CI can be stopped. 409 for a parked, closed or unclaimed ticket, 404 for an unknown id. Any live claim counts, a role's or a remote worker's included: a job on a worker's host runs through this yardd's runner for that host, and is cancelled there. The park is the fence: a pass that began before it ends as one that lost its claim and starts no job after it. Every job start reads the record under a per-ticket fence that the park takes too, so a start already past that read when Stop is pressed has its job running before the park commits, and the cancel, which comes after, stops it. The fence stays held through the scan, so a pass that an unpark lets in starts its job after the scan and is not stopped by it. A cancel that fails, for the whole ticket or for one job, is retried on every tick, and the 200 `text` says so |
| `POST /api/tickets/{id}/unpark` | `{}`, `{"note": "..."}`, either with `"confirm": true` | Signed. `yard unpark` by `owner`, with the note when given (parks.md section 2). The note is recorded as an `owner` decision in the owner's words, the ruling the unpark runs with (identities.md section 4a). Refused with 409 when the ticket is not parked. Parked is what the position fold says, not the last record: a `tier.set` or `park.moved` after the park leaves it parked (contracts.md, `unparked`). While a ticket it is blocked on is open, answers 409 `confirm` with one reason per open blocker in `detail`, unless the body carries `"confirm": true`; the 409 consumes the challenge, so the retry takes a new one. Writes no post of its own: the `unparked` event and the note's decision record it |
| `POST /api/roles/{name}/host` | `{"host": "...", "subject": "topic:<root>"}`, `subject` optional | Signed. `yard role host` by `owner`. Replies `{"ok": true, "text": ..., "placed": {"role", "subject", "host"}}`. 409 `placement` with the reason in `detail` when a placement rule refuses it |
| `POST /api/roles/{name}/move` | `{"subject": "topic:<root>", "host": "...", "abandon_lost": false, "confirm": false}`, the last two optional | Signed. `yard role move` by `owner`. 409 `confirm` with what it would do in `detail` until sent with `"confirm": true`; 409 `placement` as above. Replies `{"ok": true, "text": ..., "move": {"id", "role", "subject", "from_host", "to_host", "state", "requested_by", "requested_at", "finished_at"}}`; `state` is `pending` until every stop is confirmed, then `done`, or `abandoned` |
| `POST /api/tickets/{id}/park-move` | `{"to": "<role>", "why": "..."}` | Signed. `yard park move` by `owner`. 409 when the ticket is not parked. Writes no post of its own |
| `POST /api/tickets/{id}/park-move` on a ticket that is not parked | | 409. Nothing is written |
| `POST /api/tickets/{id}/park-move` with `why` blank or missing | | 400. Nothing is written |
| `POST /api/tickets/{id}/park-move` with `to` naming no configured role | | 404. Nothing is written |

The restart-role, restart-workers and stop-lane presses have CLI forms, which admin and any role may run (identities.md section 1): `yard restart role <role>`, `yard restart workers` and `yard lane stop <ticket>`.
Each does what its press does, with its actor's name in its post; only the presses need the passkey.
Stop lane is the whole-lane stop and a stop like `yard job stop`: `yard lane stop <ticket> --why <text>` and the button's reason are required, and each records `job.stopped` with the reason, the worktree's head and its uncommitted paths and sends the role that takes the `stopped` park a notice with the reason (none when that role is the stopper); the park's `seen` and its post name who stopped it, and the conductor's wip push saves the worktree after the job ends (parks.md).
A worktree that cannot be read stops nothing.

Status codes for the topic writes:

| Status | When |
|---|---|
| 200 | Written |
| 400 | The body is not the JSON above; `text` is empty or only spaces (reply, note, close); `option` is not one of the question's keys |
| 403 | The owner may not write this: answering an old question to `all` someone else asked (since t-695 a question goes to the owner only; one to `all` from before is answered by its asker alone); or `Origin` is not the console's. The owner may post in any thread |
| 404 | No such post or topic; for an answer, `{id}` is not in a question's topic; no such role |
| 409 | For an answer, the question's thread is settled, or for a question inside a thread, that question is: `{"ok": false, "error": "withdrawn", ...}` when it was withdrawn (its ticket closed, or its role withdrew it; Kinds, `question`), the generic settled error when it was answered already or dismissed. Otherwise `{"ok": false, "error": "confirm", "detail": ["<reason>", ...]}`: the action needs the owner to confirm; one string per reason that holds. Retried with `"confirm": true` in the body. The 409 consumes the challenge, and the retry takes a new one |
| 413 | The body is over the size limit |
| 415 | Not `application/json` |

### Comments on a ticket

The owner can comment on any ticket, parked, running, held or closed (P-14121).
A comment is talk: it is no ruling, unparks and reopens nothing, is not sent to the lane, adds no ticket event and is not published to the GitHub issue.

- **The thread.**
  A ticket has at most one comment thread.
  The first comment opens it: an ordinary Direct thread with the repo's role (`[repos.<name>] role`), no channel, titled `t-<n>: <ticket title>`, its root carrying the ticket.
  Later comments are replies in it.
  This is the ticket's only comment conversation: comments draw and behave like posts inside an open thread, with no Reply in thread action or thread under an individual comment (t-2995, replacing t-2993's per-comment threading).
  All existing comments stay in that thread.
  The store records which thread is the ticket's (`ticket_comments`), so it is never guessed from a title or a text, and two first comments at once make one.
- **Quote and reply targets.**
  In Ticket Overview, Quote inserts selected words as quoted text only; it does not target an individual comment or show “Replying to”.
  Command-R focuses the comment box without choosing a post to answer.
  Every comment send joins the ticket's one thread.
- **The role** starts as for any owner post in Direct, with the ticket's title, state and park in its brief.
  Its reply, and a reply the owner writes from the thread, are in the same conversation.
- **A changed repo role.**
  The next comment makes the same thread Direct with the current role, subscribes it and unsubscribes the former one.
  A thread moved to a channel stays there.
- **Text and `seen`** follow `POST /api/topics/{id}/reply`: the same limits, a typed yes or no under identities.md section 4, and 409 `stale`.
  A first comment has no thread to have seen, so it sends none.
- **Model and effort.**
  Optional `skills` are as on `POST /api/topics`.
  Optional `model` and `effort` use the same values and validation as `POST /api/topics`.
  They apply to the ticket's recorded comment thread, including its first comment; omitting either preserves its existing pick (Auto before any pick), so older apps keep working.
  Invalid picks refuse the whole comment without creating a thread or changing its picks.
  Before the thread exists, the composer offers only the destination role's models and efforts advertised in `GET /api/nav`, as a new Direct message does; absent or empty capabilities offer no picker.
- **Files and tags.**
  Optional `files` and `tags` use the shared composer and the same ownership, limits and validation as a thread reply, on first and later comments.
  Omitted fields are empty.
  Attachments are associated atomically with the comment; an unusable file refuses the comment rather than silently dropping it.
- **No role.**
  A ticket whose repo is not configured answers 409 `no_role` and nothing is written.

Tiers of the board writes (identities.md section 4):

| Tier | Writes | Why |
|---|---|---|
| Session | `POST /api/tickets/{id}/priority`, `POST /api/tickets/{id}/milestone`, `POST /api/tickets/{id}/labels`, `POST /api/tickets/{id}/edit`, `POST /api/topics`, `POST /api/tickets/{id}/comments`, a reply with `tags`, `POST /api/works`, `POST /api/works/{slug}`, `POST /api/topics/{id}/place`, the shelf writes, `POST /api/topics/{id}/title`, `POST /api/topics/{id}/model`, `POST /api/topics/{id}/seen`, `POST /api/topics/{id}/unread`, `POST /api/seen`, `POST /api/works/{slug}/hidden`, `POST /api/needs-you/dismiss`, `POST /api/questions/{id}/close`, `POST /api/app-reports`, `POST /api/app-speed` | Words on the board, a label on a thread, or app-owned speed figures. What each can spend is capped (the role's daily budget), and a placement is undone by placing again |
| Action | `POST /api/tickets/{id}/hold`, `POST /api/tickets/{id}/close` | Each takes the one-use challenge, and with `[console] signed_writes` on a fresh assertion, as the action buttons do |

The five ticket writes above reply with the current `revision` and a plain `text` line.
A closed ticket answers 409 `closed`; a no-op answers 200 and records nothing.
Each change appears once in Activity as made by the owner.
Ticket reads supply the repo's milestone names in rank order and labels in use.

Each button press that took effect is recorded on the board as a post from `owner` to `all` (contracts.md, Board), carrying the ticket when the press names one, with one plain line saying what it did ("Paused launching: <reason>").
It opens no thread.
`yard pause` writes the same post from its actor.
Activity shows it as a `button` row naming who pressed it ("You paused launching: <reason>", "Flywheel paused launching: <reason>").
A press that changes nothing writes none.

Every write needs the owner's session.
With `[console] signed_writes` on (default off, `identities.md` section 4), a signed write also needs a fresh passkey assertion: see Passkey below, and `identities.md` section 4 for the two tiers.
A request under `/api/` with a method other than `GET` or `HEAD` that lacks what its tier needs, once its `Host` and `Origin` have passed (421 and 403), gets 401 and `{"ok": false, "error": "<why>"}`, before its content type or body is looked at; `error` is `sign_in` with no live session, `assertion_required` for a one-use write with no valid assertion while `signed_writes` is on, and `challenge_required` for one with no valid `X-Yard-Challenge` while it is off.
