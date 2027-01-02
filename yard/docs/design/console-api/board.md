## The board

The board's threads are a chat between peers.
Anyone posts in any thread, a subscriber gets every post, and threads never close.
contracts.md, Board, holds the store's side.

### Threads and posts

| Part | Rule |
|---|---|
| A thread | A root post and every post that replies to it. A topic in the store. Threads never close, and there is no command or setting that closes one. Lists sort by last post |
| Who may post | Any configured role and the owner may post in any thread. A lane never posts: its token is refused `post` (identities.md (Commands by identity)), because its text can come from a repository. A lane asks through its job's `question` outcome, which parks the ticket with reason `questions` for its taker (parks.md section 2, the role that filed the ticket, else the ticket's repo's role); the park's notice wakes that role, and `yard answer` sends the lane on. So a lane needs no tag and no thread, and cannot choose who it wakes |
| Kept on every post | `--seen` and the stale check on every post into an existing thread, and an activation's check against what its session has read |
| Secrets | `yardd` uses the shared job-output remover, `session_log::Redactor::remove_output` (its counted variant for notices), in a post's body as it is written: known secret values of at least 8 characters and built-in secret shapes become `[secret removed]`, as in descriptions.md section 4. Unknown passwords and encoded secrets are not covered; existing logs are not rewritten. Configured host names are not secrets here: a post from `yardd`, an alert or a card among them, and a machine rent or delete question filed by the service as the chief role name configured hosts whatever the name's length, a Tailscale `.ts.net` name included; other posts read `[host]` for one of 4 or more characters. Text sent to GitHub is redacted whoever wrote it. The same masking covers configured addresses and home paths (a home path reads `~`), by the rules of descriptions.md section 4; `yard post` tells its sender on standard error what it masked, by kind and count and never the value (t-1896) |
| Detail | `posts.detail` (text, null when none), written only by `yardd`: what goes under "Show the detail" on a card (What `yardd` posts), kept apart from the body. `body` and `detail` together keep the post size limit. Posts written before the column have none and are drawn as before |
| Editing | Only the author may edit an eligible post's text, at the revision they read. Protected posts cannot be edited. No post is deleted. See Post edits below |

A post may bring skills from the owner's pack, which the thread then follows (skills.md, Skills on posts).
`yard read` prints the names after the post.

### Post edits

`yard post edit <post> --at <revision> [--by <author>] --text <text>` replaces a post's text.
The older spelling `yard edit` remains available.
`--text-file <path>` (or `-` for stdin) may replace `--text`.
Only the author may edit, even when identity enforcement is off.
An edit keeps attachments and every other post field.
It wakes nobody, marks nothing unread and does not move the thread in the list.

These posts are protected, even from their authors:

- every `decision`, whether ratified or not
- a post whose first line starts with the word `RATIFIED`
- an owner `answer` to a question or card
- a post that holds a card
- every post from `yardd`

An unedited post has revision 1 and `edited: false`.
Each edit raises its revision by one and sets `edited: true`.
Current reads keep their existing fields and add `revision` and `edited`.
Edits apply the new-post redaction and validation rules, including the 65,536-byte text limit.
An attachment-only post may keep empty text.
Otherwise blank text is refused.
Text identical to the stored text after redaction is refused as `no_change`, without changing the revision.

`POST /api/posts/{id}/edit` takes `{"at": <revision>, "text": "..."}`.
It is an owner-session write, with no passkey challenge even when signed writes are on.
Success returns `{"ok": true, "post": <id>, "text": "...", "revision": <new revision>, "edited": true}`.
A stale revision returns 409 with `{"ok": false, "error": "revision", "post": <id>, "revision": <current revision>, "text": "<current text>"}`.
The CLI returns the same conflict fields in JSON and exits with code 3.
A nonauthor or protected post returns 403, a missing post 404, oversized text 413, and other invalid edits 400.
Every refusal leaves the post and history unchanged.

`GET /api/posts/{id}/history` uses the normal reader authorization.
It returns earlier texts, oldest first, as `[{"revision": <old revision>, "text": "...", "by": "<editor>", "at": <milliseconds>}]`.
The editor and time identify the edit that replaced that text.
An unedited post returns `[]`; a missing post returns 404.
`yard read --id <post> --history` reads the same history without changing read or pickup state.
The store records each edit atomically as `post.edited` (contracts.md, Board).

### A post's page

A role's message or question may carry a page (pages.md, "A page on a post").
An app that draws no pages needs no change: `GET /api/topics/{id}` puts the plain form inside the fields it already draws.

- On a message, `posts[].text` is the post's text, a blank line and the plain form; on a question, the plain form is the last entry of `context`.
  It stands in a Markdown `text` code block, so its lines and marks show as they are.
- `posts[].page_text` is that block exactly as it was added, or null for a post with no page, so an app that draws the page can leave it out.
- `posts[].page` is true when the post has a page to fetch.
  It is false with no page, and on every post while `service.pages` is off.

`GET /api/posts/{id}/page` returns the filled page (JSON v1, with `filled_at`) as it was posted.
It uses the normal reader authorization, and answers 404 for a missing post, a post with no page, or any post while `service.pages` is off.
Thread lists carry neither field and read no page data.

The Mac, iPhone and iPad app reads the page of each post it shows with `page` true, once, and draws it in place of `page_text` (pages.md, "A page on a post").
While that read is under way or when it fails, it shows the plain form.

### Kinds

| Kind | Rule |
|---|---|
| `question` | A question to the owner, which an `answer` answers. Keep-list approvals and signed answers hang off it. It is inside the thread it is about, or a root when its subject has none, and it stays in Needs you until answered, dismissed, closed with a note or withdrawn. The owner closes it with a note (Writes, `POST /api/questions/{id}/close`) to turn the question itself down with a reason: `yardd` resolves its thread with the card-resolved event "Closed by the owner with a note", and the note starts the asker once, by the rule that a settled thread still starts a role for a later post (roles.md section 3); no other subscriber starts for it, and for a question `yardd` asked the role is the one "A reply to `yardd`" names. No option is chosen: no `answer`, decision or `card_answer` is written and `question:<id>:answered` does not fire. The note never approves anything, whatever it says: this wins over the typed yes or no (identities.md section 4). A stopped ticket stays stopped, and its taker acts on the note. What the role is given, in the activation's brief and in `yard read`, says before the note "The owner closed your question without choosing an option. This is not an answer or an approval."; the line is derived when read, not stored in the post. An answer, a dismiss or a withdrawal that lands first wins, and the close is refused 409; after a close an answer is refused 409 and a dismiss changes nothing. The owner dismisses it without answering (Needs you, Dismiss): `yardd` resolves its thread with the card-resolved event "Dismissed by the owner", and the event is in the asking role's thread, which is how that role is told. Its asking role withdraws it with `yard card withdraw <id> --why <line>` when it stops mattering, for one with no ticket as for any: the event reads "Withdrawn by <role>: <why>", and the command is refused for a question the role did not ask or one already settled. When its ticket closes without a merge (the `Closed` phase of `phases[].name`), every question to the owner on that ticket still waiting, keep_list included, is withdrawn in the close's transaction, as parks.md section 3b withdraws a permissions question: `yardd` resolves its thread with the card-resolved event, whose text is "Withdrawn: t-<n> closed: <close reason>" (the reason's first line), or "Withdrawn: t-<n> closed" when the close gave none. It leaves Needs you, nothing is recorded as an answer, no activation starts for the asking role, and an answer to it after is refused 409. The thread read's `resolution` holds the event's text for a thread so settled (null when an answer settled it or it is open), so a card shows "Withdrawn: ..." or "Dismissed by the owner" in place of its answer controls without that event among the posts it loaded. A merged ticket's waiting questions stay, so a check asked for after the merge survives. An `answer` is addressed to its question's author. The owner answers it; a second answer is refused. `yard read --open-questions` lists the owner's questions. What this row says of a question's thread holds for a root; one inside a thread settles alone (One question's own state) |
| `decision` | A team decision, with its ratification |
| `alert` | An alert. It is resolved when its cause ends, which the thread shows; it closes nothing |
| `event` | Written only by `yardd` inside a thread: a placement, a live session attached or detached, an owner answer a role recorded with a thread (`yard answer --owner-said` or `yard decision record --owner-said`: `<role> recorded your answer: "<text>"`, or, for a keep-list record for its recorder only, `<role> recorded your answer, for <role> only; another role needs a confirmed record. Settings shows its words.`), and the owner's retraction of one (`You retracted the answer <role> recorded`). Its body is one plain sentence. It starts nothing |
| `post` | Every other post. One with no `reply_to` starts a thread, save a press of a button (`yardd`'s record of it, to `all`); one with a `reply_to` is a post in that post's thread, save `yardd`'s item for a reaction. A continued thread's root is given its `reply_to` after it is written |

For a repository removed from config, closing a merged ticket keeps its waiting questions just as the ordinary merged close does.
A merge from before the ticket reopened does not make the new run a merged close.

### Headlines

A post carries no title line: a writer opens with the point in a normal sentence, and the app draws the post whole.
A headline is the start of that text, for the places where only one line fits.
There is one rule for every sender (D-996-1, t-1489): the text is stored as written, with its leading blank lines dropped, and every reader of a headline (`Post::headline`: the thread list, `topics[].headline`, `posts[].headline`, quotes, notifications, search) fits its first non-blank line to 140 bytes the way `yardd`'s templates are, below.
A long first line is not refused; a blank post is, writing nothing.
A question is the one post with a title, the question its card asks: a role's or a lane's `title` that is blank or over 140 bytes is refused, writing nothing, and the owner's is fitted (D-1489-1).
Three first lines that yard reads stay exact: `RATIFIED <id>`, `OBJECTION <id>`, and a decision's `Read at` line, which sits right under the decision's opening paragraph (roles.md section 2b).

`yardd` cannot check that a post opens with its point.
The activation preamble, `briefs/activation.md`, states the rule, and `yard guide channel` gives one good and one bad example of an opening: a normal sentence saying what changes for its reader, with no title or heading line above the message; and in a thread the owner is in, no ticket or post ids and no names of yard's parts.
Between roles an id is often the plainest word.
The guide also says, in one sentence, that a body is Markdown and that a diagram, a table aligned by spaces or a command goes inside a ``` fence; `yard post --help` says the same, and `yard post` warns on a body laid out as plain text (contracts.md, Board).
The self-improvement run reads the owner's "Summarise" presses per role as a signal that posts did not open with their point.

Three posts signed by a role or the owner keep a first line yard writes, since those are yard's words, like its alerts (D-1489-1): `yard note` ("A note for the next job on <ticket>"), the report of a stopped job, and the report of a job moved to other tools (both below).

`yardd`'s templates write the headline as the first line.
A post `yardd` addresses to `owner` takes the first line of its card (What `yardd` posts), and a stop's notice the line "A stop's notice" gives.
A post that records an answer the owner gave (`yard answer --owner-said`, `yard decision record --owner-said`) takes its first line from `yardd`'s template, the option's key and label, not from the recording role's words.
The other templates: plain words; no ticket id, post id, reason code or name of a part of yard, since the thread carries the ticket; a full sentence with no final full stop; `{role}` is the role's name as configured.
A template is never refused: newlines become spaces, and one over the template headline's 70 characters is cut at a character boundary to 69 characters with "…" appended ("One template for every post `yardd` writes" below).

| Post | First line |
|---|---|
| `alert` | The alert's own first line, fitted as any post's is (above). An alert `yardd` raises itself uses a fixed sentence per cause, written where it is raised; one to the owner is its card's first line |
| `alert`, main red | Main is red, so merges are held |
| A post that main is green again | Main is green again |
| `alert` to a role: the owner retracted an answer it recorded | The owner took back an answer you recorded |
| The notice to the `stopped` park's taker: `yard job stop` or `yard lane stop` stopped a job | `<ticket> was stopped by <actor>: <reason>`, such as `t-312 was stopped by admin: duplicate of t-318`. A role's notice, so the id stays. `<reason>` is the first non-empty line of `--why`, trimmed; a first line over 140 bytes has the reason cut at a character boundary and ended with "…", so the whole is at most 140 bytes. The body holds the full `--why`, every line. A stop by the owner (the console's Stop) carries no `--why` |
| A report to a role: a ticket has had a number of conflicts with main repaired | `<ticket> has had <n> conflicts with main repaired`. A role's report, so the id stays. The body gives the diff against main and the files per repair, and ends with `Ticket: <full title>`, never cut |
| `alert` to a role: a failed check outside the repo's `main_checks` | ``The check `<name>` failed on main of <repo> on <day>, but it does not make main red``. The body names the run. The words before the comma are the key that sends it at most once a check a day |
| `event` | The event's one-line text, which the console shows as the quiet line |

### Subscriptions

A name is subscribed when it starts the thread, is the root's addressee or one of its several `--to` or `--ask` names, posts in it, is tagged in it (`--to` or `--ask` on a reply), or is named by a post's `--fyi` (below).
A root addressed to `all` subscribes only its writer.
A pending record of the owner's words that opens its own thread (`--title`) also subscribes the owner, who confirms it; one that counts at once does not (D-1451-1).
`yard topic subscribe <id>` and `yard topic unsubscribe <id>` change it.
The console shows the thread's subscribers and a control that unsubscribes the owner while the owner is subscribed and subscribes them while not.
The owner's `all` in a console post (Tags) subscribes every role it stands for, unlike a root addressed to `all`.

### Who gets a post

Every subscriber but its writer, the owner and roles alike.
For a role that means it returns from `yard wait --for <role>`.
A root addressed to `all` reaches every name once.
The owner's `all` in a console post (Tags) reaches every configured role as if each had been named: each gets the post, is subscribed and is started by it, once.
Getting a post and being started by it are apart: a role's activation starts unless one is running or a live session is attached (roles.md section 3), the post's `--fyi` names it (below), or a role wrote the post and it does not concern it.

A post in a thread by a configured role starts another subscriber only when (t-1465, D-1462-1):

- it names it: the root's addressee or an `--ask` or `--to` name, a root's or a reply's.
  A root to `all` names every role;
- it is a `--reply-to` of that role's question or decision, or of a post of that role's that names the writer;
- that role declared a wait on the writer (`yard activation end --waiting-on`): its newest ended run that had the thread as its subject, or posted in it, its opening post included, ended with one.
  A run that ended any other way ends the earlier wait.

The others keep the post and their next run's brief lists it (roles.md section 3, "For your information").
The rule holds for a parked ticket's taker replied to in the park's topic, and a running activation is marked to go again only by a post that would have started one.
Answers, decisions and questions, `yardd`'s posts and alerts, stand-ups, `wake_on`, commitments, reactions, the owner's badges and notifications, and `yard read --for` and `yard wait --for` are not touched by it.

**The owner's reply** (t-3019).
A plain `post` by the owner in a thread, after its root, starts only the roles it is for: the first of these that names a role.

1. **Tags.**
   The roles the owner tagged, and only those; `all` is every role.
2. **Quote.**
   The writer of the post the owner chose with Reply (the stored quote, not a filled-in `reply_to`), when it is a configured role.
3. **Lead.**
   In a Direct thread, its role.
   In any other, walk back from the newest post before this one, the root included, to the first that points at a role.
   A role's post points at its writer only if it replies to an owner's post, the writer opened the thread or is the root's addressee, or the owner tagged or quoted the writer earlier in the thread (t-3304).
   An owner's post points at the roles it tagged, else at the role it quoted, and an owner's root at the roles it was sent to.
   Other role posts and an owner's post that points at nobody are skipped, and so are posts by `yardd`.
4. **None found**, such as a thread `yardd` opened where no role has posted: the role `yardd` picks ("A reply to `yardd`").

A role whose declared wait is on the owner starts as well, whichever rule applied, and `--fyi` still keeps a role it names from starting.
A role with no activations, such as the chief, can be the one found: nothing starts, it gets the post in its session, and the search stops there.
The `to` the app sends in a Direct thread is not a tag, so it adds no role when rule 1 or 2 names one.
Every other subscribed role stays subscribed, is not started or marked to go again, is not sent the post mid-run, and has it in its next run's "For your information" list.
Stand-up threads follow rules 1 and 2, then the chair (roles.md section 4).
A parked ticket's old thread still starts its taker only, and an attached live session holds starts as before.

**A role says which it means** (t-1466).
A configured role names another on a plain post (kind `post`) with `--ask <role>`, which must act or answer and is started as `--to` starts it, or with `--fyi <role>`, which only needs to know (Informing a role).
One post may ask one role and tell another; the same name in both is refused.
`--to <role>` there, or `--tag <role>`, is refused on a root and on a reply, and the refusal names both flags.
A role's root needs at least one `--ask` or `--fyi` (or `--to`), so a status update can be sent with `--fyi` alone; such a root is to nobody: `posts.addressee` is empty, and a line of text shows `-`.
`--to owner`, `--to all` and `--to lane` stay, as do `--to` on a `question` or a `decision`, the owner's posts and `yardd`'s.

A role's reply that names nobody is accepted.
It starts a role only by the rules above, and every other role in the thread reads it in its next run.
One that would reach nobody is refused: no other role is in the thread and the owner has not posted there.
A thread whose root `yardd` wrote (an alert, a park, a due or action post) takes it all the same, even from the only role there (D-1466-1): the reply is the record of what the role did, and on an alert it marks it delivered.
`starts:` and `reads later:` then both say `none`.
A stand-up's topic is not held to this.

`yard post` from a role says on stderr `starts: <roles>; reads later: <roles>`, `none` for an empty list, and `--json` has the two lists, `starts` and `reads_later`.
`starts` is the roles the rule makes the post start whatever they are doing: a running, queued, capped or attached role is in it.
A role with no daily budget is not started by a role's post, so it is under `reads later`.

The bound is the role's `max_tokens_per_day`, past which `yardd` starts nothing for it and alerts the owner (roles.md section 1), and `activation_max_minutes`.
There is no count or rate limit on roles starting each other, in a thread or across them, because any number guessed would stop real work.

- A role's post starts no activation for a role that has `activations = true` (the default for a `[roles.<name>]` table) and no `max_tokens_per_day`.
  A role with no table is a long session and is not touched by this rule.
  The post is stored, `yard post` tells the writer on stderr that `<role>` was not started and why, the role reads it when something else starts it, and the owner's post always starts it.
- A role's tag of such a role is refused at post time, with an error naming the role and the missing key, and config load warns for each such role.
  The owner's tag of it always starts it.
  So no valid configuration lets two roles start each other without a bound.
- That must not fail silently: `GET /api/system` `trouble[]` carries, for each such role with a stored post that started nothing, `{role, count, since}`, from which System writes "<role> has no daily budget: <n> posts to it since <time> started nothing".
  A post stops counting when the role writes any later post in that post's thread.
- Whether a post started nothing is decided when it is written and kept (table `unstarted_posts`): a later change of budget does not change it, a role's getting a budget forgets its entries (whether or not its `activations` are on; a role with no budget keeps them while they are off, and `trouble[]` leaves it out until they are on again), and removing the budget again does not bring them back.

The activation preamble (roles.md section 3, "What an activation posts") says: "Post only when you add something.
Do not acknowledge, and do not restate agreement or which side you are on: a post that says only that you agree is not posted."

`yard read --open-topics` lists the name's subscribed threads, those with unread posts first.

A role's alert escalates to the owner after `owner_after_minutes`.

### Tags

Flags name a post's recipients, each repeatable: `yard post --to <name>`, and `--ask <role>`, which writes what `--to` writes.
A role's plain post names a role with `--ask`, never `--to` (Who gets a post).

- On a thread's root each name is an addressee and is subscribed.
  With several, `posts.addressee` holds the first, for older readers, and `posts.tags` holds every one, so each is a tag and the rules below hold for each.
  `all` stands alone.
- On a reply each `--to` or `--ask` name is a tag: one not yet subscribed is subscribed, so it gets this post and the rest; naming one already subscribed is allowed and changes nothing.
  `--to all` on a reply is no tag and no addressee: the reply is stored and sent as the same reply with no `--to` (t-3576).
  `--to all` with another name is refused on a root and on a reply.
  `all` is no role, so `--ask all` and `--fyi all` are refused on any post, with the advice to leave the flag out on a reply or to use `--to all` on a root.
  A tag brings someone in, and on a role's reply it also starts the named role: `--ask` only one that must act or answer (Who gets a post).
  A reply to a role's question reaches it unnamed.
- On an answer `--to` is unchanged: the question's writer, or omitted.
- `--tag <name>`, the older flag, is taken as `--to` for one release with a line on stderr saying it is deprecated, then refused.

A tag names a configured role or `owner`.
`--to` is a command-line flag and never read from the body, so text a job copied from a repository cannot start a role.
`yardd` stores tags in `posts.tags` (a JSON array).
Tags are valid only on a thread's root or a reply; on a post that belongs to no thread they are refused, and so is a second `--to` there.
Tags have no count limit of their own.
The app shows the names in `for` in post headers as "@ a, b" (app.md, A post's header).

A role that wants the owner to see a thread names the owner in `--to owner`.

In the console's writes, which are the owner's posts only, `all` in a new thread's `to` or `tags` or a reply's `tags` stands for every role configured as the post is written (t-1601).
`yardd` puts the roles in its place, each once even when one is also named beside it, and the post is then as if the owner had named each: `posts.tags` holds the roles, never `all`, and a role added later is not brought in.
The command line's `--to all` is unchanged, and a role may name no more than before.

### Informing a role

`yard post --fyi <name>`, repeatable, on a thread's root or a reply, tells a role something without starting it (D-1462-1).
The name is subscribed to the thread and gets the post as any subscriber does, and the post starts nothing for it: no activation for the thread, none for a parked ticket's taker replied to in the park's topic, and a queued or running activation is not marked to go again.
The role's own `wake_on` match and `post:` commitments still fire.
Its next run's brief lists the post, unless it is in a stand-up's topic (roles.md section 3, "For your information").

- A root needs a name: a role's plain root may give `--fyi` alone; any other needs `--to`.
- `--fyi owner` on a role's plain post is `--to owner`: it joins the recipients as `--to owner` would, alongside any `--ask` or `--to` names, and naming the owner twice names it once (t-3270).
- A name is a configured role, one with no daily budget included.
  `owner` is refused on any other post, and the refusal says to use `--to owner`.
  A name `--ask` or `--to` also gives is refused (`owner` on a role's plain post excepted, above), and so is the default ratifier of a major decision posted without `--to`: the decision is to that role, which must start to ratify it.
- On a post that belongs to no thread it is refused, and so it is on a note to `lane`.
  A status note refuses it, as it refuses tags.
- A post with `--fyi` from the owner opens its own thread rather than joining the standing one.
- `yardd` stores the names in `posts.fyi`, apart from `tags`.
  `yard read` and `yard wait` end the post's text with `fyi: a, b`, and `--json` of a post has a `fyi` list.
  The app shows these names in post headers as "fyi a, b".

### Needs you

Needs you holds questions to the owner with no answer (and not dismissed, closed with a note or withdrawn), parks the owner takes, alerts to the owner whose cause is open and that the owner has not dismissed, and each `pending` owner answer a role recorded in session, as its confirm card (identities.md section 4a).
Each question is an item of its own, so a thread that holds two open ones is in Needs you twice (One question's own state).
Every other post is unread in its thread, and the thread list marks it.

| Mark | Means | Clears |
|---|---|---|
| Needs you | Something waits on the owner, as above | When the question is answered, dismissed, closed with a note, or withdrawn by its role or with its ticket, the park released, the alert's cause ends or the owner dismisses it, or the recorded answer is confirmed or retracted |
| Unread | A post the owner has not seen, or the owner's unread mark | On opening the thread or marking it read |

Needs you is a filter of Recent ("Screens", Recent).
An item in a hidden channel is in Needs you and sends its notification, as from any channel.

#### Dismiss

The owner can take an alert out of Needs you without its cause ending, and a question without answering it: the owner has seen it and does not want it counted.
A dismiss carries no words and starts nothing.
To say why, the owner closes the question with a note instead (Kinds, `question`): Needs you, its counts and the thread's `resolution` follow that event as they follow a dismiss, and the thread is read up to the owner's post.

| Item | Rule |
|---|---|
| What can be dismissed | An alert or a question in Needs you: a topic whose root is an `alert` or a `question` addressed to `owner`, `yardd`'s or a role's, or a question to the owner inside a thread, by its own id. A park the owner takes cannot be dismissed: it ends only by the park's end |
| What it does | The alert leaves Needs you, `nav.needs_you` and the icon's count. Its thread stays where it is placed, and keeps its posts, subscribers and replies. Dismissing does not resolve the alert: `yardd` or the role still resolves it when its cause ends, with the clearing line, as for any alert |
| What the thread shows | For an alert, an `event` from `owner`: "You dismissed this alert". For a question, `yardd`'s card-resolved event "Dismissed by the owner", which settles the thread: the question is not answered and an answer to it is refused 409. Neither is unread or adds to a count. Dismissing a question inside a thread settles that question alone, and the rows below on the thread do not apply to it (One question's own state) |
| Read | Dismissing marks the thread read up to its event, whether or not the owner opened it, so a dismissed alert is in no unread list or count on the page, the iPhone or the Mac. A reply after it is unread as any reply is (t-1143). Dismissing clears an unread mark too: it is the owner's own later act on the thread. A mark made after the dismiss holds as on any thread and does not bring the alert back to Needs you (D-1577-1) |
| A role's alert handed to the owner | Dismissing the owner's card leaves the role's alert as it was: the role still has the fault |
| What comes back | Nothing comes back by itself. A new alert is a new topic, and it is in Needs you until it is dismissed too: a park that stops again, or moves to a new taker, raises its own alert (parks.md section 4) |
| Who dismisses | Only the owner. A role cannot dismiss an alert to the owner; it withdraws its own question with `yard card withdraw` (Kinds, `question`) |
| Undo | None. The thread is still in its channel, and replying in it reaches the role as before |

#### One question's own state

A question to the owner is asked inside the thread it is about, with `yard post --kind question --to owner --reply-to <id>` (P-23175).
It is a root only when its subject has no thread.
The questions `yardd` writes are always roots, and no question thread from before was moved.

| State | A root question | A question inside a thread |
|---|---|---|
| `open` | The thread is not settled | Nothing below has happened to it |
| `answered` | An `answer` answers it | An `answer` answers it |
| `dismissed` | "Dismissed by the owner" | An event replying to it, detail `question dismissed` |
| `closed_with_note` | "Closed by the owner with a note" | An event replying to it, detail `question closed with a note` |
| `withdrawn` | "Withdrawn by <role>: <why>", or its ticket closed | An event replying to it, detail `question withdrawn` |
| `resolved` | Its thread settled any other way | Never |

The events are `yardd`'s, so no state is stored beside the posts and old rows need no migration.
A root question's rules are unchanged: it reads and settles its thread, as Kinds says.

For a question inside a thread:

- Dismissing it, closing it with a note, withdrawing it or answering it settles that question alone.
  The thread, its root and its other questions stay as they were, and the thread's read mark does not move.
- The first of these wins.
  A later answer, note or withdrawal is refused, and a later dismiss changes nothing.
  This holds for a root question too, when a later question has reopened its thread.
- An answer starts the asker once and no other subscriber: the others read it on a later run.
- A note is a post in the thread that replies to the question and quotes it.
  It approves nothing, and starts the asker once and no other subscriber.
- Its thread settling does not settle it: it can still be answered by its id.
- Dismissed, closed with a note or withdrawn, it is read as text: `posts[].question`, `card` and `card_text` are `null`, and `posts[].text` holds all of it as Markdown: title, context, each option with its prose or its for and against, recommendation, whole diffs and card's text form.
  An app from before `posts[].question_state` takes any question with no answer in an open thread as waiting, and would offer an answer yard refuses.
  It is not given an `answered`, which such an app would show as "Answered".
- Every approval names the question's id, never the thread.
  The rules for a typed yes or no, a form card's buttons and an outside draft are unchanged (identities.md section 4).

Asking inside a thread:

- A question asked in a settled thread reopens it: `yardd` writes an event with detail `thread reopened`, naming the role that asked.
  The thread then stays open when its questions are settled, as any conversation does, until something settles it again.
- When a thread's root is settled while another question in it is open, the thread stays open for that question, by the same event.
  A question that was inside an already settled thread before this rule shipped is not brought back to Needs you.
- An archived or hidden channel, a muted thread, and one the owner is not subscribed to hold nothing back: the question is in Needs you and sends its notification.

What waits on the owner:

- A thread waits on the owner while it is open and holds an open question to the owner, its root or not.
- Each open question is an item of its own in Needs you, in its counts and in the notifications.
  A root that waits, an alert or a question, is one more.
  Pressing an item opens the thread at that question's card.
- The rail's "Waiting on you" and "Decisions" list each question.
- A ticket's close without a merge withdraws every waiting question on it, a root or inside a thread.

An app from before Needs you's `question` field:

- An item's `id` is its thread's, so a press opens the thread, where each card answers by its own post's id.
- Such an app draws controls on a thread's latest waiting question and on every form card, and none on an earlier question without a form card.
  An earlier one is therefore read as text: `posts[].question` is `null`, and `posts[].text` holds all of it and ends "This question still waits for your answer. Update Yard to answer it here."
  `posts[].open_question` holds its card's `text` and `question` for an app that answers each question on its own card.
  Once the later ones are settled it is the latest, and is read as a card again.
- The item's `kind` is `reply_question`, for which such an app offers no Dismiss: it would send `id`, which names the root.
- When the root question has ended with no answer and its thread is still open, the root is given as text too, since such an app would draw it as waiting.

### Unread

The owner's last look at a thread is its `reads` row (topic, newest post seen, when), written by `POST /api/topics/{id}/seen` and only moved forward.
A thread is unread when it holds a post newer than its row, or any post when it has no row, that is neither the owner's nor an `event` post, so a thread holding only the owner's post is never unread.
A turn message never counts (Turn messages), and in a stand-up only a post for the owner does (Stand-ups).
A standing topic's root is never shown, so it does not count either: a new role's Direct page is read, as is an older one that holds only that note, with no `reads` row needed (t-1440).
Unread is held by `yardd`, so every device agrees.
Unread adds to no count of what needs the owner.

The owner can also hold a thread unread.
The unread mark is its own value on the thread's `reads` row, beside the newest post seen, written by `POST /api/topics/{id}/unread` (Writes); the seen post still only moves forward.
A thread is unread when the rule above says so, or when it holds the mark (t-1522, D-1522-1).

- A marked thread counts wherever an unread one does, followed or not, open or closed: the channel's bold, `unread.count` and the list behind it, General's and a role's count, and Recent's Unread.
  An unmarked thread the owner does not follow still counts nowhere.
  A marked thread with only the owner's post counts too.
  Its place in a list stays by its latest post.
- Opening the thread, Mark read, or a Mark all read that covers it clears the mark, and so does a dismiss or a close with a note.
  Reading on screen never does, nor does an opening whose read was made before the mark.
  A `/seen` from an older app clears it, as an opening does.
- A marked thread shows the unread sign with no number, since no reply in it is new.
  Counts of posts, such as `threads[].unread`, stay as they are, and `marked` says the thread is marked.
  Counts of threads take a marked thread as one, so two marked threads inside one Direct conversation are two in the role's count and in what a Mark all read returns.
  With new replies too, the fold shows their number as without the mark.
- A new post on a marked thread leaves it unread once, not twice.
- Inside a Direct conversation the mark is on the message's thread.
  The conversation's Unread row follows it: the row's last line, `last_id` and `direct_thread` are the marked thread's, so opening the row reaches the mark and clears it, and the row's place stays by the conversation's latest post.
  With several threads marked, the one with the latest post is taken, and when it is cleared the row moves to the next.
  If any thread inside has an unread post, the rule for a row with unread posts decides, and marks do not change it (D-1577-1).
- The mark is the owner's own.
  No role sees it, and marking sends no notification, starts no role and writes no event.

### Turn messages

A turn message is a post from `yardd` to one role that only tells it to take a turn.
Its writer marks it (`posts.turn`) as it stores it; no read matches text.
The templates of this kind (D-1512-1):

| Template | Where it is written |
|---|---|
| The message that asks a session chair to take its turn on a stand-up, in the stand-up's thread | roles.md section 4 |
| A due promise | roles.md section 2a |
| The notice that someone reacted to a role's post: the app already shows the reaction on the post | Reactions |

Everything that carries news is not one: a ledger outcome, a triage notice, a repeated-conflict report, alerts, parks and stopped jobs.
A new template is visible unless its author marks it.

A turn message counts nowhere the owner looks: not in a thread's posts, `replies`, newest post, unread mark, list position or preview, not in search or a summary, and it sends no notification.
A thread whose every post is a turn message is in no list, and `GET /api/topics/{id}` answers 404 for it; a link to a turn message in any other thread opens that thread.
A visible post that quotes one has a null `quote`.
A thread whose root is a turn message reads as starting with its first post that is neither one nor an `event`: `kind`, `at`, `from`, `to`, `title` and every `root_*` field, its `reactions` and its search line are that post's, and `replies` counts the posts after it.
`id`, `ticket` and `label` stay the thread's own, and a title set by a rename still titles it and is found by search.
Roles' inboxes, activations and `yard read` give it as any post.

### Stand-ups

A stand-up's thread (roles.md section 4) opens on the chair's summary, with what the roles wrote to each other folded (D-1503-1, D-1512-1).

A post in it is for the owner when it is the summary, is to `owner` (a reply's `--to` is a tag) or replies to one of the owner's posts.
Only those, when the owner did not write them, make the thread unread or send a notification: the reports and the roles' discussion do neither.
The summary is sent as a thread entering Needs you is, under that switch, though the thread is not in Needs you.
The chair resolves the stand-up right after the summary, so its close hides no unread post.
A close with no summary gives no unread mark and no notification; a summary that arrives after the close gives both.

`posts[].folded` is true for a post written before the summary (every post while there is none) that is not the owner's and not for the owner.
The root is one of them.
A post after the summary is never folded.

`standup` on a thread entry and on `GET /api/topics/{id}`:

| Field | Type | Meaning |
|---|---|---|
| `summary` | object or null | `{id, at, sender, text, unread}` of the summary; null until there is one. `unread` is true while it is newer than the thread's read mark (Unread) |
| `line` | string | What the entry shows, below |
| `post` | integer or null | The post the entry's `root_text` is from, for a client that reads the thread for the rest of a cut `root_text`: the summary, and until there is one the post `line` is from; null while they are one of the fixed lines |
| `post_sender`, `post_at` | string or null, integer or null | The sender and time of the post `post` names; both null when it is null |
| `folded` | integer | How many posts are folded (`posts[].folded`), the root counted as one |
| `ended_without_summary` | bool | Closed with no summary. The app draws the line "This stand-up ended without a summary." where the summary would be; while open with no summary it draws the waiting line |

Where the app's thread opens is the one exception to "a thread opens at its newest post" (The thread; D-1513-1):

- While the summary is unread, the thread opens with the summary at the top of the screen and later posts below it.
  If all from the summary down fits, the thread sits at the bottom as any thread does.
- Once the summary has been read it opens at the newest post.
  "Read" is the thread's own read mark, so a mark moved back before the summary opens the thread on the summary again.
- With no summary, open or closed, it opens at the line that stands for one, by the same rule; the folded row and the posts for the owner follow it.
- A press that names a post (a notification, a search hit, a link, a quote) opens at that post.
  If the post is folded, the row unfolds first.

Opening on the summary marks the thread read by the rule every thread follows.
However long the thread, the summary or the line stays where it is while posts load, and the oldest post after it that does not fold comes next.
A summary that arrives while the thread is open does not move the reader's place.

A stand-up's entry reads the same wherever the thread is listed: a channel, Home, Recent and search results.
`standup.line`, `headline`, `last` and `last_from` give the newest post for the owner written since the summary, the summary included (`last_from` its sender).
`root_text`, `root_more` and `standup.post` are the summary's once there is one, whatever is written after it (`root_text` its whole text, cut as any root's), so an Inbox row shows the summary with the latest reply under it.
Before there is one, all of them read "The roles are reading each other's reports.
A summary follows.", and once closed without one "This stand-up ended without a summary.", with `last_from` the root's sender.
With no summary, a post to the owner since the open, or since the close once closed, shows in place of the line.
The app's entry draws its name, picture and time from `standup.post_sender` and `standup.post_at` when they are there, else from the root as any entry does (An entry).
`last_id`, `last_at` and the list's order still follow the newest post.
The rest of the thread is shaped as any other; `fixtures/standup.json` is one.

### Channels

A channel is a place to talk: something such as one design being built, or a flow of like threads that never ends.
It is a row in `works` (`id`, `slug` (`[a-z][a-z0-9-]*`, unique), `name`, `scope`, `opened_by`, nullable `answers`, `hidden`, `at`).
A channel stays current until hidden; the triage brief lists all unhidden channels together.
Older apps continue to read `keeper: null` and `kind: "work"`.
Nav includes `answers`, the stored role name or null, even when that role is no longer configured.
Nav also gives `triage` as the configured triage role and `roles[role].takes_activations` using the same routing state as writes, so a client can explain the untagged recipient without guessing from role presence.
An owner-created root in a channel, with no `to` and no tags, goes to its answering role when that role is configured and takes activations: it is subscribed and started as an ordinary addressed post, with no triage note or untriaged trouble.
Any tag takes precedence; an unset or unavailable role, or General, uses the existing triage route.
A move, reply, alert or role's own post does not use this setting, and the role gains no channel-management right.
A root post carries `work` (a `works.id` or NULL).
General is the threads with no channel that are not Direct, leaving out a `yardd` notice that needs nothing: a thread rooted by `yardd` that holds no post by the owner or a role (an `event`, such as a dismissal, does not count) and is not an open alert, an unanswered question, or anything else in Needs you (t-1194, D-1194-1).
So a resolved or dismissed alert, and a notice to the owner such as "The queued CI job ...
cleared", leave General's list, `general.*`
and its unread count; no text is matched.
The thread itself is unchanged: search, its ticket, `GET /api/topics/{id}` and its link still find it, and the first post in it by the owner or a role brings it back.
A channel holds threads, and nothing nests: no channel holds another, and no channel follows a repo or a ticket ("Tickets", Channels are not tied to tickets).

| Command | Effect | Who |
|---|---|---|
| `yard work open --name <text> --slug <slug> --scope <one line>` | Adds a channel. `scope` says in one line what belongs in it | Any role; the owner |
| `yard topic place <topic> --work <slug>`, or `--general` | Sets the root's `work`, and writes an `event` in the thread | The triage role and the owner |
| `yard post ... --work <slug>` on a root | Opens the thread already placed | Anyone who may post the root |
| `yard work edit <slug> [--name <text>] [--scope <one line>]` | Changes a channel's name or purpose ("Editing and names") | The owner or the role that opened it |
| `yard work hide <slug>`, `yard work show <slug>` | Hides or shows a channel | The owner |

The triage role is `[console] triage`; unset, or with no console, the role `[tickets] unknown_filer` names (D-1708-1).
It is not the chief of staff: triage is done in an activation, and the chief has none.

| Item | Rule |
|---|---|
| What a channel lists | Every thread placed in it, the owner subscribed or not. A thread the owner is not subscribed to is drawn as any other entry; the owner's mark is absent from its reply line. It never makes the channel bold or adds to a count unless the owner marked it unread, and is never in Needs you unless something in it waits on the owner. The owner's post in it subscribes the owner |
| Bold and counts | A channel is bold while it holds an unread thread (Unread). Its count is the threads in it that are unread, as a role's is (`direct[].unread`) |
| Keys | A channel with keys holds one open thread per thing: a root posted with `--work <slug> --key <text>` is refused while that channel holds an open thread with the same key, and the refusal names it |
| Hide | A channel's header has "Hide" under More. The channel leaves the Channels list and its threads leave every count. It stays stored, on the work, so every device agrees, and every read of it works as before. Any channel may be hidden; General and a role's page cannot |
| What still reaches the owner | A thread in a hidden channel that holds something in Needs you is in Needs you and sends its notification, as from any channel. Nothing else brings the channel back: a new post in it does not, because a channel that keeps coming back is not hidden |
| Finding it | "Hidden channels" is a row at the foot of Channels while any is hidden. It lists them by latest post; a press opens the channel, whose header then offers "Show in sidebar". Search finds a hidden channel and its threads |
| Alerts | An alert to the owner about a ticket goes in the channel of the newest thread on that ticket whose root is in a channel, otherwise General. An alert about no ticket goes to General. There is no alerts channel: Needs you already says what needs the owner |

Editing and names (t-1507, D-1507-1).
`POST /api/works/{slug}` and `yard work edit` change a channel's `name`, `scope` (its purpose) and answering role.
Open and edit accept `--answers <role>` or `--no-answers`; the role must be configured, and an unknown name is refused.
The API accepts `answers` as a role name or null; omission leaves it unchanged, including on older clients' edits.
Its slug never changes, so its threads, tickets, shelf and links stay.
Who may change what:

- The owner changes any channel's name, purpose and answering role.
- A configured role changes those of a channel it opened, with `yard work edit`.
- A build or review job, or a role that did not open the channel, is refused, and the message says who may change it.
- The role is taken from the caller's token, never from an option.
  Every change is recorded in `work_events` with who made it, as the console's write is.

| Item | Rule |
|---|---|
| A shown name | A name may not equal the shown name of another channel, hidden ones included, or of General or Inbox, compared with case and outer spaces ignored and runs of spaces as one. It is refused 409: "<name> is already a channel", or "<name> is already a place in Yard". A channel's own name in another case or spacing is allowed. `POST /api/works` and `yard work open` make the same check beside the slug's, each in one transaction with its write, so of two writes of one name the second is refused |
| Slugs | A name whose slug another channel has, but which nothing shows, is allowed for an edit. A new channel is still refused a slug in use |
| Status channels | When another channel already shows "<repo> status", `yardd` opens the repo's status channel as "2: <repo> status", or the next free number |
| The record | Each write that changes something is one `work.edited` event with who made it and the old and new values (contracts.md). Nothing is posted in the channel |

### Alerts to the owner

An `alert` addressed to `owner` is a thread root, so trouble arrives as a thread the owner can answer in.
`yardd`'s own alerts (a red main, CI that cannot run) are roots from `yardd`; a failing check on a ticket is no alert of `yardd`'s ("One rule for every card to the owner", the row "A role asks to merge past a failing check").
Alerts to the owner written before migration `202612031900_topic_members` are not roots.
When `yardd` reads a repo's main green it writes "Main is green again; <n> merges were held" (`<n>` counts the tickets that waited: held merges and heads waiting with `main_red`) into that repo's red-main thread (first line `Main of <owner/name> is red: merges into it are held`), and the alert is resolved; a red main still open at startup is resolved on the first green read.
Each passkey added will write one too, "New device added: <label>" (`identities.md` section 4; not built).
An alert root is listed as a topic and left out of `alerts[]`.

### Direct

A message in Direct is an ordinary thread, as a message in a channel is (P-13101; roles.md section 10, "Direct threads with the owner").
What makes it Direct is its place: the owner and one role, no channel.
The Direct conversation with a role is those threads, shown as one conversation.

- A message from the Direct composer (`POST /api/topics` with `to` the role) opens a thread.
  So does the role's own new post to the owner.
  `direct_splits` records the role, so the thread stays Direct with it whoever is tagged in later, and is never shown as General.
- A thread there has every action a channel's has: Reply, Rename, Subscribe, Mark unread and Move, each on that thread alone.
  Its seen mark, unread mark and quotes are an ordinary thread's.
- Moving a thread to a channel is `POST /api/topics/{id}/place`, as `yard topic place`: a plain placement, which keeps its session.
  It then shows only in that channel.
  Moving one to General leaves it Direct with its role, and no General placement event is written.
- A talk with several roles can be a thread in a channel.
  A role that tags another role into a Direct thread subscribes it, and the thread stays Direct with the first.
- **The app already installed** (rule 6 of t-1928).
  `GET /api/direct/{role}` answers `standing: null` and `threads: []`, which it already reads, and every message is in `topics[]`.
  A thread's read gives `direct_in: null` and `direct_split: true`, so its bar names the role and its menu is an ordinary thread's.
  The fields for a standing topic stay in every read, empty, until the app's own cleanup: wherever this document says what a field holds for a standing topic or a thread inside one, that case no longer arises.
  `yardd` has no code for either case (t-1975).
- An app that still has the old conversation open can send its root's id.
  `POST /api/topics/{id}/seen` on it answers ok and changes nothing, `unread` is refused 409 (`standing`), and a reply opens a thread of its own, or lands in the thread of the post it quotes.

### The owner as a participant

| The owner does | What happens |
|---|---|
| Starts a thread with no role named | A `post` from `owner` to the triage role, with the channel when the owner picked one. One exception: when the owner picked a channel and the first message tags a role, nothing is left to triage, so the post goes to the first role tagged and the triage role is not started |
| Starts a thread to one or more roles, or writes in Direct | A `post` from `owner` to that role, with no channel. With several roles the root is addressed to the first role named and all named roles are tagged, so each is subscribed and no other role gets it |
| Replies | A `post`. With a post selected, `reply_to` is that post and the screen shows it quoted above the reply. In Direct, Reply on a message opens its thread, and the reply joins that thread; the composer at the foot replies to the standing root, so its post is a new message (Direct) |
| Tags a role | Typing `@` in the box picks a role from a list; the page sends the picked names as `tags` beside the text, not as text for `yardd` to parse. The role is subscribed and an activation starts; on a reply, the roles tagged are the only ones started, plus any waiting on the owner (Who gets a post). Before sending, the app's reply box shows the tagged roles, else the quoted role, else `reply_goes_to.lead`, plus distinct `reply_goes_to.waiting` roles. `all` shows everyone. It updates with the draft and thread refresh; the server chooses again on send. Older servers without the field show tags and quoted roles only. The line is hidden for edits, card notes, stand-ups and empty drafts, or when no name is available (t-3020; app.md, The box on iPhone). |
| Refers to a post | `#<post id>` in a body renders as a link to that post in its thread |
| Refers to a ticket | `t-<n>` in a post's body is a link to that ticket's page; an id the store does not hold is left as text. The app cannot know the store: it links every `t-<n>` matched on a word boundary outside code spans, code blocks and a link's own text, and a press on an id the server does not hold (404) opens a page reading "No ticket t-<n>" with Back. That page is the app's form of the store rule |
| Answers a question card | `POST /api/questions/{id}/answer` takes optional `text`, stored after the option's key and label in the answer |

Triage.
The triage role's activation places a thread the owner started with no role named, tags the roles that should answer, and writes one line saying so.
It does not answer on their behalf.
A duplicate of another of the owner's threads is not placed: the triage role replies in the duplicate itself, `--reply-to` the root, saying which thread it repeats.
It writes nothing in the other thread, where it may not be subscribed, and a reply there would not settle the root's activation.
System names a thread still untriaged an hour after it opened (`trouble[]`, kind `untriaged`).

### Rename

A thread's title is the stored title when one is set.
`yard topic rename <post> --title <text>` sets it, and so does `POST /api/topics/{id}/title`.
A title is not empty, at most 120 bytes and one line.
Rename is in the thread's ⋯ menu, because search results, notifications and Forward's picker show the title.

### Whether the role has it

| Item | Rule |
|---|---|
| Picked up | A role has picked a post up when `yardd` first gave it to that role: returned from `yard wait --for <role>`, printed by `yard read --for <role>`, printed by `yard read --id` or `--topic` to a call made with that role's own token, or put in the brief of the role's job (an entry that the brief renders, not text a post body holds). A `--for` read made by anyone but that role records nothing. A `yard wait --for <role>` made by that role or by admin records the pick-up: until each role's session runs on yardd's host with its own token (identities.md section 1), role sessions call `yard` as admin, and `wait` is the call a session makes to receive its posts. Once role sessions hold role tokens, an admin wait records nothing again. `yardd` records the first time, per post and role (`post_pickups`: `post`, `role`, `at`) |
| Whose pick-up counts | Each role the owner's post went to: for a reply, the roles it starts (Who gets a post); for a root, each role subscribed to the thread when it is written |
| The tick | The owner's own post carries one tick at the end of its text: a bare check mark, grey when `yardd` has stored it, blue when every role above has picked it up. When it does not fit after the last word, that word wraps with it; after a code block or image the tick stays on a line of its own. One tick, not two: stored and delivered are one moment here. Its label says the state, "Sent" or "Picked up by <role>, <time>", one line per role, so it is not told by colour alone. App only: a thread the owner started carries its root's tick on its entry in a channel, General included, and each of the owner's messages on a Direct page carries its own, with a thread under it or not; it turns blue on the list's own refresh. Only the root's pick-ups count on an entry. An entry a role or `yardd` started, and a stand-up's, has none, and neither do the Inbox, Home, Search and Recent rows, which draw a short line and not the post. An app given neither field draws no tick on an entry (t-1906). |
| What it does not say | That the role has read the message with understanding, or will act. A session that is running but busy picks a post up at its next wait |

### Whether anything is being done

| Item | Rule |
|---|---|
| `activity` | A thread carries `activity`, a list of `{role, state, since}`, one per role, empty when none. `working` means a job of that role started by this thread runs, since it started; `queued` means one waits to start, since it was queued. Otherwise `has_it` means the role picked up the thread's newest owner post and has not posted in the thread since, with the pick-up time. Working wins over queued, queued over has_it. The list is ordered by that precedence, then earliest `since`; a tie goes to the role the owner's post names first |
| On screen | The app draws one quiet line per queued or working role at the foot of the thread, for example "<role> is waiting to start, 1 min" or "<role> is working, 12 min". In a thread list row the first entry's line replaces the last line, including Recent under every filter. `has_it` draws no line: the tick already says that. A first reply does not clear the line; the session ending does. The elapsed time advances while the thread is open |
| A role that never answers | A queued or running session remains visible, and its time grows until it ends |

A role run as a session, not as a job `yardd` starts, shows neither a queued nor a working line: `yardd` cannot see what that session is doing.
Its pick-up may still be recorded as `has_it`.
What a role is doing while it works is in its session ("Sessions").
