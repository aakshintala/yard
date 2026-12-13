//! `yard-lint [<workspace dir>]`: the hermetic-test lint over the workspace
//! whose `Cargo.toml` is in the dir, default the one above this crate. It
//! prints each place test code goes around yard's `testing/hermetic.rs`
//! helpers as `<file>:<line>: <advice>` and exits 1 when there is one, 2 when
//! it cannot read the workspace. `scripts/repo-checks.sh` runs it.

mod lint;
mod regex;

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let manifest = std::env::args_os().nth(1).map_or_else(
        || PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/..")),
        PathBuf::from,
    );
    match lint::check(&manifest) {
        Ok(found) if found.is_empty() => ExitCode::SUCCESS,
        Ok(found) => {
            println!("test code goes around the helpers:");
            for line in found {
                println!("{line}");
            }
            ExitCode::from(1)
        }
        Err(error) => {
            eprintln!("yard-lint: {error}");
            ExitCode::from(2)
        }
    }
}
