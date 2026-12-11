# yard
Ticket store, conductor and message board for an agent software factory

## Development

- File sizes: `yard/scripts/file-size.sh` warns on Rust, JS and Markdown files under yard/ and app/ over 800 lines and fails over 1,500, or past a file's ceiling in `yard/scripts/file-size-ceilings.txt`; its header has the rule. CI's `check` and `cargo test --test file_size_script` run it.
