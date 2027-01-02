## Reviews

A ticket has a `revision`, 1 when filed and raised by each `yard ticket edit <id> --at <revision> [--title <text>] [--body-file <path>] [--running]`, which changes an open ticket's title or body and appends `ticket.edited` holding the text it replaced.
Every configured role and admin may edit any open ticket, whoever filed it; the console owner may edit title and body through the session route, but a lane and a worker may not.
`filed_by` decides only who hears first of a missing part.
An edit whose `--at` is missing or is not the ticket's revision is refused, naming the current revision, so two edits from one revision cannot both win.
While the only unfinished job is `questions`, title and body edits need no `--running` (which remains accepted), and the edit says the questions step will read the new text.
The running job is not stopped: if it succeeds on an older ticket revision, its entire result is dropped and questions runs again on the new revision before any build, with the comparison and result write atomic with edits.
Failed or stopped questions jobs park as before; edits that do not raise the revision cause no rerun.
While any other job of the ticket has not ended an edit is refused, naming the job and `--running`; with `--running` it goes through, the running job keeps the brief it started with, and the next job reads the new text.
An edit changes text only: blockers, tiers, holds and marks keep their own commands.
Tickets belong to no channel; `yard post --work` and `yard topic place --work` place threads, not tickets.
`yard ticket show` prints `revision:` and its JSON and `GET /api/tickets/{id}` carry `revision`.

A console owner may also change priority, milestone and labels and may hold or close an open ticket under the role commands' limits, as `owner`; lanes and workers gain no permissions.
These writes and their Activity entries are atomic, a no-op writes nothing, and a closed ticket refuses them.
Milestones must already exist and a label batch is all-or-nothing.
Hold and close take a one-use action challenge; confirmation, hold-clear notices and close preservation are in console-api.md.
The socket still refuses `owner` as actor.

A ticket's body opens with two parts, before `## Done when`: `## Problem`, what goes wrong today, and `## After this`, what is different after it merges (`docs/design/descriptions.md`, sections 2 and 3).
Nothing parks, refuses or holds a ticket on their absence.
The question pass checks every ticket for them (`briefs/questions.md`) and gives a `DESCRIPTION:` line; when it names a missing part, the conductor writes one `note` post from `yardd` naming the ticket and the part, to the ticket's `filed_by` when that is a configured role, else to the role `[tickets] unknown_filer` names (a required key that must name a configured role, or config load fails), and goes on.
A ticket filed by `yardd` gets none.
`GET /api/rounds?days=<n>` (default 7, at most 90) returns `description_notes[]`, each `{filer, notes}`, the notes of the window per filer as the ticket stores it, most first; a filer that is not a configured role is counted under its own name though its note went to `unknown_filer`.

Every model job's brief is the ticket's title and body, then an `## Amendments` section listing its settled decisions (`D-<ticket>-<n>`), which override the ticket text.
Briefs live in `briefs/<kind>.md`, one per model job kind; a fix job sent a conflicting merge of main gets `briefs/merge.md` in place of the fix brief.
Every word a job is told lives in a brief file, read at run time; which directory a file is read from is in repos.md (A repo's own briefs).
The fix brief asks the job to give, in its form's `evidence`, for each finding it was sent that asks for a measurement or an explanation and not a change, what it ran or read and what that showed, at most 20 lines (review-rounds.md, section 3), and in its `claims` one claim per finding.

A repo's `[repos.<name>.docs]` (`always`, `by_step` keyed by job kind, `by_label`, `by_path`, `rule`; all optional) names the files every brief that carries the ticket lists under `## Repo docs`, through the placeholder `{{docs}}`: file names, never their text (move.md section 9).
The order is `always`, the job kind's list, the lists of the labels the ticket carries, then, for a fix, review, behaviour review or verify, the lists of the `by_path` keys the branch's diff touches, each file once, then `rule`.
A `by_path` key is a path prefix whose `*` parts match one directory each.
A named file not at the base branch's head as last fetched is left out and logged.
With nothing named and no `rule`, `{{docs}}` is empty.
The check job gets none.

- The question pass (`questions`) runs after the claim, and again when its successful result was for a ticket revision edited during that job.
  Questions park the ticket with `questions` until `questions.answered`.
  The pass gives its questions in its form's `questions`, a list that may be empty.
- `[models] review_family` (models.md section 1) says whether the family rule of a review is a bar (`"different"`, the default) or a preference (`"prefer_different"`).
  What this section says of a family other than the authors' is the first.
  Under the second, a review, behaviour or verify job takes the first usable entry of another family and falls back to an author's, `job.model_picked` then carrying `author_family`.
  Under either, a review is a fresh session and never resumes a build or fix job's.
- The first review is two jobs, each on a model family other than every family recorded on the ticket's build and fix jobs (each job's row records its model, family and provider when it starts; the pick skips an entry of one of those families, and with none left the pass waits, see Conductor): `review` (Standards and Spec, and whether the diff stays in scope) and `review-behaviour`.
  Each records its own review and `review.done`.
  Each finding carries a severity the reviewer gives (review-rounds.md, section 1j): `blocks` (the change breaks something it claims or touches, loses data, opens a security hole, or has no test for a claim) or `note` (anything else); a finding with none blocks.
  Only a blocking finding is open: it goes to a fix and holds the merge.
  A note is stored with the state `noted` and posted on the PR in one summary comment per review pass (each new note, with its file and line; a pass with no new note posts nothing, and a note an earlier notes comment on the PR already lists with the same text is not posted again; the post comes before the review is recorded); it is never a fix, never a thread to resolve and never holds the merge.
  The post is best effort: one that fails is logged and fails no step.
- After a fix, the verify is scoped: it gets the open findings, the fix diff (`git diff <head before the fix>..<head>`) and the fix job's report, answers each, and may add only a new P1 on a line the fix diff added or changed, cause `regression`; anything else it sees goes in `elsewhere`, and becomes a ticket (`sighting.filed`) when it is in code main already has.
  One on the branch's own lines is an open finding with cause `branch` (see below).
  It may change a finding's cause to `implementation`, `test_gap`, `spec_gap` or `environment` in `causes`, which may name only findings it was sent; a finding it lists in `preexisting` takes `older`.
  It never re-reviews the rest.
  A CI fix or check repair that changes a head any review has read owes a verify before the ticket is pushed or merged: prior readings stand, unread nodes still run in full, and consecutive repairs share the base before the first.
  Its diff is that CI fix or check repair and any repair of it, or, when a review fix still waited on its verify, everything from that fix's base, and one verify judges both.
  Its brief carries the failed checks the CI fix or repair answers and that job's handoff.
  On a line of its diff that the CI fix or repair added, changed or deleted, and there only, it raises in `new` a new P1, or a change that gets the check or CI to pass by weakening, skipping or deleting a test or check, or by hiding the failure instead of fixing its cause, unless the ticket or a recorded decision asks for it; the second blocks the merge too, and each takes the cause `regression`.
  It does not judge the whole ticket again.
  A CI fix or check repair that leaves the head unchanged owes none; a check repair does not count as a review round, and a CI fix round counts only toward `fix_ci`'s own limit, not the review round limit.
  A fix that changes no file (it refuted every finding, or only measured) is not committed: `fix.done` keeps the head, and the verify gets an empty diff and judges the refutations and the evidence on the report.
  It parks no more than a fix that committed: with or without `evidence`, the round goes on to verify, and before that verify the conductor sets the PR body again so its `## Evidence` holds the new blocks.
- A verify lists in `preexisting` the findings about behaviour this change did not introduce.
  Each closes and gets a ticket of its own, once across every record.
  A pre-existing finding or an `elsewhere` string is filed only when what it cites is on main as it says.
  `origin/<base>` is fetched first (nothing is merged), so main is read as it is now.
  The file is the one its first `<path>:<line>` names, else any file name in the text (a `/`, or a `.`
  and an extension, as in `worker.toml`); every file it cites must be on main, and the text's quoted spans that name no file (in backticks, single quotes or double quotes) must each be found as text in one of them (the line number is not checked; with no such span the files being there is enough).
  One that fails, or that cites no file name, closes on this ticket with no ticket filed, and a finding listed in `preexisting` still takes the cause `older`; `verify.done`'s `warning` names it as not found on main, with an `elsewhere` string's text, and the ticket's steps show that warning.
  Before that, its citation is checked against the merge-base of origin/main and the head (t-1024): a cited file the merge-base lacks, a cited `<path>:<line>` or `<path>:<from>-<to>` line (up to 200 lines) the branch added or changed, or quoted code no cited file at the merge-base holds, is the branch's own code.
  Such a finding is never filed as pre-existing: it stays open on this ticket, its cause `implementation`, and goes to the fix round; such an `elsewhere` string files no ticket and is added, in the verify's transaction, as an open blocking finding on this ticket with the cause `branch`, which goes to the next fix round (t-1034).
  `verify.done`'s `warning` says it cites code the branch added.
- Of two reviews of one head, node and kind (a retried or lost review job), the newer one's findings are the open set from that review: each finding only the earlier one raised that is still open closes as `superseded` in the newer `review.done`'s transaction, counts no review miss, and stays closed (review-rounds.md, section 1i).
  A review of another head supersedes nothing.
- Settlement is final.
  A verify is recorded without any finding the store shows closed, and the position ignores a verify's mention of a finding that `findings.settled` covers, before or after it.
- For findings recorded before finding causes: an `UNDECIDED` finding closes by a doc line the fix proposes.
  A verify holds a user-visible one for surveyor; when every open finding is held, the ticket parks with `surveyor` and does not merge until `findings.settled` or a ruling.
  `yard unpark --ruling` or `--ruling-file` on a `surveyor` park closes the open findings held for surveyor whose stored text starts `UNDECIDED:` with the ruling, as `findings.settled` does: `findings.settled` by the ruler with cause `disputed` comes before `unparked`, in the same transaction, and `unparked`'s `findings` does not name them.
  No fix round runs for them and no miss is written for them, so the next pass does not park on them again (t-263).
  A ruling that needs a code change is not lost: the decision is recorded, and the role sends the ticket back to fix citing it, as from any park.
  A `spec_gap` finding is never closed so (review-rounds.md, section 1f), nor is an open finding whose text does not start `UNDECIDED:`; a held one of those is named in `unparked`'s `findings`, leaves the hold, and gets one fix round past the round limit, its brief naming the park and the ruling.
  A `spec_gap` park closes none, since it asks only about its gaps.
  `--not-a-gap` is refused, writing nothing, on a `surveyor` park; the refusal names `yard unpark --ruling` without the flag.
  A bare `yard unpark` parks again at once.
  `yard settle` stays the path for a held finding that is wrong: it closes it with no fix.
- For findings recorded before finding causes: a finding is `UNDECIDED` when its text starts with `UNDECIDED:`; new findings use the cause `spec_gap`, which parks for a ruling (review-rounds.md, section 1d); the verify, not the reviewer, decides whether it is user-visible (#19).
  Findings held for surveyor are left out of the next fix job's input but still go to the verify (#19).
  The first review runs one kind per pass, `review` then `review-behaviour`, so a pass that dies between them redoes only the second (#19).
  A model's family comes from config, not from its id (#19).
  The questions brief asks only what must be settled to meet the ticket's done-when list, or what changes what a user sees (#33).
- `yard answer` records the answer as a decision of kind `role` and appends `questions.answered` and `unparked`, or for a `question` park `question.answered` and `unparked`; it fails unless the ticket's open park, read as `yard unpark` reads it (its last stop with no release after it), is a `questions` or `question` park, so a `park.moved` or any other record after the park leaves it answerable (t-1073).
  `--then <node>` is taken only on a `question` park, and only for a `job` node of the ticket's pipeline that runs on demand (not `repair`) and comes no later than the node that asked; any other is refused, naming why, and nothing is written.
  `yard settle <ticket> <findings>... --by <actor> --ruling <ruling>` (`--text` is its older name; a role must give it, console-api.md "A ruling") takes any finding of the ticket that is open, held for surveyor or not, so a role can close a finding a verify keeps open that it judges not a defect.
  It fails, writing nothing, when any finding is closed or belongs to another ticket.
  When the ticket's last record is a `round_limit` or `surveyor` park and the settle leaves no open finding, or a `finding_stuck` park and the settle leaves no stuck finding, whether or not other findings stay open (#274), `unparked` with the settle's `by` follows `findings.settled` in the same transaction, so the dispatcher runs the ticket again and it goes on from the position its events give (merge, when nothing else is owed); the output says `<ticket> may run again`.
  Otherwise a park or `spend.stopped` that was the last record is appended again after `findings.settled`, in the same transaction, the ticket stays stopped, and the output says what still holds it.
  A fix that has not been verified is verified first, even when the settle closed the last open finding, so nothing merges on an unverified fix diff.
  The conductor writes a `round_limit`, `surveyor` or `finding_stuck` park only if, read again in the write transaction, the record still places that park; a settle that landed after the pass read the record means the pass places the ticket again instead.
  A `role` decision is settled when recorded, so it reaches the briefs' amendments; the resolution note labels it `role` (#32).
- `yard unpark <ticket> --by <actor> --ruling <text>` (or `--ruling-file <path>`, `-` for stdin; `--note` and `--note-file` are their older names, and giving both forms is refused) records the ruling as a decision of kind `role` on the ticket and appends `unparked` with `ruling` the decision's name and `findings` the open `spec_gap` findings it answers (on a `surveyor` park, the findings held for surveyor that it does not close), in one transaction; it first closes the held `UNDECIDED:` findings, as above, in the same transaction (`Store::unpark_with_ruling`, which the console's unpark with a note uses too, as an `owner` decision); the guard an unpark runs holds for both writes.
  `--body <file>` (`-` for stdin; with it, a `--ruling-file` is read by the caller, and both reading stdin is refused) replaces the ticket's body with the file's text and appends `ticket.body_changed` with the old one, in the ruling's transaction; it needs a ruling, since the body of a ticket in flight changes only with a recorded reason, and a blank body is refused.
  `--doc <path>` records the path on the decision, so the Amendments entry names the document; it needs a ruling, and an empty or absolute path or one with `..`
  is refused.
  A ruling over 2,000 characters as given (whitespace counts), or blank after trimming, fails the command and writes nothing.
  Only admin and the roles may give a ruling, as for `yard answer`; a lane's own `unpark` of a park it may lift takes none, since the ruling would override the ticket in every later brief.
  On a park whose reason needs a ruling (`spec_gap`, `cause_not_found`, `no_ci_job`), an unpark without one, from the CLI or the console, is refused and writes nothing.
  On a `spec_gap` park the ruling also writes, in its transaction, one row in `misses` (kind `spec_gap`, `post_id` NULL, `ticket`, `finding`, `by` the one ruling, `why` the decision's name) per finding it answers and per party charged (`against`): `questions` when the record holds a `questions.done`, and the ticket's `filed_by` when that is a configured role; never the repo's role as the fallback taker, nor `owner` or `yardd`.
  A settle or a close writes no miss.
  `--not-a-gap` (review-rounds.md, section 1f) says `--doc` already settled the question and the review gave the wrong cause: it needs `--doc` and `--ruling`, and is refused, writing nothing, on any park but `spec_gap`, or when `Git::exists_on_base(repo, path)` (a fetch into the repo's clone, then a read of `origin/<main>`; yardd reads it in its own clone, `Lanes::exists_on_base`) finds no file at the path, as for a document only on the lane's branch.
  It sets `findings.cause` to `implementation` for each finding it answers, appends `unparked` with `not_a_gap` and `causes`, and writes one miss per finding against `review` and none against `questions` or the filer.
  `--ci-job <name>` and `--waive-proof` (review-rounds.md, section 2c) each need `--ruling` and answer only a `no_ci_job` park: on it exactly one is required, so a ruling alone is refused, and on any other park either is refused, each writing nothing.
  A name other than `[A-Za-z0-9._ -]+` of at most 100 bytes is refused.
  They append `unparked` with `ci_job` or `waive_proof`; only admin and the roles may give them.
  Without `--ruling` the command appends `unparked` alone, with `ruling` the newest settled decision recorded on the ticket after its last `parked` was written, when there is one.
  Each decision records the ticket's last event `seq` as it is written (`decisions.after_seq`), and the order is by it, not by the clock; a settle that keeps the park writes its ruling after the park's copy, so that ruling counts.
  When the last record is a `round_limit` park, either form appends `rounds.acknowledged` by the same actor just before `unparked`, in the same transaction: unparking that park is the acknowledgement, so the next pass starts the round instead of parking again.
  A role decision reaches every later brief through the amendments, and the PR body: the body has the parts of `design/descriptions.md` section 4 in its order, its `## Decisions` section listing each role decision as `- D-<ticket>-<n> (<by>): <text>`.
  When the PR is already open, every push sets the body again, whatever the ticket's decisions, so a note given after the PR opened, and a fix job's `CHANGED:` and `CHECK:` blocks, reach it at that push; every free-text field yard sends to GitHub (PR title and body, issue comments, the resolution note, the close reason) passes through one redaction at the GitHub port (`ports::github::redact`); a merge repair's note stays between the ticket's body and the decisions while the repaired merge is the head.
  When the PR step finds a PR already open for the branch with no `pr.opened` recorded, it sets the body the same way (#29).
- `yard approve <ticket> --head <sha> [--by <role>]` (a role or admin; `--by` is checked as on `yard ack`) appends `second_review.approved` with `role` the actor.
  It is refused when the ticket's repo sets no `second_review`, when the actor is not its `role`, when `head` is not the ticket's current head, and when that head is not pushed yet, read in the transaction that writes.
  The merge step carries an approval to a later head that differs from it only by merges of main and holds the same PR diff, recording `second_review.carried` (move.md, "A second review for named paths").
- Reviewers only answer; they never edit, commit, push or comment.
  The verdict reaches GitHub as the reviewer App's status on the exact head merged.
