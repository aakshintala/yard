## 2. Memory

### 2a. Commitments

A commitment is "when <trigger> then <text>".
`yardd` watches for the trigger and fires the commitment.

Trigger forms.
Each names something `yardd` already records.

| Trigger | Fires on |
|---|---|
| `ticket:<id>:closed` | `after_merge.done` on the ticket |
| `ticket:<id>:merged` | `merge.done` on the ticket |
| `ticket:<id>:parked` | The next `parked` on the ticket |
| `ticket:<id>:parked:<reason>` | The next `parked` with that reason |
| `ticket:*:new` | A new ticket (repeating commitments and `wake_on` only) |
| `post:<kind>` | The next post of that kind addressed to the role or `all` |
| `post:<kind>:<ticket id>` | The same, about that ticket |
| `live:<ticket>` | The start of the first `yardd` run whose build commit is the ticket's merge commit or a descendant of it on main. Yard reads the build's history before the run's store transaction and uses the same test when a reminder is added; if the commit or its place in main cannot be read, it logs the commit and reason once, fires no reminders on yard's own repo, and tries again at the next start. Only the repo yardd is built from uses this history; another repo's ticket keeps the earlier event-order rule. Waited after the close: a merged ticket's close does not fire it |
| `job:<id>:ended` | The end of that job, in the store call that writes it. `yard job run --keep` records one by itself, which starts the role on its subject again in place of a `due` post (section 3, An activation delegates) |
| `ticket:<id>:job_ended` | The end of the next job on the ticket |
| `ticket:<id>:ci_ended` | The end of CI on the ticket's current head: the draft checks while its PR is a draft, else the required checks (CI ending on a head, below) |
| `main:<owner>/<name>:green:<sha>` | main passing at that commit or a later one on that repo (main passing at a commit, below) |
| `run:<owner>/<name>:<run id>:ended` | The end of that workflow run (a workflow run ending, below) |
| `host:<name>:free` | The dispatcher's first tick that finds a lane or build slot free on that host, connected |
| `release:<ticket>`, `release:<ticket>:prerelease`, `release:<ticket>:nightly` | The first published release of the ticket's repo that contains its merge (below) |
| `deploy:done` | The start of a `yardd` run on another version than the last run's: a restart onto a new build |
| `at:<YYYY-MM-DDTHH:MM>`, `at:<YYYY-MM-DDTHH:MMZ>`, and either with `:SS` seconds | That time, on the dispatcher's tick. Without `Z` it is read in the owner's time zone (`[console] time_zone`), with `Z` in UTC; either way it is stored as `at:…Z` and printed in the zone (contracts.md, Printed times). Seconds round up to the next whole minute, so it never fires early. A time skipped when the clocks go forward is refused; one that occurs twice means the first. The time as yard prints it (`at:2026-12-24 1:13 pm PST`) is accepted and stores the same instant, when its zone is the owner's zone on that date (contracts.md, Printed times). For a real deadline only, with `--no-event` (below) |
| `in:<n>m`, `in:<n>h`, `in:<n>d` | Stored as `at:` at add time |
| `every:<n>h`, `every:<n>d` | Each `n` hours or days from add time (repeating commitments only); at least 1 hour |
| `count:<n>`, with `--query "<SELECT>"` | The query's number reaching `n` (count commitments, below) |

A stop's `--until` (parks.md section 2) and a hold's (move.md) also take three forms that `yard commitment add` refuses: `question:<id>:answered` (the `answer` to that question), `ticket:<id>:unparked` (the next `unparked` on the ticket) and `alert:<id>:resolved` (that alert resolved, by the line that clears it; console-api.md, Alerts a role acts on).

Rules:
- A commitment fires once, unless it was added with `--repeat`.
  A repeating commitment is a standing wake the role sets for itself: it takes a trigger with `*` for the ticket (`ticket:*:new`, `ticket:*:parked:<reason>`), `post:<kind>` or `every:`, fires each time the trigger matches, and stays open until the role runs `drop`.
  `yard commitment add --repeat` refuses any other trigger, and its error lists the allowed forms: a trigger that can match once would leave a commitment open for ever.
  `yard commitment done` on a repeating commitment is refused, and its error says to end it with `yard commitment drop` and a reason.
  `post:due` is refused as a repeating trigger, and no post `yardd` writes when a commitment fires is matched against commitments, so a fire cannot fire another.
  A fire leaves the commitment `open`, not `fired`, so the 24-hour missed rule below does not apply to it.
  Four limits hold a role's wake rate:
  - `yard commitment add --repeat` is refused for a role with no `max_tokens_per_day`.
    The owner sets that number; it caps what the role's wakes can spend.
  - `every:` is at least one hour, so a role cannot rebuild a polling loop (Evidence: 34% of the scheduling role's calls were polls).
  - A role holds at most 10 repeating commitments.
    The eleventh `add` is refused, naming them.
  - Each one shows on the role sheet with its fire count and tokens, and the self-improvement run sees the same with the count of fires that ended with no write (section 4), and drops the ones that do nothing.
- `at:` (and `in:`) is for a deadline: a time that matters by itself, such as "at 09:00 send the day's report".
  It is not for "check whether X happened": a role that waits on a merge, a deploy, a job's end or a free host names that trigger, which fires when it happens, and does not wake on the clock to look (Evidence: 34 of the coordinator's 288 activations in a day, 12-19 to 12-20, came from `at:` checks like "at 03:00 check whether t-1165 merged and the live sha carries it" or "if job 24909 still has not ended, stop it", and 11 of them set another `at:` to look again; t-1270).
- A ticket or post trigger fires in the same transaction as the write that matches it.
  The match runs inside the store call that appends the event or the post, so no write is missed and none fires twice.
- `add` is refused when the trigger can no longer happen or has happened: the ticket is closed, the time is past, the job has ended or does not exist, the ticket of a `live:` closed unmerged, or it is live in the running build already.
  The error names the reason, so the role acts now instead.
  `live:` takes a closed ticket that merged.
- When a ticket closes, no commitment is left waiting on a ticket that is gone, and a reminder already met starts no run (t-1475, D-1468-1):
  - One waiting on `closed`, `merged` or `live` fires as before, one not yet matched with the line "ticket closed before <trigger>".
    On a ticket closed unmerged, `merged` and `live:` fire this way.
    A `live:` on a merged ticket stays open: its ticket goes live after it closes.
  - One waiting on anything else about the ticket (a park, a job's end, a post) becomes `met`: closed by `yardd` with "ticket closed before <trigger>", with no `due` post and no activation.
  - One added with `--even-if-closed` fires with that line whatever it waits for.
  - The rule covers commitments that were already open when it was built.
- Each `met` commitment is one line of the role's next brief, in part 4, between the fired and the open ones; a resumed session's prompt carries it under "Commitments met", the one-line prompt of a restart included.
  The line is used up only when an activation whose brief or prompt carried it ends `settled` or `waiting`; after any other end it shows again (D-1475-1).
  Two activations briefed before either ends may both show it.
- Firing writes a post of the new kind `due`, from `yardd` to the role, with the ticket, the commitment's id and text, the trigger and what matched it.
  A fired commitment also starts an activation (section 3).
- A fired commitment stays `fired` until the role runs `done` or `drop`.
  One left `fired` for 24 hours counts as missed (section 9).
- A timed reminder (`at:`, `in:`, `every:`) does not start a run on its fire: it waits for the role's next sweep, and all of a role's due ones share one run (section 3, Reminder sweeps; t-1476), with its alerts and event reminders when the shared sweep is on (section 3, The shared sweep; t-2202).
  `yard commitment add --on-time` starts one at once instead, for one real deadline, so it takes `at:` and `in:` only (D-1476-1).
  With `every:` it is refused: "--on-time works with at: or in: only; a repeating reminder waits for the next sweep".
  With an event trigger: "--on-time works with at: or in: only; an event reminder waits for the shared sweep, or with it off starts when the event happens".
  A refused add stores nothing.
- A reminder that needs the role's `model` whatever `wake_models` says is marked: `yard commitment add --normal-model`, or `yard commitment mark <id> --normal-model` on an open or fired one (`--clear` undoes it).
  `add` and `list` show a marked one as ", normal model".
  Who may `mark` is who may `done` and `drop`.
- A one-time timed reminder says what it stands in for: `yard commitment add` with `at:` or `in:` is refused without `--no-event "<what you are waiting for>"` (at most 400 bytes, not blank), and the refusal lists the event triggers to wait on instead.
  The text is kept in `commitments.no_event`, so `yard query` finds the events still missing.
  `--no-event` is refused on an event trigger and on `every:`; repeating reminders are unchanged (t-1581).

#### Count commitments

`yard commitment add --role <r> --when count:<n> --query "<SELECT>" --then <text>` registers a wait for a number to reach `n`, so a role does not start a session to count.
`yardd` reads the number itself, with no model (t-2905).

- The SELECT returns one row with one whole number; NULL counts as 0.
  It reads what `yard query` lets that role read, by the same guard, whoever adds it, on a read-only connection stopped after 1 second.
- `add` runs it once and prints the number.
  It refuses: a SELECT that fails, runs past 1 second or does not return one whole number; `n` below 1; `count:` without `--query`, or `--query` with another trigger; `--no-event`, `--on-time`, `--even-if-closed` or `--ticket` with it; a one-time one whose number is already `n` or more, since the role can act now.
- With `--repeat` it fires when the number goes from below `n` to `n` or more, and again only after a check found it below.
  One added already at `n` is accepted and says it waits for the number to fall first.
- A role holds at most 10 open `count:` commitments; the eleventh is refused, naming them.
  `commitments_cap`, the limit of 10 repeating ones and the daily budget a repeating one needs hold as for others.
- `yard commitment list` shows the SELECT, the last number and when it was read.
- `yard park --until`, a hold's `--until` and `wake_on` refuse `count:`.
- `yardd` checks every open one at each shared-sweep boundary (`sweep_minutes`), or each ten-minute boundary with the shared sweep off.
  Boundaries missed while it was down are not made up, nor is the one it started in: the next one checks.
  Checks run one at a time on a thread beside the dispatcher's tick, which stores each result when it next runs.
  A boundary reached while checks still run is checked once they end.
- Each check is a `yard count-check` process of its own, so that its end stops a query past its second, one inside a built-in function too.
  A process that lives 10 seconds is killed, and that is a failed check.
- A one-time one fires once.
  A repeating one fires again only after a check found the number below `n`.
  Both facts are stored, so a restart fires nothing twice.
  A check below `n` writes no post, job or activation.
- A check that fails 3 times in a row fires with "count check failed 3 times in a row: <error>" (the error cut at 400 bytes).
  A one-time one is then `fired`.
  A repeating one stays open and reports again only after a check has worked and 3 more have failed.
- A fire is delivered as any other event reminder's: with the shared sweep on it waits for the next boundary, so it is read at one and delivered at the next; with it off it starts the role at once.
  Each fire of a repeating one is a member of its own.
  The `due` post's event line is "count is <number>, n is <n>".

#### CI ending on a head

`ticket:<id>:ci_ended` wakes a role once, with a result it can act on (t-1580, D-1469-1, D-1580-1).
The check set is the one yard judges the head by, picked by the function the pipeline uses: `draft_checks` while the PR is a draft and `required_checks` once it is ready (move.md, Draft pull requests).
yard's own `yard/ci` status is not waited for.
The set is picked by the PR's state when the head's checks end, so a PR marked ready first goes on with `required_checks`.
If the head moves first, the wait follows the new head.

The `due` post's event line says "draft checks" or "required checks", the head, pass or fail, and the failed checks.
It is one-shot: a role that was told of the draft checks and also wants the full CI adds it again once the PR is ready.

Which of two cases applies is decided when the checks end, not at `add`:

- While yard is in its CI wait for the ticket (not parked or held, and at its wait, rerun or merge step), it fires on yard's own verdict for the head.
  A rerun means the checks haven't ended; a merge of main moves the head, and the wait follows it.
  Failures main already has don't count as failed: the post says pass and names them as "also failing on main".
  A verdict that fails fires for that head, also when a CI fix round then pushes a new one.
  A failure can park the ticket or send it to a fix while other checks in the set still run: that is not the end of CI, so nothing fires yet and the case below applies.
- Otherwise (parked, held or at another step) it fires when every check in the set has ended on the current head, with GitHub's results as they stand, and the post adds "yard has not judged this head".
  Closing the PR without closing the ticket does not end this wait: the ticket is parked, and its completed checks still fire the commitment.
  A verdict yard gave on the head before is not used: a rerun may have changed the result.
  A check that still shows the attempt before a rerun yard asked for has not ended, including a run cancelled to give a red main's fix a runner and then requeued.
  The dispatcher reads these PRs on its periodic refresh; when the ticket's record changed during the read, it fires nothing and looks again on the next one, since the head it read may be an old one.

`add` is refused, saying so:

- when the head's set is empty;
- when the head's checks have ended already: yard has given its verdict on it, or, while yard isn't waiting, every check in the set has ended;
- when the ticket is closed or merged, or GitHub shows its PR merged before yard has recorded it.

With no head pushed yet the add is accepted, and waits for the first one; it is refused only when both sets are empty.
If the set that then applies is empty, it fires once and says there were no checks to wait for.
A ticket that closes or merges before the commitment fires leaves it `met`, as the other `ticket:<id>:` triggers.
`yard park --until` does not take this trigger; a merge hold's `--until` does (move.md, Merge holds).
`yardd` keeps each verdict in table `ci_ends` (migration `202612232300_ci_ends`), by ticket, head and set.

#### Main passing at a commit

`main:<owner>/<name>:green:<sha>` wakes a role once main has passed at `<sha>` or a later commit of main (t-1581).
`<sha>` is 7 to 40 lowercase hex digits.
A commit passes when every push run listed on it has finished and each of the repo's `main_checks` (its `required_checks` when that is empty; repos.md section 4) is there and passed.
A check that is missing leaves the commit not passed, since its workflow may not have started, so a repo that names a check which never runs on main never passes for this trigger.
With both lists empty there is no name to look for, and the checks listed decide.
A failed run does not count, so a wait stays open through it and fires on the next pass.
On its PR refresh the dispatcher reads main back to `<sha>`, however far main has moved, so a pass while `yardd` was down is still found, and the `due` post's event line says "main passed at <sha>".
`yard park --until` and `wake_on` do not take this trigger; a merge hold's `--until` takes it (move.md, Merge holds).

#### A release containing a ticket

`release:<ticket>` wakes a role once, on the first published release of the ticket's repo that contains the ticket's merge (t-2892, P-19977), so a role does not set a timed reminder to look.
A release contains a ticket when the release tag's commit has the merge commit as an ancestor, as GitHub's compare of the two says.
Which releases count is part of the trigger:

- `release:<ticket>`: full releases only;
- `release:<ticket>:prerelease`: full releases and pre-releases that are not nightly;
- `release:<ticket>:nightly`: every published release, nightlies and pre-releases included.

A release is a nightly when its tag contains "nightly", in any case, whether or not GitHub marks it a pre-release.
Drafts never count.

A ticket not yet merged is accepted, and nothing is read until it merges.
From then on the dispatcher reads the releases on its PR refresh, and no model runs before the fire.
Releases are tried in the order they were published, every one of them, however old and however many.
`yardd` keeps the commit each tag pointed at when it was found not to contain the merge (table `release_compared`), so a later read compares only new releases and moved tags.
The `due` post's event line is "release <tag> of <owner>/<name> contains <ticket>".

A ticket closed without a merge fires the commitment on the next read, saying no release will contain it; this includes one already closed at `add`.
A read that fails is tried again on the next refresh, and after 3 failures in a row the role gets one `due` post saying why; the commitment stays open.
A rate limit is a failed read like any other.

`add` is refused for an unknown ticket, a repo with no releases, releases that cannot be read, and a ticket already in a release that counts, naming its tag.
`yard park --until`, a merge hold's `--until` and `wake_on` do not take this trigger.
yardd reads releases with the GitHub access it already has.

#### A workflow run ending

`run:<owner>/<name>:<run id>:ended` wakes a role once, when that run of a repo in yard's config ends (t-2188), so a role that started a run by hand does not guess a time.
The `due` post's event line gives the run's conclusion (such as success, failure or cancelled) and its link.
`add` is refused for a run that has ended, naming its conclusion, and for one that cannot be read.
On its PR refresh the dispatcher reads the run; if it was deleted or can't be read, the role is told so and the wait ends.
A rate limit or a GitHub outage is not that: the wait stays open.
A rerun started before the read is waited for, since the run's newest attempt is what is read.
`yard park --until`, a merge hold's `--until` and `wake_on` do not take this trigger: a hold would clear on a failed run.

`add` is refused, saying why, when the repo is not configured, when the commit is not on main, or when main has passed at it or after it already, so the role acts now instead.
If a force push takes `<sha>` off main after the add, no commit of the new history is at or after it: the wait stays open and does not fire unless main holds `<sha>` again, and the role drops it and adds one on a commit of the new history.

Table `commitments`:

| Column | Meaning |
|---|---|
| `id` | Row id; shown as `C-<id>` |
| `role` | Owning role |
| `trigger` | The trigger as written, after `in:` is turned into `at:` |
| `ticket` | Ticket the trigger names, or NULL |
| `about_ticket` | For a timed one, the ticket its run's brief gives facts of; NULL when none, and on an event one (section 3, Reminder sweeps) |
| `fire_at` | Ms, for `at:` triggers; NULL otherwise |
| `text` | What to do, at most 400 bytes |
| `state` | `open`, `fired`, `done`, `dropped`, `met` |
| `repeat` | 1 when added with `--repeat`, else 0. A repeating commitment stays `open` through its fires |
| `fires` | How many times it has fired |
| `even_if_closed` | 1 when added with `--even-if-closed`, else 0 |
| `on_time` | 1 when added with `--on-time`, else 0 |
| `no_event` | For a one-time `at:` or `in:` one, what it waits for; NULL otherwise and on older rows |
| `waiting_since` | For one waiting for a sweep (a timed one, or an event one with the shared sweep on), ms: its fire or return; NULL otherwise |
| `clean_runs` | How many clean runs left this `at:` or `in:` one open |
| `listed_at` | For a `met` one, ms: when an activation whose brief listed it ended cleanly; NULL until then. Table `commitment_listings` (`activation`, `commitment`) holds which activations' briefs listed which |
| `count_query` | For a `count:` one, its SELECT; NULL on every other, as are the four below |
| `count_last`, `count_read_at` | The last number read, and when, ms |
| `count_failures` | Checks failed in a row; a check that works sets it to 0 |
| `count_armed` | 1 when it may fire: the last number was below `n` |
| `created_at`, `created_by` | Ms; the actor |
| `activation` | Activation that added it, or NULL |
| `fired_at`, `fired_post` | Ms; the `due` post |
| `closed_at`, `closed_by`, `closed_text` | Set by `done` or `drop`, and by `yardd` for a `met` one |

Commands:

| Command | Effect |
|---|---|
| `yard commitment add --role <r> --when <trigger> --then <text> [--repeat \| --even-if-closed] [--on-time] [--no-event <text>] [--ticket <id>] [--query <SELECT>]` | Adds an open commitment. `--query` goes with `count:<n>` only (count commitments, above). Refused at `commitments_cap`. `--no-event` is required for a one-time `at:` or `in:` and refused otherwise. `--ticket` names the ticket a timed reminder is about (section 3, Reminder sweeps). With `--even-if-closed` its ticket's close fires it rather than leaving it `met`. With `--repeat` it fires on every match and is stored with `repeat` 1, under the limits above |
| `yard commitment list [--role <r>] [--state open\|fired\|all]` | Lists them, oldest first |
| `yard commitment done <id> [--text <s>]` | Marks it done. Refused on a repeating commitment, whose end is `drop`. Refused on an `at:` (or `in:`) commitment that has not fired, with "C-<n> is due at <T> and has not fired; finish it after it fires, or drop it with --why": for a time trigger the time is the point, and a role that reads the text in its brief must not act on it early (t-1070). A post, topic or ticket trigger may be done before it fires. A commitment yardd closed because its role read the helper job ("its role read it") is done already: `done` succeeds, changes nothing and says it was closed already, and `activation hand-up` naming it says the same (t-3448). A `--text` of "its role read it" is refused: yardd alone writes that text (t-3448). Nothing about the commitment is hidden from the role |
| `yard commitment drop <id> --why <s>` | Marks it dropped |

`--role` is trusted text until identities enforcement is on, as `--by` is today.
From then the role is the actor.
Inside an activation the CLI sends `YARD_ACTIVATION`, and `yardd` takes the role from the activation.

### 2b. Decisions

Decisions stay where they are: decision posts on the board and the `decisions` table on tickets.
Two things change: a decision post has a reach, below, and the guard of section 5.

A ruling on one ticket, such as "this crate may not depend on that one", is often a rule every later ticket in the repo must follow.
A long session kept it in context until a compaction dropped it.
An activation on another ticket, at the same time or a day later, never has it.
In the sources, the longest reviews were ones where a ruling stayed in a conversation and never reached a ticket or a document.

| Reach | Means | Who sees it later |
|---|---|---|
| `ticket` (default) | It settles only this ticket | Activations on the same ticket, brief part 7 |
| `repo` | A rule other tickets in the repo must follow | Everyone who reads the repo's document, once the change to it merges. Until then, every activation whose subject is in the repo, brief part 7 (section 3) |

A `repo` decision is not finished until its document says it.
The document is the lasting record: lanes, reviewers and later activations read documents, not old decisions.

`yard post --kind decision [--to <r>] [--ticket <id>] [--reach ticket|repo] [--repo <owner/name>] [--doc <path>] [--doc-ticket <id>] [--replaces <post>]`:
- `--reach repo` requires `--doc`: the document the rule belongs in, as a path from the repo root, such as `docs/contracts.md`.
  An absolute path or one containing `..`
  is refused.
  `--doc` and `--doc-ticket` are refused on a `ticket` decision.
- The repo is `--repo`, or else the ticket's repo.
  The post is refused when there is neither, when the two differ, or when the repo is not configured.
- The document change.
  `--doc-ticket <id>` names the open ticket in that repo whose PR makes the change; the subject's own ticket qualifies when its PR edits the document.
  Without it, `yardd` files a ticket in the repo in the same transaction as the post: title "Record decision P-<id> in <doc>", body the decision's text and the document, done-when "`<doc>` states the rule of P-<id>".
  A ticket that is closed, or in another repo, is refused.
- `--replaces <post>` names an earlier live `repo` decision in the same repo that this one supersedes, such as one whose document ticket closed unmerged.
  It is refused unless that decision is live.
  On a `ticket` decision it names an earlier `ticket` decision on the same ticket: a reading that was corrected, or a note that was wrong.
  A `repo` decision that names a major one, whether ratified, awaiting its ratifier or objected to, must itself carry `--major`: without it the post is refused, naming the decision and saying to add `--major --to <role>`, so one role alone never drops what two agreed or puts an objected rule in force.
  Once the new one stands (at once for a minor decision, at ratification for a major one), the replaced one is left out of every later brief, the lanes' Amendments included, so nobody reads both and has to work out which stands.
- Only a role, the owner or admin may post a decision.
  A lane's own decision would reach its ticket's later lanes as an amendment, and `--replaces` could remove a role's, as a lane's unpark note is refused for the same reason.
  A lane asks through its job's result.
- `yard answer` and `yard settle` record `ticket` decisions only.
  A ruling given there that binds other tickets is followed by a `repo` decision post.

Columns added to `posts`.
All are NULL on posts of other kinds, and `reach` NULL on a decision from before the migration reads as `ticket`:

| Column | Meaning |
|---|---|
| `reach` | `ticket` or `repo`; set on every new decision post |
| `repo` | `owner/name`; `repo` decisions only |
| `doc` | The document's path; `repo` decisions only |
| `doc_ticket` | The ticket whose PR changes the document, filed or named; `repo` decisions only |
| `replaces` | The decision this one supersedes, or NULL |

A `repo` decision's state is derived from the store, not stored:

| State | When | Live |
|---|---|---|
| `pending` | Its `doc_ticket` has no `merge.done` and is not closed | Yes |
| `lapsed` | Its `doc_ticket` closed with no `merge.done` | Yes |
| `recorded` | Its `doc_ticket` has `merge.done` | No: the document carries it |
| `replaced` | A later decision that stands names it in `replaces`: a minor one, or a major one once ratified | No |

A live decision is in brief part 7 of every activation on the repo (section 3), on the role sheet (below, "What the owner sees") and in the self-improvement run's inputs (section 4).
A `lapsed` decision stays live: its rule is in no document yet, so dropping it would lose it.
It leaves only when a new decision replaces it with a new document ticket.

A split closes its ticket, but the rule that ticket was to write is still coming.
So in the transaction that files the slices, `yardd` moves the `doc_ticket` of each live `repo` decision naming the parent to one slice: the first whose body names the decision's post id (`P-<id>`), else the first whose body names its document, as the path from the repo root, else the last in build order.
The slice's own body is read, not the parent's problem copied under it.
The decision's text and ratification stay, and it is recorded when that slice merges.
A decision that is not live at the split, such as one awaiting its ratifier, keeps the parent.

### Minor and major decisions

Not every decision needs a second role.

| | Minor | Major |
|---|---|---|
| What | Anything in the role's own area that is cheap to undo, a rule for its whole repo included. The post says what changed, why and how to undo it. A repair that restores what a document already says is minor, even to the factory: it ships, and is then posted with the line it restores | Hard to undo; disrupts another role's work; would stop work already running or leave it stuck; weakens a check, a review or a merge rule; rewords a charter |
| Who | One role. It stands once posted | A second role agrees first: `--major --to <role>`. It takes effect when ratified |
| Example | A rule that a repo's new modules carry a header | A store migration |

The owner's list is outside both.

`yard post --kind decision` gains `--major`.
`yardd` sets it itself only on a decision whose body is a charter diff, and a role sets it for the other kinds, which `yardd` cannot recognise: `--reach repo` does not make a decision major.
`--to` is optional on a minor `repo` decision: with none it is to nobody, as a role's `--fyi` root is, so it starts no activation and nothing waits on it.
A minor `ticket` decision still names one.
Decisions stored before 2026-12-25 keep the `major` they have.
A major decision is addressed with `--to` to the ratifier: the role with the most context on it (section 1, Ratifying).
When `--to` is left out, `yard post` sends it to the role the decider's `[roles.<name>] ratifier` names, and unset, to the chief of staff, the default ratifier; the chief of staff, which never ratifies its own decision, names with `--to` the role with the most context on its decision; with no chief configured, a role with no `ratifier` must give `--to` (D-1708-1).
Config load fails when a `ratifier` names the role itself or a role that is not configured.
A charter edit goes to the role that is neither its proposer nor the charter's own (section 1), or by the same default when the proposer is the charter's role.
This is the one case where the affected role is not the ratifier: section 1 keeps a role from ratifying a change to its own charter, and it may object like any other role.
Only the addressed role's `RATIFIED` counts on a major decision; any role may object.

- Ratifying is a reply to the decision whose first line is exactly `RATIFIED <id>`, and objecting is one whose first line is exactly `OBJECTION <id>`, with the reason below.
  `<id>` is the decision's post id, `P-<n>` (or bare `<n>`), its linked ticket decision id `D-<ticket>-<n>`, or the name its text gives it, `DECISION-<word>-<n>` (letters, digits and dashes in the middle part; t-1010).
  A `D-` id binds only to the post linked to that exact decision.
  A name binds only to a thread whose root decision carries that exact name as a whole token in its title or text; a reply naming another is refused like a mismatched `P-<n>`, and the refusal names the decision the root carries (D-1010-1).
  A decision that never names itself is ratified by its `P-<n>`.
  There is no command for either.
  A bare `RATIFIED <id>` is accepted; a condition goes on the lines below it and is counted (section 9).
  A role never ratifies its own decision, and a lane never ratifies.
- A decision's opening paragraph is one line, and the line right under it, with no blank line between, is `Read at <12-hex sha>.`, naming the commit the role read: the branch's head for a ticket's code, the base branch's for a document.
  `Read at: none.`
  when it read no code.
- Until it is ratified, a major decision is shown in brief part 7 under "awaiting <role>" and is not in a lane's Amendments.
  An objection leaves it out of both until the decider replaces it.
  A decision it names in `--replaces` stays live until the new one is ratified.
  A minor decision is in part 7 and the Amendments from the moment it is recorded.
- It is a post addressed to the ratifier, so it starts an activation for that role, which replies, as with a question.
- What the ratifier of a factory change checks: what a job started before the change and a job started after it will each see, and which briefs or lessons must change first.
- A `RATIFIED <id>` reply to a decision stored minor, from any role but the decider, is accepted and recorded, and makes the decision major and ratified.
  `--major` stays the only way a decision is made major when posted: `yardd` infers nothing from its text, since a keyword list would misfire both ways.
  A ratification only adds scrutiny, so refusing it is the wrong default (D-1081-1).
- Any role may object to a minor decision at any time.
  The decision stays in force.
  The decider replies: it replaces the decision, or keeps it and says why.
  If the objector objects again, the role that is neither the decider nor the objector decides (section 1, Ratifying).
- Nothing here reaches the owner's list.
  A decision of the roles, ratified or not, is never an owner's answer and is never recorded or shown as one.

### 2c. Lessons

A lesson is one short operational fact the role learned.
Most lessons re-learned after compaction were command forms and tool quirks, so a lesson has a kind:

| Kind | Holds | Example |
|---|---|---|
| `command` | An exact command form to copy, in one code span | `` `yard wait --for <role>` sleeps until a post to the role arrives; do not loop on `yard read` `` |
| `quirk` | How a tool, shell, guard or model name behaves | "`zsh` expands `?` in an unquoted URL; quote every URL" |
| `fact` | Anything else | "a `pass_failed` park after a `yardd` restart clears with `yard unpark`; do not file a ticket" |

Any activation of the role may add one, not only the self-improvement run, and it is in the next brief whose scope it matches.
A quirk that stops three lanes in an afternoon is learned on the first and applied to the second.
The daily run merges and prunes what the day added.

There is no count cap.
A lesson costs bytes in a brief, and only the lessons whose scope matches an activation reach its brief.

#### Scope

Each lesson has a scope: `always`, or one or more of the forms below.
A lesson with several scopes matches when any one matches.

| Scope | Matches an activation when |
|---|---|
| `always` | Always. It cannot be combined with another scope |
| `repo:<owner/name>` | The subject's ticket is in that repo |
| `tool:<name>` | `<name>`, a command name such as `gh` or `delegate`, appears as a whole word in the rendered subject (part 6 of the brief) |
| `kind:<subject kind>` | The activation's subject kind is that kind: `topic`, `post`, `park`, `due`, `alerts`, `improve`, `status` or `status_prep` (section 3) |
| `park:<reason>` | The activation's subject is a park with that reason, such as `questions` or `spec_gap`, or `denied` for a command a guard refused. Any reason parks.md defines is accepted. It is the scope for a lesson about how to rule on that kind of park; a lesson about a question passed to another role is scoped `kind:topic` |
| `ticket:<id>` | The subject's ticket is that ticket |

#### What is not a lesson

| It is | It goes |
|---|---|
| A rule the role must follow every time | The charter's `## Standing rules`, by a proposed charter edit (section 4) |
| A defect in yard, a tool or a script | A ticket (`yard ticket new`). Remembering a workaround leaves the defect in place |
| Something to do later | A commitment (section 2a) |
| A decision | A decision post (section 2b) |
| A rule for a repo's code | A `repo` decision, which files the change to its document (section 2b) |

#### Storage

Table `lessons`:

| Column | Meaning |
|---|---|
| `id` | Row id; shown as `L-<id>` |
| `role` | Owning role |
| `kind` | `command`, `quirk` or `fact` |
| `text` | At most 400 bytes, one paragraph |
| `evidence` | What it was learned from: a post (`P-<id>`), an event (`E-<seq>`), a miss (`M-<id>`), an activation (`A-<id>`), a journal line (`J-<id>`) or a refusal (`R-<id>`). Required; `add` checks that it exists. A finding from a group of refusals cites one refusal of the group; a finding about cost cites an activation |
| `created_at`, `created_by`, `activation` | When it was added (ms), actor, activation or NULL |
| `last_applied_at`, `last_applied_activation` | The last time it was loaded into a brief, and that activation; NULL until then |
| `replaces` | The lesson this one replaced, or NULL |
| `retired_at`, `retired_by`, `retired_why` | Set when replaced or retired |

Table `lesson_scopes` (`lesson`, `scope`) holds one row per scope, written with the lesson and never changed.

How "applied" is recorded: when an activation moves to `running`, in the same transaction, `yardd` sets `last_applied_at` and `last_applied_activation` on every lesson rendered into its brief, in part 3 or part 5.
Its limits:
- It records that the lesson was in front of the model, not that the model read it, acted on it, or that it helped.
- An `always` lesson is applied on every activation, so the field tells nothing about it.
- A matched lesson cut by the budget is not applied.
  The activation's `lessons_left_out` lists it (section 3).
- `yard activation brief` prints a brief and records nothing.

#### Rules

- `add` with scope `always`, and `rescope` to `always`, are refused when part 3 as the brief renders it, its heading and closing newline included, would exceed `lessons_always_max_bytes`.
  The error names `lessons_always_max_bytes`, its value and the set's current size.
- Lessons are never edited.
  `--replaces <id>` and `rescope` write a new row and retire the old one in the same transaction.
  Each is refused unless the old lesson is live and the role's own, so two activations changing one lesson cannot both succeed.
- A `command` lesson whose text holds no code span is refused.

#### In the brief

| Part | Holds | Order | Over budget |
|---|---|---|---|
| 3, stable | Live `always` lessons | By kind (`command`, `quirk`, `fact`), by id within each | Cannot happen through `add`. If `lessons_always_max_bytes` is lowered below the live set, whole lessons are kept in that order to the budget, then the line "<n> always lessons left out; `yard lesson list --role <r>`" |
| 5, variable | Live lessons, other than `always`, whose scope matches the subject | `last_applied_at` newest first; never-applied ones after, newest added first; then by id | Each lesson is cut to 300 characters, then a line names `yard lesson list --role <r> --subject <kind>:<id>` for the full text. Cut lessons are kept in that order to `lessons_matched_max_bytes`, then the line "<n> matched lessons left out; `yard lesson list --role <r> --subject <kind>:<id>`" |

A lesson cut every time is never applied, so it stays at the bottom of the order.
The self-improvement run sees each lesson left out and how often (section 4), and narrows its scope or retires it.

#### Commands

| Command | Effect |
|---|---|
| `yard lesson add --role <r> --kind command\|quirk\|fact --scope <s> [--scope <s>...] --evidence <id> --text <s> [--replaces <id>]` | Adds a lesson |
| `yard lesson rescope <id> --scope <s> [--scope <s>...] --evidence <id>` | Replaces it with the same text under the new scope |
| `yard lesson retire <id> --why <s> [--evidence <id>]` | Retires one with no replacement |
| `yard lesson list [--role <r>] [--subject <kind>:<id>] [--history]` | Live lessons by id, with scope, evidence and last applied. `--subject` shows the lessons the role's brief for that subject carries in part 5, matched against the subject as the brief renders it, and where the same cut falls; `--history` adds retired ones |

### 2d. Entries

An entry is long-lived text a role keeps current in place: a convention, a piece of running state.
Posts, decisions, the journal and lessons are append-only, so before entries such a thing was posted again or lost in history (t-1204, gap 1 of the wiki move).
Each write is a new version and every version is kept.

An entry is named by its scope and a name.
The scope is `all`, a repo (`owner/name`) or a role; the config must name the repo or role.
The name is 1 to 64 bytes of lowercase letters, digits and `-`.
A version's text is at most 16 KB, not blank, and redacted as a post is.

Who may write (set or end): a repo's role in its repo's scope, a role in its own scope, any role in `all`.
The owner and admin may write any.
A lane, a worker and the review worker write none; anyone with a token reads any.

An entry is never put in a brief by itself: briefs keep lessons and decisions.
A role reads an entry when a brief, a charter or a lesson names it, with `yard entry show`.

Ending retires an entry; its history stays.
`yard entry set` on an ended entry revives it (D-1204-1): it writes the next version and the entry is live again, and the history keeps the end (who, when, `--why`) as its own row between the versions.

| Command | Effect |
|---|---|
| `yard entry set <scope> <name> --by <role> (--text <s> \| --file <path>) [--why <s>]` | Writes the next version, reviving an ended entry. `--file -` reads stdin |
| `yard entry show <scope> <name> [--version <n>]` | The newest version, or version `n`: number, author, time and text, marked `ended <date> by <role>` when ended |
| `yard entry list [<scope>] [--all]` | Live entries, by scope then name, at their newest version; `--all` adds ended ones, each marked `ended <date> by <role>` |
| `yard entry history <scope> <name>` | Every row, oldest first: each version's number, author, time and `--why`, and each end's author, time and `--why` |
| `yard entry end <scope> <name> --by <role> --why <s>` | Retires it. Refused for an entry never set or already ended |

`yard --backup <path>` runs `entry show`, `entry list` and `entry history` over a backup copy of the store, opened read-only (t-1232; `docs/contracts.md`, "Reading a copy").

Entries are not in `yard search` or `yard query` yet.

### What the owner sees

`GET /api/roles/{name}` gains four lists.
The console's role sheet shows them; the owner changes them only by a note to the role.

| Field | Source |
|---|---|
| `lessons[]`: `id`, `kind`, `scope[]`, `text`, `evidence`, `created_at`, `last_applied_at`, `replaces` | Live lessons |
| `lessons_changed_7d` | Lessons added, rescoped or retired in 7 days |
| `commitments[]`: `id`, `trigger`, `text`, `state`, `fired_at`, `repeat`, `fires`, `tokens` | Open and fired commitments. `tokens` is the sum, over the activations its fires started, of `tokens_in`, `cache_read`, `cache_write` and `tokens_out`. The sheet shows a repeating one with its fire count and tokens |
| `repo_decisions[]`: `id`, `repo`, `doc`, `doc_ticket`, `state` (`pending` or `lapsed`), `text`, `at` | The role's live `repo` decisions (section 2b), whose document change has not merged, oldest first. The sheet marks a `lapsed` one |
| `activations[]` | Section 6 |

`due` posts show in the activity tab as kind `due`.
