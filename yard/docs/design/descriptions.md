# Design: a ticket and a PR say what they are for

Status: proposal, 2026-12-03.

## 1. The problem

A ticket today is a title and a `## Done when` list. That is what the lane that builds it needs, and it is all the console and the PR show. A reader who did not write the ticket cannot tell what is wrong today or what will be different after it merges.

| Seen in the first days | Why it fails a reader |
|---|---|
| A title that is a code and a noun phrase, such as "Parks P1: a park has a taker and a topic" | It names the mechanism. It does not say what goes wrong without it |
| A body that starts at `## Done when` | The checklist assumes the reader knows the design document it came from |
| A PR body that is the ticket's body plus a list of decisions (the conductor writes it so) | The same gap, and nothing on what the lane changed or how to see that it works |

The cost is not only the reader's. A reviewer job reads the same body, and a ticket that does not state its problem leaves the review to infer the intent from the checklist.

## 2. The ticket

A ticket's body opens with two short parts, before `## Done when`.

| Part | What it holds | Limit |
|---|---|---|
| Title | The outcome as a sentence a user of the system would say: "A parked ticket shows who must act". A design document's code may follow in brackets: "(parks P1)" | One line |
| `## Problem` | What goes wrong today, in words a reader who has not seen the code follows, with one concrete case | About 3 sentences |
| `## After this` | What a user sees or can do that they could not before. For a change no user sees: what stops going wrong, or what becomes cheaper | About 3 sentences |
| `## Done when` | As today | |
| `## Not in scope` | Optional. What a reader might expect here that another ticket holds | |

"User" is whoever uses what the ticket changes: the person the product answers to, a role, a lane, an operator.

The two parts are prose, not lists, and name no file, function or table: those belong in Done when.

Not every ticket needs them. A ticket a tool files from a failure (a flake sighting, a review finding filed as its own ticket) opens with the failure itself: its problem is that text and its outcome is always that the failure stops. Asking for two paragraphs there gets boilerplate. The rule covers tickets a role or a person writes.

## 3. Who checks it, and what a miss costs

Nothing refuses, parks or holds a ticket because of what its body leaves out. A missing part is reported, counted and shown; it never stops a build.

| Where | What happens |
|---|---|
| The filer | Writes the two parts. The rule is in each role's charter and in the brief its triage or ticket-writing job runs from |
| The question pass | Already reads every ticket before a build (`briefs/questions.md`, `briefs/questions-task.md`). Its brief gains one check, below. When the check fails, the pass writes one `note` post to the filer naming the ticket and the missing part, and carries on to the build. It asks no question for it and parks nothing |
| The count | Each such note is counted against the filer in the rounds report (review-rounds.md), beside its other figures |
| The console | A ticket with neither part says so on its page (console-api.md) |

The check, word for word:

> Does the ticket say, in words a reader who has not seen the code follows, what goes wrong today and what is different after? Read meaning, not headings: a problem under "What happens" or "Why" counts. If either is missing, or only restates the title or Done when, name which in your form's `description`.

`description` is one of `ok`, `problem`, `after`, `problem,after`, a field of the question pass's form (pipeline.md, section 3). A missing one counts as `ok` and sends no note; `yard job end` refuses any other value, so the job corrects it (D-86-1's warning is no longer needed).

Why it does not park. A product repo that yard serves may rule that no check refuses or blocks on what a body says, and the first one does: its earlier tools once gated on body wording, and lanes spent rounds fixing prose, not code. A park here would also come at the worst moment, after a lane has a slot. The question pass still asks its questions when a ticket is too unclear to build; that is a different test, of whether a lane can do the work.

Rejected: a refusal in `yard ticket create` of a body without the two headings. A heading with nothing useful under it passes such a check, an issue with the meaning under other headings fails it, and an imported issue (move.md) cannot be refused.

Who the filer is. A ticket records `filed_by`, which it does not today:

| How the ticket was made | `filed_by` |
|---|---|
| `yard ticket create` | The caller's identity: a role's name, `admin` or `owner` |
| yardd files it itself from a failure (a flake sighting, a finding filed as its own ticket) | `yardd`. These are the tickets section 2 exempts |
| `yard import` | The role `[import] triage` names |
| A row from before the column | `unknown` |

A filer that is not a configured role, `admin` and `owner` included, has its note sent to `[tickets] unknown_filer`. Counts are kept under the filer stored on the ticket. A ticket whose filer is `unknown` is never exempt. The key has no default: a role's name is config, not a constant (D-86-1).

For an imported issue the filer is the triage role (`[import] triage`, move.md), which writes the two parts when it triages. In practice the problem is usually there under some heading and the outcome is the part missing.

## 4. The PR

The conductor writes a PR's body from the ticket (the open-PR step and every later update). It becomes:

| Part | From |
|---|---|
| Title | The ticket's title |
| The link line | The body's first line: `Closes #N` for a ticket with a `github_issue`, `Refs #N` for a capture ticket (move.md 4a), none for an internal one. Written by the conductor at every body write, and by nobody else |
| `## Problem`, `## After this` | The ticket's, word for word. Where the ticket has neither heading, the body's text before `## Done when`; with one heading, that part alone |
| `## What changed` | The newest author handoff's `changed` (pipeline.md, section 3): at most 5 lines, each one change in plain words. The newest `done` handoff from a build, fix or check repair replaces the one before; nothing is appended, so the text cannot describe an earlier round's code |
| `## How to check` | The same handoff's `check`: at most 5 lines, each a command to run with the result to expect, or a thing to look at with what it should show. "Run the tests" is not one |
| `## Left out` | The same handoff's `left_out`: what the ticket asked for that the change does not do. Absent when it is empty |
| `## Weakened tests` | The same handoff's `weakened`: each test deleted, skipped or made to assert less. Absent when it is `none` |
| `## Done when` | The ticket's |
| `## Decisions` | As today |
| `## Evidence` | Each finding's latest `EVIDENCE` block from a fix job (review-rounds.md, section 3), with the finding's and the job's ids. Absent when no fix job gave one |
| A role's note | As today, after a rule |

Redaction. Yard has none today, and a job's words have not reached a public page before this. D2 adds one pass at the GitHub port, over every free-text field yard sends (PR body and title, issue comments, resolution note, close reason), whoever wrote it:

| Removed | Replaced by |
|---|---|
| Every secret yardd holds: each token it has loaded or issued, and the App keys' text | `[redacted]` |
| A path inside a worktree | The path from the repo's root |
| A home path, `/Users/<x>` or `/home/<x>` from any host | `~`. A user name outside a path is not matched: it is an ordinary word, and may be the repository owner's name |
| A configured host name or address of 4 or more characters, as a whole word, any case; and any name ending `.ts.net` | `[host]` |

Apart from the home path's shape and `.ts.net`, it works on values yardd knows, not on patterns for what a secret looks like, so it cannot be told what it missed. That is why a lane's brief still says to write no path or host name.

When the body is written. The conductor writes the PR's body when it opens the PR and again at every push step, whatever the ticket's decisions. Today a push updates the body only when the ticket has a role decision, which would leave a fix's `CHANGED:` unseen.

`briefs/build.md` asks for the fields in the form the build ends with through `yard job end`. Until P3, `briefs/fix.md` and `briefs/check-repair.md` still ask for `CHANGED:` and `CHECK:` blocks at the end of the job's answer: the conductor parses them into a handoff row of the job's own, keeping the newest handoff's value for a block the job leaves out. A ticket whose jobs all ended before handoffs reads the blocks from the jobs' text. The fields are information. No review reads them for findings, no gate reads them, and nothing about them holds a merge.

| Case | What the conductor does |
|---|---|
| A job gives neither block | It writes no handoff, so the parts come from the handoff before it, or are absent from the PR body. The job is not failed |
| A block longer than 5 lines | Cut at 5, with a last line saying how many were left out. Not refused |
| A host path, user name or token in a block | Removed by the redaction below before the body is sent |
| A closing keyword before an issue reference ("fixes #12") | The reference is written as plain text, not a link GitHub acts on. A lane's prose must not close an issue; only the conductor's link line does |

The GitHub issue of an imported ticket is not rewritten by yard. The triage role edits it when it triages, by that repo's own workflow.

## 4a. The squash commit

A PR merges as one squash commit, and yard sends that commit's title and message with the merge (t-644). GitHub's default message for a PR of several commits lists the branch's commit messages, so a lane commit saying "fixes #N" would close #N on merge.

| Part | From |
|---|---|
| Title | `<PR title> (#N)`: the ticket's title as the PR shows it, and the PR's number. Closing keywords in the title are made plain text as in the body |
| Message | The PR body's template filled with the link line, the `CHANGED:` block and the `CHECK:` block only, so each shows where and under what text the PR body shows it (with the shipped template: the link line, `## What changed`, `## How to check`). A template that omits a block, or puts text around it on its line, does the same in the commit; text the template holds on lines of its own, or under another part's heading, is not sent. Nothing else: no problem text, Done when, decisions, notes or evidence (section 8) |
| Source | The parts the PR is written from at the merge: the conductor writes the PR's title and body from them just before it merges, then sends the commit from the same parts, so a ticket edit made while CI ran cannot make the commit differ from the PR. A body edited by hand on GitHub is not sent |

Only the link line can close an issue, in the commit as in the body: closing keywords in the blocks are made plain text the same way, and no branch commit's message reaches main's log. Both texts go through the redaction of section 4.

## 5. Tickets already filed

On yard's own repo, the filer rewrites the title and adds the two parts for every open ticket with no claim, in one pass (D4). On a product repo with many open issues there is no sweep: the triage role adds the parts as each issue comes up for triage or is made ready, where a brief is being written anyway. A ticket with a live claim is left as it is. Closed tickets are not touched.

## 6. Tickets

### D1. The question pass reports a missing problem or outcome

Done when:

- [ ] `briefs/questions.md` and `briefs/questions-task.md` carry the check of section 3, word for word, and the answer block has a `DESCRIPTION:` line: `ok`, or which part is missing.
- [ ] A migration adds `filed_by` to tickets, filled as section 3's table gives; existing rows get `unknown`. `yard ticket show` prints it. Config load fails, naming the key, when `[tickets] unknown_filer` is absent or names no configured role.
- [ ] When the line names a missing part, the conductor writes one `note` post to the ticket's filer, or to the `unknown_filer` role, and goes on to the build. A ticket whose `filed_by` is `yardd` gets none.
- [ ] Tests with a fake job: a ticket whose body starts at `## Done when` gets the note and builds, with no park and no question; a ticket with both parts, or with the meaning under other headings, gets none; a ticket filed by `yardd` gets none; a ticket with filer `unknown` sends its note to the configured role.
- [ ] The rounds report counts the notes per filer.
- [ ] `contracts.md` names the two parts as what a ticket's body opens with, and says nothing parks on their absence.

### D2. The PR body

Done when:

- [ ] The conductor's PR body has the parts of section 4, in that order.
- [ ] `briefs/build.md` and `briefs/fix.md` ask for `CHANGED:` and `CHECK:` blocks, and `CHECK:` as a command with the result to expect. A longer block is cut at 5 lines with a count of what was left out.
- [ ] The redaction function of section 4 exists and every free-text field sent to GitHub passes through it. Tests: a block holding a loaded token, a home path inside the worktree, a home path outside it, a configured host name, a `.ts.net` name not in config, and a home path of a user yardd has never seen, and a role decision holding a home path, reach the fake with none of them; the word `yard` and `<owner>/<repo>` pass through unchanged.
- [ ] The body is written again at every push step. Test: a fix job on a ticket with no decision gives a new `CHANGED:`, and the fake's PR body holds it after the push. `contracts.md` is amended to say so.
- [ ] A closing keyword before an issue reference in a block does not make GitHub link the issue for closing: a test reads the PR's closing references from the fake and finds only the conductor's own.
- [ ] Tests: a build with both blocks; a build with none (the two parts are absent, the job is not failed); a fix job's `CHANGED:` and `CHECK:` replace the build's and a fix job with none leaves the build's; a ticket with neither `## Problem` nor `## After this` uses its text before `## Done when`.

### D3. `yard ticket edit`

Done when:

- [ ] `yard ticket edit <id> --at <revision> [--title <text>] [--body-file <path>]` changes an open ticket's title or body, by any configured role or `admin`, whoever filed it (D-88-1); a lane token is refused. `filed_by` decides only who is asked first about a missing part. It appends an event holding the old text and naming the editor. A ticket has a `revision`, starting at 1 and raised by each edit; an edit naming an older revision, or none, is refused, naming the current one, so two editors cannot both win. `yard ticket show`, its JSON and the console's ticket read give `revision`. Tests: a role that did not file the ticket edits it and the event names that role; a lane token is refused.
- [ ] Every job's start event records the ticket revision its brief was built from. When the conductor appends that event it reads the revision again, in the same transaction; if it differs from the one the brief was built from, the brief is built once more from the new text before the job runs. So an edit lands wholly before a job's brief or wholly after its start. A test edits a ticket between the two reads and finds the job's brief holds the new text. A merge review's section holds no title, so the brief is the one place the reviewer reads it. An edit made while the conductor opens the PR is set on the PR's title as well as its body.
- [ ] Edit changes text only. Blockers, holds and marks keep their own commands, each of which already reruns the readiness test.
- [ ] While a job of the ticket has not ended, an edit is refused unless `--running` is given, and the refusal names the job and the flag: the job's brief was built from the old text. With it, the running job keeps its brief and the next job reads the new text; the edit stops nothing and posts nothing. A ticket with no job in flight, parked or not, needs no flag (D-88-1).
- [ ] The identities table has its row.

### D4. Rewrite the open tickets

A task for the filing roles, not a build. Blocked on D3. Done when:

- [ ] Every open ticket with no claim has a title that states its outcome and a body that opens with the two parts.

## 7. Amendment 1: the shapes are config, and a title fits a row

Status: proposal, 2026-12-09.

Sections 2 and 4 give a ticket's parts and a PR body's parts, and today both live in code: the conductor builds the PR body in Rust, and the ticket's parts are written into each role's charter and brief by hand. A repo that wants other parts, or other words, needs a code change. And nothing bounds a title: of 435 tickets, 41 have a title over 100 characters, 35 of them filed by yardd, which titles a pre-existing finding `Pre-existing: <the finding's first line>`, a whole sentence with a file and line range. In the Tickets list (console-api.md) one such title takes three lines.

### The two templates

| Item | Rule |
|---|---|
| Where | Two Markdown files, `ticket.md` and `pr.md`, in the directory `[jobs] templates` names (default `"templates"`), resolved as `briefs` is. A repo may name its own with `[repos."<owner>/<name>"] ticket_template` and `pr_template`, each a file path resolved the same way; a repo's key wins over the directory's file, per file. Both tables refuse unknown keys today, so each key is added to its table. Yard ships `ticket.md` and `pr.md` holding sections 2 and 4 as they stand, so nothing changes until someone edits them |
| `ticket.md` | The parts a ticket's body opens with: each a `##` heading and, under it, one or two lines saying what goes there. The file is text for a writer, not a schema. `yard ticket template [--repo <owner>/<name>]` prints it: the repo's file with `--repo`, the directory's without it. No brief spells the parts out today; the roles' charters do, and they point at the command instead of copying the parts |
| `pr.md` | The PR body, with one placeholder per part of section 4: `{link}`, `{problem}`, `{after}`, `{changed}`, `{check}`, `{left_out}`, `{weakened}`, `{done_when}`, `{decisions}`, `{evidence}`, `{note}`. The conductor fills it at every body write, in the file's order. A placeholder is `{name}`, `name` of letters, digits and `_`, and must be one of those above; a `{` not starting such a name, or not closed by `}` after it, is text. A directory named by default, with no `templates` directory beside the config, gives the shipped files; one that exists must hold both files. A part is empty when its text is empty or only whitespace. A line holding only one placeholder whose part is empty is removed, and so is the nearest non-blank line above it when that line is a Markdown heading (starts with `#`) and no other non-empty part sits between them; runs of blank lines left behind collapse to one. A placeholder inside other text is replaced by its text, empty or not. Closing keywords are made plain on the assembled text of each line outside `{link}`, so a keyword in the file and a reference in a part count together. Text outside placeholders is sent as written, through the redaction of section 4 |
| What stays code | Where each placeholder's text comes from, the 5-line cut, the redaction and the link line's keyword handling. Those are rules about safety and truth, not shape |
| A bad template | Config load fails, naming the file: a missing file, a `pr.md` without `{link}` (the link line is the only thing that closes an issue), or an unknown placeholder |

The question pass's check (section 3) reads meaning, not headings, and stays as written: a repo that renames the parts in `ticket.md` does not change what the check asks.

### A title fits a row

| Item | Rule |
|---|---|
| The limit | `[tickets] title_max` (default 80), counted in Unicode characters (scalar values); `…` counts as one. A value under 2 fails the config load, since a cut title is a word and `…`. A title with a control character, such as a carriage return, is not one line and is treated as too long |
| `yard ticket create`, `yard ticket edit --title` | Refuse a longer title, saying the limit and the length. This is a length, not a judgement of the text, so section 3's reason for not refusing a body does not apply: no heading can pass it while saying nothing |
| `yard import` | Does not refuse: the issue exists on GitHub already. A longer title is kept. When the question pass runs on such a ticket, the conductor, not the job, compares the title's length with the limit and sends the filer the note of section 3 naming the title as too long, in the same post when a part is also missing. The question pass's block does not change |
| A finding yardd files | The `yard-verify` block gains `titles`, which its parser accepts: `{"<finding id>": "<title>"}` for each finding in `preexisting`, and `{"elsewhere:<index>": "<title>"}` for each `elsewhere` string, counted from 0 in the order given. Each title is at most `title_max`, the outcome as section 2 says. yardd files under that title, with the finding's text first in the body. A `titles` key naming no finding in `preexisting` and no `elsewhere` index is ignored and recorded as a warning on the job. A missing, empty or too-long title is not a failed job, and yardd falls back: when the text starts with `<path>:<line>` (a run of non-space characters without `:`, a colon, digits), `Review finding in <path>` if that fits; otherwise the text's first words, cut before the word that would pass `title_max - 1` and ended with `…` |
| The Tickets list | Wraps a title in full and never cuts it. The limit is what keeps a row to one or two lines |

Rejected: cutting long titles in the list. It hides the problem where it is made. Rejected: a model job that retitles yardd's tickets after filing. The verify job has just read the finding and the code, and naming the outcome there costs one line.

### D5. Templates in config

Done when:

- [ ] `[jobs] templates`, `[repos."<owner>/<name>"] ticket_template` and `pr_template` load, a repo's key winning per file; the shipped `templates/ticket.md` and `templates/pr.md` reproduce sections 2 and 4, and a test finds a PR body built from them identical to today's for the same ticket and handoff.
- [ ] The conductor builds every PR body from `pr.md` by the rule above. Tests: a template that reorders parts and renames a heading gives that body; an empty `{left_out}` removes its line and its heading; a whitespace-only part counts as empty; a placeholder inside a sentence is replaced in place; a heading with a non-empty part between it and the empty placeholder stays.
- [ ] Config load fails on a missing template, an unknown placeholder, or a `pr.md` without `{link}`.
- [ ] `yard ticket template` prints the repo's `ticket.md`, or the directory's when the repo names none.

### D6. Titles fit

Done when:

- [ ] `[tickets] title_max` loads (default 80); `yard ticket create` and `yard ticket edit --title` refuse a longer title, naming the limit and the length. `yard import` keeps it.
- [ ] `briefs/verify.md` asks for `titles` for every `preexisting` finding and every `elsewhere` string; the `yard-verify` parser accepts the key; yardd files under it. Tests: a given title is used for each kind; a missing, an empty and an over-long title each fall back, to `Review finding in <path>` for text with a `path:line` prefix and to the cut words otherwise, within the limit counted in characters, and the job is not failed.
- [ ] On an imported ticket with an over-long title, the question pass sends the filer the note naming the title. Test with a fake job.
- [ ] The filing roles retitle every open ticket over the limit that has no live claim, in one pass with `yard ticket edit`, as section 5 does for the parts; a claimed ticket is retitled when its claim ends.

## 8. Amendment 2: GitHub gets what changed and how it was proved

Status: decided, 2026-12-12.

Yard writes to GitHub in three places: the PR body, the comment that closes a PR without a merge, and the resolution note on the issue. The PR body's `{decisions}` part and the resolution note list every decision on the ticket, with who made it, and quote the owner's console posts word for word. A role's note goes into the PR body too. Yard's repos are public, and a reader needs none of that to judge the change.

| Item | Rule |
|---|---|
| The PR body | The shipped `templates/pr.md` drops `{decisions}` and `{note}` and their headings. The two placeholders stay valid, so a repo may put them back in its own `pr_template`. The rest of section 4 stands |
| The resolution note | `Resolved by #N, merged as <commit>.`, `Resolved by #N.` or `Resolved.` when merged, and `Closed without a merge.` when not. No decisions and no close reason |
| Closing a PR without a merge | The comment is `Closed without a merge.` and nothing else |
| Where the decisions go | Nowhere new. They stay in yard's store, the console and `yard ticket show`, as today |
| Not changed | `yard export`'s comment. It hands a ticket back to tools that read their rulings from the issue, a role runs it by hand, and without the rulings the old tools can't go on |

Until D7 builds, a deployment gets the PR body now by keeping its own `templates` directory beside its config: a copy of the shipped `ticket.md`, and `pr.md` with the two parts removed.

### D7. Generic GitHub text

Done when:

- [ ] The shipped `templates/pr.md` holds no `{decisions}` and no `{note}`. A test builds a PR body for a ticket that has an owner decision, a role decision and a role's note, and finds none of their text in it.
- [ ] The resolution note and the PR-close comment are the fixed texts above. Tests: a ticket with console posts, settled decisions and a close reason posts none of them to the issue or the PR.
- [ ] `yard export`'s comment is unchanged, and its existing tests pass.
