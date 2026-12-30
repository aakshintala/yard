# Design: moving a repo's tickets onto yard

Status: proposal, 2026-12-03. For any repo whose tickets live as GitHub issues run by older tools. One repo's own plan (its dates, first tickets and settings) is not here: it is with whoever runs that move. Items marked UNVERIFIED are claims nobody has checked. The section "Open" lists what this document does not settle. Revised 2026-12-16: the roles trial (5a). Amended by the owner, 2026-12-20 and 2026-12-22: a repo may switch outright, with a short proof run in place of the trial (sections 6 to 8).

## The problem

Yard has a store, a conductor and designs for a second repo's settings (repos.md). Nothing says how a repo's existing work gets in. Measured on the first large repo on 2026-12-03:

| Fact | Number |
|---|---|
| Open issues | 143 |
| Ready to build | about 50 |
| Blocked | 53, by a phrase in prose ("blocked on #N"), never a GitHub link. The blocker is often not an issue: a date, a release cut, an answer still owed |
| Needing a plan first | 36 |
| In flight on a typical evening | 12 to 14, plus 4 to 6 parked on a recorded blocker |
| State held outside GitHub | Per-ticket state files, file claims, a file per parked ticket saying what it waits on, lane worktrees, a few thousand run files |
| State held on GitHub | Labels (category, state, area), two milestones, rulings as issue comments with a stable id, the latest plan as an issue comment |

What yard has today: a ticket with `repo`, `title`, `body`, `state`, `kind`, `tier`, `internal`, an optional issue number, and blocker edges. No import, no pull of new issues, no archive, no labels, no milestone. The spec gives each one line (section 4.2).

## Order

1. The roles trial (section 5a): the coordinator runs on activations, not a long session.
2. The repo moves (sections 6 to 8); what the old tools still have in flight is drained in the switch (section 7, step 3).
3. After it each repo has one role, and a chief of staff outside yard holds the machines and the tools (roles.md section 1, Areas).

## 1. What comes across

Nothing in flight has to survive the switch (spec, constraint 6). That rule decides most rows.

| Today | On yard | Why |
|---|---|---|
| Open issue | A ticket, published, with its issue number | The spec's import |
| Closed issue and its comments | A read-only archive row, searchable | Rulings are cited by id long after close |
| Category label | `kind`, by a map in config (section 2). The label stays on the issue when the repo's config carries it | A repo's CI may read it: a `bug` label can gate a PR on a failing commit |
| Process label (ready, blocked, needs a plan, needs an answer, needs triage) | The ticket's state at import (section 3). The label is not carried, and is taken off the issue at the switch | Yard's record is the state; a copied label drifts |
| Area label, milestone | Carried as `labels` and `milestone` (section 2) | Scope and release gating are read from them |
| A ruling comment | A decision on the ticket, with its old id kept as `ref` | A build brief carries a ticket's decisions (roles.md) |
| The latest plan comment | A note on the ticket (`yard note`) | The next build should read it |
| Other comments | Archive only | Evidence, not input |
| "Blocked on #N" | A blocker edge when #N is an open issue of the repo; otherwise a park (section 3) | An edge needs a ticket at the other end |
| The file saying what a parked ticket waits on | A park, with the file's text in `seen` | 4 to 6 tickets are parked at any time and the reason is nowhere else |
| A branch with an open PR | The ticket's `branch` (section 4) | The work is kept; the lane is not |
| Per-ticket state file, claims, fences, rosters, run files, worktrees | Dropped | A drained lane needs none of it |

## 2. Fields a ticket gains

| Field | What it is | Who writes it |
|---|---|---|
| `labels` | A set of strings. Yard gives none a meaning. A repo's config names which are carried: `[repos."<owner>/<name>"] labels = ["area:*", "bug", "enhancement", "test-only"]` | The import; then `yard ticket label <ticket> <label>` and `--remove` |
| `milestone` | One string, or none | The same, `yard ticket milestone <ticket> <name>`; `--clear` removes it |
| `branch` | The branch the ticket's work is on, when it is not yard's own `yard/t-<n>` | The import only |
| `rounds_before` | Fix rounds the ticket used before it came to yard; 0 when absent | The import only |
| `imported_label` | The process label the issue carried at import, for an export | The import only |
| `diagnose_first` | The ticket gets a diagnose step before its build, whatever its kind | The import; `yard ticket new --diagnose-first` |
| `hold` | A condition that ends by itself, before which the ticket is not ready (section 3) | The import; `yard ticket hold` |

`yard ticket list` filters by `--label` and `--milestone`, each an exact match: no glob, which is only in the config's `labels`. A repeated `--label` is AND, and `--label` with `--milestone` is AND. Both are published to the issue. So a small set of labels stays on the public issues, for the record and for CI: the ones the repo's config carries, which must include every label a workflow of the repo reads. The import refuses to run when `[repos."<owner>/<name>"] ci_labels` names a label that `labels` does not carry.

The kind map is config, because another repo's labels differ:

```toml
[repos."<owner>/<name>".import]
kind = { "bug" = "bug", "enhancement" = "task", "test-only" = "task" }
diagnose_first = [{ title_prefix = "Flaky tests:" }]
skip_labels = ["security"]
default_kind = "task"
triage = "<role>"              # takes gates, unlabelled and unmapped parks; unset, the repo's role
scheduler = "<role>"           # takes a park file with no for: line; unset, the repo's role
blocked_marker = '(?i)\bblock(s|ed|er|ing)?\b'
```

And on the repo's own table, beside `only_label`: `team_logins = ["<owner login>", "<agents App login>", "<role login>"]`, the logins the import does not mark `outside`.

An issue with no mapped label takes `default_kind`. An issue carrying a `skip_labels` label is never imported, pulled or put in the archive: a report that should have been a private advisory must not reach a brief or a search.

A flake stays a `task`. A repo may gate a `bug` PR on a failing commit, which a flake fix cannot produce, so the import must not turn a defect in test code into a `bug` to get the diagnose step. The ticket gains a flag, `diagnose_first`, which gives a ticket of any kind the diagnose step a `bug` gets (contracts.md, Tickets). The import sets it by `diagnose_first`'s rules; a role sets it with `yard ticket new --diagnose-first`.

## 3. The import

`yard import github <owner>/<name> [--parks <dir>] [--dry-run]`, admin or any role. The start-to-finish journey in `tests/restarts/journeys.rs` checks two open issues and a repeated import after manual repo setup.

| Rule | Detail |
|---|---|
| Idempotent | One ticket per repo and issue number (the store's unique index). A second run changes nothing it already imported, so a stopped import is resumed by running it again |
| Dry run | Prints, per issue, the ticket it would make: kind, labels, milestone, the blocking sentences it used, edges, holds, the park and its taker, the decisions and note found. Writes no ticket, hold, park, decision or note. A switch does not need one (section 7). The adapter's own call log (contracts.md, Adapters) still records each request it makes, a dry run's too |
| The fence | While `[repos."<owner>/<name>"] only_label` is set, the import and the poll of section 5 both take only issues carrying that label, and treat every other issue of the repo as not yard's. A repo's trial (section 6) sets it and its switch removes it; a repo with a proof run sets it for those tickets (section 6) and removes it at the switch too. One key governs both, so the poll cannot make a ticket the import would have left alone. The poll keeps the `only_label` its cursor was read under and starts again from the first issue when the key changes or goes with no import after it, so an issue the fence passed over is read once it no longer does. After an import it goes on from the saved place instead (below) |
| Where the poll goes on | A run that finishes records when it began, taken before its first GitHub read, and the `only_label` it ran under; a dry run or a failed run records nothing. The next poll lists from the saved place, even one saved under another `only_label`. With no saved place it lists from the import's start if no issue of the repo had a ticket when the import began, else from the first issue. In that listing an issue last updated before the import began is passed over before any request of its own, unless its ticket is older than the import's start, so a comment, sighting or close made on it before the import is still acted on. If `only_label` changes again before that poll and no import follows, the poll starts from the first issue and passes nothing over |
| Archive | The texts of issues with no ticket are archived before any ticket is made. The comments of an issue that already has a ticket, open or closed, are left to the poll of section 5, which acts only on those it finds new |
| `outside` | Set as identities.md section 3 gives it. A ticket is `outside` when its issue's author, or the author of a ruling or the plan comment the import carries, is not in the repo's `team_logins` (`[repos."<owner>/<name>"] team_logins`: the owner's login, the yard Apps' and the roles'). Unset, every author is outside. `yard ticket show` prints it |
| Calls | Through the `GitHub` adapter, paged, within its rate-limit rules. The open and the closed issues are listed 100 a request (GitHub counts pull requests in those pages), and one request reads each state of an issue named but not taken. Comments, closed issues' included, are not asked for issue by issue: they come from the repo-wide list of issue comments, 100 a request, pull requests' comments included, in order of `updated`, each request asking `since` the last time seen, so GitHub's 300-page limit is not reached. When the list's first answer says it has more pages than there are issues to take, each issue's comments are asked for instead; so they are when 30,000 or more comments share one second of `updated`, which `since` cannot move past. Fiber's import, closed issues included, takes under 500 requests |

The state at import, from a map in the same config table:

```toml
[repos."<owner>/<name>".import.state]
"ready-for-agent" = "ready"
"needs-plan"      = "ready"
"blocked"         = "blocked"
"needs-owner"     = { park = "owner" }
"needs-triage"    = { park = "<role>" }
```

| Result | What the import writes |
|---|---|
| `ready` | An open ticket with no park. It is launched when its turn comes |
| `blocked` | Every blocker the issue names is kept, not the first found. Each `#N` in a blocking sentence (`blocked_marker`) of the body or the last ruling becomes an edge when #N is an issue yard has a ticket for that is open on GitHub, and an `issue` hold when #N is open and yard has none (it is outside the fence, or skipped). Then every rule of `[[repos."<owner>/<name>".import.blockers]]` that matches a blocking sentence applies, below. The ticket is ready only when all of them have cleared. When the issue yields no edge, no hold, no gate and no park, it gets a park for the role in `unmapped_blocker` with the blocking sentences in `seen` |
| `{ park = "<taker>" }` | A park with reason `imported`, for that taker |
| No state label | A park with reason `imported` for the triage role |

A blocking sentence is a sentence or list item, in the body or the last ruling, that matches `blocked_marker` (default `(?i)\bblock(s|ed|er|ing)?\b`). Only blocking sentences are read for `#N` and matched against blocker rules.

An issue with several mapped labels. Of its state labels the most cautious wins: park over blocked over ready, and of two parks the one for `owner`, else the label first in byte order. That label is kept on the ticket as `imported_label`. Two labels that map to different kinds are not guessed between: the ticket takes `default_kind` and is parked `imported` for the triage role, with `seen` naming the labels. That park is the taker whatever the state label or a blocker rule gives (their reasons join `seen`); only a park file overrides it.

Two open issues that block each other cannot both have an edge, since the store takes none that closes a cycle. The lower is written first with an `issue` hold on the other, and is parked `imported` for the triage role with `seen` naming both, so a person decides which waits.

The roles the import names are config: `triage` and `scheduler`, each defaulting to the repo's role (`[repos.<name>] role`, roles.md section 1, Areas); `unmapped_blocker` defaults to the triage role. `triage` is optional: unset, the repo's triage role is the repo's role (amended: owner 2026-12-19, one role per repo; it replaces D-741-1's fallback to `[console] triage`). The same role takes the repo's imported parks, its outside-comment topics, its bugs' milestone asks (order.md section 7) all resolved by one function, `Config::repo_triage`; it decides no other park, which goes to its taker by parks.md section 2. A repo's own key comes first because `[console] triage` places the owner's threads across every project, while a repo's triage belongs with that repo's role.

Blockers that are not tickets. Most of a large repo's blocked issues wait on something that happens by itself, and a topic each for a role would be fifty topics nobody needs. A blocker rule is a pattern over a blocking sentence and what to do:

```toml
[[repos."<owner>/<name>".import.blockers]]
pattern = "next (CI )?sighting"
then = { hold = "sighting" }

[[repos."<owner>/<name>".import.blockers]]
pattern = "on or after (\\d{4}-\\d{2}-\\d{2})"
then = { hold = "date" }          # the date is the first group

[[repos."<owner>/<name>".import.blockers]]
pattern = "v0\\.0\\.1 cut|after release"
then = { gate = "Release v0.0.1 is cut" }

[[repos."<owner>/<name>".import.blockers]]
pattern = "owner (decision|answer)"
then = { park = "owner" }
```

| `then` | Result |
|---|---|
| `hold = "date"` | The ticket is held until the date, then is ready. No role acts |
| `hold = "sighting"` | The ticket is held until a comment by one of the repo's `sighting_logins` lands on its issue, seen by the poll of section 5. Import keeps this hold even when the logins are unset |
| (no rule: an open issue yard has no ticket for) | An `issue` hold on #N: held until that issue closes on GitHub. A 410 (deleted) is a close; a 404 is an error and ends nothing, since GitHub also answers 404 for an issue the App cannot read. The poll reads the state of the issues holds name, and nothing else of them, whatever the fence. |
| `gate = "<title>"` | An edge to one internal ticket of that title, made once per repo and title: kind `task`, no issue, body "Made by the import. Close this when it is true; every ticket behind it is then free.", parked `imported` for the triage role. Closing it frees every ticket behind it |
| `park = "<taker>"` | A park with reason `imported` |

A hold is not a park or a conductor wait. A ticket carries a set of holds and is ready when the set is empty and no edge blocks it: at most one date hold, at most one sighting hold, and any number of issue holds. Each is set with `yard ticket hold <ticket> --until <YYYY-MM-DD>`, `--sighting` or `--issue <n>`. A start hold takes `--why <text>`, one line of at most 200 bytes, which the store keeps with the hold; an external hold set with `--external` in the same command keeps it too, on its own row, and an invalid reason is refused before GitHub is read; `--why` goes with a hold being set, so `--clear --why` is refused. `--until ticket:<n>:closed` is refused, since a wait on another ticket is `yard ticket block <ticket> --by <n>`. A date hold ends at 00:00 on its date in the owner's time zone (`[console] time_zone`), and is shown as `until <date>`; one that ends at any other time, as a hold stored when the day was UTC's, keeps its instant and is shown with the time (`until 2026-12-25 4:00 pm PST`), with its seconds and milliseconds when it has them (`4:00:59 pm`). A date rule in the import ends at midnight the same way, and a second `--until` replaces it. `--clear` alone removes every hold; `--clear --until`, `--clear --sighting`, `--clear --issue <n>` or `--clear --external <url>` removes that one. Each is shown with its reason by `yard ticket show`. A date hold, a sighting hold and an issue hold each end by themselves. A role can set one on any ticket that is not running. A parked ticket with no unfinished job can be given a date, sighting or issue hold even while it keeps its claim; setting one releases its park in the same transaction. The held ticket starts no job until all its holds end, and more holds can be set or replaced while its claim remains, provided it has no unfinished job. A ticket with an unfinished job is refused.

A manual `yard ticket hold --sighting` is refused before any write or GitHub read when the ticket is internal, has no GitHub issue, or its repo has no `sighting_logins`; `--clear --sighting` remains available. `yard ticket capture` still files its capture and holds the parent in these cases, but warns that the hold cannot end by itself and says why.

An external hold says the ticket waits on another repo's GitHub issue or pull request. `yard ticket hold <ticket> --external <url>`, repeatable, takes `https://github.com/<owner>/<repo>/issues/<n>` or `/pull/<n>`, and drops a trailing `#...` or `?...`; anything else is refused. An issue of the ticket's own repo is refused: that is `--issue`. GitHub is read before the hold is written: one that is closed or merged already, or that cannot be read, is refused and nothing is written. The store keeps its state, the time of that read and its newest comment then. Besides a ticket that is not running, it may be set on a parked one, which keeps its claim, park and question. It may also be set together with another hold, or after a start hold has released the park, while the claim remains and no job is unfinished. Set again on the same issue, it changes nothing. It does not end by itself: `--clear` removes it, and a closed ticket's external holds are no longer read. A held ticket is not started, and `yard ticket show` and the console's held text say `waiting on <owner>/<repo>#<n>`, parked or not.

### Merge holds

A start hold, above, keeps a ticket off the ready list. A merge hold lets every step run and is a wait at merge: the ticket's jobs, checks, reviews and fix rounds go on as usual, and its merge waits until the hold is cleared.

- `yard ticket hold <ticket> --merge-only --why <text>` sets it, with `--by` the role setting it; `--why` is one line of at most 200 bytes. A second set replaces the first. `yard ticket hold <ticket> --merge-only --clear` clears it. A plain `--clear` does not, so clearing a start hold cannot release a merge by accident. A lane may do neither.
- `--until <trigger>`, with `--why`, names the event that lifts the hold: any one-shot trigger of `yard commitment add` (roles.md section 2a), `ticket:<id>:ci_ended` and `main:<owner>/<name>:green:<sha>` included, or `question:<id>:answered`, `ticket:<id>:unparked` or `alert:<id>:resolved` as a stop's `--until` takes (parks.md section 2). The trigger may be about the held ticket, except its `closed`, `merged` and `live`, which the hold itself keeps from happening. A trigger is judged as it is for a stop's `--until`, a `post:` one against posts to the setter or `all` and newer than the hold. `ci_ended` and `main:` are read from GitHub before the hold is written, as `yard commitment add` reads them. A repeating form, one that has happened already or can no longer happen, is refused, and no hold is set or replaced.
- Splitting a merge-held ticket gives each slice the same setter and reason, with a `ticket.merge_hold` event, in the filing transaction. Its trigger and observation window are copied too, except a trigger about the parent (including its jobs or posts): that is omitted and the slice stays held until cleared by hand. A parent without a hold gives its slices none. The setter clears each slice that does not need the hold.
- When the trigger fires, `yardd` clears the hold on its next tick and starts no run: `ticket.merge_hold` with `by` `yardd`, `set` false and `until` the trigger. When it can no longer fire, such as a ticket closed before it merged, the hold stays and `yardd` posts to the setter, once, saying why; a setter that is a role with activations gets a run for that post. The owner gets no post. A second set drops the earlier trigger, with `--until` or without, and `--clear` and a close drop it with the hold.
- If the setter was removed as a role, an impossible trigger is still marked as such and the hold stays, but no post is sent to the removed role. Other holds continue to settle.
- It may be set on any open ticket, running or not: the not-running rule above does not apply, since it stops nothing that runs. A ticket may carry both kinds; each is set and cleared on its own. It ends when the ticket closes.
- A merge-held ticket that reaches its merge waits there with reason `merge`, cause `merge_hold` and, as detail, who set it and why. It does not park and holds no wait condition. It keeps its claim, host and worktree and gives up its lane, unless a job of it runs or its work is not saved (worker.md section 6a, A ticket held at its merge). Once the hold is cleared it takes the next free lane on its host ahead of the tickets not yet started, and that pass merges it, after the usual up-to-date and required-check rules.
- The merge hold always wins (order.md, section 4): a `fixes_main` ticket with one does not merge through a red main or a red release run, and shows the merge hold as its reason. Setting one on a `fixes_main` ticket prints a warning that main stays red until it is cleared.
- A hold cannot be set while the merge call is under way. The pass reads the hold and records the call in one transaction; a set after that is refused ("the merge call is under way") until the call ends, however long it takes (the record has no expiry: the call can outlast the claim's lease). A new claim of the ticket does not end it, since a lapsed lease does not show the call is over. It ends when the pass ends (whatever it ended with), when the ticket closes, or when yardd starts anew, which has no pass left running. So a hold that was set is never passed by a merge. The caller sets it again after the call.
- Each set or clear appends `ticket.merge_hold` {`by`, `set`, `why`}, with `until` when the set named a trigger or the trigger cleared it. `yard ticket show` prints the hold and its trigger, or that the trigger can no longer fire; `yard status` lists merge-held tickets apart from parked ones, with "<n> lanes held by merge holds", which counts only those that kept their lane; the ticket read gives `merge_hold` (console-api.md).

A park written by the import is an ordinary park: it has a taker and a topic (parks.md), and it ends with `yard unpark`, `yard ticket block` or a close. So the blocked issues become edges where a ticket blocks them, holds where time or a sighting frees them, and topics only where a person must say what they wait on. Nothing is launched on a guess.

Parks the old tools held. Each ticket parked by the old tools has a file saying what it waits on. The import takes a directory of them, `--parks <dir>`, one file per issue, named `<issue number>.md`; any other name fails the run, naming it. The first lines, up to the first blank line, are keys in any order: `for: <role>` (else the scheduler role), `round: <n>` (the ticket's `rounds_before`) and `branch: <name>` (the ticket's `branch`; the import does not search PRs, and no PR number is stored). The rest is `seen`. The file's park, with reason `imported`, adds to what the state map gives: the ticket keeps its edges and holds, and where the state map also gives a park the file's park is written. A file for an issue that is not imported (closed, skipped, outside the fence, or with a ticket already) is a warning line in both the dry run and the real run, not a failure, and its `for:` line is not read.

Rulings and plans are found by pattern, also config: `ruling_pattern` (a regex over a comment whose first group is the ruling's id) and `plan_pattern`. A ruling becomes a decision of kind `role` by the comment's author with `ref` set to the old id, and any command that takes a decision's id takes its `ref` too. A `D-<ticket>-<n>` name, spelled exactly so (`D-02-1` is not `D-2-1`), always wins: it finds that decision even when another decision carries the same text as its `ref`. A name that matches more than one decision otherwise, such as the `ref` of decisions on more than one ticket, in one repo or two, is refused, listing each match's `D-` name, ticket and repo. The caller then names one as `D-<ticket>-<n>`, which is always unique. The newest comment matching `plan_pattern` becomes one note, kept apart from decisions: no read of decisions, no PR body and no resolution note lists it, and `yard ticket show` prints it. A ruling's text is the comment from the matched id to its end, cut at 2,000 bytes on a character boundary with a last line "(cut; full text: <comment URL>)"; the plan note is the same at 6,000 bytes, from the match. Both record `github:<login>` as author and the comment URL.

The archive. Closed issues, and every comment of every issue, go into one table with SQLite's full-text index. `yard archive search <words> [--repo] [--skip n]` returns issue number, title, a snippet and the URL, 50 hits a page and a note when more remain; `yard archive show <owner>/<name>#<n>` prints the issue and its comments. The archive is read-only and is not a ticket: nothing launches from it. A role's brief does not include archive text; a role searches it as a tool.

## 4. Work that exists on a branch

After a drain, some tickets are parked with a branch and an open PR. The import records the branch; a ticket stores no PR number. When such a ticket is next built:

| Step | Detail |
|---|---|
| The worktree | Made from the ticket's `branch`, not from the base |
| Branch gone | The branch is not on the remote: park `branch_missing` (default taker the ticket's repo's role, `seen` names the branch). It never falls back to a fresh branch. The taker pushes the branch back and unparks, or closes the ticket |
| The brief | The briefs of the jobs that write to the branch, build, diagnose and fix, gain one paragraph (reviews and verifies get none): "Work on this ticket exists on this branch (PR #N). Read the diff against the base first, and the decisions below, which were made about it. Keep what is right and finish the ticket by adding commits on top. Never rebase, squash or rewrite the branch." N is read live when the brief is made (`find_pr(repo, branch)`); with no open PR the paragraph drops "(PR #N)". The ticket's imported rulings are in the brief as its decisions (roles.md) |
| Rounds already used | The ticket carries `rounds_before`, from the park file's `round:` line. The conductor's round number is that plus its own, so a ticket imported at round 3 reaches the round limit after its first fix on yard, not after six more |
| The record | Starts empty. The existing commits were checked and reviewed by other tools, which yard cannot vouch for, so the conductor runs the local check, the CI wait and both reviews on the head as for any build |
| The PR | `GitHub::open_pr` already returns a branch's open PR, so no second PR is opened |

## 4a. Flakes

A repo whose CI files one issue per flaky test file works those issues by rules yard's one-ticket-one-PR path does not have. Three are needed before flake tickets move:

| The old tools' rule | On yard |
|---|---|
| The issue is the key CI files sightings under | The ticket keeps its issue for life. A split makes new tickets with new issues; the original keeps the key |
| A capture PR merges and does not close the issue, when the cause was not found | The capture is its own ticket. On a `cause_not_found` park (review-rounds.md section 2b) the taker runs `yard ticket capture <ticket>`: it files an internal ticket for the capture change, whose PR body says `Refs` the issue, and sets the parent's hold to `sighting`. The parent is not blocked by the capture; the next sighting, with the capture's output, makes it ready and its diagnose runs again |
| Quiet close: after N days and M runs of the base branch's CI with no sighting, the issue closes with no fix; a later sighting reopens it | `[repos."<owner>/<name>"] quiet_close = { days = 14, base_runs = <M> }`. A ticket whose `sighting` hold has lasted that long gets a close request with reason `quiet`. A sighting comment on an issue whose ticket closed `quiet` reopens the issue and the ticket: `ticket.reopened`, state `open`, the record continuing. A sighting yard records of a test whose flake ticket closed for any other reason reopens that ticket too, unless the sighting's head lacks its merged fix commit, in the same repo and whether the test passed its rerun or failed it too (but see the branch's own repeated failure, below), with a note naming the new failure and any merged fix, and it starts again at diagnose (D-1213-1; contracts.md, the flake ticket paragraph) |

The three, in detail:

A close by merging only considers sightings recorded after its `merge.done`; a close requested by hand or for quiet only considers sightings after its `close.requested`. If both occur in one run, the first starts the close: the later event does not discard sightings already recorded during it. In every case, sightings before the latest `ticket.reopened` belong to an earlier run and cannot reopen it again. A sighting after the merge while the close finishes reopens the ticket unless marked `lacks_fix`.

- The capture. `yard ticket capture <ticket> --title <text> --summary <line> [--visible] --body-file <path> --by <role>` writes, in one transaction, the capture ticket, `capture.filed` {`capture`, `by`} on the parent, `unparked`, and the parent's `sighting` hold. It is refused, writing nothing, unless the parent's open park is `cause_not_found`; that park's condition becomes: the last `diagnose.done` is `not_found`, and no `unparked` with a `ruling`, no `diagnose.again` and no `capture.filed` follows it. Title, summary (descriptions.md, section 3) and body are all required; an empty or whitespace-only body is refused. yardd appends to the body the parent's id, `Refs #<issue>` and the parent's `ruled_out` list. The capture ticket is in the parent's repo, kind `task`, internal, tier `normal`, filed by the role. After the capture the parent's position is `diagnose`, run on the list the first diagnosis used, not the `deep` list, once the sighting ends the hold. That brief carries the earlier `ruled_out` list and names the capture ticket and its PR. A capture does not use up `diagnose.again`, and a second `not_found` parks `cause_not_found` again.
- The quiet close. The clock starts at the later of the time the hold was set and the newest sighting comment; a hold cleared and set again starts over. `days` counts whole days. `base_runs` counts distinct base-branch commits with at least one workflow run on that branch that finished `success` or `failure` since the start. yardd asks GitHub only once `days` are met, at most once a day a ticket, and when the request fails nothing closes on that pass. Both must be met. `base_runs` absent means 0; `quiet_close` absent means no quiet close; `days` is required. A run counts when it finished at or after the start, whenever it was created. The close is asked for once: a ticket with a close request already open keeps it and its reason, and a hold cleared and set again while GitHub is being asked is judged afresh, not closed on the old hold's days and runs. An issue outside the repo's `only_label` fence, or with a `skip_labels` label, is not closed.
- A GitHub sighting after a merge close. When GitHub shows the issue reopened and a newly imported comment by a `sighting_logins` login was posted after the merge, yard reopens the ticket at `diagnose`. The sighting producer must reopen the issue only for a head containing the fix; yard does not infer commit containment from comment text. A role's or person's GitHub reopen without a new authorized sighting leaves the ticket closed, and yard closes the issue again without a notice: ticket state is owned by yard (section 5).
- The reopening. A sighting posted after the quiet close was asked for, on a ticket closed `quiet`, appends `ticket.reopened` and puts the position at `diagnose`, with no hold (of any kind) and no park; one that arrives while the close is still running opens the ticket once the close has finished. A sighting posted before the ticket's `sighting` hold was set does not end that hold. A close of a reopened ticket is judged by its own events: those before `ticket.reopened` are not under way, and the 30 days its saved work keeps run from its latest close. A close by hand after reopening retains the newest earlier merged fix when no newer fix merged, so the next reopening names that fix's PR. The diagnosis runs on the ordinary list with the earlier `ruled_out` in its brief. Nothing earlier is cleared: a used `diagnose.again` stays used. A sighting yard records itself (a `flake.seen` filing, or the tests of a `wait_ci.failed`, so a test that fails its rerun too counts) reopens the test's flake ticket, in the failing ticket's repo, the same way whatever its close's reason, `fixed` and a merged fix included, and one that arrives while a close of any reason is still running opens the ticket once the close has finished, except a sighting on a head lacking the merged fix (a job in the repo's `gate_jobs` and a cancelled run's failed job are no sighting, repos.md section 2), and so does a sighting of a test whose flake ticket closed `--into` another, which reopens that other ticket; the reopening names the test, the ticket it failed on, the close reason and the merged fix's PR, and `yardd` posts a note saying so on the ticket to the repo's role (D-1213-1). No new flake ticket is filed for such a test. If the sighting's head lacks that run's merged fix, yard records it as `flake.sighted` with `commit` and `lacks_fix: true` but does not reopen the ticket, including after an in-progress close finishes. A close without a merged fix still reopens as before. On failed CI, wait_ci merges main and runs CI on the merged head instead of starting a fix job for that test. The note heads the earlier close's own words `Note from the earlier close:`, so they are not read as describing the new failure.
- A branch's own repeated failure (D-1520-1, amending D-1213-1). When a reopened flake ticket closes by hand or is closing without a new merge, its newest earlier merged fix remains its fix; a current quiet close has no fix for this rule (D-2228-1). A branch can break a fixed test with its own change (a size cap or a budget, say), and yard does not guess from the change whether it did. A failed test is noted on its closed flake ticket (`flake.sighted` with `test`, `on`, `commit` and `excepted: true`) and does not reopen it when all of these hold: it is in the `new` list of a `ci_verdict` repo's `wait_ci.failed`; it failed at least twice, on the rerun of the same head (a new attempt of the run that failed it: another workflow's rerun says nothing about this test) or again on the head made by merging main; the head holds the ticket's merged fix; and main's latest finished run, the one the verdict was judged against, passes it: its test report names the test as passed. A main job that succeeded without running the test, or passed it only on a nextest retry, does not count. A single failure with no rerun (reruns off, or refused by GitHub), a main result that is not known, or a close with no merged fix or for `quiet` reopens as before, and so does a test that fails and then passes on rerun. The same ticket failing again adds no second sighting. When a second, different ticket is noted since the last close, yardd posts once to the repo's role: `<test> failed on t-A and t-B since t-<n> closed; reopen it if neither change explains it`, with `yard ticket reopen t-<n> --by <role>`; later tickets add sightings and no post. The command reopens a closed flake ticket on its newest such sighting, and is refused for a ticket that is open or has none since it closed. An owner reopens nothing this way: admin and roles do. A red main has no rule of its own: it files its fix ticket as today (D-552-1), leaves the flake ticket closed, and the new ticket's text names it.
- Closing into another ticket. `yard ticket close <t> --into <open ticket> --note <why>` moves a flake ticket's tests to the target, which tracks them from then on: sightings are noted there and file no new ticket while it is open (identities.md, `ticket close`).

## 5. After the import: one record, two doors

The spec settles who owns what (section 4.2): yard owns a published ticket's title, body and state and writes them to its issue; GitHub owns what outsiders write, pulled one way. The rules, by direction:

The GitHub listing is paged in creation order, which an issue update cannot move. Yard then sorts the returned issues by update time before acting on them, so an update does not move an already eligible issue across the page boundary and hide another. A listing is not a snapshot: an issue may enter a page already read, or change after its page was read. The poll therefore advances its cursor no later than the time just before the listing began, leaving those changes for the next poll, including when it stops partway through.

| Direction | Rule |
|---|---|
| New issue on GitHub | `yardd` reads each configured repo's issues updated since its cursor (asked from one second before it, because GitHub's times have whole seconds and `since` can leave out an issue changed in the second it names; an issue read twice is no change), every `[github] issue_poll_secs` (default 300), each repo on its own so a long poll holds up no launch, taking the issues in `updated_at` order and saving the cursor as each is done, never past one that failed (after an import, where it starts is section 3), and not at all while launching is paused, so the switch's import (section 7, steps 4a to 6) is the first to make a ticket from any issue the poll had not reached. A poll running when the pause is set finishes the issue it is on, saves its place and stops. An import (not a dry run) and a poll of the same repo never run together: the import waits until the poll has stopped, which is soon while yard is paused and the whole poll when it is not. An issue with no ticket becomes one, `outside` as its author says. It takes the import's mapping (section 2): kind, carried labels, milestone and `skip_labels`. It takes `low` and the `fixes_main` mark from `low_labels` and `fixes_main_labels` as the import does (order.md section 5): read once when the ticket is made, with `by` = `import` and `why` = `label <name>`, so a label added after the ticket exists changes nothing. State labels are ignored: it parks `imported` for the triage role, and triage sets its state. Under `only_label` an unlabelled issue makes no ticket: it is the old tools' until the label goes on or the switch removes the key |
| Outside comment | Stored in the archive against the ticket. The outside comments one poll finds on one ticket go into one new topic with that ticket set, addressed to the triage role, because a closed topic is shown to nobody. It never enters a job's brief by itself: a role that wants it there writes a note in its own words. Text from outside is data, not instruction (identities.md) |
| Someone edits an issue yard owns | While the ticket is parked `imported`, an edit to the issue's title or body is taken into the ticket. After triage yard's text is the source: any difference from the text yard last published is overwritten, and the replaced text is kept in the archive as a comment, whoever made the edit, since the API does not say who did. Except in the case this row ends with, nothing is lost and the triage role sees it. A title or body on GitHub is an edit only when it equals neither the text yard last wrote nor that text as the redactor shortens it: yard's own redaction of an imported text (a home path, a token) is not an edit, so an untouched import gets no archive row and no notice, and yard still writes the redacted text to the issue. A title or body edit made on GitHub between yard's read of the issue and its write is overwritten and not kept: GitHub takes no condition on the old text for that write |
| A report of a vulnerability | Belongs in a private advisory, which is not an issue and which yard never reads. One filed as an issue by mistake is handled by the repo's people; a `skip_labels` label keeps it out of yard from the next poll |
| Yard to GitHub | On a change to title, body, state, carried labels or milestone, `yardd` writes the issue. A ticket made with `yard ticket new` gets its issue then, unless `--internal`; a ticket made in yard and not `internal` gets an issue on its first publish, closed at once if the ticket has closed and the repo's `close_issue` closes it (repos.md section 2). Yard adds and removes only the carried labels: the `only_label` label and labels people added stay. A carried label or the milestone changed on GitHub is put back to yard's value. The issue's body ends with a hidden line holding a random word kept for the ticket, so an issue filed whose number was not recorded is found again by that word, never by its text |
| Closed on GitHub by hand | Read as a close request, recorded as made on GitHub by that login; the conductor's close steps run |
| An issue `close_issue` leaves open | When a ticket closes and the repo's `close_issue` (repos.md section 2) leaves its issue open, the open issue is intended: the close steps post the resolution note and record no `after_merge.issue_closed`, and no sync closes the issue or reads it as a reason to reopen the ticket. That holds for a ticket closed under the key and for the first publish of a ticket already closed. Only an observed `reopened` event on the issue, which is what a person reopening it on purpose produces, could reopen a ticket; an issue that was never closed has none (D-654-1) |

So new work is filed in yard, and GitHub stays the public front door. A role files with `yard ticket new`; a person outside files an issue.

## 5a. Before the move: the roles trial

Where roles run until then, and what makes activations the normal mode, is roles.md, "Where roles run today"; this section does not restate it. It sets only the trial's own rules and bars.

The coordinator role runs only as activations (roles.md section 3) for 3 days, with no long session. Its charter and brief are yard's (roles.md sections 1 and 3). The person the product answers to reaches it only through the app; attaching to a terminal is break-glass and counts as a failure. The chief of staff (roles.md section 1, Areas) holds deploys, restarts, drains and recovery while the trial runs.

The model. The trial uses the same model and effort as the long session it replaces, so decision quality is compared on context, not model. The model does not change mid-trial; if quota runs short, the trial stops early and reports its tokens.

It starts when the restart test (t-934) passes, and the fixes for jobs never collected after a stop (t-920) and for slot holds outliving a restart (t-848) are deployed. It may run while the repo to be moved is still on the old tools.

It passes when all of these hold:

| # | Mark | Bar |
|---|---|---|
| 1 | Nothing dropped | Every park, topic and post addressed to the coordinator is acted on |
| 2 | Speed | The median time from park to unpark is no slower than the long session's over the 3 days before |
| 3 | No break-glass | Nobody attaches to a terminal |
| 4 | Restart | It survives a deliberate restart of `yardd` mid-activation |
| 5 | Tokens | Within the role's `max_tokens_per_day`. The cost is reported, not a bar |
| 6 | Decision quality | The design role judges every ruling and unpark daily and records each miss with `yard miss`, naming the missing context. The same judgement on the long session's 3 days before is the baseline. A brief change during the trial is allowed, and is logged with the miss that caused it |

If it fails, the coordinator returns to a long session, the misses become tickets, and the trial runs again.

## 6. A trial beside the old tools

A repo moves in one of two ways: the trial below, then the switch, or an outright switch after a short proof run. The person the product answers to chooses. Two systems must never work one issue, so the fence below holds in both.

The proof run (owner, 2026-12-22):

- The repo's table is loaded with `only_label = "yard"`: yard takes only labelled issues, and the old tools refuse them and go on with every other issue. For those days two pipelines merge in the repo, on different issues, each under the repo's merge rule.
- Only an issue no lane has started gets the label. The scheduler role picks 3 to 5. Between them they cover each kind of host the repo needs and, where the repo plans some tickets first, one that needs a plan. This replaces the "What goes in" row and the Mac part of "What stays out". Flake tickets stay out.
- A ticket sent back for a yard fault stops new starts for the repo on yard until the fault is fixed. "Sending one back" and "When to send back" hold.
- The bars that end a trial do not apply, the 20 tickets included. The aim is that the 3 to 5 merge.
- The repo then switches in one evening (section 7). The switch removes `only_label` and runs the import, which takes the rest; the poll then goes on from its saved place (section 3). A proof-run ticket still open stays the ticket it is.
- The first 5 tickets dispatched after the switch are the canary; those of the proof run do not count. Each merges under the repo's unchanged merge rule, with no owner action, no bypass of a rule or guard and no hand repair of its head. One sent back for a yard fault stops dispatch for the repo until the fault, filed as a yard bug, is fixed. The way off yard is then the back-out (section 8).

The trial:

| Rule | Detail |
|---|---|
| The fence | A label, `yard`. The old tools refuse an issue that carries it; yard, with `only_label = "yard"`, imports and polls only those. The label goes on before the import and is the single thing both sides read |
| Where the old tools check | At their choke points, not in each launcher: the command that starts a ticket, the command that starts a job, the command that merges, and the query that lists what is ready. Measured on the first repo's tools: about 25 lines. Triage is a reader too: the role that moves process labels leaves a labelled issue's labels alone, or two systems write one state |
| What goes in | Only an issue no lane of the old tools has started: the fence stops a start and a merge, not a job of a lane already running, so labelling work in flight would leave two systems on it until its merge was refused. Among those, small ready bugs and docs tickets: no plan needed, Linux only, no test that must start the product's own sessions, no check that runs only on the base branch |
| What stays out until proven | Flake and diagnosis tickets (they need `yard job cancel` and host marks), anything marked for the Mac |
| Sending one back | `yard ticket return <ticket> --why <text>` does for one ticket what `yard export github` does for each (section 8, step 2): it pushes the saved head to the ticket's branch, writes the one comment with the ticket's parks, decisions and notes so the old tools' roles can read them, and puts back a process label by export's rule. Then it closes the ticket in yard with the close reason `returned`, without closing its issue, and removes the trial label; with `only_label` unset that removal does nothing. It is refused on a running ticket and on an internal ticket with no issue. A kept workflow save is checked before any handoff writes, by the saved-head rule in section 8, step 2. |
| When to send back | Two parks for a tooling reason (`ci_missing`, `environment`, `denied`) on one ticket; the saved head and the PR head disagreeing; a ruling made on GitHub that yard did not pick up by the next step. Each is also filed as a yard bug |

The trial ends, and the switch may be proposed, when all of these hold:

| Measure | Bar |
|---|---|
| Tickets merged through yard | 20 |
| Sent back among the last 10 | 0 |
| Open yard bugs filed from the trial | None that parks a ticket |
| Hands per merged ticket (notes, unparks and moves by a role) | At or below the old tools' figure for the same kind of ticket: small ready bugs and docs tickets, counted by the scheduler role from the old tools' records before the trial starts. The overall figure is no bar: on the first repo it was a median of 5 mid-run instructions a ticket, pulled up by long tickets the trial leaves out |
| A second host | At least one ticket that must run on the Mac has merged through yard, once host marks are proven. Tickets that could run anywhere are not sent to the Mac to fill a count |

## 7. The switch

One evening. Every step is a command somebody runs; the order matters.

| # | Step | Who |
|---|---|---|
| 0 | The go. The preconditions holding make the switch possible, not due: the roles report that they hold, and the evening is chosen by the person the product answers to. There is no calendar date | Owner |
| 1 | The preconditions below hold | Coordinator checks |
| 2 | Turn the old tools off for the repo: a marker their start, job and merge commands read and refuse on, the choke points section 6 names for a trial's fence. For the first repo's tools the marker is a label defined in the repo, `yard-off`: the repo is off while the label exists, it is one source every host reads, creating it and deleting it are one action each, and a read that fails for any other reason refuses. It goes first, because a scheduled tick of the old tools fills any slot the drain frees | Tooling role |
| 3 | Drain. Park every running lane with its reason, or let it merge. A park here pushes the lane's branch in the same act: a commit that exists only in a worktree is lost otherwise. About 30 minutes for parks; 4 to 8 hours to let most merge | Scheduler role |
| 4 | Write the what-it-waits-on file for every parked ticket, first line `for: <role>` (a role's name or `owner`), second line `round: <n>` when fix rounds were used | Scheduler role |
| 4a | `yard pause`, for all of yard, before anything below. Nothing launches and the issue poll stops, one already running at its next issue, and the import of step 5 waits for it to have stopped, so no ticket is made before the import maps it. The pause is stored and outlives a restart (settings.md, Pause outlives a restart) | Coordinator |
| 4b | Remove `only_label` from the repo's table and load the config. `yard status` must still show launching paused before the next step | Coordinator |
| 5 | The import, once: `yard import github <repo> --parks <dir>`. It runs while yard is paused: the pause holds the poll and launches, not this command. Note the newest hourly backup first; it is the way back if the mapping is wrong for the whole repo | Coordinator |
| 6 | The roles read the tickets it made, in their own sessions because activations are paused too, and correct the wrong ones in yard. They check `kind`, `diagnose_first` and `outside` first, because no command changes those on a ticket and a second import skips every issue that has one (section 3). Wrong across the repo: restore the backup of step 5, which discards every correction made so far, fix the import tables, and import again. Wrong on a few tickets: file a replacement for each with the right fields, copying over its body, blockers and any ruling, then close the imported ticket into it | Roles |
| 7 | `yard resume`, once the roles say the tickets are right: the roles' activations and the dispatcher's launches start | Coordinator |
| 8 | Remove the process labels from every issue, and the `yard` trial label where a trial ran; neither has a meaning after the switch | Coordinator |

There is no full dry run before the import (owner, 2026-12-22): it reads every issue a second time, and with yard paused a wrong ticket is corrected before anything acts on it. `--dry-run` stays in the command, for a repo whose import tables have never been read against real issues.

Preconditions:

| Needed | From |
|---|---|
| The install on yardd's host | The owner's step list |
| Per-repo settings, slots, required checks, caps and guards | repos.md sections 2 to 5 |
| A list of models per step, and readings from jobs | models.md (A list per step) and models.md (The quota reading) |
| Parks with takers and topics; `environment` and `denied` | parks.md (Every park has one taker) |
| Review causes and rulings | review-rounds.md section 1 |
| Identities enforced, roles from config | identities.md sections 1 to 5 |
| The three roles' charters for yard | Section 9 |
| The old tools' off marker, merged | Step 2 |
| The old tools' fence, merged; then the trial's bars, or a passed proof run | Section 6 |
| The roles trial passed | Section 5a |
| The restart test passes | t-934 |
| The repo's own blockers for running under yard are merged | Named by the scheduler role at the time |

## 8. Backing out

At the switch the repo that holds the old tools is archived on GitHub, once no other repo uses them. Archiving is recoverable: a back-out unarchives it first. After the switch the old tools stay installed and untouched until all of these hold (owner ruling, 2026-12-20):

- yard has run 3 days since the cutover with no back-out. A back-out restarts the 3 days from the next cutover;
- one nightly backup push has succeeded at every destination;
- one daily restore check has passed. The chief of staff runs that check, outside yard; this doc names it only as a condition.

Once all three hold, the old tools are removed even before 14 days have passed; the 14 days no longer apply. Until then a back-out takes the steps below.

| Step | Detail |
|---|---|
| 1 | Pause yard's launches for the repo and let running jobs end or cancel them |
| 2 | `yard export github <repo>`: first check every ticket, and refuse, listing the tickets, while any ticket is running or any state has no `export` entry; nothing is written until every ticket maps and every kept-save workflow check passes. A branch that already holds the saved sha needs no wip fetch or push. Otherwise a kept save (`wip.saved` with `kept: true`) is compared with the destination branch and the base branch by identities.md's `workflows` compare rule. Any workflow change still to push refuses the export before handoff writes for any ticket; the one refusal message lists every refused ticket, sha, destination branch and workflow path. A holder of the `workflows` grant, else the owner, reads the diff and pushes that exact sha to that branch, unforced, then runs the command again. A kept save with no workflow change left to push comes from yardd's kept ref, never an absent or stale wip ref. A save already pushed to the wip ref keeps its existing path. No token is widened, and no new fetch or bundle route is added: if the pusher lacks existing access to the kept commit in yardd's clone, the handoff must wait for the owner. Then, for each open ticket, push its saved head to its branch, and write its parks, decisions and notes as one issue comment, as `yard ticket return` does. Put back a process label: the one the issue carried at import (the ticket records it as `imported_label`) when the ticket's state is still what that label mapped to, and otherwise the label `[repos."<owner>/<name>".export] state` gives for the state it has now. The comparison is of the coarse state only: ready, blocked or parked, never the taker; a held ticket maps as blocked. That table is one label per state, because the import map is many to one (two labels both mean ready) and cannot be read backwards. Write each blocker edge into the comment as "blocked on #N", and each decision with its id at the start of a line: `D-<ticket>-<n>`, or the old `ref` for an imported ruling. So the old tools find both. Before any write, each rendered comment, marker line included, that holds a decision is matched against `ruling_pattern`, and a ticket's plan note, where it has one, against `plan_pattern`; a ticket with no decision or no note has nothing to match. A miss refuses the export for that repo and writes nothing. The comment holds the decisions last, and an import reads every decision from a comment that carries the export marker. A ticket whose latest wip save failed is refused: its newest work is saved nowhere. Each ticket is claimed (holder `export`) from the first check to the last write, so no job starts on it meanwhile; a return closes the ticket in yard before it takes the trial label off. The comment carries a marker line holding the ticket's id: a later run finds its comment by the marker, edits it in place, and leaves it alone when the text is the same, so an issue has one comment however many runs |
| 2a | What an export does not restore: the old tools' review verdicts and file claims. A fresh review run and a fresh claim at launch replace them. State files the old tools keep on a host are rebuilt by their own takeover step |
| 3 | Remove the marker (for the first repo's tools, delete the `yard-off` label). The old tools read issues, labels and branches, as before |

What a back-out loses: yard's event history for those tickets stays in the store and is not on GitHub; a ticket filed in yard as `internal` has no issue and must be filed by hand.

Once all three conditions above hold, the old tools are removed by their own PRs (spec section 7), and `yard export` stays as the way out of yard for any repo.

## 9. Roles and briefs

Roles. Each role needs a charter file for yard (roles.md section 1). A role drafts its own from its current role document: what it is responsible for and what it may decide stay; every command of the old tools is replaced by yard's or dropped. Another role ratifies the draft, and the owner approves its section `## May decide` (roles.md section 1). The roles that move are each repo's role (roles.md section 1, Areas); the chief of staff stays a long session by design. Before the owner's ruling of 2026-12-19 (one role per repo) five roles were to move, each with its own area. The coordinator's draft is due before the roles trial (section 5a), where it is tested, and the others' before the switch (section 7). Where the repo has a proof run in place of a trial, its role's charter is first tested there and by the canary tickets (section 6). After the switch each repo keeps its one role and the chief of staff stays outside yard (the Order section), by charter edits under roles.md section 1.

A role outside yard, as the chief of staff is, reads the store from a backup copy when `yardd` is down, with `yard --backup` (contracts.md, Migrations, "Reading a copy").

Not every duty has a yard command, and none is needed: deploying the tools, administering a host, keeping guards and allowlists, and reviewing yard's own PRs are done with the role's own tools, and the charter says so. A role's own repo becomes one more configured repo when its tickets move, by this same document.

Briefs. A build or review job must read the repo's rules. `briefs/build.md` says "read the repo's own docs first", which is too loose for a repo with thirty documents. A repo's config names them:

```toml
[repos."<owner>/<name>".docs]
always = ["AGENTS.md", "docs/workflow.md", "GLOSSARY.md"]
by_step = { build = ["docs/code-quality.md"] }
by_label = { "area:tui" = ["docs/tui.md", "docs/testing/screens.md"] }
by_path = { "Cargo.toml" = ["docs/dependencies.md"], ".github/workflows/" = ["docs/ci.md"], "crates/*/tests/" = ["docs/testing.md"] }
rule = "When code and a doc disagree, the doc wins."
```

Briefs gain the placeholder `{{docs}}`, a list of file names, never their text: the `always` list, then the job's step's list, then the lists whose label the ticket carries, then, for a fix, review or verify, the lists whose path the branch's diff touches, then `rule`. A `by_path` key is a path prefix in which `*` matches one directory. A named file that does not exist at the base head is left out and logged.

The list is config, not a file in the repo, because a lane's PR could otherwise change the instructions every later job gets.

Tickets that cannot run as designed:

| Kind | Answer |
|---|---|
| Mac only | `yard ticket mark <ticket> host:<name>` (identities.md) |
| A test that refuses to run inside the product's own session, when the job's harness is the product | A ticket-level limit on harness, below |
| A loaded repeat run for a flake | `yard slot run`, and `yard job cancel` to stop it (repos.md, parks.md) |
| A check that runs only on the base branch | `main_checks` (repos.md section 4) |

`yard ticket mark <ticket> not-harness:<name>`: every job of the ticket, its reviews and verifies included, skips each list entry served by that `[harness.<name>]`, resolved from the model's name or prefix whether or not the entry has a `harness` label (models.md section 1), by the rules of models.md section 3; a name no model entry resolves to is refused. With no entry left, the ticket waits for placement with a `fit:<step>` condition, or, if already placed, parks `host_fit`; the condition or park names why (models.md section 4). It is a mark like `host:`, set by a role. `yard ticket mark --clear not-harness:<name> --all <repo>` removes it from every ticket of a repo, for the day the cause is fixed.

Nobody knows in advance which tickets need it: the need shows when a test refuses to start. So a repo's config can name the fix where a park's text, whatever its reason, matches:

```toml
[[repos."<owner>/<name>".environment_hints]]
pattern = "from_session"
hint = "This test will not start inside the product's own session. Set the mark not-harness:<name> and unpark."
```

The text matched is the park's `seen` before hints are added; each matching hint is added once, and a later park of the same ticket does not add it twice.

`pattern` is matched as a case-sensitive substring of a park's text, whatever its reason. The hint is added to the park's `seen`. The taker sets the mark and unparks; the ticket does not go back to the old tools.

## 10. Review and pull request rules a repo may set

### A second review for named paths

Some code needs a second review, from a third model family where one is required, or the role's approval on the PR: a product's sandbox and permission code, say, or its release and update channel. A quiet change there is a safety regression.

A repo's config names the paths, with the role whose approval stands in for the second review:

```toml
[repos."<owner>/<name>".second_review]
paths = ["src/sandbox", "src/permission", "src/login", "scripts/release"]
role = "<role>"
```

The paths are prefixes, so a test file beside the code matches too: weakening a test there is the same regression. The repo's role settles the list.

When a pushed head's diff touches a named path, the merge waits for one more review (below, by which family), or for `role`'s approval of that head, given with `yard approve <ticket> --head <sha>`. The wait is a merge wait with cause `second_review`, not a park; `yard ticket show` and `yard status` show it and what it waits for. The merge step records what the head touches as `second_review.due`, and the pipeline's `second_review` node, after `behaviour_review`, runs the review once the findings already open are fixed. It takes the `review` list; which families it may run on follows `[models] review_family` (models.md section 1; the table below). An approval counts only while its role is the repo's current `role`; after the role changes, an old approval neither merges the head nor stops the review. Its findings go through the usual fix rounds, and their verifies are that node's. An approval counts only for the head being merged: a new head needs a new one, with one exception (DECISION-1062-1). An approval of an earlier head carries to the head being merged when every commit after it, first parent, is a merge of main onto the one before, and the PR's diff against where it left main is byte-identical to the approved head's. The merge step then records `second_review.carried`, naming the role, the approved head (`from`) and the new head (`to`), and that counts as the role's approval of `to`. Any other change still needs a new approval, and so does a merge whose conflict resolution slipped in an edit, since the diff then differs. A commit the clone cannot read carries nothing.

| `review_family` | The family the second review runs on |
|---|---|
| `"different"` (default) | None on the ticket's build, fix and first review jobs, a first review attempt that failed included. A fix that later runs on the second reviewer's family voids that review: the merge waits for `role`. With no such family left the cause stays `second_review` and its detail says no third family is configured, until `role` approves |
| `"prefer_different"` | The first usable entry of a family no build, fix or first review job used; else one of a first reviewer's family that wrote nothing; else an author's. Usable is as for any pick: quota, harness and marks. Its clean review clears the merge wait whichever family ran it, and a later fix on that family does not void it. With no entry usable it waits on quota as any review does, and config load asks for no third family |

A diff that changes what a required check does needs `role`'s approval whatever the paths; no review stands in for it. The files that change a required check are anything under `.github/workflows/`, whether or not `check_paths` lists it, those the repo's `check`, `check_build`, `check_test`, `check_tests`, `format` and `merge_check` commands name as a path (a command's first word, when it holds a `/`), and the prefixes of the key's `check_paths`. Yard guesses no further.

The owner's yes to a merge (repo-policy.md section 4; **not built**) is another thing: `yard approve` does not give it and it does not stand in for `role`'s approval. It carries to a new head by the same rule as an approval here.

The role is woken, not left to notice the wait (t-1158). When the merge step records `second_review.due`, `yardd` posts one `alert` to `role`: a root post about the ticket, which starts the role's activation (roles.md section 3). It names the ticket, its PR and head, the named paths or the files that change a required check, and the line to run, `yard approve <ticket> --head <sha>`. It is keyed by ticket and head, so a head posts once however often the merge step passes it; a new head that needs approval again posts again, and resolves the earlier head's alert. `yardd` resolves the alert when that head's approval is recorded (by `yard approve`, or carried from an earlier head), or when the second review of it stands, and the activation it started then settles. It is written before the event, so a pass that fails between the two posts on the next.

### Draft pull requests

A repo may keep a pull request a draft until its review loop is done, with CI reporting under another name meanwhile: the first repo's draft reports `CI (draft)`, runs mutation tests only once the `mutants` label is on, and reports the required `CI` when the PR is marked ready.

A repo's config says so:

```toml
[repos."<owner>/<name>".pull_requests]
draft = true
labels = ["mutants"]
draft_checks = ["CI (draft)"]
```

With `draft` set, yard opens the PR as a draft carrying `labels`. While GitHub shows the PR as a draft, CI on a pushed head is judged against `draft_checks` in place of `required_checks` (a PR that is already ready, marked by hand or adopted ready, is judged against `required_checks`), so the review rounds and their fix pushes go on as usual. When the last review round ends with no open finding, yard marks the PR ready and the head waits for `required_checks` as usual. A head pushed after that, by a fix for a failed check, keeps the PR ready. A role waits for either set to end with `ticket:<id>:ci_ended` (roles.md section 2a, CI ending on a head). Marking ready is yard's own GitHub call, made with yardd's credentials, so a lane needs no new permission. It needs the same pull request write access yard already uses to open PRs; if the App's installation on a repo lacks it, widening the installation is the owner's decision, not yard's.

The details:

- `draft` defaults to false, so a repo without the table opens PRs ready. Config load refuses `draft = true` with no `draft_checks`, and an empty name in either list.
- The PR is marked ready at the merge step, after a merge hold is read, through GitHub's GraphQL `markPullRequestReadyForReview`; REST has no call for it. The record gets `pr.ready`, and from then on every head waits for `required_checks`, as does the CI wait clock.
- An error that may clear (a 5xx, a timeout, a rate limit) is waited out once, as other GitHub calls are, and recorded as `pr.ready_retry`. A refusal (403, 404, 422), or a second such error, parks with cause `ready_failed`, with GitHub's status and message in `seen`. The park goes to the role `[alerts] host` names, the chief of staff (parks.md, section 2).
- `yard doctor` reads the agents App's installation on each repo with `draft = true` and fails when it lacks `pull_requests: write`. When it cannot read the installation, for example because the key is readable only by yardd, it says so in a note. Yard never widens the installation.

## Open

| Question | Why it is not settled here |
|---|---|
| A model that fails on one host only | A reading is per provider, not per host, so nothing records "this entry is dead here". Left to models.md once it has happened under yard |

## Where this shows elsewhere

| Where | Change |
|---|---|
| spec.md 4.2 | The import and the pull of outside issues are as this document gives them |
| contracts.md Store | Tickets gain `labels`, `milestone`, `branch`, `rounds_before`, `imported_label`, `diagnose_first`, `hold`; the ready list leaves out a held ticket; new archive table with a full-text index; decisions gain `ref` |
| contracts.md Config | `[repos."<owner>/<name>"] labels`, `ci_labels`, `only_label`, `team_logins`; `.export` (`state`); `sighting_logins`, `quiet_close`, `environment_hints`; `.import` (`kind`, `diagnose_first`, `skip_labels`, `default_kind`, `state`, `blockers`, `unmapped_blocker`, `ruling_pattern`, `plan_pattern`); `.docs`; `[github] issue_poll_secs` |
| `src/conductor/event.rs` | `parked` reason `imported`; `ticket.reopened`; the close reasons `quiet` and `returned` |
| contracts.md CLI | `yard import github`, `yard export github`, `yard ticket return`, `yard ticket label`, `yard ticket milestone`, `yard ticket hold`, `yard ticket capture`, `yard ticket new --diagnose-first`, `yard archive search`, `yard archive show`; the mark `not-harness:<name>` |
| briefs | `{{docs}}`; the existing-work paragraph of section 4 |
