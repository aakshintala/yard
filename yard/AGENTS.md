# Working on yardd

`yard/` is one Rust crate that builds `yardd`, the service, and `yard`, the command line every role and job uses. It also holds the harness layer (`harness/`, its own crate), the web console (`console/`), the job briefs (`briefs/`) and the eval scripts (`eval/`).

## Before editing a module

Read the module's `//!` header before editing it: it says what the file holds and what it may be edited for. Put new code where a header says it belongs. The rules for changing a contract, a port, `src/types.rs` or a migration are in `docs/contracts.md`.

`briefs/` holds every word a job or activation is told, with `{{placeholders}}`; `docs/design/repos.md` lists which brief is added to what.

Name yard's parts with the spec's vocabulary (`docs/spec.md`, section 3).

## Read work

A dispatcher pass or a console request reads one ticket's history at most once. `from`, `after`, filters and limits apply in SQL or by file position, never after loading. A console `GET` makes no writes, except a lookup record kept on purpose.

## Check

From `yard/`:

```sh
cargo test <module>
cargo test --test suite <file>::   # one file in tests/
```

The files in `tests/` are modules of one program, `tests/suite.rs` (`lane_uid` apart); a new file is added there.

From the repo root (the directory holding `yard/`), not `yard/`:

```sh
sh yard/scripts/repo-checks.sh leak-scan deploy briefs fixtures hermetic
```

Run the tests of the modules you touched; tests run in-process against the fakes for GitHub and the job runner. A change to files in `yard/console/` also runs the one script there that covers it, as `docs/design/pipeline/checks.md` says, not all of `console/check.sh`; a change only to Rust in `yard/src/service/console/` needs only its Rust tests. CI runs the whole `console/check.sh` on every code pull request. A refused test counts as left out only under the Unix-socket exception in `docs/design/pipeline/jobs-and-sessions.md`: its only failure is the sandbox refusing a Unix socket and a dry run of the local check lists its suite; any other refused test ends the job `denied`.

After its tests pass, a job that writes code runs these last on its finished work and fixes failures in its own change:

- Run `cargo fmt` directly in `yard/`, and also in `app/` when files there changed.
- Run `yard slot run -- cargo clippy --all-targets -- -D warnings` in `yard/` when Rust or Cargo files there changed. For such changes in `app/`, run `yard slot run -- cargo clippy --locked --all-targets -- -D warnings` there too. Docs-only changes run no clippy.
- Run `sh yard/scripts/repo-checks.sh leak-scan deploy briefs fixtures hermetic` last, from the repo root, after any edit to `briefs/` too: its `briefs` scan checks headings and phrases other code depends on.

Name a failure main also has in `check` and leave it alone. If a guard refuses any of these commands, do not retry, reword or split it. If a guard refuses a command or no slot can be had, name it in `left_out` and end as otherwise: the local check still runs it before the push.
