# Design: a ticket and a PR say what they are for

Status: proposal, 2026-12-03.

## 1. The problem

A ticket that does not state its problem leaves readers and reviewers to infer its intent from the checklist.

## 2. The ticket

A ticket's body opens with two short parts, before `## Done when`.
The parts are those of the repo's `ticket.md` (section 5); yard ships the ones below.

| Part | What it holds | Limit |
|---|---|---|
| Title | The outcome as a sentence a user of the system would say: "A parked ticket shows who must act". A design document's code may follow in brackets: "(parks P1)" | One line, at most 80 characters (section 6) |
| Summary | Not in the body: the `--summary` field. What the change does for the owner or the team, in plain English with no code names, file names or ticket jargon: "The app tells you when a review finds a bug in a merged change" | One line, at most 140 bytes |
| Visible | Not in the body: the `--visible` field, yes or no, default no. Yes when the owner will notice the change: the app's behaviour, what they spend, an alert they get, something they must do | |
| `## Problem` | What goes wrong today, in words a reader who has not seen the code follows, with one concrete case | About 3 sentences, at most 600 characters |
| `## After this` | What a user sees or can do that they could not before. For a change no user sees: what stops going wrong, or what becomes cheaper | About 3 sentences, at most 600 characters |
| `## Done when` | The checklist the lane builds to | |
| `## Not in scope` | Optional. What a reader might expect here that another ticket holds | |

The summary and the visible mark are set at filing (t-1180): `yard ticket new` is refused without `--summary`, naming the flag, and with a summary that is blank, more than one line, or over 140 bytes.
`--visible` alone is yes; `--visible no` and leaving it out are no.
`yard ticket edit <t> --summary <line> --visible yes|no` changes either one, raises no revision (neither is brief text) and records `ticket.summary` with the values it replaced.
Both are owner-facing: the summary is what the console and the app show under the title, and what a status note quotes; the mark is how such a note picks what the owner will notice.
`yard ticket capture` is filed by a role and takes `--summary` (required) and `--visible` as `ticket new` does.
Tickets yard files itself (the conductor's flake and finding tickets) and tickets `yard import` copies over carry no summary and the mark no (D-1180-1); so does every ticket filed before t-1180.
The console and app show no summary line for them, never the title twice or a placeholder, and a status note treats them as not visible.
Every role brief that files a ticket asks for `--summary`.

"User" is whoever uses what the ticket changes: the person the product answers to, a role, a lane, an operator.

The two parts are prose, not lists, written for the owner, and name no file, function or table: those belong in Done when.

A split writes them for each part (pipeline.md, "Splitting a big ticket").
Every slice's body opens with `## Problem` then `## After this`, for that slice alone, then `## Done when` and the rest.
The parent's problem follows at the end under `## The problem of the ticket this was split from`, so a slice keeps its evidence and has one `## Problem`; it is left out when it is the slice's own text.

Not every ticket needs them.
A ticket a tool files from a failure (a flake sighting, a review finding filed as its own ticket) opens with the failure itself: its problem is that text and its outcome is always that the failure stops.
Asking for two paragraphs there gets boilerplate.
The rule covers tickets a role or a person writes.

## 3. Who checks it, and what a miss costs

A ticket already filed is not parked or held because of what its body leaves out.
`yard ticket new` checks before filing and `yard job end` checks a split form, as below.
A missing part is reported, counted and shown; it never stops a build.

| Where | What happens |
|---|---|
| The filer | Writes the two parts, as `yard ticket template` prints them (section 5). Each role's charter points at the command |
| `yard ticket new` | Before filing, print every warning on stderr and refuse, creating neither a ticket nor a GitHub issue, if a part is missing, over 600 characters, or holds code. Name `--as-is`, which files unchanged and prints the warnings. A lane filing a follow-up has the same check. With no warnings filing is unchanged. Tickets yardd files itself and filing from the app or console are unchanged |
| `yard ticket edit --body-file` | Print the same warnings after editing; none for a ticket `yardd` filed from a failure. `yard ticket close --split` prints the same for each slice; yard moves and fills nothing |
| `yard job end` on a split | The exception: it refuses a slice whose body does not open with `## Problem` then `## After this`, each with text, naming the slice and the part. The job is still running and fixes its own form, as for an empty title; nothing parks. Length and code are warnings in the answer |
| The question pass | Already reads every ticket before a build (`briefs/questions.md`, `briefs/questions-task.md`). Its brief gains one check, below. When the check fails, `yardd` sends the filer one notice naming the ticket and the missing part, in no thread, which wakes a role it is to (console-api.md, What `yardd` posts; t-697), and the pass carries on to the build. It asks no question for it and parks nothing |
| The count | Each such note is counted against the filer in the rounds report (review-rounds.md), beside its other figures |
| The console | A ticket with neither part says so on its page (console-api.md) |

The check, word for word:

> Does the ticket say, in words a reader who has not seen the code follows, what goes wrong today and what is different after? Read meaning, not headings: a problem under "What happens" or "Why" counts. If either is missing, or only restates the title or Done when, name which in your form's `description`.

`description` is one of `ok`, `problem`, `after`, `problem,after`, a field of the question pass's form (pipeline.md, section 3).
A missing one counts as `ok` and sends no note; `yard job end` refuses any other value, so the job corrects it.

What counts as code is a shape, not a judgement: a backtick, a path (`src/bin`, `config/settings.ini`) or source file name, a name like `a_b`, `aB`, `a::b` or `f()`, or a `--flag`.
A link is not code, nor are two plain words with a slash between them, as in and/or: one slash makes a path only beside a usual directory's name (`src`, `bin`, `docs`) or before a file name with an extension.

Why it does not park.
A product repo that yard serves may rule that no check refuses or blocks on what a body says, and the first one does: its earlier tools once gated on body wording, and lanes spent rounds fixing prose, not code.
A park here would also come at the worst moment, after a lane has a slot.
The question pass still asks its questions when a ticket is too unclear to build; that is a different test, of whether a lane can do the work.

A role can still file a body without the two headings with `yard ticket new --as-is`: a heading with nothing useful under it would pass such a check, an issue with the meaning under other headings would fail it, and an imported issue (move.md) cannot be refused.

Who the filer is.
A ticket records `filed_by`, and `yard ticket show` prints it:

| How the ticket was made | `filed_by` |
|---|---|
| `yard ticket create` | The caller's identity: a role's name, `admin` or `owner` |
| yardd files it itself from a failure (a flake sighting, a finding filed as its own ticket) | `yardd`. These are the tickets section 2 exempts |
| `yard import` | The role `[import] triage` names |
| A row from before the column | `unknown` |

A filer that is not a configured role, `admin` and `owner` included, has its note sent to `[tickets] unknown_filer`.
Counts are kept under the filer stored on the ticket.
A ticket whose filer is `unknown` is never exempt.
The key has no default, since a role's name is config, not a constant: config load fails, naming the key, when `[tickets] unknown_filer` is absent or names no configured role.

For an imported issue the filer is the triage role (`[import] triage`, move.md), which writes the two parts when it triages.
In practice the problem is usually there under some heading and the outcome is the part missing.

## 4. The PR

The conductor writes a PR's body from the ticket (the open-PR step and every later update), by filling the repo's `pr.md` (section 5).
The parts it can fill:

| Part | From |
|---|---|
| Title | The ticket's title |
| The link line | The body's first line: `Closes #N` for a ticket with a `github_issue`, `Refs #N` for a capture ticket (move.md 4a), none for an internal one. Written by the conductor at every body write, and by nobody else |
| `## Problem`, `## After this` | The ticket's, word for word. Where the ticket has neither heading, the body's text before `## Done when`; with one heading, that part alone. On a later write, headings in that copied headless text are not the PR's handoff sections, even if redaction, line endings or a later ticket edit changed the text |
| `## What changed` | The newest author handoff's `changed` (pipeline.md, section 3): at most 5 lines, each one change in plain words. The newest `done` handoff from a build, fix or check repair replaces the one before; nothing is appended, so the text cannot describe an earlier round's code |
| `## How to check` | The same handoff's `check`: at most 5 lines, each a command to run with the result to expect, or a thing to look at with what it should show. "Run the tests" is not one |
| `## Left out` | The same handoff's `left_out`: what the ticket asked for that the change does not do. Absent when it is empty |
| `## Why no test` | The first `Why no test:` line of the newest author handoff's `left_out`, or of the newest build handoff's `left_out` if the author gives none. "Left out" does not repeat it (review-rounds.md, section 2e). Absent when there is none. A `pr_template` without `{why_no_test}` keeps the reason under `## Left out` |
| `## Never reproduced` | For a ticket whose diagnosis is `unreproduced`: that the bug was never reproduced, the `<file>:<line>` where reading found the cause, and the newest build handoff's `failing_test` and `failure_line`, the test that failed before the fix (review-rounds.md, section 2e). Absent for any other ticket. A `pr_template` without `{unreproduced}` keeps it under `## Left out` |
| `## Weakened tests` | The same handoff's `weakened`: each test deleted, skipped or made to assert less. Absent when it is `none` |
| `## Done when` | The ticket's |
| `## Decisions` | The ticket's role decisions, each with its id and who made it |
| `## Evidence` | Each finding's latest `EVIDENCE` block from a fix job (review-rounds.md, section 3), with the finding's and the job's ids. Absent when no fix job gave one |
| `## Merge repairs` | Each merge of main that conflicted and was repaired: the main commit, the files, the repair commit and its review. Absent when none |
| `## Known failing on main` | For a repo that sets `ci_verdict` (ci-throughput.md, section 1): each test the newest `yard/ci` verdict forgave, by workflow, job, binary and test. Absent when the verdict forgave none |
| A role's note | A role's note on the ticket, after a rule |

The shipped `pr.md` leaves out `## Decisions` and the role's note: yard's repos are public, and a reader needs neither to judge the change.
Both stay in yard's store, the console and `yard ticket show`.
A repo may put them back in its own `pr_template`.

Redaction.
One pass runs at the GitHub port, over every free-text field yard sends (PR body and title, issue comments, resolution note, close reason), whoever wrote it:

| Removed | Replaced by |
|---|---|
| Every secret yardd holds: each token it has loaded or issued, and the App keys' text (exact values under 8 characters are skipped) | `[secret removed]` |
| Known shapes: GitHub tokens, provider API keys, Bearer values, PEM private keys and AWS access keys | `[secret removed]` |
| A path inside a worktree | The path from the repo's root |
| A home path, `/Users/<x>` or `/home/<x>` from any host | `~`. A user name outside a path is not matched: it is an ordinary word, and may be the repository owner's name |
| A configured host name or address of 4 or more characters, as a whole word, any case; and any name ending `.ts.net` | `[host]` |

Posts and GitHub text use `session_log::Redactor::remove_output` (its counted variant for sender notices), the same secret removal as job output, before the separate host and path masks.
It matches known values, including their JSON-escaped spelling, and built-in token shapes; runtime held tokens and issued-token checks remain covered.
Unknown passwords and encoded secrets are not covered.
Existing saved logs are not rewritten, and no unredacted copy is kept by this pass.
There is no limit on how many values yardd holds: every one is removed.
When the secret remover cannot be built, the text is refused, never saved or sent uncleaned: the post, the GitHub write or the job's output fails with an error that says so.
The chief then gets one alert, at most once an hour while it lasts, and the owner gets it when no chief is set.
Its words are fixed, so it is the one post written without the remover.
A job's supervisor cannot reach the store, so it leaves an empty mark in the job's directory, and `yardd` writes the alert when starting that job, waiting on it or reading its result fails for this reason.
A lane's brief still says to write no path or host name.

When the body is written.
The conductor writes the PR's body when it opens the PR and again at every push step, whatever the ticket's decisions, so a fix's `changed` reaches it at that push.

An edit on the pull request.
`## What changed` and `## How to check` may be corrected on GitHub.
An edited section stays, in every later body and in the squash message (section 4a), until a later `done` handoff gives different text for that section than the one yardd last wrote there from a handoff.
yardd keeps that text for each ticket (`pr_written`); the other section and a section nobody edited are written from the handoff.
Every other section is written over.
A section emptied on the PR stays empty: its heading stays in the body, over an HTML comment that does not show, and the squash message leaves the section out.
A heading inside a fenced code block is part of the section.
A PR with nothing kept for it, one last written before yardd kept the text, counts a section as edited when it is not the text of any of the ticket's `done` handoffs.
A section is written from the handoff when the PR cannot be read, when its heading is gone, or when the repo's `pr.md` gives it no section of its own: the placeholder alone under a heading, with the next heading or nothing after it.

The build, fix and repair jobs give the fields in the form each ends with through `yard job end` (pipeline.md, section 3).
A ticket whose jobs all ended before handoffs reads `CHANGED:` and `CHECK:` blocks from the jobs' text, by the cases below.
The fields are information.
No review reads them for findings, no gate reads them, and nothing about them holds a merge.

| Case | What the conductor does |
|---|---|
| A job gives neither block | It writes no handoff, so the parts come from the handoff before it, or are absent from the PR body. The job is not failed |
| A block longer than 5 lines | Cut at 5, with a last line saying how many were left out. Not refused |
| A path, host name or token in a block | Removed by the redaction above before the body is sent, as far as its rules reach: a home path becomes `~`, a configured host name `[host]`, a token yardd holds `[secret removed]`. A user name outside a path stays |
| A closing keyword before an issue reference ("fixes #12") | The reference is written as plain text, not a link GitHub acts on. A lane's prose must not close an issue; only the conductor's link line does |

The GitHub issue of an imported ticket is not rewritten by yard.
The triage role edits it when it triages, by that repo's own workflow.

## 4a. The squash commit

A PR merges by its repo's `merge_method` (repos.md section 2): by default as one squash commit, and yard sends that commit's title and message with the merge.
GitHub's default message for a PR of several commits lists the branch's commit messages, so a lane commit saying "fixes #N" would close #N on merge.

| Part | From |
|---|---|
| Title | `<PR title> (#N)`: the ticket's title as the PR shows it, and the PR's number. Closing keywords in the title are made plain text as in the body. A repo's `pr_title` changes the PR title's text before ` (#N)`; its `commit_message`, when set, is the whole subject, with no ` (#N)` added (repos.md section 2) |
| Message | The PR body's template filled with the link line, the `CHANGED:` block and the `CHECK:` block only, so each shows where and under what text the PR body shows it (with the shipped template: the link line, `## What changed`, `## How to check`). A template that omits a block, or puts text around it on its line, does the same in the commit; text the template holds on lines of its own, or under another part's heading, is not sent. Nothing else: no problem text, Done when, decisions, notes or evidence (section 8) |
| Source | The parts the PR is written from at the merge: the conductor writes the PR's title and body from them just before it merges, then sends the commit from the same parts, so a ticket edit made while CI ran cannot make the commit differ from the PR. A body edited by hand on GitHub is not sent, except an edited `## What changed` or `## How to check` (section 4) |

Only the link line can close an issue, in the commit as in the body: closing keywords in the blocks are made plain text the same way, and under `squash` no branch commit's message reaches main's log.
Both texts go through the redaction of section 4.

A repo whose `merge_method` is `merge` gets a merge commit with the same title and message as the table above.
The branch's own commits reach main beside it, so their messages reach main's log too: a lane in such a repo keeps issue-closing keywords (`fixes`, `closes`, `resolves` before a `#N`) out of its commit messages (t-653, D-653-1), and the conductor's own commits (`<ticket id>: <ticket title>`, and its fix and repair commits) put a ticket title's closing references in a code span the same way as the PR title does.

## 4b. Screenshots of the app

An app ticket that changes how a screen looks shows the reviewer and the owner pictures of it, not only the text drawings in `app/screens/*.txt` (t-911, D-911-1).
A lane has no display, so "screenshots" means the PNGs the headless test runtime writes: `SCREENSHOTS=<dir>` on the app's drawing tests (`app/AGENTS.md`, Screenshots).

| Item | Rule |
|---|---|
| Which PNGs | Exactly the drawings whose `app/screens/*.txt` changed in the PR's diff against main. Each drawing is one screen at one size and one mode, so the set follows from the diff, with no pixel comparison. No new drawing and no change: no PNGs and no comment. `app/screens/phone-layout.txt` is not a drawing: it lists where the text and controls of every screen sit on the phone, shows no one screen and no test renders it, so it has no PNG and a change to it adds none |
| Where they go (ruled) | One commit of the PNGs alone on an orphan branch `yard/shots/<ticket>`: no parent, never merged, force-replaced with each new set, deleted when the ticket's own branch is. One PR comment shows them by raw URL on that branch. They show fixture data only, so a public repo is fine |
| Where they go (now) | A lane's token reads and cannot push or comment (identities.md, section 5), so a lane cannot push that branch, and D-911-1 widens no permission. Until the conductor pushes it, the lane writes the PNGs under `$TMPDIR` and lists them in its handoff's `check`, one line naming the changed drawings and the directory, which reaches the PR's How to check. The directory is written relative to a variable, for example `$TMPDIR/shots`, never as its expanded path, because the line reaches a public pull request; a reviewer does not ask for the expanded path. Up to 10 changed drawings are named one by one. Above 10, the line gives how many drawings changed, how many have a PNG, any that have none, and the `git diff --name-only <main> HEAD -- app/screens/` command that lists them; a reviewer does not ask for the names. Every changed drawing is still rendered. That list is D-911-1's fallback (c): a text list of the files, kept as the job's artifact because the handoff is recorded with the job. The files themselves are not kept and nothing yet retrieves them for the reviewer, so the reviewer sees the PNGs only when the conductor push above is built. Keeping or fetching the files would widen a grant, which D-911-1 forbids |
| What they cannot show | The pixels come from the Linux rasteriser, so glyph edges may differ slightly from the Mac. A check that needs the real device (gestures, system sheets, Rune's paste prompt) stays a check on the installed build after merge (D-782-8) |

## 5. The two templates

A ticket's parts and a PR body's parts are config, so a repo that wants other parts, or other words, edits a file and changes no code.

| Item | Rule |
|---|---|
| Where | Two Markdown files, `ticket.md` and `pr.md`, in the directory `[jobs] templates` names (default `"templates"`), resolved as `briefs` is. A repo may name its own with `[repos."<owner>/<name>"] ticket_template` and `pr_template`, each a file path resolved the same way; a repo's key wins over the directory's file, per file. Both tables refuse unknown keys, so each key is in its table. Yard ships `ticket.md` holding section 2's parts and `pr.md` holding section 4's, without `{decisions}` and `{note}` and their headings. The PR's title and the squash commit's subject are the repo's `pr_title` and `commit_message` (repos.md section 2) |
| `ticket.md` | The parts a ticket's body opens with: each a `##` heading and, under it, a few lines saying what goes there. The shipped file says the two parts are written for the owner and shows one good example of each. The file is text for a writer, not a schema. `yard ticket template [--repo <owner>/<name>]` prints it: the repo's file with `--repo`, the directory's without it. The roles' charters point at the command instead of copying the parts |
| `pr.md` | The PR body, with one placeholder per part of section 4: `{link}`, `{problem}`, `{after}`, `{changed}`, `{check}`, `{left_out}`, `{why_no_test}`, `{unreproduced}`, `{weakened}`, `{done_when}`, `{decisions}`, `{evidence}`, `{repairs}`, `{forgiven}`, `{note}`. The conductor fills it at every body write, in the file's order. A placeholder is `{name}`, `name` of letters, digits and `_`, and must be one of those above; a `{` not starting such a name, or not closed by `}` after it, is text. A directory named by default, with no `templates` directory beside the config, gives the shipped files; one that exists must hold both files. A part is empty when its text is empty or only whitespace. A line holding only one placeholder whose part is empty is removed, and so is the nearest non-blank line above it when that line is a Markdown heading (starts with `#`) and no other non-empty part sits between them; runs of blank lines left behind collapse to one. A placeholder inside other text is replaced by its text, empty or not. Closing keywords are made plain on the assembled text of each line outside `{link}`, so a keyword in the file and a reference in a part count together. Text outside placeholders is sent as written, through the redaction of section 4 |
| What stays code | Where each placeholder's text comes from, the 5-line cut, the redaction and the link line's keyword handling. Those are rules about safety and truth, not shape |
| A bad template | Config load fails, naming the file: a missing file, a `pr.md` without `{link}` (the link line is the only thing that closes an issue), or an unknown placeholder |

The question pass's check (section 3) reads meaning, not headings, and stays as written: a repo that renames the parts in `ticket.md` does not change what the check asks.

## 6. A title fits a row

A title must fit a row of the Tickets list (console-api.md).
Without a limit, a finding yardd files takes the finding's whole first line as its title, file and line range included, and fills three lines there.

| Item | Rule |
|---|---|
| The limit | 80 Unicode characters (scalar values); `…` counts as one. A title with a control character, such as a carriage return, is not one line and is treated as too long |
| `yard ticket create`, `yard ticket edit --title` | Refuse a longer title, saying the limit and the length. This is a length, not a judgement of the text, so section 3's reason for not refusing a body does not apply: no heading can pass it while saying nothing |
| `yard import` | Does not refuse: the issue exists on GitHub already. A longer title is kept. When the question pass runs on such a ticket, the conductor, not the job, compares the title's length with the limit and sends the filer the note of section 3 naming the title as too long, in the same post when a part is also missing. The question pass's block does not change |
| A finding yardd files | The `yard-verify` block gains `titles`, which its parser accepts: `{"<finding id>": "<title>"}` for each finding in `preexisting`, and `{"elsewhere:<index>": "<title>"}` for each `elsewhere` string, counted from 0 in the order given. Each title is at most 80 characters, the outcome as section 2 says. yardd files under that title, with the finding's text first in the body. A `titles` key naming no finding in `preexisting` and no `elsewhere` index is ignored and recorded as a warning on the job. A missing, empty or too-long title is not a failed job, and yardd falls back: when the text starts with `<path>:<line>` (a run of non-space characters without `:`, a colon, digits), `Review finding in <path>` if that fits; otherwise the text's first words, cut before the word that would pass 79 characters and ended with `…` |
| The Tickets list | Wraps a title in full and never cuts it. The limit is what keeps a row to one or two lines; a cut in the list would hide the problem where it is made |

## 7. Editing a ticket

`yard ticket edit <id> --at <revision> [--title <text>] [--body-file <path>] [--running]` changes an open ticket's title or body.

| Item | Rule |
|---|---|
| Who | Any configured role or `admin`, whoever filed the ticket, and the owner through the console's session-authenticated title and body edit. A lane or worker is refused; the socket still refuses `owner` as actor. `filed_by` decides only who is asked first about a missing part |
| The record | An event holding the old text and naming the editor |
| Revision | A ticket has a `revision`, starting at 1 and raised by each edit. An edit naming an older revision, or none, is refused, naming the current one, so two editors cannot both win. `yard ticket show`, its JSON and the console's ticket read give `revision` |
| A job's brief | Every job's start event records the ticket revision its brief was built from. When the conductor appends that event it reads the revision again, in the same transaction; if it differs from the one the brief was built from, the brief is built once more from the new text before the job runs. So an edit lands wholly before a job's brief or wholly after its start. A merge review's section holds no title, so the brief is the one place the reviewer reads it. An edit made while the conductor opens the PR is set on the PR's title as well as its body |
| A job in flight | While the only unfinished job is `questions`, a title or body edit needs no `--running`, though it remains accepted, and the output says questions will read the new text. The job keeps running; if it succeeds on an older revision, its result is dropped and questions runs again before a build, with the revision comparison and result write atomic with edits. Each finished job causes at most one rerun and only after an edit; failed or stopped jobs park as before, and changes without a revision do not rerun questions. While any other job has not ended, an edit is refused unless `--running` is given, and the refusal names the job and flag. With it, the running job keeps its brief and the next job reads the new text; the edit stops nothing and posts nothing. A ticket with no job in flight, parked or not, needs no flag |
| What it changes | Text only. Blockers, holds and marks keep their own commands, each of which already reruns the readiness test. A console edit that changes neither title nor body is a no-op: no revision or event |

## 8. The other text yard sends to GitHub

Besides the PR body, yard writes to GitHub when it closes a PR without a merge and in the resolution note on the issue.
Neither lists decisions, quotes the owner's console posts or gives a close reason.

| Item | Rule |
|---|---|
| The resolution note | `Resolved by #N, merged as <commit>.`, `Resolved by #N.` or `Resolved.` when merged, and `Closed without a merge.` when not, or for a close `already_on_main` `Closed without a merge: <why>.` (pipeline.md, "Already on main") |
| Closing a PR without a merge | The comment is `Closed without a merge.` and nothing else, except for a close `already_on_main`: `Closed without a merge: <why>.`, naming main's commit that carries the change |
| `yard export`'s comment | Carries the ticket's parks, decisions and notes (move.md). It hands a ticket back to tools that read their rulings from the issue, a role runs it by hand, and without the rulings the old tools can't go on |

## Old amendment numbers

| Old amendment | Now in |
|---|---|
| Amendment 1 (2026-12-09): the shapes are config, and a title fits a row | Section 5, The two templates; section 6, A title fits a row; section 2's title row |
| Amendment 2 (2026-12-12): GitHub gets what changed and how it was proved | Section 4, the paragraph on the shipped `pr.md`; section 5's Where row; section 8, The other text yard sends to GitHub |
