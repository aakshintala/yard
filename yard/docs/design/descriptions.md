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

Rejected: a hard refusal in `yard ticket create` of a body without the two headings. A heading with nothing useful under it passes such a check, and an imported issue (move.md) cannot be refused. The check that reads the words is the question pass.

## 3. Who checks it

The question pass already reads every ticket before a build starts (`briefs/questions.md`, `briefs/questions-task.md`). Its brief gains one check:

> Does the ticket say, in words a reader who has not seen the code follows, what goes wrong today and what is different after? If either is missing or is only a restatement of the title or of Done when, ask for it as a question to the filer.

The question parks the ticket for the role that filed it, as any question does. Its answer is recorded as a decision, and the brief carries it; the filer may also edit the ticket's body once `yard ticket edit` exists (section 6, D3).

For an imported issue the filer is the triage role (`[import] triage`, move.md), which writes the two parts when it triages. An issue that already says both in its own words under other headings passes: the check reads meaning, not headings.

## 4. The PR

The conductor writes a PR's body from the ticket (the open-PR step and every later update). It becomes:

| Part | From |
|---|---|
| Title | The ticket's title |
| `## Problem`, `## After this` | The ticket's, word for word. Where the ticket has neither heading, the body's text before `## Done when` |
| `## What changed` | The build job's `CHANGED:` block: at most 5 lines, each one change in plain words. A fix job may give a new block, which replaces it |
| `## How to check` | The build job's `CHECK:` block: at most 5 lines, each a command to run or a thing to look at, with what it should show |
| `## Done when` | The ticket's |
| `## Decisions` | As today |
| A role's note | As today, after a rule |

`briefs/build.md` and `briefs/fix.md` ask for the two blocks at the end of the job's answer, in the same form as the blocks they already give. A job that gives none leaves those two parts out of the PR body; that is not a failed job.

The GitHub issue of an imported ticket is not rewritten by yard. The triage role edits it when it triages, by that repo's own workflow.

## 5. Tickets already filed

The filer rewrites the title and adds the two parts for every open ticket that has no claim. A ticket with a live claim is left as it is. Closed tickets are not touched.

## 6. Tickets

### D1. The question pass asks for a missing problem or outcome

Done when:

- [ ] `briefs/questions.md` and `briefs/questions-task.md` carry the check of section 3, word for word.
- [ ] A test with a fake job: a ticket whose body starts at `## Done when` gets a question to its filer and parks; a ticket with both parts gets none.
- [ ] `contracts.md` names the two parts as what a ticket's body opens with.

### D2. The PR body

Done when:

- [ ] The conductor's PR body has the parts of section 4, in that order.
- [ ] `briefs/build.md` and `briefs/fix.md` ask for `CHANGED:` and `CHECK:` blocks; the parser takes at most 5 lines of each and drops the rest.
- [ ] Tests: a build with both blocks; a build with none (the two parts are absent, the job is not failed); a fix job's `CHANGED:` replaces the build's; a ticket with no `## Problem` heading uses its text before `## Done when`.

### D3. `yard ticket edit`

Done when:

- [ ] `yard ticket edit <id> [--title <text>] [--body-file <path>]` changes an open ticket's title or body, by its filer or `admin`, and appends an event holding the old text.
- [ ] A ticket with a live claim is refused unless `--running` is given: the lane's brief was built from the old text.
- [ ] The identities table has its row.

### D4. Rewrite the open tickets

A task for the filing roles, not a build. Blocked on D3. Done when:

- [ ] Every open ticket with no claim has a title that states its outcome and a body that opens with the two parts.
