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
cargo fmt --check
cargo clippy --all-targets -- -D warnings   # yard's local check runs this: a lane job does not
cargo test <module>
cargo test --test suite <file>::   # one file in tests/
```

The files in `tests/` are modules of one program, `tests/suite.rs` (`lane_uid` apart); a new file is added there.

From the repo root (the directory holding `yard/`), not `yard/`:

```sh
sh yard/scripts/repo-checks.sh leak-scan deploy briefs fixtures hermetic
```

Run the tests of the modules you touched; tests run in-process against the fakes for GitHub and the job runner. A console change also runs `bash console/check.sh`, which needs headless Chrome.

Run `repo-checks.sh` last, before the job ends, and after any edit to `briefs/` too: its `briefs` scan checks that headings and phrases other code depends on are still there.

If a guard refuses this command, do not retry, reword or split it. The local check runs it before the push, so the job does not need it: name it in `left_out` and end as you otherwise would.
