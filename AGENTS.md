# Working on yard

Yard is the software factory that builds every project the owner runs, yard itself included: `yardd` runs tickets from claim to merge through model jobs, with a message board and a native app on top. Two Cargo workspaces: `yard/` (service, CLI, console) and `app/` (Mac and iPhone app). Before changing code in either, read its own `AGENTS.md`.

Yard is planned as a general purpose software factory for anyone, on Ubuntu first. The machines are the owner's own and yard rents none today; rented lane hosts are planned again since 2026-12-30.

## This repo is public

Write machines, paths and people so that nothing private is committed: a machine by its role ("the Mac", "the box"), a path relative to the repo or as `~/...`, a person by role ("the owner", "the chief", "yard's role"). Home-directory paths, host names, user names, email addresses and keys never go in a commit.

## How a change lands

1. Work is cut into tickets in yard's store. A ticket's checklist is the work.
2. Each ticket gets a branch. A job commits in its worktree and stops there: yard pushes the branch, opens the pull request and merges main into it when main moves. Never rebase a pushed branch.
3. CI on the exact head commit, plus a review from a different model family, gates the merge.
4. Pull requests are squash merged, so a branch's own history is disposable.

A ticket that states the behaviour is built with its design document updated in the same pull request, so the repo holds the reason. Only a ticket whose own text says its design must be agreed first waits for a document to merge.

A wording change skips the ticket and the lane: when a change touches only the words of documents or briefs, and the exact text is known, the role opens the pull request itself. CI runs on it. Another role reads the diff and approves that exact head in a post on yard's message board; the author then merges it once CI is green. A later commit, other than a merge of main, needs a new approval. This does not cover:

- code, tests, settings or workflow files: they go through a ticket;
- text that decides something not yet agreed: the decision comes first;
- a file only the owner may change, such as a charter's duties: the owner's yes comes first.

## Owning docs

Each rule has one owning doc. A split document's file is its index; open only the parts you need. Read it before changing what it decides; where a mock or the code disagrees with it, the doc wins. In any doc, OPEN marks an undecided point and UNVERIFIED a claim nobody has checked. When a doc you change ends with "Where this shows elsewhere", update the docs it names in the same PR.

- Purpose, constraints, vocabulary or build order: `yard/docs/spec.md`.
- Which layer owns a job, what a layer may depend on, or the order spread jobs are redesigned: `yard/docs/design/layers.md`.
- What a module holds and may be edited for: its file's `//!` header. An event's payload: its doc comment, in `yard/src/conductor/event.rs` or where it is named.
- A port, the rules every event shares, the config, or another contract between modules: `yard/docs/contracts.md`.
- A ticket's steps, how a job ends, or lane sessions: `yard/docs/design/pipeline.md`.
- One function that decides a ticket's next step, and moving to it (a proposal, not built): `yard/docs/design/next-step.md`.
- Parks, waits and who takes them: `yard/docs/design/parks.md`.
- Review rounds, verifies, or diagnosing a bug: `yard/docs/design/review-rounds.md`.
- The order tickets start in: `yard/docs/design/order.md`.
- Merges of main, check bypasses or lost work in the conductor: `yard/docs/design/conductor-holes.md`.
- What a ticket or PR must say, and their templates: `yard/docs/design/descriptions.md`.
- Per-repo settings, checks, build limits, or which brief file is added where: `yard/docs/design/repos.md`.
- Who changes a repo's tests, review and merge approval, or the owner's yes to a merge: `yard/docs/design/repo-policy.md`.
- Adding a repo: `yard/docs/design/repo-add.md`.
- What yard asks of a code host such as GitHub, or the order its code moves to that interface: `yard/docs/design/code-hosts.md`.
- Moving a repo's tickets onto yard: `yard/docs/design/move.md`.
- Roles, charters, activations, journals and lessons: `yard/docs/design/roles.md`.
- Sign-in, tokens, lane users or GitHub Apps: `yard/docs/design/identities.md`.
- The owner's skills pack, how roles search it and load a skill: `yard/docs/design/skills.md`.
- Setting up yard for a new person: the install script, the chief's own session, or the interview: `yard/docs/design/setup.md`.
- What a release must pass, its number and notes, data kept across updates, or the published guides: `yard/docs/design/release.md`.
- `yard worker` and running jobs on a machine: `yard/docs/design/worker.md`.
- Renting a machine, or what yard asks of a service that rents them: `yard/docs/design/machines.md`.
- Operator settings changed without a release (not built): `yard/docs/design/settings.md`.
- Picking a job's model: `yard/docs/design/models.md`.
- Starting, resuming or logging harness sessions: `yard/docs/design/harness.md`.
- Anything the console or app reads, writes or shows: `yard/docs/design/console-api.md`, then `console-cards.md` for cards and `app.md` for the app.
- The app's layers, its crates, or the order it is split in (not built): `yard/docs/design/app-crates.md`.
- The look of a screen: `yard/docs/design/mocks/README.md`.
- Measuring yard or model picks: `yard/docs/design/eval.md`, `yard/docs/design/bench.md`.
- What to test, how thoroughly and with which kind of test, or deleting tests: `yard/docs/journeys.md`; which tests cover each line now: `yard/docs/journey-tests.md`.
- Splitting yard into a coordination layer and a factory (paper only): `yard/docs/design/workos.md`.

- App Cargo commands must run from inside `app/`; see `app/AGENTS.md` for the reason and slot command.

## File sizes

Documents are written one sentence per line.

File size is never a gate: no check, in CI or yard's local check, looks at how long a file is, and a branch that grows a file past 800 lines merges like any other (t-1051). Still, split a Rust, JS or Markdown file under `yard/` or `app/` before it grows past 800 lines when the change gives a natural seam; a daily report lists oversized files to split (`yard/docs/design/pipeline.md`, "File size never gates").
