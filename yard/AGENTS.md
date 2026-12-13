# Working on yardd

`yard/` is one Rust crate that builds `yardd`, the service, and `yard`, the command line every role and job uses. It also holds the harness layer (`harness/`, its own crate), the web console (`console/`), the job briefs (`briefs/`) and the eval scripts (`eval/`).

## Before editing a module

Read its entry in `docs/contracts.md`, the module map. Each entry says what the module holds and what it may be edited for, and the file holds the rules for changing a contract, a port, `src/types.rs` or a migration. Put new code where the map says it belongs.

`briefs/` holds every word a job or activation is told, with `{{placeholders}}`; `docs/design/repos.md` lists which brief is added to what.

Name yard's parts with the spec's vocabulary (`docs/spec.md`, section 3).

## Check

From `yard/`:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test <module>
```

Run the tests of the modules you touched; tests run in-process against the fakes for GitHub and the job runner. A console change also runs `bash console/check.sh`, which needs headless Chrome.
