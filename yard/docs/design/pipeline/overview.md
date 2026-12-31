## CI failure history reads

The shared-failure brake compares failures only within the same repo and six-hour window.
A failed git history read waits for another pass without sending a fix or parking as shared; three consecutive failed reads on the same head park with the read error.
Success or unpark resets the count.
A branch walk over 500 commits still uses the ancestry fallback.
Push recovery carries checks and reviews only when both tree reads succeed and the trees match (repos.md, CI failure history comparisons).

## The problem

See the [pipeline graph](graph.md), [job and session rules](jobs-and-sessions.md), and [checks](checks.md).

## Evidence

The retained measurement targets are in [Measures](watch.md#6-measures).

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
