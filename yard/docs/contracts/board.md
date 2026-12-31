## Board

The `yard` CLI's `--help` and `-h` show a compact form derived from the command's descriptions: its first sentence, usage, subcommands, and one line per visible argument or flag with its value names, possible values, defaults and first sentence.
Descriptions longer than 100 characters are cut at a word with `...`.
Global flags are grouped on one closing line, followed by `Full text: yard help <command>` using the command's path.
`yard help <command>` prints the full text previously shown by `--help`; bare `yard --help` lists the commands in the same compact form.
Usage errors and `yardd` help are unchanged.

Posts are what an agent or the owner writes on purpose.
They are not events: they sit in the `posts` table (migrations `0013_posts` and `202612022136_board_topics`), outside every ticket's record, and the conductor never reads them.

Post edits (D-1274-1, migration `202612212010_post_edits`) change only `posts.body` and `posts.revision`.
Revision starts at 1, including existing rows.
Shared post reads add `revision` and `edited` (`revision > 1`) without removing existing fields.
Only the author may edit.
Every decision, every `yardd` post, a card host, an owner answer to a question or card, and a first line starting with the word `RATIFIED` are protected.
Attachments stay.
Edits use the new-post redactor and validation, with a 65,536-byte text limit; blank text needs an attachment.
Identical stored text is refused as no change.
The caller must supply the revision it read.
A conflict returns the current revision and current text, writing nothing.
The store checks and writes under one immediate transaction, so concurrent edits at the same revision have only one winner.
An edit changes no subscriptions, deliveries, activations, reads, unread state or thread ordering.

The shelf (migrations `202612181858_shelf_items`, `202612231901_shelf_direct` and `202612232000_shelf_direct_fill`) is the table `shelf_items`: a row has a `work` (a channel's shelf), a `direct` (a role's Direct shelf) or neither (General), never both, with one row per shelf and `ref`.
A read names its shelf as `ShelfPlace`, so a Direct shelf never reads as General.
Whether a Direct shelf's role is configured is judged above the store, by the console and the CLI: a put needs a configured role; a read also takes any name with a standing conversation or a shelf row.
`yardd` writes a thread's `file` and `ticket` rows on the shelf of the thread's place, and moves them, with one merge rule, in the transaction that places the thread; subscribing moves nothing.
`202612232000_shelf_direct_fill` changed no schema: its data step, run once from `migrate_with`, filled the Direct shelves of a store from before it, and went with the squash that holds it.
The routes, `shelves[]` and `yard shelf` are `docs/design/console-api.md`, The channel's shelf.

Each successful edit atomically appends `post.edited {post, revision, replaced_text, by, at}` to `post_events`, then exposes the new revision.
Here `post` is the post id, `revision` is the new revision, `replaced_text` is its old stored body, `by` is the author, and `at` is milliseconds.
`post_events` has `seq`, `post` (foreign key), `name`, `payload` (JSON) and `at`; updates and deletes are refused.
These are board history events, not ticket events.
No conductor or delivery consumer reads them.
History reads return each earlier body with revision `event.revision - 1`, editor and replacement time, oldest first.
They change no read state; an unedited post has empty history.
The CLI and HTTP routes, status codes and conflict payloads are in console-api.md, Post edits.

- Columns: `id` (ascending), `at` (ms), `sender`, `addressee`, `kind`, `ticket` (optional ticket id), `reply_to` (optional post id), `body`, `topic` (the root's id, on a `post` with a `reply_to`, an `answer` or an `event`; on no other post), `tags`, `cc` and `fyi` (JSON arrays of names, `[]` when none).
  Names match `[a-z][a-z0-9-]*`; `all` is an addressee, never a sender.
  The body is stored as given.
  A post whose body is blank is refused, writing nothing.
- Kinds (console-api.md, Kinds): `question`, `answer`, `decision`, `alert`, `post`, and `due`, `park` and `event`, which only `yardd` writes.
  Rows of the older kinds `note`, `reply`, `report` and `action` were migrated to `post`, and `closed` is gone.
  Every kind but `answer`, a `post` with a `reply_to` and a role's `post` naming roles with `--fyi` alone needs `--to` (or `--ask`), and may carry `reply_to` as a plain pointer that no topic rule touches.
  An `answer` whose `reply_to` is a post that is not a question (in a topic, with no question at its root) is stored as a `post` with that `reply_to`, and the output says so (t-3268); an answer to a question is unchanged.
  `due` is written only by `yardd`, from `yardd` to a commitment's role, when the commitment fires (migration `202612022358_commitments`); its body is `C-<id>: <text>`, `trigger: <trigger>`, then `event: <name>`, `post: <id>`, `time: <YYYY-MM-DDTHH:MMZ>` or `ticket closed before <trigger>`, one per line.
  `event` is written only by `yardd`, inside a topic, as one plain sentence (an owner answer recorded in session names, `<role> recorded your answer: "<text>"` from `yard answer --owner-said` or `yard decision record --owner-said`, a keep-list record for its recorder only without the words, and `You retracted the answer <role> recorded` on its retraction); it starts nothing, and `yard post --kind event` is refused from every peer.
- A ticket's close and its commitments (roles.md section 2a, t-1475, migration `202612231200_met_commitments`): an open one waiting on `closed`, `merged` or `live`, or with `commitments.even_if_closed` set (`yard commitment add --even-if-closed`, not with `--repeat`), fires; a `live:` on a merged ticket stays open.
  Any other takes state `met`, with `closed_by` `yardd` and `closed_text` `ticket closed before <trigger>`, and writes no post and queues no activation.
  Briefs and resume prompts list a `met` one until `commitments.listed_at` is set, which the end `settled` or `waiting` of an activation recorded in `commitment_listings` as having been given its line does (D-1475-1).
- CI ending on a head (roles.md section 2a, t-1580, migration `202612232300_ci_ends`): the trigger `ticket:<id>:ci_ended`.
  Table `ci_ends` (`ticket_id`, `commit_sha`, `draft`, `outcome`) keeps yard's verdict per head and check set, written by the pass that decides it, in the transaction that fires the commitment.
  A ticket yard is not waiting on has its PR read on the dispatcher's PR refresh, through `Lanes::ticket_pr_snapshot`.
  `yard commitment add` reads the PR before it adds one, in the command line and in the service, and refuses when nothing is left to wait for.
- Main passing at a commit (roles.md section 2a, t-1581): the trigger `main:<owner>/<name>:green:<sha>`.
  On its PR refresh the dispatcher reads every commit of main from the waited-for one on (`GitHub::base_commits_from`), and fires on a pass at any of them (`GitHub::commit_passed`: every counted check there and passed).
  A commit a force push took off main never fires.
  `yard commitment add` reads it first, in the command line and in the service (`Lanes::main_since`), and refuses a commit not on main or one main has passed already.
- A workflow run ending (roles.md section 2a, t-2188): the trigger `run:<owner>/<name>:<run id>:ended`.
  `GitHub::workflow_run` reads one run by id and answers `None` when there is no such run.
  `yard commitment add` reads it first, in the command line and in the service (`Lanes::workflow_run`).
  The dispatcher reads each waited-on run on its PR refresh and fires with its conclusion and link, or that it cannot be read; a rate limit or outage leaves the wait open.
  No stop, merge hold or `wake_on` takes it.
- A release containing a ticket (roles.md section 2a, t-2892, migration `202612291305_release_waits`): the triggers `release:<ticket>`, `release:<ticket>:prerelease` and `release:<ticket>:nightly`.
  `GitHub::releases` lists a repo's published releases and `GitHub::tag_contains` says whether a tag holds a commit.
  `yard commitment add` reads them first, in the command line and in the service (`Lanes::releases`, `Lanes::tag_contains`).
  Table `release_waits` keeps each commitment's failed reads in a row and whether the role was told, and `release_compared` the releases already found not to contain its merge.
  No stop, merge hold or `wake_on` takes it.
- A merge hold that clears itself (move.md, Merge holds; t-1582, migration `202612241200_merge_hold_until`): `yard ticket hold <ticket> --merge-only --until <trigger>` keeps the trigger on the `merge_holds` row (`until_trigger`, `until_seq`, `until_post`, `until_met_at`, `until_never_at`).
  The dispatcher's tick judges it as a stop's `--until` and clears the hold, or posts to the setter once it can no longer fire.
  If the setter was removed, it marks the trigger impossible without posting, and continues with other holds.
  A `ci_ended` wait is in `Store::ci_waits` and a `main:` one is read with the commitments' waits.
- A one-time timed reminder's reason (t-1581, migration `202612240000_no_event`): `yard commitment add` with `at:` or `in:` and no `--repeat` requires `--no-event <text>`, stored in `commitments.no_event`; its refusal lists the event triggers.
  `--no-event` is refused otherwise, with nothing stored.
- Shared-sweep status timing (t-2204; roles.md section 3).
  `yard status` and `GET /api/status` give each `parks[]` entry a nullable `sweep_wait` of `{since, at}`, Unix milliseconds since the wait began and of the due boundary.
  An eligible stop keeps its boundary after freezing until launch; overdue times remain due, rather than moving on each read.
  A stop that starts immediately, lifts, closes, starts its run or exhausts its two clean runs has no sweep wait, nor does any stop with the sweep off.
  The text appends `waiting for sweep at <local time> (waiting <age>)` to that park's line.
  The app's ticket page reads the same field as `park.sweep_wait` (console-api.md).
- The shared sweep (roles.md section 3, "The shared sweep"; t-2202, migration `202612261301_role_sweeps`; stopped tickets t-2203, migration `202612271201_stop_sweeps`).
  `[roles] sweep_minutes` (default 0, off; the shipped config sets 15), `sweep_max_members` (default 10, at least 1) and `sweep_patient_minutes` (default 60; 0 makes no member patient) sit beside the roles' tables.
  A boundary with only patient members (timed reminders whose ticket is neither parked nor urgent, and the alerts `yardd:cpu` and `yardd:memory`, none left by an earlier run) queues nothing until the oldest has waited that long, and a patient `--normal-model` reminder starts no part of its own before then (t-3016).
  `role_batches` and `role_batch_members` keep each part's frozen members, its boundary, member count and end, `fire_waits` the repeating event reminders' matches that wait, and `post_waits` answer-seeking role posts per recipient (t-2204, migration `202612271202_post_sweeps`), and `stop_waits` the stopped tickets that wait, one row a ticket.
  `role_batch_members.pass_why` records a role-post member's pass reason for its batch's recipient without declaring the run settled (t-2990, migration `202612292012_sweep_post_pass`).
  A part's run is a `due` activation with the subject `due:S-<part id>`; its cost is the sum of its activations' `cost_usd`.
  `yard activation hand-up --only <item>` hands single members to the role's `model`, and is refused outside such a run.
- Timed reminders (roles.md section 2a and section 3, Reminder sweeps; t-1476, migration `202612231936_reminder_sweeps`): `commitments` gains `on_time`, `waiting_since` and `clean_runs`, and `reminder_batches` and `reminder_batch_members` keep each sweep's frozen membership, less the reminders its brief has no room for, which leave it before the run starts and wait for the next sweep with the `waiting_since` their member row kept.
  A batch's run is a `due` activation with the subject `due:R-<batch id>`; an `--on-time` one keeps `due:<commitment id>`.
  `yard commitment add --on-time` is refused unless the trigger is `at:` or `in:`, with nothing stored.
  A batch run's tokens count in equal shares to its members.
  Rows that predate the migration have `on_time` 0, and one that had already fired is not run again.
  A timed reminder also keeps `commitments.about_ticket` (t-1477, migration `202612232235_reminder_ticket`): the adding run's ticket, or the one `yard commitment add --ticket <id>` names, which is refused on an event trigger or for an unknown ticket, with nothing stored.
  The brief of its sweep's or `--on-time` run gives that ticket's state, step and last event; it takes no part in firing or closing.
  Older rows have it NULL.
- Count commitments (roles.md section 2a; t-2904, migration `202612291200_count_commitments`): `yard commitment add --when count:<n> --query <SELECT>` runs the SELECT once under the target role's `yard query` guard, stopped after 1 second, and stores it in the nullable columns `count_query`, `count_last`, `count_read_at`, `count_failures` and `count_armed` of `commitments`; earlier rows are unchanged.
  `commitment list` shows the SELECT, last number and read time, and its JSON adds `query`, `count` and `count_read_at`, absent on other commitments.
  `yardd` checks them at each boundary, each in a hidden `yard count-check <database> <role>` process that takes the SELECT on stdin and prints the number, or the reason on stderr with exit code 1 (roles.md section 2a).
- Ticket decision verdicts may also name `D-<ticket>-<n>`; the linked post must be the root of the reply's thread, just as for a post id.
- A `question`'s body is a JSON object: `topic` (string), `keep_list` (bool), `title` (string), `context` (strings), `options` (objects with `key`, `label`, `recommended` (bool), `for` and `against` (strings)) and `recommendation` (string), and no other field.
  `yard post --kind question` refuses any other body, writing nothing.
  Every other kind's body is plain text.
- A `decision` post has a reach (migration `202612032200_decision_reach`, `docs/design/roles.md` section 2b).
  Columns `reach` (`ticket` or `repo`, set on every new decision; NULL on an older one, read as `ticket`), `repo` (`owner/name`), `doc` (the document's path from the repo root), `doc_ticket` (the ticket whose PR writes the rule into `doc`) and `replaces` (the decision post this one supersedes) are NULL on posts of other kinds, and `repo`, `doc` and `doc_ticket` on a `ticket` decision.
  `yard post --kind decision [--reach ticket|repo] [--repo <owner/name>] [--doc <path>] [--doc-ticket <id>] [--replaces <post>]`: `--reach repo` needs `--doc`, a relative path with no `..`; the repo is `--repo`, else the ticket's, and must be configured and agree with the ticket's; `--doc-ticket` names an open ticket in that repo, and without it `yardd` files "Record decision P-<id> in <doc>" in the post's transaction.
  `--replaces` on a `repo` decision names a live `repo` decision in the same repo; on a `ticket` decision, a `ticket` decision on the same ticket.
  A refused post writes nothing and files nothing.
  A `repo` decision is `pending` while its document ticket is open with no `merge.done`, `lapsed` once it closed with none, `recorded` once it has one, and `replaced` once a later decision that stands names it; before any of these it is `awaiting` while major and unratified, and `objected` once objected to before ratification; `pending` and `lapsed` are live.
- Minor and major decisions (roles.md section 2b, migration `202612081200_major_decisions`).
  `posts.major` is 1 on a major decision and 0 on a minor one (NULL on other posts and older decisions, which stand); `posts.verdict` is `ratified` or `objection` on a reply recorded as one.
  `yard post --kind decision --major` marks a decision major; yardd marks by itself only one whose body is a diff (a `+++` header and a hunk) of a file `[roles.<name>] charter` names, so a `--reach repo` decision without `--major` is minor and stands from its posting, and may leave out `--to` (it is then to nobody and starts no activation).
  A `repo` decision whose `--replaces` names a major one, ratified, awaiting or objected to, is refused without `--major`.
  A major decision goes `--to` its ratifier, a configured role other than its author, and for a charter edit not the charter's own role; with no `--to` it takes the default (a charter edit: the first configured role neither proposer nor charter's own, or the own-area default when they are the same; otherwise the author's `[roles.<name>] ratifier`, by default the chief of staff per roles.md section 1, Ratifying), and is refused naming `--to` when none exists.
  From an activation a decision whose first line is not `Read at <12 hex>.`
  or `Read at: none.`
  is refused.
  Every decision written since the migration is a topic root of its author and addressee.
  A reply in it whose first line is `RATIFIED <id>` or `OBJECTION <id>` (`<id>` or `P-<id>`, the topic's decision) is a verdict, from any configured role: `RATIFIED` only from the addressee of a major decision not yet ratified, objected or replaced, tagging the author, lines below it its conditions; `OBJECTION` from any role but the author on a decision not replaced, tagging the author, or the ratifier once ratified, and a second from the same role tagging the role that is neither the decider nor the objector; any other first line with those words is refused, as is a verdict on another decision.
  A major decision is in brief part 7 as `- awaiting <role>: ...`
  until ratified and in no lane's Amendments, and what it replaces stays live; an objected unratified one is in neither until replaced.
  A lane's Amendments carry the ticket's standing decisions and its live `repo` decisions.
  `yard activation cost` ends with the GitHub API budget left for each App at its last call that reported one (text only); `--quality` adds objections to the role's decisions, ratifications with conditions and major decisions replaced after an objection, per decision day.
- `park` is written only by `yardd`, from `yardd` to a park's taker, in the transaction that appends `parked` or `spend.stopped` (migration `202612031500_parks`, which also gave each ticket stopped by a park or `spend.stopped`, with no `unparked` or `close.requested` after it, an open one with the full body, to its default taker).
  It is the stop's notice to its taker (console-api.md, A stop's notice) and opens no thread.
  Its body names the ticket and title, the reason, the step, `seen`, the logs, how many times the ticket parked with that reason and the commands that end it.
  `park.moved` writes a new notice to the new taker.
  A park thread written before parks opened none is resolved by `yardd` when its park ends.
  A `yard post --kind park` is refused.
- A press that took effect is recorded by `yardd` as a `post` (an `action` before migration to `post`): the console's buttons (pause, resume, stop-lane, restart-role, restart-workers) from `owner`, `yard lane stop` and `yard restart workers` from their actor, and `yard pause` and `yard resume` from its actor (under `enforce = "on"` the caller's own name, which `--by` may only repeat; before that the `--by` it was given, `admin` with none), each to `all`, in the press's own transaction, except restart-workers (migration `202612032000_action_posts`).
  It carries the ticket when the press names one, and its body is one plain line saying what the press did (`Paused launching: <reason>`, `Resumed launching`, `Paused launching for <repo>: <reason>`, `Resumed launching for <repo>`, `Stopped t-<n>`, `Restarted the workers on <hosts>`).
  A press refused, or one that changed nothing (a resume of launching that is on or of a repo not paused, the same pause again by the same actor with the same reason), writes none.
  restart-workers sends its message only after the press's transaction commits, and writes its post after the sends, not in that transaction: the one line names the hosts that took the restart and, apart, those not reached (`Restarted the workers on <hosts>; not reached: <hosts>`).
  It writes none when no host took it.
  It opens no topic.
- A topic is a root post: a `question`, a `post` with no `reply_to`, or an `alert` addressed to `owner` written since migration `202612031900_topic_members` (an older alert is no topic) or from `yardd` to any name but `all` (console-api.md (Alerts a role acts on); the role is subscribed), and every `post` with a `reply_to`, `answer` and `event` in it.
  A reply to a reply is in the root's topic: `yardd` stores the root's id in `topic`.
  Topics never close, and no command or setting closes one (console-api.md, The board).
  A question or note from before topics is a topic with no replies.
- Subscriptions (`subscriptions`: `topic`, `name`, `since`; migration `202612160641_subscriptions` made them from `topic_members`, dropping muted rows, and dropped that table).
  A root subscribes its author and its addressee, unless that is `all`; any post in a topic subscribes its writer, and a tag or `--fyi` subscribes that name.
  `yardd` is never subscribed.
  `yard topic subscribe <id> --by <name>` and `yard topic unsubscribe <id> --by <name>`, with any post id in the topic, add or remove the name; it must be a configured role or `owner`.
  Any configured role and the owner may write in any topic, subscribed or not.
  A lane token is refused `post` whatever `enforce` (identities.md section 1): a lane's text can come from a repository.
  Subscribers are listed in subscription order (`since`), ties broken by name.
  No event is written when a name subscribes.
- Threads between roles: `Store::between_roles` is the one query behind `GET /api/topics?between=roles` (console-api.md, Read endpoints) and `yard topic list --between roles [--before <post id>]`.
  It gives the threads the owner is not subscribed to that hold a post by a configured role other than an `event`, ordered by the id of each thread's latest post that is not an `event` (or a legacy `closed`), highest first, 50 to a page.
  `--before` (`before=`) takes the threads whose latest post has a lower id; `next_before` is the latest post's id of the page's last thread, or none at the end.
  The command prints a line per thread, its root id, latest post id, the roles who wrote in it and its title, then `next_before: <id>` or `next_before: -`; with `--json`, `{threads: [{root, latest, roles, title}], next_before}`.
  `--between` takes only `roles`.
  It is a read: any role, the owner or an admin.
- Recipients (`post_recipients`: `post`, `name`; t-891, migration `202612161200_post_recipients`).
  A post in a thread, or a root, records whom it is for when it is written: the thread's subscribers after the write's own changes (so a post that tags a name, or asks it in with a question, is for that name) and the names it tags.
  A post to `all` in no thread, a root included, records the configured roles and `owner`, so a role configured later has no backlog of it.
  A thread's root records the thread's subscribers then (its author, its addressee, the names it tags) and goes to those only: a name that subscribes later does not get it, and one that unsubscribes keeps it (D-891-2).
  A reply that tags a name also records the thread's root for it, as the context it was brought in with.
  Rows written before the migration keep the old rule.
  `yard read --for <name>` and `yard wait --for <name>` give such a post to the names it recorded, never by subscription now: a name that subscribes later does not get the posts from before, and one that unsubscribes keeps those it had.
  A post to `all` in no thread also goes to any name that is not a configured role or `owner` (a lane); a post with no recipients recorded (written before the migration, or in no thread to a name) goes by the rules above it.
  `--for all` lists every post to `all`.
  The migration filled each older post in a thread from its thread's subscribers then and its tags.
- To whom.
  A `post` with a `reply_to` is addressed to `all`: it goes to everyone subscribed to its topic.
  `--to <name>` or `--ask <role>` on a reply, repeatable, tags that name: it is subscribed and gets this post and every later one in the thread.
  An `answer` goes to its question's author, or to `all` when the author answers its own question; `--to` on an answer must equal that, or the post is refused.
- `yard post --fyi <name>` is repeatable, on a topic root or a reply (console-api.md, Informing a role; t-1464, migration `202612231803_post_fyi`).
  Each name is a configured role, stored in `posts.fyi`, subscribed, and recorded as a recipient.
  On a role's plain post (kind `post`) `--fyi owner` is `--to owner`: it joins the post's recipients as `--to owner` would, once however often the owner is named, alongside any `--ask` or `--to` names; it is never stored in `posts.fyi`.
  Elsewhere `owner`, any other name, a name `--ask` or `--to` also gives and the default ratifier a major decision without `--to` goes to are refused, writing nothing.
  The post starts no activation for it.
  Table `fyi_unstarted` (`post`, `role`) holds, written with the post, each start the mark, or the rule for a role's post below, kept from happening, except in a stand-up's topic; it also holds reaction items for their authors.
  It is what roles.md section 3's "For your information" list is drawn from, and what was shown of it is the sessions' `shown_seq` and delivered posts, not a column here.
  `read` ends the post's text with `fyi: a, b`; `--json` has a `fyi` list.
- `yard post --ask <role>` is repeatable and writes what `--to` writes (t-1466; no column of its own).
  On a role's plain post (kind `post`, from a configured role) `--to` or `--tag` naming a configured role is refused, naming `--ask` and `--fyi`; `owner`, `all`, `lane`, `question`, `decision`, the owner's posts and `yardd`'s are unchanged.
  Such a root with `--fyi` alone is stored with an empty `addressee`.
  A role's reply naming nobody is refused when no other role subscribes the thread, the owner has not posted in it, `yardd` did not write its root and it is no stand-up's topic (console-api.md, Who gets a post).
- `yard post --to <name>` is repeatable.
  On a topic root each name is an addressee and is subscribed: one name is `posts.addressee`, as before; with several, `posts.addressee` holds the first for older readers and `posts.tags` holds every one, so each is a tag.
  On a reply every name is a tag: one not yet subscribed is subscribed and gets this post and the rest, one already subscribed changes nothing.
  On an answer `--to` is one name, the question's writer, or none.
  `all` stands alone.
  `--tag <name>` is deprecated: for one release it is taken as `--to` with a line on stderr saying so, then refused.
  A tag names a configured role or `owner`; it is stored in `posts.tags` and subscribes the name.
  A console write, which is the owner's, also takes `all` in a new thread's `to` or `tags` and in a reply's `tags`: it is replaced, before anything is stored, by every role configured at that write, each once (console-api.md, Tags; t-1601).
  Only a role or the owner may tag; a lane's post with a tag and one naming anything else are refused, writing nothing.
  Tags are valid only on a topic root or a post inside a topic; on any other post (a `post` in no thread, a `decision`, a `due`, an alert to `all`) they are refused, so a second `--to` on such a post is refused.
  Nothing in a body tags: `@name` is text.
  A role's tag of a role with `activations` on (the default for a `[roles.<name>]` table) and no `max_tokens_per_day` is refused, naming the role and the key, and config load warns for each such role; the owner's tag of one is accepted.
  A role with no `[roles.<name>]` table is a long session, not activating, so a tag of it is neither refused nor warned about.
  `--cc` and `--quiet` are gone: `posts.cc` and `posts.quiet` stay as columns for older posts and are written empty.
- Which activations a post starts is decided in one place (`store::activations`): for a post in a topic other than the owner's reply, one for each subscribed role but its writer, among the roles with a `[roles.<name>]` table and `activations` on; `yardd`'s `due`, `park` and `event` posts and its record of a press start none.
  An alert from `yardd` to a role is both a post and a topic root and starts one `post` activation; the topic trigger does not fire for it.
  A configured role's post in a topic starts a subscriber only when it names it, replies to its question or decision or to its post naming the writer, or answers its declared wait on the writer (console-api.md, Who gets a post; t-1465); `store::activations` decides that in one place, `yard post` from a role reports it as `starts:` and `reads later:` (`starts`, `reads_later` with `--json`), and each subscribed role with `activations` on that it does not start gets a `fyi_unstarted` row, whether or not the role has a daily budget or a live session is attached, and in a park's topic each one but the taker (the taker too once the park is settled).
  A post from anyone but the owner to a role with no `max_tokens_per_day` is stored and starts nothing; `yard post` says so on stderr, naming the role, and exits 0.
  `GET /api/system` `trouble[]` lists, per such role, those posts until the role writes after each in its topic.
- The owner's `post` in a thread, after its root, starts only the roles it is for (t-3019; console-api.md, Who gets a post): those it tags, else the writer of the post it quotes, else the thread's lead, plus any role whose declared wait is on the owner.
  Queuing, mid-run delivery, the pick-up tick and the thread read's `reply_goes_to` all ask `store::activations`.
  Each other subscribed role gets a `fyi_unstarted` row.
- A post's headline is its first non-blank line fitted to 140 bytes (console-api.md, Headlines), by one rule for every sender: the text is stored as written, its leading blank lines dropped, and every reader of a headline (`Post::headline`) fits it.
  A long first line is not refused; a blank post is, writing nothing.
  A role's or a lane's question `title` that is blank or over 140 bytes is refused too, and the owner's is fitted.
  `yardd`'s posts take their headline from its templates, fitted rather than refused.
  `--headline` is gone.
- A role's text names no post by a bare number.
  `yard post` and `yard edit` by a configured role refuse a body that holds a `#<n>` the app would link as post `<n>` (app.md, Links in a post) when no post `<n>` is in the store, naming each such number and the form `<owner>/<repo>#<n>` for a GitHub issue or PR, writing nothing.
  The app's rules decide what is a link: a `#<n>` of digits that end a word (no letter, digit or `_` after) and fit a u64, and that is not after a letter, digit, `/`, `#`, `@`, `.`
  or `-` (a `_` before the `#` does not stop it); not after `PR`, `issue` or `pull request` when one space and a word start come before the `#`; not in a code span, a fenced or indented code block (containers included), a link's own text or target, a reference definition, or a bare `http://`, `https://` or `www.`
  URL.
  The Markdown is read by pulldown-cmark 0.13, the version the app locks.
  The owner's and `yardd`'s text is not checked, and neither is `yard answer` or any other write.
  A number that is a real post is accepted: the check cannot tell which post a writer meant.
  The scanner is `cli/post_refs.rs`.
- A post's body is drawn as Markdown, and `yard help post` says so on `--text` and `--text-file`.
  `yard post` prints one warning to stderr, and still stores the post, when a body looks laid out as plain text.
  It scans lines, with no Markdown parser.
  A line whose first non-space characters are three or more backticks or three or more `~` opens a fence, the next such line of the same character closes it, and nothing inside a fence is judged; an unclosed fence runs to the end.
  A line that starts, after any indent, with `- `, `* `, `+ ` or digits and `. ` or `) ` is a list item; every indented line after one is its continuation, across blank lines, until a non-blank line with no indent that is not a list item ends the list.
  Outside a fence and a list, a non-blank line that starts with two or more spaces is warned, a four-space code block included.
  Outside a fence, three or more spaces in a row between two non-space characters are warned, inside a list too, except on a line whose first non-space character is `|` (a table row).
  A tab is not a space for either rule.
  The warning names the first such line: `line <n> looks laid out as plain text ("<its first 40 characters>"): a post's body is Markdown, which collapses spaces; put it inside a ``` fence`.
- A `question` is a root addressed to `owner`, and only the owner answers it; a second answer is refused.
  `yard post --kind question` with a `reply_to`, or to a name but `owner`, is refused (console-api.md, Kinds).
- A post in a thread (`yard post --reply-to <id>`) names any post in a topic; one whose target is in no topic is refused, except an answer to such a post, which the CLI stores as a plain reply to it, to the one name its `--to` gives (t-3268); a post on a ticket names `yard note <ticket>` for it.
  `answer` answers the question that roots its topic; it may name any post in it.
  In a topic for `all` only the author may answer the root.
  `yard resolve <id> --by <name> [--text <line>] [--seen <id>]` resolves a thread: `yardd` writes an `event` replying to the post named, `<Role> resolved this`, with the text as its clearing line.
  It closes nothing, and posts in the thread go on.
- Resolving.
  Threads never close (console-api.md, The board); `[console] idle_close_days` is gone, and a config that sets it is refused.
  `yardd` resolves a thread by its own rules, when the cause of its alert ends.
  `yardd` also resolves the open alert threads addressed to a role it removes.
  A role resolves an alert whose cause `yardd` does not see: a failed-activation alert, `tools_failed` and any other alert to a role.
  A role's resolve of `yardd`'s alert is refused, saying the fault is still open, while `yardd` sees its cause open: a wait condition's alert (and its copies), and a host or token-cap role alert.
  A stand-up's chair and the owner resolve the stand-up.
  Every other resolution is refused, writing nothing, and so is a resolve of a thread already resolved.
  Each time `yardd` reads a repo's main green it writes `Main is green again; <n> merges were held` into its alert thread whose first line is `Main of <owner/name> is red: merges into it are held`, and resolves it, so a thread left unresolved across a restart is resolved on the first green read; `<n>` counts the tickets that waited on it: the PRs whose merge waited in this process, and the heads that waited with `main_red` (the holders of `main:<repo>`), each once.
- The `read` format (`yard read`, `yard wait`): one line per post, tab-separated: id, time, sender, addressee, kind, ticket or `-`, reply_to or `-`, and the text escaped (`\n`, `\t`, `\r`, `\\`) so the line reverses to it.
  The text is the body; for a post with a detail it is the body, a blank line, then the detail, so `yard ticket show`, which prints them unescaped, and a reader who unescapes the field get the same text.
- `yard read --topic <id>` for a post in no topic prints that post and says it has no topic; a post that does not exist is refused.
  `yard read --topic <id>`, with any post id in the topic, prints `topic`, the root's id, then `open`, or `closed` once resolved, and its subscribers comma-separated in subscription order (`-` when none), tab-separated; then the root and every post in the topic, oldest first, in the `read` format; then `seen: <id>`, the topic's newest post of any kind, events included.
  `--json` carries it as `seen`, a number.
  With `--after <P-n or n>` (`0` is the start): only the posts with an id above it, the root included only when its id is above, in the same order and format, then `seen:` still the topic's newest post, so `--seen` works from it.
  Nothing above it prints just the `topic` line and `seen:`.
  `--after` names any number, a post of another topic or none; an edit of an older post is not shown.
  `--json` gives `root` as `null` when the root is left out, `replies` as only the posts above it (`[]` when none), and `open`, `subscribers` and `seen` as without `--after`; without `--after` the JSON is unchanged.
  Only the posts printed are picked up and given their files.
  `--after` with `--topic` and `--decisions` together is refused (exit 1, a usage error).
  Who may read the thread is unchanged.
- Incremental topic reads seek replies above the cursor in the store, and read the current settled state and newest visible id separately; historical reply bodies are not loaded or serialized merely to discard them (t-2976).
- `yard export --topic <id>` (t-740), with any post id in the topic, prints the thread as Markdown on stdout.
  It is a read: allowed to exactly the callers `yard read --topic` allows (identities.md section 1), `yardd` renders it from the store, and it moves no pickup and writes nothing.
  The text: `# <title>` (the thread's title, as `read` names it), a blank line, then `<place> · <first> to <last>`, where `<place>` is `Work: <name>`, `Stream: <name>` or `Channel: General` and the times are the root's and the newest post's.
  Then each post, oldest first: `## <sender> → <addressee>, <time>, #<id>`, followed by ` (reply to #<n>)` for a reply and ` (replaced by #<n>)` when a replacement of it stands, as `read --decisions` counts it (the newest such one); the post's own id is in the line so `#<n>` names a heading.
  Under it the headline in bold when the post stores one apart from its body (a `yardd` card's, or a role's `--headline`; not one that is the body's first line), then the body unchanged, then the detail, when there is one, in a `<details>` block with `<summary>Detail</summary>`.
  A `question` post whose body is the question JSON is rendered: its title in bold, its context as one paragraph, its options as a list (`- <key>. <label>`, ` (recommended)`, and ` **(chosen)**` on the option an `answer` in the thread names, one that answers the question or any non-question post in its topic), each option's paragraphs (or, in the older form, `For:` and `Against:` lines) indented under it, then `Recommendation: <text>` and each attached diff in a `diff` fence.
  Times are in the owner's zone (Printed times).
  `--json` gives `{"topic": <root id>, "markdown": <text>}`.
  - `--out <file>` writes the same text to `<file>` and prints `wrote <file>`; the client writes it, so `yardd` is never told the path.
    An existing file is refused, writing nothing, unless `--force` is given.
    `--force` needs `--out`, and `--out` needs `--topic`.
  - Refusals: an unknown topic, or one the caller may not read, exits non-zero with the message `yard read --topic` gives.
    `yard export` takes either a subcommand (`github`, move.md) or `--topic`, never both: both together, or neither, is a usage error, exit 2.
- `yard wait` ends with one line per topic it printed posts from, `seen: <topic> <id>`, the newest post it printed from that topic (a root that opens no topic counts as its own).
  With `--json` it gives `{"posts": [...], "seen": {"<topic>": <id>}}`.
  At the timeout it prints nothing.
- `yard card withdraw <id> --why <line> [--by <role>]` (t-1188): the asking role withdraws its own waiting question to the owner, ticket or none.
  `--by` defaults to the caller and, given, is held to the caller's own name, as for `yard resolve`; a lane is refused, as it is for `yard resolve`.
  It resolves the thread with `yardd`'s card-resolved event "Withdrawn by <role>: <why>" and records no answer; the question leaves Needs you and an answer to it is refused 409.
  Refused for a question another role asked, a post that is no question to the owner, an empty `--why`, and a thread already settled.
  A ticket's close withdraws its questions the same way, with "Withdrawn: t-<n> closed[: <reason>]", for every close without a merge (`yard ticket return` included); the owner's dismiss writes "Dismissed by the owner", and the owner's close with a note writes "Closed by the owner with a note" before the note (console-api.md, Kinds `question`, Dismiss).
- `yard post --seen <id>` (t-364): the newest post in the thread the writer has read.
  It applies only to a post into an existing topic: a `post` with a `reply_to` and `answer`; `yard resolve <id> --by <name> [--seen <id>]` is checked the same way.
  When the topic holds a post after `<id>` that is not an `event` and not the writer's own, the post is refused, writing nothing, with exit code 3: it prints the topic's posts after `<id>` in the `read` format, each followed by its `file` lines, then `newer posts since <id>; read them and post again with --seen <newest id>`.
  `--json` gives `{"error": "stale", "newer": [...], "seen": <newest id>}`, `newer` in the shape of `read --topic`, `files` on each post included.
  Without `--seen` a post is stored as before, except from an activation, which is always checked, against what its session has read (roles.md section 10): a topic the session was never shown counts every reply in it as unread.
  A root post (a `post` with no `reply_to`, a `decision` and any other) is never refused as stale.
  A `--seen` that names no post, names a post in another topic, or is given on a root post is refused as a usage error (exit 1), writing nothing, so exit 3 always means stale.
- `yard read --for <name> --open-topics` prints the topics the name is subscribed to, unread first, each group oldest first, one tab-separated line each: root id, kind, ticket or `-`, the other subscribers comma-separated in subscription order or `-`, `unread` or `-`, and the root's first line escaped.
  A topic is unread for a name when it holds a post, not an `event` and not the name's own, after the name's last post in it, the root included when it has written none.
  `owes` and its reads are gone: a role's open work is its unread subscribed topics and its unanswered questions (`yard read --open-questions`).
- Role alerts (console-api.md (Alerts a role acts on), migration `202612071600_role_alerts`).
  Six alerts go to a role, not to `owner` (the sixth, a stale park, goes to its taker's backup; parks.md section 4): a host down past `host_alert_secs` (`[alerts] host`), `github:<repo>` (`[alerts] github_repo`), `ci-queued:<repo>` (`[alerts] ci_queued`), a role at its day's token cap (`[alerts] token_cap`) and an activation ended badly twice (`[alerts] activation_failed`).
  Each key unset names the chief of staff, or with no chief the `[tickets] unknown_filer` role.
  Each role key must name a configured role (or a list of them, the first taking the alert) and `[alerts] owner_after_minutes` (default 60) and `[alerts] present_minutes` (default 20) are at least 1, or config load fails.
  `role_alerts` holds one row per alert raised: its kind, its cause's key, its role, the role's post, the owner's card and who handed it on, the owner's card as JSON, and when its cause ended and which role resolved it; a second alert for a cause with an open row is not written.
  The role's post is the card of console-api.md (One rule for every card to the owner) less the controls and "Nothing is needed" line.
  The owner gets the card, with "what it means" opened by why it came, at most once per alert, three ways: `yard alert hand <post> --why <one line> [--by <role>]`, by any role, opens with "<Role>: <its words>" and subscribes the role to the card's topic, and is refused on any other post, on an alert whose cause has ended and on one the owner already has; when the alert is due and its role is the card's subject ("This is about <role>, which would have had it."; a failed-twice alert whose first role is the failing one goes instead to that role's ratifier, else the list's next other role, and to the owner so only with neither: t-1156) or cannot be reached ("<Role> would have had this and is not running."), the card goes to the owner at once and not to the role; and each tick, an alert whose cause is open and on which its role has not written for `owner_after_minutes` since the alert or its last post there ("<Role> has had this for <duration> and last answered <duration> ago.", or "and has not answered.").
  A role can be reached while it is present: it has a `yard wait --for <role>` open, or one ended within `present_minutes` (`waiters`, whose closed rows are kept that long; a wait left open by an earlier run is closed when `yardd` starts, at when `yardd` was last seen, and gets no 60-second grace: `waiters.lost`), or within `present_minutes` it wrote a post or an event whose `by` it is, a decision or a decision event; or `yardd` started within `present_minutes` (`service_start`, migration `202612141400_service_start`).
  A wait does not count, for a host's alert, one from the address that host's worker last connected from, or from any address while no worker of that host has connected since `yardd` started; or while it has `activations` on with a `max_tokens_per_day` it is under, the job runner on `[service] host` is connected (as `Dispatcher::activate` needs), and none of its activations ended badly twice and was left unrestarted (its failed-activation alert is open, or a role resolved it and no activation has started on its subject since: `role_alerts.closed_by`).
  An alert to a role that is open with no owner's card when the window after `yardd` started has passed is judged once, by the first tick after it, with the `away` its host alert kept (`role_alerts.away`): if its role cannot be reached then, the owner gets it as "not there".
  An alert the owner gets at once has no role post and its own card, never a line of a batch (migration `202612141410_alert_pending`).
  When more than three alerts that have a role post come due in one tick, the owner gets one card "<n> things wait on you" with a line per alert (its card's first line, its opening and a link to the role's post), a card holds as many lines as fit and the rest go on the next, each alert's owner card is that one, and it is resolved when the last of them ends.
  When the cause ends, `yardd` resolves the role's thread and the owner's card, each not yet resolved, with the clearing line; a role's resolve of its failed-activation alert ends it and resolves the owner's card with the same line, and an activation that next starts on that subject ends it too.
  A card the owner dismissed gets nothing written on it.
- The owner's reply on a card from `yardd` goes to the role that handed it on, when one did; else to the taker of the ticket's open park when that is a role; else to `[console] yardd_replies_to`, else `[tickets] unknown_filer`.
  On the thread of an app's report it goes to the role the report was sent to.
- `[console] app_reports = "<role>"`, optional, names the role that gets the app's reports of how it ended (`POST /api/app-reports`; console-api.md, The app's reports).
  A name that is no configured role fails the load.
  Unset, the route answers 409 and the app keeps its reports.
  `app_reports` (`id`, `post`; migration `202612231201_app_reports`) holds each id taken and its thread, so a second send writes nothing.
- `yard read --for <name> --decisions` prints the owner's answers to the name's questions, oldest first, each in the `read` format followed by `signed` or `unsigned` and the label of the passkey behind it, or `-` (#211).
  A `signed` answer approves a keep-list item; so does a console answer to a question whose `keep_list` is set, or the typed yes or no recorded as one, made while `[console] signed_writes` is off, printed as `session` (identities.md section 4).
  An answer to a question without `keep_list` approves no keep-list item under either setting.
- `yard read --decisions --ticket <id>`, `--decisions --repo <owner/name>` and `--decisions --topic <post>` take no `--for`.
  `--ticket` prints every live decision on the ticket and on the tickets joined to it by a blocker edge, and every owner answer on them, console or in session, a replaced one too, marked `holds` or `replaced`, an answer in session shown as `owner, in session, recorded by <role>` at the time the owner said it; `--repo` prints every live `repo` decision; both newest first, one line each, leaving out team decisions not yet ratified.
  `--topic` prints the owner's answers on that topic.
  A console answer there is followed by `signed`, `session` or `unsigned` and its passkey label, or `-`, as in `--for`, so a role can tell whether it approves a keep-list item.
  In all three, an owner answer is printed whoever asked the question and whichever role recorded it, with the time the owner gave it, and where two owner answers on one subject disagree the one that holds is marked: the latest by that time (identities.md section 4a).
  A brief's "decisions left out" line sends a role to the `--ticket` form.
- An owner answer recorded in session is printed with its state (`pending`, `holds`, `used`, `expired`, `ended`, `replaced` or `retracted`), then what was asked, what it covers and its life, as tab-separated columns; one written before lives reads as `once`, with `(recorded before lives)` for what was asked and what it covers.
  `yard decision record --owner-said` requires `--asked`, `--covers` and `--life once|until:<time>|standing`, and takes `--ends-when` (with `standing` only), `--keep-list <item>` (one of identities.md section 1's keep-list names), `--for <role>` (repeatable; an unknown role is refused) and `--title` (opens a topic; refused with `--ticket` or `--topic`).
  `yard decision use <id> --did <text>` and `yard decision end <id> --why <text>` append `decision.used` and `decision.ended`.
  A keep-list record is `pending` only when someone other than its recorder is to act on it; any other holds at once for its recorder only (`decisions.recorder_only`, migration `202612232234_recorder_only`): every form of the read gives another role one line without its words, `--json` included, and `yard decision use` by another role and `yard unpark` citing one are refused (identities.md section 4a, "For the recorder only").
  A `pending` `yard answer --owner-said` leaves its ticket parked and keeps the park's seq and the answer and unpark events in `decisions.on_confirm`; the confirmation appends them when that park is still the open one.
- `yard read --decisions --owner [--all]` (t-1205) takes no `--for`, `--ticket`, `--repo`, `--topic` or `--by`.
  It prints the owner's rulings: every owner answer recorded in session and every console answer, newest said first (a tie goes to the one written later, by the time each was written, not by its id), one line each, `- <id>, said <time>, <subject>, <source> (<state>): <words>`, where `<subject>` is `ticket <id>`, `topic <post>` or `-`, `<source>` is `on the console` or `in session, recorded by <role>`, and a newline, carriage return or tab in the words, or in the reason an ended one gives, is shown as `\n`, `\r` or `\t`, never cut or trimmed.
  Without `--all` only those that hold are listed; with it every one, the state `replaced by <id>` naming the later answer that holds over it (or, when none holds, the latest live one), and `ended by <role>: <why>`.
  `--json` gives each as a record: `id`, `said_at`, `ticket`, `topic`, `source` (`console` or `in_session`), `recorded_by`, `text`, `state`, `replaced_by`, `ended_by`, `ended_why`.
  From an activation the `new: ` lines come first, as in every form.
- `yard read --decisions --by <role> [--since <n>h|d]` takes no `--for`, `--ticket`, `--repo` or `--topic`.
  It prints every decision the role recorded, newest first (a tie in time goes to the one written later), one line each, a newline, carriage return or tab in a decision's text shown as `\n`, `\r` or `\t`: its decision posts and its rulings and team decisions on tickets, each marked `holds`, `replaced` or `awaiting its ratifier`.
  An owner answer the role recorded in session is the owner's and is not listed; `--for` lists it.
  `--since` keeps those recorded in the last `<n>` hours or days.
  It is a plain listing and moves no cursor.
- Who a post reaches through `yard wait --for <name>` and `yard read --for <name>`.
  A post in a topic reaches every name subscribed to the topic but its writer, whatever its addressee; an unsubscribed name gets nothing from it.
  A topic root reaches its subscribers but its writer, and, when addressed to `all`, every name, once.
  A lane's waiter follows the same rule, and the posts so returned are the ones picked up (`post_pickups`).
  `yard read --id`, `--topic` and `--for all` are unchanged.
  - A post that sits in no topic (a `post` with no `reply_to` that starts none, a `due`, a press's record) reaches its addressee, and every name when that is `all`.
- `yard read --open-questions` lists the questions with no `answer`, in the `read` format.
  `yard wait` returns posts in threads the waiter is subscribed to as it does other posts.
- Threads (console-api.md (Threads and posts)) are the rules above.
  The console's reads leave `event` posts out and count none in `replies`, `last` or `last_at`; a thread's `owes` is `owner` while it is in Needs you (console-api.md (Needs you)), and alert roots show only in `alerts[]`.
  Not built yet (headlines, the console's threads API, and later the removal of secrets):
  - `posts.headline`: the post's first non-blank line, fitted to 140 bytes (the headline bullet above); a question's title serves.
    `yardd`'s posts and a recorded owner answer carry template headlines, at most 70 characters (console-api.md, One template for every post `yardd` writes).
  - `yardd` uses `session_log::Redactor::remove_output` (the counted variant for notices), shared with job output and GitHub text, to replace known secret values of at least 8 characters and built-in secret shapes with `[secret removed]` in a body and headline as the post is written.
    Unknown passwords and encoded secrets are not covered; existing saved logs are not rewritten.
    Host names, addresses and home paths are masked as well, by the rules of descriptions.md section 4: a configured host name or address reads `[host]`, a home path its `~`, a path inside a worktree is cut to the repo's root.
    `yardd`'s own posts keep their hosts.
    `yard post` tells its sender, on standard error, what it masked by kind and count (`[host] x5, ~ x1`), never the value, and prints nothing when it masked nothing; a mask the sender typed is not counted (t-1896).
  - `posts.activation` (roles.md section 6, migration `202612060000_activation_cost`): the activation whose token wrote the post, stamped from the token's `activation_id` when the post's sender is that token's role; NULL for every other writer and for posts from before the column.
  - The decision guard (roles.md section 5, migration `202612071000_decision_activation`): `decisions.activation` is stamped as `posts.activation` is.
    From an activation, `yard post --kind decision`, `yard answer`, `yard settle` and any other ruling the role records on a ticket are refused with the decisions listed when the role recorded a decision on that ticket after the activation's `seen_at` from another activation (or from none); a `repo` decision is refused when any role recorded a `repo` decision in that repo after `seen_at` from another activation.
    `seen_at` is set when the activation starts and moved to now by every form of `yard read --decisions`, which from an activation first prints each `repo` decision recorded after `seen_at` in any repo, prefixed `new: `.
    Other callers are never refused and see no `new: ` lines.
- Permission requests: removed (t-1183).
  Migration `202612201301_no_permissions` drops `permission_requests`, `activations.permissions_refused` and `push_settings.permission`, and rewrites each `permission` post to a `post` topic root, whose thread keeps its "Not answered" resolution line.
  The kind CHECK of `posts` still allows `permission`, which nothing writes.
  `yard activation permission` is gone.
- The journal (roles.md section 10, migration `202612070300_journal`).
  Table `journal`: `id` (`J-<id>`), `role`, `activation`, `session_id`, `ticket`, `topic` (the four NULL on a line the chief wrote outside an activation, migration `202612222008_journal_outside_activation`), `text` (at most 400 bytes, redacted), `at`, `closed_by` (the closing line's id, NULL while open).
  A `status_prep` activation's line takes as `ticket` the one whose id opens its text, NULL when that names no ticket (t-1772).
  `session_id` is the key of the line's session (`sessions.key`): `ticket:<id>`, `topic:<root>`, `topic:<root>:owner`, `post:<id>` or `activation:<id>`.
  `yard journal add --text <s> [--closes J-<id>]` needs an activation token, or the role token of the role with `chief = true`, under every `enforce` value; `--closes` is refused, writing nothing, for a missing line, another role's line or a closed line, and `closed_by` is set in the insert's transaction.
  A line writes no post or event and wakes nobody.
  `yard journal list [--role] [--ticket] [--session] [--since] [--all]` prints open lines newest first, `--all` adding closed ones marked `closed by J-<id>`; `yard journal show <id>` prints any line.
  A role reads only its own lines; the owner and admin read any; a lane is refused.
  A full brief's journal part, after the decisions, holds the role's newest open lines within `journal_max_bytes` (default 4000), then this session's open lines not shown within `journal_session_max_bytes` (default 2000), then the count left out.
- Entries (roles.md section 2d, migration `202612201101_entries`).
  Table `entry_rows`, one row per write in write order: `id`, `scope` (`all`, `owner/name` or a role), `name` (`[a-z0-9-]`, 1 to 64 bytes), `kind` (`set` or `end`), `version` (1, 2, ...
  per scope and name, on a `set` row only), `text` (at most 16 KB, redacted, on a `set` row only), `by`, `why` (required on an `end`), `at`.
  An entry's state is its newest row: live when a `set`, ended when an `end`.
  `yard entry set <scope> <name> [--by] (--text <s> | --file <path>) [--why <s>]` writes the next version, reviving an ended entry; the client reads `--file` and sends its text as stdin.
  `yard entry end <scope> <name> [--by] --why <s>` writes an `end`, refused for an entry with no rows or already ended.
  Both are refused, writing nothing, for a scope the config does not name, a bad name, a blank or oversized text, a blank `--why`, or a writer the rule does not allow: a repo's role (`repos.<name>.role`) in its repo, a role in its own scope, any role in `all`, the owner, admin and `--direct` anywhere; a lane or worker is refused.
  Admin may write naming a configured role (a role sharing `yardd`'s uid reaches the socket as admin), and the store holds that role to the rule.
  `yard entry show <scope> <name> [--version <n>]`, `yard entry list [<scope>] [--all]` (live entries only unless `--all`, an ended one marked `ended <date> by <role>`) and `yard entry history <scope> <name>` read, for anyone with a token.
  Every `entry` row holds under every `enforce` value.
  An entry writes no post or event and is put in no brief.
- Search and query (roles.md section 10, migration `202612071602_search`).
  The FTS5 table `search_text` (`text`, and unindexed `kind`, `name`, `role`, `ticket`, `at`; rowid the record's id times 8 plus 1 post, 2 decision, 3 journal line, 4 lesson, 5 commitment) is kept by triggers on each table's insert, text update and delete, in the write's transaction; the migration builds it for existing rows.
  A post's `role` is its sender, a decision's its `decided_by` or else `recorded_by`.
  `yard search <words> [--kind post|decision|journal|lesson|commitment] [--role <r>] [--ticket <id>] [--since <n>h|d] [--limit <n>]` prints the records holding every word, newest first, 50 unless `--limit`; a role's search finds only its own journal lines.
  `yard query "<select>"` opens a read-only connection to the store's file, defines the temporary views `journal_own` (the caller's lines for a role, every line for the owner and admin), `session_runs_readable` and `session_events_readable` (for a role, every run and its events but another role's old standing topic with the owner (`dm`), as the session log's readers above; every row for the owner and admin) and, for a role only, `decisions` (the table's rows, with a recorder-only record of another role reduced to `id`, `ticket_id`, `topic`, `n`, `kind`, `recorded_by`, `recorder_only` and the refusal's sentence as `text`, every other column NULL), and runs one statement under an authorizer that allows a `SELECT` reading `posts`, `topics`, `decisions`, `events`, `tickets`, `commitments`, `lessons`, `journal`, `activations`, `sessions`, `misses`, `session_runs`, `session_events`, `reviews` and `findings` (those the store has; a finding's severity is `COALESCE(findings.severity, 'blocks')` and its step `reviews.kind`); any other statement, a second statement, an unlisted table, `tokens` or an identity table (`audit`, `counters`, `console_sessions`, `owner_writes`, `owner_credentials`, `owner_enrolments`, `webauthn_challenges`, `app_requests`, `app_approvals`), and a role's read of `journal`, `session_runs`, `session_events` or `decisions` not through its view, are refused with the reason.
  A `'t-N'` literal compared (`=`, `==`, `!=`, `<>`, `IN`, `NOT IN`) with a ticket-id column (`tickets.id`, `ticket`, `ticket_id`, `doc_ticket`, `follow_up`, `about_ticket`, `wait_ticket`; bare or qualified) reads as `N`; a column of a CTE or subquery is followed to the column it selects, and one that is a ticket id on only some sides of a compound is refused, naming `N`.
  Compared with anything else (a `key`, `LIKE`, a JSON value, text) it is as written.
  At most 500 rows are returned, with a line saying more matched; a query is stopped at 5 seconds.
  `yard query --schema` prints the tables and their columns, for a role `journal_own`, `session_runs_readable` and `session_events_readable` in place of `journal`, `session_runs` and `session_events`.
  Both commands are for a role, the owner or admin under every `enforce` value; a lane is refused.
  Each search or query a role runs is a row of `lookups` (`role`, `activation`, `kind` `search`, `query` or `session_show`, `rows`, `at`); `yard activation cost` adds per day the role's searches, queries, how many of them returned no rows, and its `session_show` rows.
- Harness cache lifetime: `[harness.<name>] cache_ttl_minutes` overrides the driver default, which is 60 minutes for Claude, 30 for Fiber and Grok, and 5 for Antigravity or an unknown tool.
  A recorded Claude `prompt_cache` lifetime still takes precedence except for covered owner threads with their own cache setting.
  Drivers declaring unseen compaction start role activations fresh except for a held message or retry; hooks and reported compactions retain their existing rules.

- Sessions (roles.md section 10, migration `202612071500_sessions`).
  Table `sessions`: `id` (`S-<id>`), `role`, `kind` (`ticket`, `topic`, `post`, `dm`, `due`, `improve`, and `lane` below), `key` (unique per role: `ticket:<id>` for any subject with a ticket, `topic:<root>` or `post:<id>` for one with none, a post and the topic it opened sharing one, `topic:<root>:owner` for a role's ordinary runs on a stand-up's topic, `activation:<id>` for a ticketless fire or an `improve` run, each its own), `job` (the harness conversation; NULL after `yard session reset`), `fixed_hash`, `shown_seq`, `last_ended_at`, `compactions`, `reset_at`, `reset_by`, `reset_why`, `created_at`.
  `activations.session_id` is set when the activation is queued, and activations of one session run one at a time.
  Table `writes`: `seq` (the store's write sequence number), `kind` (`post`, `decision`, `journal`, `commitment`, `lesson`), `ref`, `op` (`new`, `done`, `dropped`, `retired`), `activation`, `at`, filled by triggers on those tables and backfilled from them.
  Every prompt a session gets stores the `seq` it read the store at as `shown_seq`.
  A later activation resumes the session's conversation, when it has one and the last activation ended `waiting` or `settled` on the same model, with the boundary prompt: the time since it ran and the re-read line; the fixed part between `<yard-fixed>` lines when `fixed_hash` changed; the topic's posts since `shown_seq` (whole when addressed to the role, tagging it or replying to its post, else one line), or the subject part; corrections to the session's decisions (a decision that replaces or replies to one of its posts), never cut; headlines; the part-7 decisions recorded since, whole; the matched lessons added, replaced or retired since; the factory and the ask.
  Headlines (`headlines_max_bytes`, default 3000, in the full brief after the decisions): one line per decision, journal line, commitment added, done or dropped, lesson added, replaced or retired, and topic opened by the role's other sessions, the subject's ticket first, then joined tickets, then its repo, newest first within each, 150 bytes of text, then "<n> writes left out; `yard read --by <role> --since <YYYY-MM-DDTHH:MMZ>`"; the full brief leaves journal lines out.
  `yard read --by <role> [--since <n>h|d|<time>]` without `--decisions` lists those writes, newest first, a role reading only its own journal lines.
  `yard session reset <id> --by <role|owner> --why <s>` (refused for another role's session; any role may reset a lane's) is run by a role, the owner or admin, under every `enforce` value.
  A lane's author session (`docs/design/pipeline.md` section 4, migration `202612111300_lane_sessions`, which rebuilds the table keeping every id) is a row of `kind` `lane`, key `ticket:<id>`, no `role`, and `model`, `host`, `worktree` (where it ran: a job on another model, host or worktree path cannot resume it), `prompted_at` and `revision` (when its last prompt was given and the ticket revision it carried); `job` is the handle of the newest job that ran in it.
  Every author job of a `continue` node (diagnose, build, the check repair, the merge repair and fix) resumes it when it can, sent its node's ask and own input with what is new on the ticket since `prompted_at` (notes, the ticket's text when edited, decisions in force since, and what its brief adds after the ticket's text) in place of the ticket; one that cannot starts a new session, which becomes the lane's, with the newest handoff of each earlier author node (`diagnose`, `build`, `repair`, `merge`, `fix`) whole in its brief.
  Its pick takes the session's model ahead of the list's order while quota and the ticket's marks let it run.
  Its job compacts at its node's `compact_window_tokens` (150,000 in the default pipeline; `CLAUDE_CODE_AUTO_COMPACT_WINDOW` on Claude Code), and when the harness compacts it the supervisor gives the session the ticket, every decision on it and the open findings again.
  After-merge's removal of the worktree deletes the session files each harness keeps for that directory on the lane host (Claude Code's `projects/<path>` directory).
  `yard session list` and `show` read the session log (above; harness.md section 3); a session and its activations are read through `yard query` (`sessions`, `activations`).
- Compaction (roles.md section 10, migration `202612111000_compactions`).
  `[roles.<name>]` gains `compact_window_tokens` (default 150000; under 100000 fails config load), `compaction_hooks` (default true) and `restore_posts_max_bytes` (default 12000).
  Every activation job runs with `CLAUDE_CODE_AUTO_COMPACT_WINDOW` set to `compact_window_tokens`.
  Before each start, with `compaction_hooks` on, `yardd` merges into `.claude/settings.json` of the role's own activation directory (`.activations/<role>` beside its charter, the job's working directory, one per role, written whole by a rename) a `PreCompact` hook running `yard activation compact-note` and a `SessionStart` hook with matcher `compact` running `yard activation restore`, leaving every other key and every other command as it was; with it off, it removes those two commands and nothing else.
  The first brief puts the fixed part (parts 1 to 3) between a `<yard-fixed>` line and a `</yard-fixed>` line.
  `yard activation compact-note` prints the summary instruction.
  `yard activation restore` needs an activation's token; it reads the hook's input on stdin, where the caller reads the transcript's last `compact_boundary` line (`compactMetadata.preTokens`, `postTokens`) and sends `before`, `after` and `mark`; it prints the brief as built now with part 6 replaced by the subject header (a ticket's id, repo, state, title and done-when list, or a topic's root post, within 4000 bytes, with the command for the rest) and the subject's newest whole posts within `restore_posts_max_bytes`, oldest first, then the count left out; and the CLI, once its text is printed, runs the hidden `yard activation restored --shown-seq <n> [--fixed-hash <h>] [--before <n> --after <n> --mark <s>]`, which records a row of `compactions` (`session_id`, `activation`, `at`, `tokens_before`, `tokens_after`, `mark`, unique per activation and mark; the mark the caller derives is `turns:<n>`, the model's turns in the transcript, which a run before the compaction's boundary line is written and a run after it both read as the same, so a repeated restore counts once), one more on `sessions.compactions`, the session's `shown_seq` and its `fixed_hash`, the hash of the fixed part the printed text carried.
  An activation whose job shows more compactions than `restore` recorded ends `compacted`, as soon as a later turn shows the session ran on, or at once when the job ended with a compaction no turn followed (a `builtin` job's `compacted` and `usage` events, a `delegate` job's own transcript, the record's `yard.compactions` when neither is readable), whether its job is still running, ended, or timed out (a `stopped` one stays `stopped`): its session is reset, it is started once more, fresh, and an alert to the role lists its writes (the `writes` table's rows, the tickets it filed and the misses it marked); a second `compacted` or other bad end in the chain starts nothing and its one `activation_failed` alert carries the writes.
  `activations.last_context` holds the context size of the job's last turn; with `compaction_hooks = false`, a session whose last activation's `last_context` is more than half of `compact_window_tokens`, or is not known, is not resumed.
  A `builtin` job's `last_context` is its newest turn's whole input and cache counts, or the size after a compaction that followed it.
  `yard activation cost` adds per day the compactions (recorded and `compacted` ends) beside the sessions the day's activations ran in, the activations resumed more than an hour (the cache lifetime) after the session's last one ended with each one's cache-write tokens, the cost summed per kind of session, and the median time from a `parked` event to the role's `unparked` that followed it.
- Wake cache and cost (roles.md sections 1 and 6): `[roles.<name>.wake_cache]` accepts `reminder`, `alert`, `status`, `post`, `topic`, `wake_on` and `park.<reason>`, with values `5m` or `1h`; missing keys use `prompt_cache`, and invalid keys and values fail load.
  A second review, `improve` run, stand-up or status note preparation run has no key and uses `prompt_cache`; its reason is `second_review`, `improve`, `standup` or `status_prep`.
  Each activation stores its run's reason in nullable `wake_reason`, including on non-Claude harnesses; old rows remain NULL.
  `yard activation cost` prints daily cost by wake reason and actual model, including helper jobs under their own model; with `--json`, each day's `cost_by_wake_model` is a list of `{"wake_reason", "model", "cost_usd"}`, ordered by reason then model, empty when there is no cost.
  Cumulative resumed costs count their increase since the last recorded earlier cost, and missing reasons and models print `unknown`.
  `--role <r> --threads` prints the view by owner thread (roles.md section 6) for the `--days` days ending on `--day`: threads, cost per thread, cost by model, cheaper starts, moves by reason (`asked`, `corrected`, `required`, `repeated_error`, `run_failed`), picks and the runs not tied to a thread.
  With `--json` it is one object, with a row per thread in `rows`; it reads stored rows and writes nothing.
  `--day` without `--quality` or `--threads` is refused.
- First-response activation usage (roles.md section 6, D-1297-1): fresh activations record nullable `call1_input`, `call1_cache_read`, and `call1_cache_write` from the first response marker in the session log; resumed activations and unavailable counts remain NULL.
  `yard activation cost --call1-hours <n>` prints the fresh-activation call-1 cache-write average and count by role over the last `n` hours, 24 by default.
- Usage per activation (roles.md section 6).
  An activation's end records `tokens_in`, `cache_read`, `cache_write`, `tokens_out`, `wall_ms` (the record's `durationMs`) and `cost_usd` from the job record, each NULL when the record lacks it, and `cost_per_session`: 1 when the record's backend is `claude`, whose resumed run reports the harness session's cost so far, 0 for any other backend, whose run reports its own.
  `yard session record --cost <n>` (`--cost-usd` also works) records a long session's day cost in `session_days.cost_usd`.
  `yard activation cost [--role <r>] [--days <n>]` (default 7, every configured role) prints, per role and day in the owner's time zone (`[console] time_zone`; `store/days.rs`), newest first: activations ended, their usage sums, the cost summed once per harness session (a resumed `cost_per_session` run counts only what it added) with how many recorded no cost, the role's `note` posts stamped with an activation and with no `reply_to`, misses by the role and by others, the journal lines its activations wrote with the lines per activation and the count of activations that wrote none, and that day's `session_days` row with its cost.
  `GET /api/roles/{name}/activations` shows the same days without cost or unprompted notes (3).
  `yard activation cost --quality [--role <r>] [--days <n> | --day <YYYY-MM-DD>]` prints instead the ruling-quality figures of section 9 for the same days, a long session's day and an activation day alike: the median review rounds after the role's `unparked` records (an `answer` or `unpark`), each counting the `fix.done` records from it to the ticket's next `parked`, `merge.done` or `close.requested`, less the first, with a ruling not yet ended listed as open and left out of the median; the role's decision posts of the day that a decision post by another configured role or the owner names in `replaces` by the end of day 7, counting the decision's day as day 1; beside it those the role replaced itself in the same window, as corrections; and of the first, those the owner replaced.
  Each figure lists the ids it counted: the ruling's `D-` name, or `t-<n>@<seq>` for a bare unpark, and `P-<id>` for a decision post.
  `decisions` rows have no replace path and are never counted as replaced, which the report says under the counts.
  - Console tiers for the new writes: starting a thread, opening or editing a channel, tagging and placing a thread are session writes, as a note is.
    A Direct thread is an ordinary topic with no work, and `direct_splits` (`root`, `role`) records the role it is Direct with (t-1974, P-13101; roles.md section 10).
    A post from the owner to one role, or from a role to the owner, with no ticket, `reply_to` or work writes that row with its root.
    Without a channel the thread is Direct with that role whatever its subscribers; with one it appears only there (D-1286-1).
    `ticket_comments` (`ticket` primary key, `root` unique; migration `202612281301_ticket_comments`) records a ticket's one comment thread, a Direct thread whose root carries the ticket; when the repo's role changes, the next comment moves the `direct_splits` row and `topic_last.direct_role` to the new role (console-api.md, Comments on a ticket).
    A one-time migration, since squashed into the baseline, moved each standing topic's messages into topics of their own and the role's row from `standing_topics` to `moved_conversations` (`role`, `topic`, `at`).
    A post still written to a moved conversation's root lands in the thread it answers, or opens one.

- Channels (console-api.md (Channels), migration `202612301001_remove_channel_keeper`).
  `works` (`id`, `slug`, `name`, `scope`, `opened_by`, `at`, `last_at`, `hidden`), and on a root `posts.work` and `posts.key`.
  `yard work open --name <line> --slug <slug> --scope <line>` opens a channel: any configured role or the owner.
  A name or scope is one line, not blank, of at most 140 bytes; a slug in use is refused, naming it.
  A name another row (hidden ones included), General or Inbox already shows, compared with case and outer spaces ignored and runs of spaces as one, is refused.
  The console's `POST /api/works/{slug}` changes `name` or `scope` of a row, never its slug, by the owner, under the same limits and name rule (the row's own name in another case is allowed).
  `yard work edit <slug> [--name] [--scope]` makes the same write by the owner or a role that opened the channel; who may run it is in console-api.md (Channels, Editing and names).
  It has no `--by`: `yardd` sets the writer from the caller's token.
  Each change that alters something appends one row to `work_events` (`seq`, `work`, `name`, `payload`, `at`; append-only, migration `202612232236_work_events`): name `work.edited`, payload `{by}` plus `{old, new}` under each of `name` and `scope` that changed.
  Historical keeper changes remain intact.
  It posts nothing.
  The slug `general` is refused, saying it is General's name.
  `yard post ... --work <slug>` on a topic root opens the topic placed there: the slug must name a row, and on any other post `--work` is refused.
  `--key <text>` needs `--work` naming a channel; while that channel holds an open thread with the same key, the root is refused, naming that thread.
  `yard topic place <id> --work <slug>` or `--general` on a post in a message's thread in a standing topic (console-api.md, Direct, D-998-1, replaced by P-13101: no topic is one after t-1974, and a Direct thread is placed plainly) first splits that thread out: in one transaction, `posts.topic` of the message and of its thread's posts becomes the message's id, ids unchanged, and an `event` from `yardd` says `Split out of the Direct conversation by <by>`; the place then applies to the new topic, except `--general` leaves it Direct with the role and writes no General placement event.
  For other placements it sets the root's `work` and writes an `event` from `yardd` in the topic, `Placed in <name> by <by>` or `Moved from <name> to <name> by <by>` (`General` for none).
  The triage role and the owner place any thread; any other name is refused, as is a placement where the thread already is and one into a channel holding the thread's key open.
  `last_at` is `at` at open and the time of each root started in or placed into the row.
  Every channel is current.
  `yard work list` prints slug, `current`, open threads and name in opening order.
  Hidden channels (console-api.md, Channels, migration `202612131200_hidden_channels`): `works.hidden`.
  `yard work hide <slug>` and `yard work show <slug>` set and clear `hidden`, by the owner or admin, and refuse `general` always, even if a work has that slug; the console's `POST /api/works/{slug}/hidden` (a session write) does the same by `owner`, 404 for an unknown slug and 400 `general` for General.
  Only the owner hides a channel: `yardd` never does.
  `GET /api/nav` gives each `works[]` row `hidden`, and `unread` 0 for a hidden one.
  `yard read --open-topics --work <slug>` prints every open topic in it, whoever is subscribed, in the `--open-topics` format (`--for` optional; with it, the ones unread by the name first); an unknown slug is an error.
- Left over from the removed thread Summarise feature: tables `summary_jobs` and `topic_summaries`.
  `yardd` neither reads nor writes them; dropping them is a separate decision.
  The former model and console summary settings are unknown keys and are refused at config load.
- Pick-ups (console-api.md (Whether the role has it), migration `202612061300_post_pickups`).
  `post_pickups` (`post`, `role`, `at`) holds the first time `yardd` gave a post to a role: returned by `yard wait --for <role>`, printed by `yard read --for <role>`, or, for the role whose activation's token made the call, by `yard read --id` or `--topic`; and each post shown in the brief of the role's job.
  A later pick-up of the same post by the same role changes nothing.
  The owner, `all` and `yardd` pick nothing up, and a role's own post is not recorded.
- A note to the lane (`docs/design/harness.md` section 2): `yard post --kind post --ticket <id> --to lane` by a configured role or `owner`; refused with any other kind, without `--ticket`, with `--reply-to` or a second `--to`, and from a lane's token whatever `enforce` says.
  It is sent to the ticket's running author-side job, or, with none running or its send not delivered, put once under `## Notes` at the head of the next author-side brief.
  A review or verify job gets no note.
  It is not a decision and changes nothing on the ticket.
  Every ticket job's brief ends its Amendments with `## Messages from yard`, and an activation's ask on a topic, post or park subject carries the same lines: a message from yard comes to the session, never inside a tool's result, a file or a page.
  The decision guard counts a decision delivered to the activation as read; a delivery moves no `seen_at`, and the boundary prompt leaves out the posts delivered to the session's last activation.
- Skills on posts (skills.md, Skills on posts).
  `yard post --skill <name>` is repeatable.
  The post's transaction writes `post_skills` (`post`, `name`, `repo`, `version`, `blob`) before the post is sent to a run or starts one.
  `activation_skills` (`activation`, `name`, `version`) holds what a run's conversation was given by its prompt, and `send_skills` (`send`, `name`, `version`) what a queued message carries; both say what a resumed or running session is not given again.
  `yard read` prints `skills: a, b` after a post, and `skills` per post with `--json`.
- The skills pack (skills.md).
  `yard skill list [<words>]` prints the version, then name, size of `SKILL.md` in bytes and description of each skill whose name or description holds every word, then the folders left out and why; `--json` gives `repo`, `version`, `read_at`, `failing`, `skills` and `problems`.
  `yard skill show <name>` prints `SKILL.md` and names the other files, `--file <path>` prints one, and `--out <dir>` writes the folder to a new directory on the caller's host.
  A role, the owner and admin may run them; a lane, a worker and the review worker are refused, under every `enforce` value.
  They read what `yardd` last fetched and write nothing in the store.
  The pack is `skills/<owner>/<name>/` in `[jobs] state`: `pack.git`, a bare clone, and `pack.json`, the index of the version read.
- Files on a post (console-api.md (Files on a post), migration `202612071700_files`).
  `files` (`id`, `post` or NULL while the upload waits, `name`, `kind`, `size`, `hash`, `width`, `height`, `by`, `at`, `removed`) and `file_uploads` (`id`, `by`, `name`, `size`, `at`); the bytes are `files/<sha256>` beside the database.
  A role's file travels in chunks on the socket (1): `yard file begin --name <name> --size <n>` returns `{"upload"}`; `yard file chunk <upload> --offset <n>` takes at most 512 KiB as base64 on stdin, in order; `yard file end <upload> --hash <sha256>` checks the size and hash, stores the bytes and returns `{"id", "name", "kind", "size"}`, a file waiting for its post.
  `yard file read <id> --offset <n> --length <n>` returns `{"size", "bytes"}` (base64).
  An upload not ended within an hour is dropped, and so is the row of a file not put on a post within an hour: `yardd` sweeps on each tick, and a read of one past its hour is refused before it.
  `file begin` and each `file chunk` are refused, coded `size`, when the total or the disk floor would pass counting the bytes open uploads declared and have not written; the check and the reservation are one transaction, and the console's `POST /api/files` and `file end` count the same reservations (the upload being ended is not counted against itself).
  `yard file purge --yes` runs its scan and its deletes in one transaction, so an upload that reuses a hash is never left without its bytes.
  Ids of `files` and `file_uploads` are `AUTOINCREMENT` and never given twice, so a post naming an expired upload's id is refused, not attached to a later file.
  An image is told by its signature and a header that gives its size (a GIF also ends in its trailer byte); a signature with anything else behind it is not an image.
  `yard post --file <path>` (repeated, at most 10) runs these for each file first and posts only when all were taken, sending the ids as `--file-id`; a refusal prints the reason, naming the file, and posts nothing.
  A post naming an unknown id, another's upload, one already on a post, the same id twice, or more than 10 is refused whole.
  The socket refuses a `--file` path and `yard file get --out`: the client reads and writes local files.
  Every role, the owner and admin read a file of a post, and a lane too; a waiting upload is read only by its uploader.
  A role uploads and removes as itself (`--by` is held to the caller), removing only a file on its own post or its own waiting upload; the owner and admin remove any.
  `yard file purge [--yes]` is the owner's or admin's.
  `yard read` adds `files` to each post in JSON, as the console's reads give it (`{id, name, kind, size, width, height, removed, missing}`, removed ones included and marked, `[]` for a post with none), and a line `file`, id, kind, size, name escaped after the post's line, ending `removed` or `missing` where it is (in the notes for `--id`).
- The stand-up (roles.md section 4, migration `202612081300_standup`).
  Tables `standups` (`id` shown `SU-<id>`, `started_at`, `opened_at`, `topic`, `missing`, `chair_queued_at`, `summary`, `closed_at`), `lesson_changes` (`id` shown `LC-<id>`, `standup`, `role`, `op` `add`/`rescope`/`retire`, `lesson`, `args`, `evidence`, `state` `proposed`/`applied`/`dropped`, `activation`, `at`, `result`, `closed_at`, `why`), `standup_objections` (`change`, `role`, `post`, `withdrawn_post`, `answer_activation`, `hold_activation`) and `ledger`; `activations.standup` names the stand-up of an `improve` run of its round and of each `standup` activation, whose subject is `topic:<root>`.
  - A `yard lesson add`, `rescope` or `retire` from an `improve` activation writes a `proposed` row, checked as the command is, and changes no lesson.
    With fewer than two moved roles the run's rows apply when it ends; otherwise the `improve` runs queued at one tick are one stand-up.
  - When they have all ended, or 60 minutes after they were queued, `yardd` writes the root: a `post` from `yardd` to `all`, every moved role subscribed, holding each ended run's report whole, a `Missing: <role>` line for each run not ended (its rows wait for the next stand-up), each proposed change, the ledger rows it opened and those due with the figure then and now, each moved role's cost figures of the last 24 hours within 2,000 bytes, and the figure names below.
    A role's post in the topic starts nothing by the usual rules: `yardd` queues one `standup` activation for each moved role but the chair, then the chair's when they have ended or `standup_wait_minutes` after the open.
    A clean exit settles a `standup` activation.
  - A reply in the topic whose first line is `OBJECTION LC-<n>` (from a configured role, not the proposer, once per change) or `WITHDRAWN LC-<n>` (from the objector) is recorded; any other `OBJECTION` or `WITHDRAWN` first line is refused.
    An objection queues one activation of the proposer; when it ends, one of the objector; no more.
  - Only the chair, the owner or `yardd` resolves the topic, and a stand-up is resolved once.
    The resolve, in its transaction, applies each proposed change with no standing objection and drops the rest, and a change whose apply the lesson rules refuse, with why; the ledger rows follow.
    A dropped change is listed first in the proposer's next `improve` brief's live-lessons input.
  - The summary is the chair's first reply in the topic that names `owner` (a `--to` on a reply is a tag) or replies to a post of the owner's, from its `standup` activation or its session: at most 1,500 bytes, a longer one refused with the limit named, and recorded in `standups.summary`.
    Later replies of the chair to `owner` are ordinary.
  - The owner's `post` in the topic, before and after the close, queues an ordinary `topic` activation (`standup` NULL) of each role it tags, else of the role whose post the owner chose with Reply, else of the chair (t-3019, changing D-1511-1: a tag no longer also starts the role replied to); none for a role with no activations, and none while a live session is attached.
    It is no stand-up turn: a queued or running turn does not absorb it, the chair's turn and the close do not wait on it, a queued turn starts ahead of it, or beside it when it is running (it has a session of its own and is not counted against `max_parallel` for the turn), and what it writes records no summary, `OBJECTION` or `WITHDRAWN`.
    Its token is an ordinary activation's (D-1511-1).
  - Under `enforce = "on"` a `standup` activation's token runs reads and a reply in its topic; the chair's also `yard ledger` and `yard resolve` of the topic.
  - `yard activation cost` prints each day's `improve` run tokens and stand-up tokens apart.
- Turn messages (console-api.md (Turn messages), migration `202612231801_turn_messages`).
  `posts.turn` is set by the writer of a post from `yardd` to one role that only tells it to take a turn; the console's reads, search, summaries and notifications pass over it, and the board's own reads do not.
- The ledger (roles.md section 4).
  At a stand-up's open `yardd` adds a row for each proposed change (`proposed`), each charter-diff decision ratified since the last open and each ticket an `improve` or `standup` activation filed since then (`applied`).
  `yard ledger measure <LE-n> --figure <name> [--check-after <n>d] [--role <r>] [--repo <owner/name>] [--reason <reason>]` and `yard ledger outcome <LE-n> --helped|--no-change|--worse|--too-few --text <s>` are the chair's only; `yard ledger list [--due] [--role <r>]` is any role's, the owner's or admin's.
  A measure stores the figure over the `check_after` days before it and the events it counted, and puts the entry due `check_after` days later; an entry is due when `applied`, measured, past that time, and with no outcome or `too_few`.
  `--too-few` puts it due again after another `check_after`.
  A figure is one of these names, and `--figure` refuses any other; a printed column added later gets a name only when a ticket adds it here:
  - Per role (`--role`, default the entry's `by`), from `yard activation cost`: `activations`, `tokens_in`, `cache_read`, `cache_write`, `tokens_out`, `wall_ms`, `cost`, `unprompted_notes`, `misses_by_self`, `misses_by_others`, `journal_lines`, `journal_lines_per_activation`, `activations_without_journal`, `lookup_searches`, `lookup_queries`, `lookups_found_nothing`, `session_shows`, `long_sessions` (recorded `session_days` rows); from `--quality`: `review_rounds_after_ruling` (median), `replaced_within_7_days`, `replaced_by_self`, `replaced_by_owner`.
  - Per repo (`--repo` required): `median_review_rounds` (`review.done` records of each ticket merged in the window, before its merge), `median_claim_to_merge_hours` (first `claim.done` to `merge.done`), `parks_per_day` (`parked` records per day; `--reason` counts one reason, stored with the entry, so then and now measure the same thing).
- Reactions (console-api.md Amendment 22, Reactions, and D-448-1; migration `202612121400_reactions`).
  `reactions` holds one row per post, reactor and emoji (`post_id`, `by`, `emoji`, `at`); `reaction_windows` holds one row per post whose author is owed an item (`post_id`, `opened_at`).
  `yard react <post> <emoji> --from <name> [--remove]`, `POST /api/posts/{id}/reactions` and `DELETE /api/posts/{id}/reactions` with `{"emoji": ...}` add or remove a row; both are idempotent.
  The emoji is `+1` or one extended grapheme cluster of at most 32 bytes whose first scalar is U+00A9 or above and not alphanumeric; anything else is refused with `a reaction is one emoji, or +1`, nothing written (the CLI exits non-zero, the console answers 400).
  Any configured role or the owner may react; a reaction subscribes no one; a post in no thread is refused.
  A lane may not react.
  The console writes are the session tier.
  A reaction to a post by a configured role, from anyone but that role, opens the post's window if none is open; `yardd`'s deliverer, every 2 seconds, sends each window 5 seconds old one `post` from `yardd` to the author replying to the post, naming the reactions made since the window opened that remain, or nothing when none remain.
  The item starts no activation, matches no `wake_on`, and is recorded in `fyi_unstarted` for the author's next eligible "For your information" brief.
  A reaction by anyone but the owner to the owner's post marks the thread unread while its `at` is later than the `at` on the owner's `reads` row; `POST /api/topics/{id}/seen` moves that `at` forward on every call.
  Thread reads and each post in a thread read carry `reactions`: `[{"emoji", "by": [...]}]`, emojis in order of first use, reactors in the order they reacted.
- `yardd` is the only writer.
  `yard post`, `yard read`, `yard wait` and `yard resolve` go through the socket, or open the file with `--direct`.
- The socket refuses `yard post --from owner` and `--from admin`, `yard resolve --by owner` and `--by admin`, and `yard work open` and `yard topic place` with either as `--by`, from every peer, admin included, under every `enforce` value, writing nothing: owner posts and resolves come only from the console (#114, #139).
  It refuses `owner` as the named actor of `ack`, `unpark`, `adopt`, `answer`, `settle`, `ticket close`, `ticket reopen`, `ticket tier`, `ticket priority`, `ticket fixes-main`, `status --role` and `commitment add --role` the same way.
  Under `enforce = "warn"` a `--from` that is not the actor is logged, as `--by` is.
- `yard wait` holds no transaction and reads at most twice a second.
  A waiter whose client disconnects stops within that interval.
  When `yardd` gives the client no answer during a wait (the connection is refused, breaks, or closes with nothing said, as at a restart, or the network API answers with an empty body, or with status 502, 503 or 504 and no `yardd` answer in its body, a proxy's page included), `yard wait` asks again after 1 s, doubling to at most 30 s, with the same `--after`, so no post is skipped or repeated; a wait that starts while `yardd` is down does the same from its first attempt.
  Each retry writes one line on stderr, naming the error and the pause; a wait that succeeds first time writes none.
  A refused token, an unknown role, or any other answer from `yardd`, and a reply of any other status that is not empty and is not valid JSON or not text, are never retried: the wait exits 1 at once.
  `--timeout` bounds the whole wait, retries included: the first attempt carries it as given, each retry what is left of it rounded down to a whole second, no attempt starts after it has run out, and each attempt may take only the time left in all (connecting, sending and every read of the answer), so the wait never ends later than `--timeout` (a `--timeout 0` wait is asked once and given 1 s).
  An answer that comes after that is never read: a post in it is not lost, because the next wait with the same `--after` returns it.
  When it runs out and the last attempt did not reach `yardd`, `yard wait` prints nothing on stdout, writes one stderr line saying `yardd` was unreachable and for how long, and exits 3.
  A timeout that ends while connected, with no posts, prints nothing and exits 0.
