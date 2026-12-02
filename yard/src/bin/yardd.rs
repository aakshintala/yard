//! `yardd`: the yard service. See `yard::service`.

#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::todo,
    clippy::unimplemented
)]

use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    // The live job runner starts its supervisors with this binary.
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "supervise") {
        let code = yard::ports::job_runner::supervise::main(&args[1..]);
        return ExitCode::from(u8::try_from(code).unwrap_or(1));
    }
    match yard::service::main() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "yardd: {error}");
            ExitCode::FAILURE
        }
    }
}
