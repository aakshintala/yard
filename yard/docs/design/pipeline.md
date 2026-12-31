<!-- Index made by yard/scripts/split_docs.py. A branch that conflicts here runs `python3 yard/scripts/split_docs.py carry`. -->

# Design: the pipeline is config, a job ends through a tool, and a lane's session continues

This design changes how a ticket's steps are defined and how the jobs of one lane hand work to each other.
It builds on harness.md, which lets yard resume a session and read its events.

The `fix_ci` job reads finished failed jobs' logs even while their Actions run continues.
If such a log is empty, the fix waits and retries; once the run ends it starts even if the log is still missing, naming it as missing.
Logs of running jobs are not read.
Finished-run-only readers keep their existing scope.

- [pipeline/overview.md](pipeline/overview.md): CI failure history reads · The problem · Evidence · What this design sets
- [pipeline/graph.md](pipeline/graph.md): 1. The pipeline is a graph in config · Nodes · What stays the engine's · Edges and loops · The default pipeline · Straight to the fix · Groups
- [pipeline/graph-position.md](pipeline/graph-position.md): Splitting a big ticket · Already on main · How the position is derived · What config load refuses
- [pipeline/jobs-and-sessions.md](pipeline/jobs-and-sessions.md): 2. A job ends through a tool · Why a job failed · 3. The handoff form · 4. A lane's session continues · The rule · The session-age rule · What a resumed node is sent · Skills · Compaction · A context that fills up · Reviewers
- [pipeline/checks.md](pipeline/checks.md): 5. The check and its receipt · Receipts · A failed check goes back to its author · File size never gates · A check that could not run · Narrow locally, full in CI · A red main files its fix · One failure on many tickets
- [pipeline/watch.md](pipeline/watch.md): 6. Measures · 7. Tick cadence · Live-size query time · Whole-operation read work · Cadence · Launch scan work · 8. The watch · Merge lock turns · Cost · Contract changes · Decided
