# Working on yardd

`yard/` is one Rust crate that builds two programs: `yardd`, the service, and `yard`, the command line every role and job uses. It also holds the harness layer (`harness/`, its own crate), the web console (`console/`), the job briefs (`briefs/`) and the eval scripts (`eval/`). Read the root `AGENTS.md` first.

## Where things live

`docs/contracts.md` is the module map: for each module, what it holds and what it may be edited for. Read a module's entry before editing it, and put new code where the map says it belongs.

- `src/conductor/`: one ticket from claim to merge. `position.rs` works out where a ticket is from the PR and the event log; `drive.rs` does each step.
- `src/dispatcher/`: starts conductors from the ready list, under each machine's caps.
- `src/store/`: the SQLite store and its migrations.
- `src/service/`: `yardd`: the socket server, the console API, tokens and roles.
- `src/ports/<port>/`: each outside system behind a trait, with a live adapter, a fake and a remote one over a worker.
- `src/worker/`: `yard worker` and its messages with `yardd`.
- `briefs/`: every word a job or activation is told, with `{{placeholders}}`. `docs/design/repos.md` lists which brief is added to what.

## Rules that keep the modules apart

- Change a contract in its own PR, not inside a feature.
- `src/types.rs` takes additions only.
- A port's contract change updates its fake and its live adapter in the same PR.
- A migration on main is never edited. Fix it with a new migration.
- Tests run in-process against the fakes for GitHub and the job runner (spec section 7).
- Words: do not call yard's parts "hub", "session", "keeper" or "delegate"; those name Fiber's and delegate's parts. The spec's vocabulary table has yard's words.

## Check

From `yard/`:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test <module>
```

Run the tests for the modules you touched. A console change also runs `bash console/check.sh`, which needs headless Chrome. On a pull request CI runs formatting and clippy; the full suite runs on main and when the build environment changes (`.github/workflows/yard.yml`).
