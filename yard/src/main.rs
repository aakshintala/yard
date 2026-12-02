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
    // The job supervisor the live job runner starts; not a user command.
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "supervise") {
        let code = yard::ports::job_runner::supervise::main(&args[1..]);
        return ExitCode::from(u8::try_from(code).unwrap_or(1));
    }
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
