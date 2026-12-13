# Design: moving a repo's tickets onto yard

Status: proposal, 2026-12-03. Written for the first large repo, Fiber, and worded for any repo whose tickets live as GitHub issues run by older tools. Items marked UNVERIFIED are claims nobody has checked. The section "Open" lists what this document does not settle.

## The problem

Yard has a store, a conductor and designs for a second repo's settings (repos.md). Nothing says how a repo's existing work gets in. Measured on Fiber on 2026-12-03:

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
triage = "surveyor"            # takes gates, unlabelled and unmapped parks
scheduler = "flywheel"         # takes a park file with no for: line
blocked_marker = '(?i)\bblock(s|ed|er|ing)?\b'
```

And on the repo's own table, beside `only_label`: `team_logins = ["<owner login>", "<agents App login>", "<role login>"]`, the logins the import does not mark `outside`.

An issue with no mapped label takes `default_kind`. An issue carrying a `skip_labels` label is never imported, pulled or put in the archive: a report that should have been a private advisory must not reach a brief or a search.

A flake stays a `task`. A repo may gate a `bug` PR on a failing commit, which a flake fix cannot produce, so the import must not turn a defect in test code into a `bug` to get the diagnose step. The ticket gains a flag, `diagnose_first`, which gives a ticket of any kind the diagnose step a `bug` gets (contracts.md, Tickets). The import sets it by `diagnose_first`'s rules; a role sets it with `yard ticket new --diagnose-first`.

Rejected: a field per label family (`area`, `category`, `wayfinder`). Each is one repo's convention, and yard would learn a new field per repo. Rejected: carrying the state labels. Two records of one state is the drift the spec cut.

## 3. The import

`yard import github <owner>/<name> [--parks <dir>] [--dry-run]`, admin or any role.

| Rule | Detail |
|---|---|
| Idempotent | One ticket per repo and issue number (the store's unique index). A second run changes nothing it already imported, so a stopped import is resumed by running it again |
| Dry run | Prints, per issue, the ticket it would make: kind, labels, milestone, the blocking sentences it used, edges, holds, the park and its taker, the decisions and note found. Writes no ticket, hold, park, decision or note. The roles read this before the real run. The adapter's own call log (contracts.md, Adapters) still records each request it makes, a dry run's too |
| The fence | While `[repos."<owner>/<name>"] only_label` is set, the import and the poll of section 5 both take only issues carrying that label, and treat every other issue of the repo as not yard's. The trial (section 6) sets it; the switch removes it. One key governs both, so the poll cannot make a ticket the import would have left alone. The poll keeps the `only_label` its cursor was read under and starts again from the first issue when the key changes or goes, so an issue the fence passed over is read once it no longer does |
| `outside` | Set as identities.md section 3 gives it. A ticket is `outside` when its issue's author, or the author of a ruling or the plan comment the import carries, is not in the repo's `team_logins` (`[repos."<owner>/<name>"] team_logins`: the owner's login, the yard Apps' and the roles'). Unset, every author is outside. `yard ticket show` prints it |
| Calls | Through the `GitHub` adapter, paged, within its rate-limit rules. 143 open issues with comments is a few hundred calls |

The state at import, from a map in the same config table:

```toml
[repos."<owner>/<name>".import.state]
"ready-for-agent" = "ready"
"needs-plan"      = "ready"
"blocked"         = "blocked"
"needs-owner"     = { park = "owner" }
"needs-triage"    = { park = "surveyor" }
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

The roles the import names are config: `triage` (default `surveyor`) and `scheduler` (default `flywheel`); `unmapped_blocker` defaults to the triage role.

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
| `hold = "sighting"` | The ticket is held until a comment by one of the repo's `sighting_logins` lands on its issue, seen by the poll of section 5 |
| (no rule: an open issue yard has no ticket for) | An `issue` hold on #N: held until that issue closes on GitHub. A 410 (deleted) is a close; a 404 is an error and ends nothing, since GitHub also answers 404 for an issue the App cannot read. The poll reads the state of the issues holds name, and nothing else of them, whatever the fence. V2 adds the read and the store function that ends the hold; the poll calls it from V5 |
| `gate = "<title>"` | An edge to one internal ticket of that title, made once per repo and title: kind `task`, no issue, body "Made by the import. Close this when it is true; every ticket behind it is then free.", parked `imported` for the triage role. Closing it frees every ticket behind it |
| `park = "<taker>"` | A park with reason `imported` |

A hold is not a park and not a conductor wait: the ticket has not started. A ticket carries a set of holds and is ready when the set is empty and no edge blocks it: at most one date hold, at most one sighting hold, and any number of issue holds. Each is set with `yard ticket hold <ticket> --until <YYYY-MM-DD>`, `--sighting` or `--issue <n>`. A date hold ends at 00:00 UTC on its date, and a second `--until` replaces it. `--clear` alone removes every hold; `--clear --until`, `--clear --sighting` or `--clear --issue <n>` removes that one. Each is shown with its reason by `yard ticket show`. A date hold, a sighting hold and an issue hold each end by themselves. A role can set one on any ticket that is not running.

### Merge holds

A start hold, above, keeps a ticket off the ready list. A merge hold lets every step run and is a wait at merge: the ticket's jobs, checks, reviews and fix rounds go on as usual, and its merge waits until the hold is cleared.

- `yard ticket hold <ticket> --merge-only --why <text>` sets it, with `--by` the role setting it; `--why` is one line of at most 200 bytes. A second set replaces the first. `yard ticket hold <ticket> --merge-only --clear` clears it. A plain `--clear` does not, so clearing a start hold cannot release a merge by accident. A lane may do neither.
- It may be set on any open ticket, running or not: the not-running rule above does not apply, since it stops nothing that runs. A ticket may carry both kinds; each is set and cleared on its own. It ends when the ticket closes.
- A merge-held ticket that reaches its merge waits there with reason `merge`, cause `merge_hold` and, as detail, who set it and why. It does not park, holds no wait condition, and keeps its lane, claim and build place, as a ticket waiting on a red main does: capacity shrinks by one lane per held ticket. Once the hold is cleared the next pass merges it, after the usual up-to-date and required-check rules.
- The merge hold always wins (order.md, section 4): a `fixes_main` ticket with one does not merge through a red main or a red release run, and shows the merge hold as its reason. Setting one on a `fixes_main` ticket prints a warning that main stays red until it is cleared.
- A hold cannot be set while the merge call is under way. The pass reads the hold and records the call in one transaction; a set after that is refused ("the merge call is under way") until the call ends, however long it takes (the record has no expiry: the call can outlast the claim's lease). A new claim of the ticket does not end it, since a lapsed lease does not show the call is over. It ends when the pass ends (whatever it ended with), when the ticket closes, or when yardd starts anew, which has no pass left running. So a hold that was set is never passed by a merge. The caller sets it again after the call.
- Each set or clear appends `ticket.merge_hold` {`by`, `set`, `why`}. `yard ticket show` prints the hold; `yard status` lists merge-held tickets apart from parked ones, with "<n> lanes held by merge holds"; the ticket read gives `merge_hold` (console-api.md).

Rejected for now: freeing the lane while the merge is held and taking one again on clear. It needs a rule for a worktree whose base moved and a way back onto a host. If held tickets ever starve the lanes, that is a ticket then (D-252-1).

A park written by the import is an ordinary park: it has a taker and a topic (parks.md), and it ends with `yard unpark`, `yard ticket block` or a close. So the blocked issues become edges where a ticket blocks them, holds where time or a sighting frees them, and topics only where a person must say what they wait on. Nothing is launched on a guess.

Parks the old tools held. Each ticket parked by the old tools has a file saying what it waits on. The import takes a directory of them, `--parks <dir>`, one file per issue, named `<issue number>.md`; any other name fails the run, naming it. The first lines, up to the first blank line, are keys in any order: `for: <role>` (else the scheduler role), `round: <n>` (the ticket's `rounds_before`) and `branch: <name>` (the ticket's `branch`; the import does not search PRs, and no PR number is stored). The rest is `seen`. The file's park, with reason `imported`, adds to what the state map gives: the ticket keeps its edges and holds, and where the state map also gives a park the file's park is written. A file for an issue that is not imported (closed, skipped, outside the fence, or with a ticket already) is a warning line in both the dry run and the real run, not a failure, and its `for:` line is not read.

Rulings and plans are found by pattern, also config: `ruling_pattern` (a regex over a comment whose first group is the ruling's id) and `plan_pattern`. A ruling becomes a decision of kind `role` by the comment's author with `ref` set to the old id, and any command that takes a decision's id takes its `ref` too. A `D-<ticket>-<n>` name, spelled exactly so (`D-02-1` is not `D-2-1`), always wins: it finds that decision even when another decision carries the same text as its `ref` (ruling D-70-8). A name that matches more than one decision otherwise, such as the `ref` of decisions on more than one ticket, in one repo or two, is refused, listing each match's `D-` name, ticket and repo. The caller then names one as `D-<ticket>-<n>`, which is always unique. The newest comment matching `plan_pattern` becomes one note, kept apart from decisions: no read of decisions, no PR body and no resolution note lists it, and `yard ticket show` prints it. A ruling's text is the comment from the matched id to its end, cut at 2,000 bytes on a character boundary with a last line "(cut; full text: <comment URL>)"; the plan note is the same at 6,000 bytes, from the match. Both record `github:<login>` as author and the comment URL.

The archive. Closed issues, and every comment of every issue, go into one table with SQLite's full-text index. `yard archive search <words> [--repo] [--skip n]` returns issue number, title, a snippet and the URL, 50 hits a page and a note when more remain; `yard archive show <owner>/<name>#<n>` prints the issue and its comments. The archive is read-only and is not a ticket: nothing launches from it. A role's brief does not include archive text; a role searches it as a tool.

## 4. Work that exists on a branch

After a drain, some tickets are parked with a branch and an open PR. The import records the branch; a ticket stores no PR number. When such a ticket is next built:

| Step | Detail |
|---|---|
| The worktree | Made from the ticket's `branch`, not from the base |
| Branch gone | The branch is not on the remote: park `branch_missing` (default taker flywheel, `seen` names the branch). It never falls back to a fresh branch. The taker pushes the branch back and unparks, or closes the ticket |
| The brief | The briefs of the jobs that write to the branch, build, diagnose and fix, gain one paragraph (reviews and verifies get none): "Work on this ticket exists on this branch (PR #N). Read the diff against the base first, and the decisions below, which were made about it. Keep what is right and finish the ticket by adding commits on top. Never rebase, squash or rewrite the branch." N is read live when the brief is made (`find_pr(repo, branch)`); with no open PR the paragraph drops "(PR #N)". The ticket's imported rulings are in the brief as its decisions (roles.md) |
| Rounds already used | The ticket carries `rounds_before`, from the park file's `round:` line. The conductor's round number is that plus its own, so a ticket imported at round 3 reaches the round limit after its first fix on yard, not after six more |
| The record | Starts empty. The existing commits were checked and reviewed by other tools, which yard cannot vouch for, so the conductor runs the local check, the CI wait and both reviews on the head as for any build |
| The PR | `GitHub::open_pr` already returns a branch's open PR, so no second PR is opened |

Rejected: importing the old tools' review state. Their findings have no ids yard knows, and a re-review costs one round.

## 4a. Flakes

A repo whose CI files one issue per flaky test file works those issues by rules yard's one-ticket-one-PR path does not have. Three are needed before flake tickets move:

| Rule today | On yard |
|---|---|
| The issue is the key CI files sightings under | The ticket keeps its issue for life. A split makes new tickets with new issues; the original keeps the key |
| A capture PR merges and does not close the issue, when the cause was not found | The capture is its own ticket. On a `cause_not_found` park (review-rounds.md section 2b) the taker runs `yard ticket capture <ticket>`: it files an internal ticket for the capture change, whose PR body says `Refs` the issue, and sets the parent's hold to `sighting`. The parent is not blocked by the capture; the next sighting, with the capture's output, makes it ready and its diagnose runs again |
| Quiet close: after N days and M runs of the base branch's CI with no sighting, the issue closes with no fix; a later sighting reopens it | `[repos."<owner>/<name>"] quiet_close = { days = 14, base_runs = <M> }`. A ticket whose `sighting` hold has lasted that long gets a close request with reason `quiet`. A sighting comment on an issue whose ticket closed `quiet` reopens the issue and the ticket: `ticket.reopened`, state `open`, the record continuing. No other close is reopened: a sighting after any other close files a new flake ticket that names the closed one |

D-168-1 settles the three:

- The capture. `yard ticket capture <ticket> --title <text> --body-file <path> --by <role>` writes, in one transaction, the capture ticket, `capture.filed` {`capture`, `by`} on the parent, `unparked`, and the parent's `sighting` hold. It is refused, writing nothing, unless the parent's open park is `cause_not_found`; that park's condition becomes: the last `diagnose.done` is `not_found`, and no `unparked` with a `ruling`, no `diagnose.again` and no `capture.filed` follows it. Title and body are both required; an empty or whitespace-only body is refused. yardd appends to the body the parent's id, `Refs #<issue>` and the parent's `ruled_out` list. The capture ticket is in the parent's repo, kind `task`, internal, tier `normal`, filed by the role. After the capture the parent's position is `diagnose`, run on the list the first diagnosis used, not the `deep` list, once the sighting ends the hold. That brief carries the earlier `ruled_out` list and names the capture ticket and its PR. A capture does not use up `diagnose.again`, and a second `not_found` parks `cause_not_found` again.
- The quiet close. The clock starts at the later of the time the hold was set and the newest sighting comment; a hold cleared and set again starts over. `days` counts whole days. `base_runs` counts distinct base-branch commits with at least one workflow run on that branch that finished `success` or `failure` since the start. yardd asks GitHub only once `days` are met, at most once a day a ticket, and when the request fails nothing closes on that pass. Both must be met. `base_runs` absent means 0; `quiet_close` absent means no quiet close; `days` is required. A run counts when it finished at or after the start, whenever it was created. The close is asked for once: a ticket with a close request already open keeps it and its reason, and a hold cleared and set again while GitHub is being asked is judged afresh, not closed on the old hold's days and runs. An issue outside the repo's `only_label` fence, or with a `skip_labels` label, is not closed.
- The reopening. A sighting posted after the quiet close was asked for, on a ticket closed `quiet`, appends `ticket.reopened` and puts the position at `diagnose`, with no hold (of any kind) and no park; one that arrives while the close is still running opens the ticket once the close has finished. A sighting posted before the ticket's `sighting` hold was set does not end that hold. A close of a reopened ticket is judged by its own events: those before `ticket.reopened` are not under way, and the 30 days its saved work keeps run from its latest close. The diagnosis runs on the ordinary list with the earlier `ruled_out` in its brief. Nothing earlier is cleared: a used `diagnose.again` stays used.

Rejected: letting one ticket merge several PRs. The conductor's position, the reviews and the after-merge steps all assume one, and the capture is a different change with its own review.

## 5. After the import: one record, two doors

The spec settles who owns what (section 4.2): yard owns a published ticket's title, body and state and writes them to its issue; GitHub owns what outsiders write, pulled one way. Built today: the resolution note and the issue close. Missing, and specified here:

| Direction | Rule |
|---|---|
| New issue on GitHub | `yardd` reads each configured repo's issues updated since its cursor (asked from one second before it, because GitHub's times have whole seconds and `since` can leave out an issue changed in the second it names; an issue read twice is no change), every `[github] issue_poll_secs` (default 300), and not at all while launching is paused, so the switch's import (section 7, steps 4a to 6) is the first to make a ticket from an issue. An issue with no ticket becomes one, `outside` as its author says. It takes the import's mapping (section 2): kind, carried labels, milestone and `skip_labels`. State labels are ignored: it parks `imported` for the triage role, and triage sets its state (D-165-1). Under `only_label` an unlabelled issue makes no ticket: it is the old tools' until the label goes on or the switch removes the key |
| Outside comment | Stored in the archive against the ticket. The outside comments one poll finds on one ticket go into one new topic with that ticket set, addressed to the triage role. Rejected: posting into a topic that is closed, which nobody is shown (D-165-1). It never enters a job's brief by itself: a role that wants it there writes a note in its own words. Text from outside is data, not instruction (identities.md) |
| Someone edits an issue yard owns | While the ticket is parked `imported`, an edit to the issue's title or body is taken into the ticket. After triage yard's text is the source: any difference from the text yard last published is overwritten, and the replaced text is kept in the archive as a comment, whoever made the edit, since the API does not say who did. Nothing is lost and the triage role sees it (D-165-1) |
| A report of a vulnerability | Belongs in a private advisory, which is not an issue and which yard never reads. One filed as an issue by mistake is handled by the repo's people; a `skip_labels` label keeps it out of yard from the next poll |
| Yard to GitHub | On a change to title, body, state, carried labels or milestone, `yardd` writes the issue. A ticket made with `yard ticket new` gets its issue then, unless `--internal`; a ticket made in yard and not `internal` gets an issue on its first publish, closed at once if the ticket has closed. Yard adds and removes only the carried labels: the `only_label` label and labels people added stay. A carried label or the milestone changed on GitHub is put back to yard's value. Rejected: writing the exact label set, which removes the trial label (D-165-1). The issue's body ends with a hidden line holding a random word kept for the ticket, so an issue filed whose number was not recorded is found again by that word, never by its text |
| Closed on GitHub by hand | Read as a close request, recorded as made on GitHub by that login; the conductor's close steps run |

So new work is filed in yard, and GitHub stays the public front door. A role files with `yard ticket new`; a person outside files an issue.

## 6. The trial

The spec's order is a trial beside the old tools, then the switch. Two systems must never work one issue.

| Rule | Detail |
|---|---|
| The fence | A label, `yard`. The old tools refuse an issue that carries it; yard, with `only_label = "yard"`, imports and polls only those. The label goes on before the import and is the single thing both sides read |
| Where the old tools check | At their choke points, not in each launcher: the command that starts a ticket, the command that starts a job, the command that merges, and the query that lists what is ready. Measured on the first repo's tools: about 25 lines. Triage is a reader too: the role that moves process labels leaves a labelled issue's labels alone, or two systems write one state |
| What goes in | Only an issue no lane of the old tools has started: the fence stops a start and a merge, not a job of a lane already running, so labelling work in flight would leave two systems on it until its merge was refused. Among those, small ready bugs and docs tickets: no plan needed, Linux only, no test that must start the product's own sessions, no check that runs only on the base branch |
| What stays out until proven | Flake and diagnosis tickets (they need `yard job cancel` and host marks), anything marked for the Mac |
| Sending one back | `yard ticket return <ticket> --why <text>` does for one ticket what `yard export github` does for each (section 8, step 2): it pushes the saved head to the ticket's branch, writes the one comment with the ticket's parks, decisions and notes so the old tools' roles can read them, and puts back a process label by export's rule. Then it closes the ticket in yard with the close reason `returned`, without closing its issue, and removes the trial label; with `only_label` unset that removal does nothing. It is refused on a running ticket and on an internal ticket with no issue. Rejected: returning with no process label, which leaves an issue the old tools never pick up (D-166-1) |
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
| 0 | The go. The trial's bars and the preconditions holding make the switch possible, not due: the roles report that they hold, and the evening is chosen by the person the product answers to. There is no calendar date | Owner |
| 1 | The preconditions below hold | Coordinator checks |
| 2 | Turn the old tools off for the repo: a marker their start, job and merge commands read and refuse on, the same places as the trial's fence. For the first repo's tools the marker is a label defined in the repo, `yard-off`: the repo is off while the label exists, it is one source every host reads, creating it and deleting it are one action each, and a read that fails for any other reason refuses. It goes first, because a scheduled tick of the old tools fills any slot the drain frees | Tooling role |
| 3 | Drain. Park every running lane with its reason, or let it merge. A park here pushes the lane's branch in the same act: a commit that exists only in a worktree is lost otherwise. About 30 minutes for parks; 4 to 8 hours to let most merge | Scheduler role |
| 4 | Write the what-it-waits-on file for every parked ticket, first line `for: <role>` (a role's name or `owner`), second line `round: <n>` when fix rounds were used | Scheduler role |
| 5 | `yard import github <repo> --parks <dir> --dry-run`; the three roles read it and fix labels or files until it is right | Roles |
| 6 | The real import | Coordinator |
| 7 | Start the roles on yard: their activations, the dispatcher's launches | Coordinator |
| 8 | Remove the `yard` trial label and the process labels from every issue; neither has a meaning after the switch | Coordinator |

Preconditions:

| Needed | From |
|---|---|
| The box install | The owner's step list |
| Per-repo settings, slots, required checks, caps and guards | repos.md S1 to S5 |
| A list of models per step, and readings from jobs | models.md M1, M2 |
| Parks with takers and topics; `environment` and `denied` | parks.md P1, P5 |
| Review causes and rulings | review-rounds.md RR1 onward |
| Identities enforced, roles from config | identities.md tickets 1 to 10 |
| The three roles' charters for yard | Section 9 |
| The old tools' fence, merged | Section 6 |
| The trial's bars | Section 6 |
| The repo's own blockers for running under yard are merged | Named by the scheduler role at the time |

## 8. Backing out

For 14 days after the switch the old tools stay installed and untouched.

| Step | Detail |
|---|---|
| 1 | Pause yard's launches for the repo and let running jobs end or cancel them |
| 2 | `yard export github <repo>`: first check every ticket, and refuse, listing the tickets, while any ticket is running or any state has no `export` entry; nothing is written until every ticket maps. Then, for each open ticket, push its saved head to its branch, and write its parks, decisions and notes as one issue comment, as `yard ticket return` does. Put back a process label: the one the issue carried at import (the ticket records it as `imported_label`) when the ticket's state is still what that label mapped to, and otherwise the label `[repos."<owner>/<name>".export] state` gives for the state it has now. The comparison is of the coarse state only: ready, blocked or parked, never the taker; a held ticket maps as blocked. That table is one label per state, because the import map is many to one (two labels both mean ready) and cannot be read backwards. Write each blocker edge into the comment as "blocked on #N", and each decision with its id at the start of a line: `D-<ticket>-<n>`, or the old `ref` for an imported ruling. So the old tools find both. Before any write, each rendered comment, marker line included, that holds a decision is matched against `ruling_pattern`, and a ticket's plan note, where it has one, against `plan_pattern`; a ticket with no decision or no note has nothing to match. A miss refuses the export for that repo and writes nothing. The comment holds the decisions last, and an import reads every decision from a comment that carries the export marker. A ticket whose latest wip save failed is refused: its newest work is saved nowhere. Each ticket is claimed (holder `export`) from the first check to the last write, so no job starts on it meanwhile; a return closes the ticket in yard before it takes the trial label off. The comment carries a marker line holding the ticket's id: a later run finds its comment by the marker, edits it in place, and leaves it alone when the text is the same, so an issue has one comment however many runs (D-166-1) |
| 2a | What an export does not restore: the old tools' review verdicts and file claims. A fresh review run and a fresh claim at launch replace them. State files the old tools keep on a host are rebuilt by their own takeover step |
| 3 | Remove the marker (for the first repo's tools, delete the `yard-off` label). The old tools read issues, labels and branches, as before |

What a back-out loses: yard's event history for those tickets stays in the store and is not on GitHub; a ticket filed in yard as `internal` has no issue and must be filed by hand.

After 14 days with no back-out the old tools are removed by their own PRs (spec section 7), and `yard export` stays as the way out of yard for any repo.

Rejected: keeping process labels in step during the 14 days. It would be a second writer of state for every ticket to save one command on a path that should not be taken.

## 9. Roles and briefs

Roles. Each role needs a charter file for yard (roles.md section 1). A role drafts its own from its current role document: what it is responsible for and what it may decide stay; every command of the old tools is replaced by yard's or dropped. Another role ratifies the draft, and the owner approves its section `## May decide` (roles.md section 1). The drafts are due before the trial ends, because the trial is where they are tested.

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

Rejected: a preamble file in the repo. A lane's PR could change the instructions every later job gets, and the config is what a role reviews.

Tickets that cannot run as designed:

| Kind | Answer |
|---|---|
| Mac only | `yard ticket mark <ticket> host:<name>` (identities.md) |
| A test that refuses to run inside the product's own session, when the job's harness is the product | A ticket-level limit on harness, below |
| A loaded repeat run for a flake | `yard slot run`, and `yard job cancel` to stop it (repos.md, parks.md) |
| A check that runs only on the base branch | `main_checks` (repos.md section 4) |

`yard ticket mark <ticket> not-harness:<name>`: every job of the ticket, its reviews and verifies included, skips each list entry whose `harness` is that name (models.md section 1), by the rules of models.md section 3; a name no entry carries is refused. With no entry left, the ticket waits and the wait names the mark. It is a mark like `host:`, set by a role. `yard ticket mark --clear not-harness:<name> --all <repo>` removes it from every ticket of a repo, for the day the cause is fixed.

Nobody knows in advance which tickets need it: the need shows when a test refuses to start. So a repo's config can name the fix where a park's text, whatever its reason, matches:

```toml
[[repos."<owner>/<name>".environment_hints]]
pattern = "from_session"
hint = "This test will not start inside the product's own session. Set the mark not-harness:<name> and unpark."
```

The text matched is the park's `seen` before hints are added; each matching hint is added once.

`pattern` is matched as a case-sensitive substring of a park's text, whatever its reason. The hint is added to the park's `seen`. The taker sets the mark and unparks; the ticket does not go back to the old tools. The mark arrives with V4b; until then the taker moves the ticket by hand.

## Open

| Question | Why it is not settled here |
|---|---|
| A model that fails on one host only | A reading is per provider, not per host, so nothing records "this entry is dead here". Left to models.md once it has happened under yard |

## Contract changes

| Where | Change |
|---|---|
| spec.md 4.2 | The import and the pull of outside issues are as this document gives them |
| contracts.md Store | Tickets gain `labels`, `milestone`, `branch`, `rounds_before`, `imported_label`, `diagnose_first`, `hold`; the ready list leaves out a held ticket; new archive table with a full-text index; decisions gain `ref` |
| contracts.md Config | `[repos."<owner>/<name>"] labels`, `ci_labels`, `only_label`, `team_logins`; `.export` (`state`); `sighting_logins`, `quiet_close`, `environment_hints`; `.import` (`kind`, `diagnose_first`, `skip_labels`, `default_kind`, `state`, `blockers`, `unmapped_blocker`, `ruling_pattern`, `plan_pattern`); `.docs`; `[github] issue_poll_secs` |
| contracts.md Events | `parked` reason `imported`; `ticket.reopened`; the close reasons `quiet` and `returned` |
| contracts.md CLI | `yard import github`, `yard export github`, `yard ticket return`, `yard ticket label`, `yard ticket milestone`, `yard ticket hold`, `yard ticket capture`, `yard ticket new --diagnose-first`, `yard archive search`, `yard archive show`; the mark `not-harness:<name>` |
| briefs | `{{docs}}`; the existing-work paragraph of section 4 |

## Tickets

Each is filed by the coordinator. V1 to V4b are needed for the trial; V5 to V7 for the switch; V8 before flake tickets move.

### V1. Labels, milestone and branch on a ticket

Done when:
- [ ] `labels`, `milestone` and `branch` exist, with `yard ticket label`, `yard ticket milestone` and the two list filters.
- [ ] `diagnose_first` gives a `task` the diagnose step; `yard ticket hold --until`, `--sighting`, `--issue`, `--clear` exist; a ticket with any hold is not on the ready list; a date hold ends by itself.
- [ ] A ticket with `branch` gets its worktree from that branch and the brief paragraph of section 4; `rounds_before` is added to the round number wherever the round limit and its alert are judged; `open_pr` returns the existing PR.
- [ ] Tests: a ticket with a branch and an open PR on the fakes is built, checked, reviewed and merged through that PR with no second PR; a ticket imported with `rounds_before` 5 parks `round_limit` when its first fix round on yard would start.

### V2. The import

Depends on: V1; parks.md P1.

Done when:
- [ ] `yard import github` follows section 3: the kind and state maps, `skip_labels`, `diagnose_first`, the blocker rules (date and sighting holds, gates, parks), edges from "blocked on #N", parks with reason `imported`, rulings as decisions with `ref`, the newest plan as a note, `only_label`, `--parks` (with `for:`, `round:` and `branch:`), `--dry-run`.
- [ ] Park files are `<issue number>.md`, any other name failing the run; a park file adds to the state map's edges and holds and its park is written over the state map's; a file for an issue not imported is a warning.
- [ ] The import writes `labels`, `milestone`, `imported_label`, `outside`, `rounds_before` and `branch`; `branch` only from a park file; no PR number.
- [ ] The `GitHub` port reads an issue's state, and one store function ends the `issue` holds whose issue has closed; nothing runs it on the tick yet.
- [ ] Tests on the fake `GitHub`: a second run writes nothing; a run stopped half way and run again ends with the same store as one full run; a blocked issue naming an open issue gets an edge, one naming an open issue outside the fence gets an `issue` hold that ends when that issue closes, one naming both an open issue and a date gets the edge and the hold and is ready only after both, one matching a date rule gets a hold, two matching one gate rule share one gate ticket, and one matching nothing gets a park; an issue with a skip label is not in the store; a dry run writes nothing and prints every ticket.

### V3. The archive

Depends on: V2.

Done when:
- [ ] Closed issues and all comments are stored and indexed by the import; `yard archive search` and `show` work; nothing in the archive is offered by the dispatcher.
- [ ] Tests: a ruling id in a closed issue's comment is found by search; an issue with a skip label is not in the archive.

V4 is cut in two (ruling on t-72): V4a needs V1 only; V4b needs models.md M1.

### V4a. Docs named in briefs

Depends on: V1.

Done when:
- [x] `[repos."<owner>/<name>".docs]` loads and `{{docs}}` is filled as section 9 gives it, in every brief that has `{{brief}}`.
- [x] Tests: a ticket with an area label gets that label's docs; a fix whose diff touches a mapped path gets that path's docs; a missing file is left out.

### V4b. The harness mark and environment hints

Depends on: models.md M1; identities marks ticket, parks P2. Replaces V4c.

Done when:
- [x] `not-harness:<name>` is a mark; every job on a marked ticket, reviews and verifies included, skips that harness's entries and waits when none is left; `yard ticket mark --clear not-harness:<name> --all <repo>` removes it from every ticket of the repo.
- [ ] A park whose text matches an `environment_hints` pattern carries the hint in `seen`, for any reason; tests for `job_failed` and a failed check, and that a second park of the same ticket does not double the hint.

### V5. Issues in, tickets out

Depends on: V2, V3.

Done when:
- [ ] The poll of section 5 makes a ticket from a new issue with the import's kind, carried labels, milestone and `skip_labels`, ignores its state labels, parks it `imported` for the triage role, and stores outside comments in the archive and in one new topic per poll and ticket, addressed to the triage role.
- [ ] The poll sets `low` and the `fixes_main` mark from `low_labels` and `fixes_main_labels` as the import does (order.md section 5, D-137-1), through `import::poll`, which O4 built and V5 extends (`import::from_labels`, `Store::set_from_labels`): `by` = `import`, `why` = `label <name>`, read once when the ticket is made. A test: an issue with a `low_labels` label that arrives after the import becomes a `low` ticket, and a label added after its ticket exists changes nothing.
- [ ] A change to a published ticket's title, body, state, carried labels or milestone is written to its issue; a ticket made with `yard ticket new` gets its issue then, unless `--internal`. Yard adds and removes only carried labels; a carried label or the milestone changed on GitHub is put back.
- [ ] A comment by a `sighting_logins` login ends a `sighting` hold. While the ticket is parked `imported` an edit to the issue's title or body is taken into the ticket.
- [ ] Tests: under `only_label` the poll makes no ticket for an unlabelled issue and makes one when the label is added; an outside issue becomes one ticket across two polls; an outside comment is in no brief; two outside comments found by one poll go into one new topic; an edit after triage is overwritten and the replaced text kept as an archive comment; the trial label and a label a person added survive a publish (D-165-1).

### V6. Return and export

Depends on: V2.

Done when:
- [ ] `yard ticket return` and `yard export github` follow sections 6 and 8: return pushes, comments, puts back a process label, closes with reason `returned` and removes the trial label; export checks every ticket before it writes.
- [ ] Tests: after an export every open ticket's branch on the fake holds its saved head, its issue has one comment with its parks and decisions, and its process label is `imported_label` when its coarse state is unchanged and the `export` table's otherwise, for a ticket imported from each of two labels that both map to ready; each edge is in the comment as "blocked on #N"; each decision's line starts with its id; a second export edits no comment when nothing changed and adds none; an export with a running ticket, a state with no `export` entry, or a comment `ruling_pattern` does not match writes nothing; `yard ticket return` is refused on a running ticket and on an internal ticket with no issue (D-166-1).

### V7. The switch, rehearsed

Depends on: V1 to V6.

Done when:
- [ ] The steps of section 7 are run end to end against a copy: the repo's issues imported into a scratch store with `--dry-run` reviewed by the three roles, and the differences they find fixed in the maps.
- [ ] The step list, with the exact commands, is in the install document.

### V7a. An answer given in a role's session

Specified in identities.md section 4a; listed here because the switch needs it: the roles' work with the owner happens in their sessions.

### V8. Flakes: capture tickets and quiet close

Depends on: V1, V5; review-rounds.md's `cause_not_found` park.

Done when:
- [ ] `yard ticket capture` files the capture ticket and sets the parent's hold, as section 4a gives it; the capture's PR body says `Refs` and its merge closes no issue.
- [ ] `quiet_close` closes a ticket whose sighting hold has lasted the days and base-branch runs configured; a sighting on its issue reopens issue and ticket with `ticket.reopened`; a ticket closed any other way is not reopened.
- [ ] Tests: a not-found diagnosis, a capture merged, a sighting, a second diagnosis that confirms, a fix merged, with one issue throughout; a quiet close and its reopening.

## Amendment 2026-12-12: Fiber's first batch

Sections 1 to 9 are built: V1 to V8, repos.md S0 to S5, parks.md P1 and P5, the identities tickets, the red release run hold (order.md, Amendment 2026-12-09), and the old tools' trial fence in their start and merge commands. This amendment says what is left before the first Fiber ticket runs on yard, and sets the trial's first batch. Fiber's facts here come from its surveyor and flywheel roles.

### When

No yard lane on Fiber before Fiber's v1.0.0 release has shipped. Two pipelines merging in a release week is a risk with no gain: the first batch is post-release work. The batch starts on the first day after the release when the rows of "What is left" are done.

### The first batch

Four issues from Fiber's `v1.1` milestone, all `ready-for-agent`, chosen for a small blast radius:

| Issue | What | Why it fits |
|---|---|---|
| #6070 | Docs: what counts toward a connection's 4,096 unanswered commands | Docs only |
| #5898 | One journey test failure | One test, one area |
| #6069 | A tool-setup eval kit in `research/harness-bench` | No product code |
| #5913 | Fix the new toolchain's lints | Mechanical, but it touches many files: it runs alone, after the others merge |

The old tools keep everything else: tickets marked `needs-plan` or `blocked`, the `area:reviewer` and providers tickets, and any ticket with a ruled route on an existing branch. #6044, a flaky test that fails only on macOS, waits for the second batch, once the Mac host is in: a Linux host can neither reproduce it nor prove a fix. Section 6's "What goes in" rule still holds: no ticket a lane of the old tools has started.

The batch passes when, within 7 days of its start, 3 of the 4 have merged under Fiber's unchanged merge rule, with no owner action, no bypass of a rule or guard, no hand repair of a ticket's head, and spend inside the share set for yard below. Section 6's bars for the switch are unchanged. A batch that passes widens the trial to `needs-plan` tickets, which take Fiber's planning step first.

### Fiber's settings

| Setting | Value |
|---|---|
| `only_label` | `yard`, the label both sides already read. The old tools' ready list skips it too (one filter, the flywheel role's) |
| `check` | `scripts/check`. Its last line is `scripts/check: PASS` or `scripts/check: FAIL (exit N)` |
| `failed_test_pattern` | cargo-nextest's failure line, measured from a real failing run before the batch starts |
| `required_checks` | `["CI"]` |
| `main_checks` | `["CI"]`, with `red_main_holds_merges = false` (order.md, Amendment 2026-12-12). Fiber's workflow says a red post-merge run never holds merges: `main` is fixed forward, and each failure is a red `main` bug that the next ticket choice takes first. So a red `CI` on `main` holds no merge, while a ticket that fails only on main's break waits `main_red` and is not sent to a fix round. Until O10 merges, `main_checks` is `["no-check-holds-merges"]`, which loses that wait |
| Release run | Fiber's nightly workflow, so a red nightly holds merges until a rerun passes (order.md, Amendment 2026-12-09). Today the old tools hold this by hand. A ticket marked `fixes_main` merges through the hold, as order.md section 4 gives it, which carries Fiber's rule that the nightly's fix merges |
| `lanes` | 2 for the batch. The old tools keep their lanes on the same host and the same subscriptions |
| Docs | `always`: `AGENTS.md`, `docs/workflow.md`, `GLOSSARY.md`. `by_step` build: `docs/code-quality.md`, `docs/code-quality/lints.md`, `docs/testing.md`. `by_label` `area:tui`: `docs/testing/screens.md`, `docs/testing/fakes.md`. `rule`: "When code and a doc disagree, the doc wins." |
| Models | The builder and its reviewer come from different model families, as Fiber's workflow requires. A model the old tools keep out of review stays out |
| Pull requests | Opened as drafts, with the `mutants` label, and marked ready when the review rounds are done (below) |
| Round limit | 4. Rounds 2 and 3 need the flywheel role's grant, which on yard is an unpark with a ruling |
| Parks | Process parks (rounds, CI, the nightly, PR shape) go to flywheel. Spec gaps, builder questions and anything a user sees go to surveyor. Host and tool parks go to switchyard. The workaround that sends yard's own parks to design ends before Fiber is configured |

### What is left

| # | Item | Owner of the work |
|---|---|---|
| F1 | The new box installed, with yard's worker on it | Owner, then the yard coordinator |
| F2 | Fiber's block in yard's config, as above; `yard doctor` clean for it | Yard coordinator |
| F3 | The old tools' ready list skips `yard` issues | Flywheel |
| F4 | `failed_test_pattern` for cargo-nextest, measured, and the local check's time on the box read from the old tools' gate journals | Yard coordinator |
| F5 | A second review for named paths (below) | Yard ticket |
| F6 | The charters for flywheel and surveyor on yard: what each decides and which parks it takes | Each role, ratified by the other |
| F7 | The old tools' figure for hands per merged ticket, for the batch's kind of ticket. Counted on 2026-12-12 over 7 merged `ready-for-agent` tickets: a median of 1 flywheel ruling and a mean of 2.3, or 2 and 3.3 counting the mark-ready step. `needs-plan` tickets take 6 to 15 | Done |
| F8 | t-350's findings that a second repo needs | Yard tickets |
| F9 | Draft pull requests (below) | Done (t-631) |

### A second review for named paths

Fiber's surveyor asks for a second review, from a third model family or a surveyor approval on the PR, on changes to its reviewer, its sandbox and permission code, and its release and update channel. A quiet change there is a safety regression. Yard has no rule for this.

A repo's config names the paths, with the role whose approval stands in for the second review:

```toml
[repos."<owner>/<name>".second_review]
paths = [
  "crates/loop/src/reviewer", "crates/routing/src/reviewer", "crates/main/src/reviewer",
  "crates/loop/src/sandbox", "crates/tools/src/shell/sandbox", "crates/loop/src/permission",
  "crates/config/src/rules", "crates/contract/src/rules", "crates/log/src/escalations",
  "crates/cli/src/login",
  "crates/cli/src/release", "crates/cli/src/update",
  "crates/extensions/src/release", "crates/extensions/src/update",
  "scripts/release",
]
role = "surveyor"
```

The paths are prefixes, so a test file beside the code matches too: weakening a test there is the same regression. The list is Fiber's, as its surveyor settled it: the reviewer, the sandbox and permission rules, the record of what the reviewer allowed, provider login, and the release and update channels of Fiber and its extensions.

When a pushed head's diff touches a named path, the merge waits for one more review, from a model family neither the builder nor the first reviewer used, or for `role`'s approval of that head, given with `yard approve <ticket> --head <sha>` (D-630-1). The wait is a merge wait with cause `second_review`, not a park; `yard ticket show` and `yard status` show it and what it waits for. The merge step records what the head touches as `second_review.due`, and the pipeline's `second_review` node, after `behaviour_review`, runs the review once the findings already open are fixed. It takes the `review` list and skips every family on the ticket's build, fix and first review jobs, a first review attempt that failed included. A fix that later runs on the second reviewer's family voids that review: the merge waits for `role`. An approval counts only while its role is the repo's current `role`; after the role changes, an old approval neither merges the head nor stops the review. With none left the cause stays `second_review` and its detail says no third family is configured, until `role` approves. Its findings go through the usual fix rounds, and their verifies are that node's. An approval counts only for the head being merged: a new head needs a new one.

A diff that changes what a required check does needs `role`'s approval whatever the paths, as Fiber's workflow already says; no review stands in for it. The files that change a required check are anything under `.github/workflows/`, whether or not `check_paths` lists it, those the repo's `check`, `check_tests`, `format` and `merge_check` commands name as a path (a command's first word, when it holds a `/`), and the prefixes of the key's `check_paths`. Yard guesses no further.

Until F5 merges, the batch carries no ticket that touches a named path.

### Draft pull requests

Fiber's workflow keeps a pull request a draft until its review loop is done. A draft runs the same CI jobs, with mutation tests only once the `mutants` label is on, and reports its verdict as `CI (draft)`. Marking the PR ready runs CI again at the same head, reusing that head's mutation pass, and reports the required `CI`. Yard opens every PR ready today.

A repo's config says so:

```toml
[repos."<owner>/<name>".pull_requests]
draft = true
labels = ["mutants"]
draft_checks = ["CI (draft)"]
```

With `draft` set, yard opens the PR as a draft carrying `labels`. While GitHub shows the PR as a draft, CI on a pushed head is judged against `draft_checks` in place of `required_checks` (a PR that is already ready, marked by hand or adopted ready, is judged against `required_checks`), so the review rounds and their fix pushes go on as today. When the last review round ends with no open finding, yard marks the PR ready and the head waits for `required_checks` as usual. A head pushed after that, by a fix for a failed check, keeps the PR ready. Marking ready is yard's own GitHub call, made with yardd's credentials, so a lane needs no new permission. It needs the same pull request write access yard already uses to open PRs; if the App's installation on a repo lacks it, widening the installation is the owner's decision, not part of this ticket.

As built (t-631):

- `draft` defaults to false, so a repo without the table opens PRs ready as before. Config load refuses `draft = true` with no `draft_checks`, and an empty name in either list.
- The PR is marked ready at the merge step, after a merge hold is read, through GitHub's GraphQL `markPullRequestReadyForReview`; REST has no call for it. The record gets `pr.ready`, and from then on every head waits for `required_checks`, as does the CI wait clock.
- An error that may clear (a 5xx, a timeout, a rate limit) is waited out once, as other GitHub calls are, and recorded as `pr.ready_retry`. A refusal (403, 404, 422), or a second such error, parks with cause `ready_failed`, with GitHub's status and message in `seen`. The park goes to the repo's tools role, by default switchyard (parks.md, section 2).
- `yard doctor` reads the agents App's installation on each repo with `draft = true` and fails when it lacks `pull_requests: write`. When it cannot read the installation, for example because the key is readable only by yardd, it says so in a note. Yard never widens the installation.

Before F9 merged, Fiber's flywheel marked each batch PR ready by hand when its review was done, as it does for the old tools, and that counted as a hand in the batch's measures.

### Not in the batch

- A ticket that needs a provider's credentials for a live-model test.
- A second fix PR on a ticket whose first PR is still open. The old tools split such a fix into a new ticket. Yard does the same until it is shown to be common.
- The old tools' retirement for Fiber. That waits for section 7's switch.
