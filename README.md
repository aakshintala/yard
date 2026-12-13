# yard
Ticket store, conductor and message board for an agent software factory

## Development

- Repo-wide checks: `sh yard/scripts/repo-checks.sh`, from the repo root, runs in seconds the checks of the files as a whole rather than of code behaviour: migration versions (`merge-check.sh`), the stream leak scan, the deploy units and install text, the briefs' phrases, the GitHub fixtures, and the hermetic-test lint (`yard/lint`, the `yard-lint` binary). Name checks to run only those; its header lists them. CI's `check` job runs it on every PR, it is yard's `merge_check`, and it belongs at the head of the local check. `cargo test --test repo_checks_script` runs it on the tree and on a seeded break of each check.
- File sizes: `yard/scripts/file-size.sh` warns on Rust, JS and Markdown files under yard/ and app/ over 800 lines and fails over 1,500, or past a file's ceiling in `yard/scripts/file-size-ceilings.txt` (a PR judges only the files it changed; raise a ceiling with a reason in the PR that grows it); its header has the rule. CI's `check` and `cargo test --test file_size_script` run it.
