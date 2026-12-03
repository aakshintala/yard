# Three holes in the conductor

Status: proposal, 2026-12-03. Each is a way a ticket gets past a check, or loses work, that the contracts do not close. Items marked UNVERIFIED are claims nobody has checked.

## 1. A merge of main that carries more than the merge

Today: when main is merged into a lane's branch, the new head counts as "a merge of main" and keeps the reviews the branch already had (contracts.md, Conductor: a moved worktree is reviewed again "unless" the new head is a merge of main). That is right for a clean merge, whose content follows from its two parents. It is wrong in two cases:

| Case | What gets past |
|---|---|
| The merge had conflicts and a merge-repair job, or a person, resolved them | The resolution is new code no review read |
| A person merged by hand and edited other files in the same commit | The same, in files that had no conflict at all |

Both reach main on CI alone.

The rule: a merge of main keeps the branch's reviews only when the conductor can make the same commit itself.

| Step | Detail |
|---|---|
| The test | For a head that is a merge of main, the conductor merges the head's two parents again in memory (`git merge-tree --write-tree <parent1> <parent2>`). The merge is clean when that succeeds with no conflict and its tree is the head's tree |
| Clean | As today: the reviews stand, the local check and CI run on the new head |
| Not clean | The conductor appends `merge.resolved` with the head, the files that conflicted and the files that differ from the automatic result, and one review job runs before the merge step |
| That review | Kind `review`, the repo's `small` tier unless the ticket's tier is higher, on a family other than the author's. Its diff is the resolution only: for each file named in `merge.resolved`, the head against the automatic merge where there is one, and, where the file conflicted, two diffs: the head against each parent. A combined diff would not do: it leaves out a file resolved as one parent's version, which is the resolution that drops the other side's change. Its brief says what it is looking at: "this is how a conflict with the base branch was resolved; report where the resolution drops or changes behaviour from either side, reintroduces anything the base branch removed, or adds anything else". The brief names what each side meant to do: the ticket's title, and for each file named, the subject lines of the base branch's commits that touched it since the merge base |
| Two sides, one rule | Where both sides changed the same rule of a doc or spec in different ways, the reviewer reports a finding with cause `spec_gap`, which goes to the role that rules on the spec (review-rounds.md). The merge cannot pick a side. An adjacent doc edit is an ordinary resolution |
| The head | The merge commit is the ticket's head in the record before the next step starts, as contracts.md already requires of every merge of main; H1 tests it, because a merged head nobody recorded is the commoner failure in practice |
| Findings | The usual path: a fix round and its verify |

So the cost falls only on merges that had conflicts or hand edits, and the review reads tens of lines, not the branch.

Where the two can differ. `git merge-tree` never uses rerere, and before git 2.40 it did not read `merge.*` config, so merge drivers could differ. Every known difference judges a clean merge not clean and costs one small review, never the reverse. The worker's startup check requires git 2.40 or later, and the conductor passes no strategy option to its merge.

What this test is not. A merge that is clean by this test is clean as text only. A merge that breaks behaviour with no conflict is caught by the local check and CI on the merged head, as today.

## 2. A review that is lost with its last message

Today: a review, behaviour review or verify answers with one fenced block in its last message, and only the last message is read (the briefs say so). A job whose last message is lost, cut short, or followed by one stray line fails its parse, and the ticket parks `job_failed`. The review's work was done; only its delivery failed. A role then has to unpark it to run the same review again.

| Rule | Detail |
|---|---|
| A parse that fails | The conductor runs the job once more, recorded as `job.retried` with `rule` `no_block`. Where the harness can resume a session, the retry resumes the same one with a short ask: "your last message did not end with the one block the brief asks for; reply with that block and the `STATUS:` line only". The review is not done again, so it costs little and cannot return different findings. Where the harness cannot resume, the same job starts fresh. It is counted apart from the other retries (models.md section 3) |
| A second failure | Parks `job_failed`, as today. `seen` holds the parse error and the first job's last message, cut to 2,000 bytes: a block cut short by a full context says a fresh run will fail the same way |
| What gets the retry (D-53-1) | Only a missing or malformed block gets the `no_block` retry; an unsent finding id, a finding listed twice, or a status other than DONE parks `job_failed` at once. The unit is one per kind and commit. A resume that cannot start falls back to a fresh start, still the one retry |
| What does not change | Only the last message is read. An earlier complete block is not used: a reviewer may write a draft block and then correct it, and reading the draft would record findings it withdrew |

Applies to the jobs whose output is a block: `review`, `review-behaviour`, `verify` and `questions` today, and `diagnose` from the ticket that gives it the `yard-diagnosis` block (review-rounds.md section 2a). Until then a diagnosis is free text and has no parse to fail.

Rejected: having the reviewer write its block to a file. Reviewers write nothing (contracts.md, Reviews), and a file adds a second place for the answer to be wrong.

## 3. A pass that panics

Today: three failed passes in a row park a ticket with `pass_failed`. A pass that panics, in place of returning an error, may never be counted, so the ticket is tried again on every tick for as long as the cause lasts.

| Rule | Detail |
|---|---|
| At the pass boundary | `yardd` catches a panic in a pass, logs it with its location, and counts it as a failed pass for that ticket |
| The park | `pass_failed`, with `seen` holding the panic's message and location, to switchyard (parks.md) |
| The lock and the claim | Released as for any failed pass. A panic that poisons shared state stops `yardd`, and the service manager restarts it: one ticket's defect must not hold every other ticket |

UNVERIFIED: whether this is already so after #165. H3's first step is a test that says; the ticket closes there when the test passes on main.

## Contract changes

| Where | Change |
|---|---|
| contracts.md Conductor | A merge of main keeps the reviews only when `git merge-tree` of its parents gives its tree; otherwise `merge.resolved` and one review of the resolution |
| contracts.md Events | New `merge.resolved` (`commit`, `conflicted[]`, `differs[]`); `job.retried` `rule` gains `no_block` |
| contracts.md Service | A panic in a pass is a failed pass |
| briefs | New `review-merge.md` |

## Tickets

Each is filed by the coordinator.

### H1. A merge of main that is not clean gets a review

Done when:
- [ ] `Git` gains a call that merges two commits in memory and returns the tree or the conflicted files. The worker's startup check fails on a git older than 2.40.
- [ ] A head that is a merge of main and not clean by section 1 appends `merge.resolved` and runs one review of the resolution, on a family other than the author's, before the merge step; a clean one behaves as today.
- [ ] `briefs/review-merge.md` exists with section 1's text, and its diff holds only the files `merge.resolved` names.
- [ ] Tests on `position` and a temp repo: a clean merge of main starts no review; a conflict resolved by the merge-repair job starts one; a hand merge with an edit to a file that did not conflict starts one, and the edit is in its diff; a conflicted file resolved as one parent's version is in the diff against the other parent; after any merge of main the record's head is the merge commit before the next step starts.
- [ ] The brief carries the ticket's title and, per named file, the base branch's commit subjects since the merge base.

Ruling D-52-1 (option A): once H1 lands, `merge.repaired` no longer clears the reviews. The resolution review replaces the full re-review, and the PR-body note says so. That review's diff is everything in which the merge commit's tree differs from what `git merge-tree --write-tree` gives, conflicted file or not, so a repair job that touched a file outside the conflict is still read.

### H2. A block job whose parse fails runs once more

Done when:
- [ ] A `review`, `review-behaviour`, `verify` or `questions` job, and a `diagnose` job once its block exists, whose output fails its parse is started again once as `job.retried` with `rule` `no_block`; a second failure parks `job_failed`.
- [ ] Tests on the fake runner: a review with no block, then one with a block, records the second's findings and no park; two with no block park once, with the first job's last message in `seen`. On a fake runner that can resume, the retry is a resume of the first job's session with the short ask.
- [ ] `JobRunner` gains whether a job can be resumed and a call that resumes it with a new prompt.

### H3. A panic in a pass is a failed pass

Done when:
- [ ] A test makes a pass panic three times and finds a `pass_failed` park with the panic's message in `seen`. When it passes on main with no change, this ticket closes with that result.
- [ ] Otherwise: the panic is caught at the pass boundary, counted, and the ticket's claim released; other tickets run on the same tick.

