//! The `yard` command.

#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::todo,
    clippy::unimplemented
)]

use std::io::Write;
use std::process::ExitCode;

use clap::Parser;
use serde_json::json;

use yard::cli::{Cli, run};

/// Prints one JSON value: the result on stdout, or `{"error": ...}` on stderr
/// with exit code 1.
fn main() -> ExitCode {
    match run(&Cli::parse()) {
        Ok(value) => match writeln!(std::io::stdout(), "{value}") {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        },
        Err(error) => {
            let _ = writeln!(
                std::io::stderr(),
                "{}",
                json!({ "error": error.to_string() })
            );
            ExitCode::FAILURE
        }
    }
}
