//! `yardd`: the yard service. See `yard::service`.
//!
//! Holds: The `yardd` binary's entry, and what the process sets before any
//! thread starts.
//!
//! Edit it for: What `yardd` starts.

#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::todo,
    clippy::unimplemented
)]
// Debug builds on a Linux test thread overflow on large frames (t-470); the
// threshold is `stack-size-threshold` in clippy.toml.
#![warn(clippy::large_stack_frames)]

use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    // The live job runner starts its supervisors with this binary.
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "supervise") {
        let code = yard::ports::job_runner::supervise::main(&args[1..]);
        return ExitCode::from(u8::try_from(code).unwrap_or(1));
    }
    // The child that compresses a backup, so its memory is not yardd's.
    if args
        .first()
        .is_some_and(|arg| arg == yard::store::COMPRESS_ARG)
    {
        return ExitCode::from(yard::store::compress_main(&args[1..]));
    }
    // A start on a copy of the newest backup, and the process it runs in.
    if args
        .first()
        .is_some_and(|arg| arg == yard::service::rehearse::ARG)
    {
        return ExitCode::from(yard::service::rehearse::main(&args[1..]));
    }
    yard::memory::give_back_freed();
    if let Err(error) = yard::store::compress_in_a_child() {
        let _ = writeln!(std::io::stderr(), "yardd: finding its own binary: {error}");
        return ExitCode::FAILURE;
    }
    if args
        .first()
        .is_some_and(|arg| arg == yard::service::rehearse::CHILD_ARG)
    {
        return ExitCode::from(yard::service::rehearse::child_main(&args[1..]));
    }
    match yard::service::main() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "yardd: {error}");
            match error {
                yard::service::ServiceError::QuickCheck(_) => {
                    ExitCode::from(yard::service::quick_check::EXIT)
                }
                _ => ExitCode::FAILURE,
            }
        }
    }
}
