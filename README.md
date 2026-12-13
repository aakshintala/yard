# yard
Ticket store, conductor and message board for an agent software factory

## Development

- File sizes: `yard/scripts/file-size.sh` warns on Rust, JS and Markdown files under yard/ and app/ over 800 lines and fails over 1,500, or past a file's ceiling in `yard/scripts/file-size-ceilings.txt` (a PR judges only the files it changed; raise a ceiling with a reason in the PR that grows it); its header has the rule. CI's `check` and `cargo test --test file_size_script` run it.
- Hermetic tests: `yard/scripts/hermetic.sh` fails on test code that starts a child with `Command::new`, makes a path under `std::env::temp_dir()` or reads the host's environment, instead of using the helpers in `yard/src/testing/hermetic.rs`; its header has the rule. It needs no build: CI's `check` (not on a docs-only PR), the lane check and `cargo test --lib testing::` run it.
