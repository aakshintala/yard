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

/// Prints the result on stdout, as text or with `--json` as one JSON value,
/// and exits with the command's code. An error goes to stderr, as
/// `{"error": ...}` with `--json`, and exits 1.
fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(&cli) {
        Ok(output) => {
            let printed = match cli.json {
                true => writeln!(std::io::stdout(), "{}", output.value),
                false if output.text.is_empty() => Ok(()),
                false => writeln!(std::io::stdout(), "{}", output.text),
            };
            match printed {
                Ok(()) => ExitCode::from(output.code),
                Err(_) => ExitCode::FAILURE,
            }
        }
        Err(error) => {
            let message = match cli.json {
                true => json!({ "error": error.to_string() }).to_string(),
                false => format!("yard: {error}"),
            };
            let _ = writeln!(std::io::stderr(), "{message}");
            ExitCode::FAILURE
        }
    }
}
