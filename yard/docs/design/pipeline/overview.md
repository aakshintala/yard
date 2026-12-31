## CI failure history reads

The shared-failure brake compares failures only within the same repo and six-hour window.
A failed git history read waits for another pass without sending a fix or parking as shared; three consecutive failed reads on the same head park with the read error.
Success or unpark resets the count.
A branch walk over 500 commits still uses the ancestry fallback.
Push recovery carries checks and reviews only when both tree reads succeed and the trees match (repos.md, CI failure history comparisons).

## The problem

Four things are fixed in code or left to text today.

- The order of a ticket's steps is the `Step` enum and the fold in `src/conductor/position.rs`.
  A repo that wants one more step, such as a formatter before the check or a second review, needs a code change.
  So does a repo that wants fewer.
- A job reports its result as text yard parses: a `STATUS:` line, `CHANGED:` and `CHECK:` blocks, one line per finding, `EVIDENCE` blocks.
  A job that gets the format wrong fails though its work is good.
  A job cannot ask a question: its only results are done and blocked.
- Every step is a fresh job (spec 4.4: "A fix job gets the findings and the diff, not a resumed builder context").
  The fix job reads the code again and does not know what the builder tried, rejected or was told.
  roles.md section 10 found the opposite rule right for roles: a session lasts as long as its subject.
- The local check runs again on a tree it has already passed, and a failed check starts a fresh repair job that knows only the log.

## Evidence

- `briefs/build.md`, `fix.md`, `diagnose.md`, `merge.md` and `check-repair.md` each end with a parsed `STATUS:` line.
  `build.md` and `fix.md` add `CHANGED:` and `CHECK:` blocks of at most 5 lines each, and `fix.md` adds a line and an optional `EVIDENCE F-<id>:` block per finding.
  Each is a format a model must reproduce exactly.
- `job.retried` exists partly for a job that "ended done" with a result yard could not use.
- roles.md section 10 measured resume on Claude Code: a 97,000-token session resumes in 4 to 9 seconds while its cache is warm and in 23 seconds after six minutes idle.
  Its rejected options include a fresh session whenever the cache has expired: "It loses the session's working state on every late reply to save one cache write."
- contracts.md (How the position is derived), is 30 rules in prose.
  Most are about what the engine does inside one step (a moved worktree, a merge of main, a rerun of CI).
  Few are about the order of steps.
  The order is the part a repo wants to change.

## What this design sets

1. A ticket's steps are a graph in config: nodes, each node's outcomes, and the node each outcome leads to.
   The default graph is today's steps.
2. A job ends by calling `yard job end` with an outcome and a handoff form.
   yard validates and stores both.
   No result is parsed from a job's text.
3. The handoff form is the standard record of a job's work.
   Each field names who reads it.
4. One lane has one author session.
   The build, every repair and every fix resume it.
   Reviewers start fresh; a verify after a small fix resumes the reviewer whose findings it checks (section 4, "Reviewers").
5. A passed check leaves a receipt keyed by the tree and the command, and a failed check goes back to the session that wrote the code.
