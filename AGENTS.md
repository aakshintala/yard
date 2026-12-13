# Working on yard

Yard is the software factory that builds Fiber: a service (`yardd`) that runs tickets from claim to merge through model jobs, plus a message board, a web console and a native app. The repo has two Cargo workspaces, `yard/` (the service, the CLI, the console) and `app/` (the Mac and iPhone app). Each has its own `AGENTS.md`; read the one for the half you change.

## This repo is public

Nothing committed may hold home-directory paths, host names, user names, email addresses or keys. Write a machine as its role ("the Mac", "the box"), a path relative to the repo or as `~/...` with no user name, and a person by role ("the owner", "design").

## How a change lands

1. Work is cut into tickets in yard's store. A ticket's checklist is the work.
2. Each ticket gets a branch. A job commits in its worktree and stops there: yard pushes the branch, opens the pull request and merges main into it when main moves. Never rebase a pushed branch.
3. CI on the exact head commit, plus a review from a different model family, gates the merge.
4. Pull requests are squash merged, so a branch's own history is disposable.

A change to what the code must do lands its design first: the doc PR merges, then a ticket is filed carrying its own checklist. A doc never holds the list of build tickets.

## Docs: which one owns what

Read the owning doc before changing what it decides. A design decision is written into its doc in the same PR as the change, so the repo holds the reason. Text marked OPEN is undecided; UNVERIFIED is a claim nobody has checked.

Whole system:
- `yard/docs/spec.md`: why yard exists, its constraints, vocabulary, parts and build order.
- `yard/docs/contracts.md`: what each module holds, what it may be edited for, and what the modules promise each other.
- `yard/docs/design/repos.md`: per-repo settings, checks and build limits; the table of brief files.
- `yard/docs/design/move.md`: moving a repo's tickets, issues and rulings onto yard.
- `yard/docs/design/workos.md`: a paper split of yard into a coordination layer and a factory app. Nothing built.

The pipeline:
- `yard/docs/design/pipeline.md`: a ticket's steps as a config graph, how a job ends, one author session per lane.
- `yard/docs/design/parks.md`: a park's one named taker, waits versus parks, what a taker may do.
- `yard/docs/design/review-rounds.md`: bounded review rounds; a bug is built only after its cause is confirmed.
- `yard/docs/design/order.md`: the order tickets start in.
- `yard/docs/design/conductor-holes.md`: ways a ticket could pass a check or lose work, and their fixes.
- `yard/docs/design/descriptions.md`: what a ticket and a PR must say, with templates and checks.

Roles and people:
- `yard/docs/design/roles.md`: charters, memory, activations, journals, lessons and briefs.
- `yard/docs/design/identities.md`: owner sign-in, role and lane tokens, lane Unix users, GitHub Apps.

Machines and models:
- `yard/docs/design/worker.md`: `yard worker`, which runs jobs and checks on a machine.
- `yard/docs/design/settings.md`: operator settings changeable without a release. Nothing built.
- `yard/docs/design/models.md`: picking each step's model by list and quota.
- `yard/docs/design/harness.md`: how yard starts, resumes, messages and logs harness sessions.

Console and app:
- `yard/docs/design/console-api.md`: the console's contract: every read, write, screen and key. The app follows it too.
- `yard/docs/design/console-cards.md`: role-built cards and Markdown posts. Proposal.
- `yard/docs/design/app.md`: the native Mac and iPhone app.
- `yard/docs/design/mocks/`: the look the docs leave open. Where a mock and a doc differ, the doc wins.

Measuring:
- `yard/docs/design/eval.md`: the paired eval of yard against the tools it replaced.
- `yard/docs/design/bench.md`: the standing benchmark of model picks on past tickets.

A design doc that changes other docs ends with "Where this shows elsewhere": when you change one, update the docs it names.

## File sizes

`yard/scripts/file-size.sh` warns on Rust, JS and Markdown files under `yard/` and `app/` over 800 lines and fails over 1,500, or past a file's ceiling in `yard/scripts/file-size-ceilings.txt`. The script's header owns the rule. A PR that grows a file past its ceiling raises the ceiling in the same PR, with a one-line reason. A split is its own ticket.
