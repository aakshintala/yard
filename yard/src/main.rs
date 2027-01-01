//! The `yard` command.
//!
//! Holds: The `yard` binary's entry.
//!
//! Edit it for: Nothing but the entry.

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

use serde_json::json;

use yard::cli::{Cli, run, use_config_zone};

fn write_binary_output(out: &mut impl Write, value: &serde_json::Value) -> std::io::Result<()> {
    use base64::Engine as _;
    let bytes = value
        .get("output_base64")
        .and_then(|v| v.as_str())
        .and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok())
        .ok_or_else(|| std::io::Error::other("invalid helper output response"))?;
    out.write_all(&bytes)
}

/// Prints the number on stdout, or why there is none on stderr.
fn count_check(args: &[std::ffi::OsString]) -> ExitCode {
    let mut sql = String::new();
    let result = match args {
        [database, role] => std::io::Read::read_to_string(&mut std::io::stdin(), &mut sql)
            .map_err(|error| error.to_string())
            .and_then(|_| {
                yard::store::count_at(database.as_ref(), &role.to_string_lossy(), &sql)
                    .map_err(|error| error.to_string())
            }),
        _ => Err("usage: yard count-check <database> <role>".to_string()),
    };
    match result {
        Ok(count) => {
            let _ = writeln!(std::io::stdout(), "{count}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            // Short of a pipe's buffer, so the caller can read it after the exit.
            let end = error.floor_char_boundary(4_000);
            let _ = writeln!(std::io::stderr(), "{}", &error[..end]);
            ExitCode::FAILURE
        }
    }
}

/// Fiber role commands bypass review only for the listed command prefixes.
/// These global flags would bypass that decision, so refuse them before parsing.
fn fiber_role_flag(role: bool, args: &[std::ffi::OsString]) -> Option<&str> {
    if !role {
        return None;
    }
    args.iter().find_map(|arg| {
        let arg = arg.as_encoded_bytes();
        ["--direct", "--config", "--backup"]
            .into_iter()
            .find(|flag| {
                arg == flag.as_bytes()
                    || arg
                        .strip_prefix(flag.as_bytes())
                        .is_some_and(|rest| rest.starts_with(b"="))
            })
    })
}

/// Prints the result on stdout, as text or with `--json` as one JSON value,
/// and exits with the command's code. An error goes to stderr, as
/// `{"error": ...}` with `--json`, and exits with its code, 1 for most.
fn main() -> ExitCode {
    // The job supervisor the live job runner starts; not a user command.
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(flag) = fiber_role_flag(std::env::var_os("YARD_FIBER_ROLE").is_some(), &args) {
        let _ = writeln!(
            std::io::stderr(),
            "yard: {flag} is not available in a Fiber role session"
        );
        return ExitCode::FAILURE;
    }
    if args.first().is_some_and(|arg| arg == "supervise") {
        let code = yard::ports::job_runner::supervise::main(&args[1..]);
        return ExitCode::from(u8::try_from(code).unwrap_or(1));
    }
    // The guard `yard slot run` starts around its command.
    if args.first().is_some_and(|arg| arg == "slot-guard") {
        let code = yard::cli::slot_run::guard_main(&args[1..]);
        return ExitCode::from(u8::try_from(code).unwrap_or(1));
    }
    // One `count:` commitment's check, in a process of its own: its end stops
    // a query that ran past its second. The SQL is read from stdin.
    if args.first().is_some_and(|arg| arg == "count-check") {
        return count_check(&args[1..]);
    }
    // One session through a driver, for `eval/canary.py --program-dir`: how a
    // release candidate's own program runs the canary's task.
    if args.first().is_some_and(|arg| arg == "canary-run") {
        let args: Vec<_> = args[1..]
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        return ExitCode::from(harness::canary::cli(&args));
    }
    // The worker that serves yardd's job calls on a lane host.
    if args.first().is_some_and(|arg| arg == "worker") {
        return match yard::worker::cli(std::env::args_os().skip(1)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                let _ = writeln!(std::io::stderr(), "yard worker: {error}");
                ExitCode::FAILURE
            }
        };
    }
    // The worker's runner: every job, check and git command on a lane host.
    if args.first().is_some_and(|arg| arg == "runner") {
        return match yard::worker::runner::cli(std::env::args_os().skip(1)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                let _ = writeln!(std::io::stderr(), "yard runner: {error}");
                ExitCode::FAILURE
            }
        };
    }
    // The install check, run as the user yardd runs as.
    if args.first().is_some_and(|arg| arg == "doctor") {
        return ExitCode::from(yard::cli::doctor::cli(std::env::args_os().skip(1)));
    }
    // The owners and modes of the paths yardd relies on, run as root.
    if args.first().is_some_and(|arg| arg == "check-perms") {
        return ExitCode::from(yard::cli::check_perms::cli(std::env::args_os().skip(1)));
    }
    // The bench's run (bench.md section 5): eval/bench_run.py, run from `yard/`
    // as every eval script is; its exit code is the command's.
    if args.first().is_some_and(|arg| arg == "bench") && args.get(1).is_some_and(|a| a == "run") {
        let status = std::process::Command::new("python3")
            .args(["-I", "eval/bench_run.py"])
            .args(&args[2..])
            .status();
        return match status {
            Ok(status) => ExitCode::from(
                status
                    .code()
                    .and_then(|c| u8::try_from(c).ok())
                    .unwrap_or(1),
            ),
            Err(error) => {
                let _ = writeln!(std::io::stderr(), "yard bench run: python3: {error}");
                ExitCode::from(2)
            }
        };
    }
    let cli = Cli::try_parse_from(std::env::args_os()).unwrap_or_else(|error| error.exit());
    match use_config_zone(&cli).and_then(|()| run(&cli)) {
        Ok(output) => {
            for note in &output.notes {
                let _ = writeln!(std::io::stderr(), "yard: {note}");
            }
            let binary = matches!(
                &cli.command,
                yard::cli::Command::Job {
                    command: yard::cli::JobCommand::Output { file: Some(_), .. }
                }
            );
            let printed = match cli.json {
                false if binary => write_binary_output(&mut std::io::stdout(), &output.value),
                true => writeln!(std::io::stdout(), "{}", output.value),
                false if output.text.is_empty() => Ok(()),
                false if output.raw => write!(std::io::stdout(), "{}", output.text),
                false => writeln!(std::io::stdout(), "{}", output.text),
            };
            // Out of the buffer too: a write into a closed pipe that stdout
            // only held is an error here, before anything is recorded.
            let printed = printed.and_then(|()| std::io::stdout().flush());
            match printed {
                // A restore is recorded once its text is out: if this
                // process dies first, yardd sees a compaction nothing
                // recorded and stops the activation (roles.md section 10).
                Ok(()) => match yard::cli::restored_after(&cli, &output).map(|next| run(&next)) {
                    Some(Err(error)) => {
                        let _ =
                            writeln!(std::io::stderr(), "yard: recording the compaction: {error}");
                        ExitCode::FAILURE
                    }
                    _ => ExitCode::from(output.code),
                },
                Err(_) => ExitCode::FAILURE,
            }
        }
        Err(error) => {
            let message = match cli.json {
                true => json!({ "error": error.to_string() }).to_string(),
                false => format!("yard: {error}"),
            };
            let _ = writeln!(std::io::stderr(), "{message}");
            ExitCode::from(error.code())
        }
    }
}

#[cfg(test)]
mod output_tests {
    #[test]
    fn fiber_role_global_flags_are_refused_in_any_position() {
        use std::ffi::OsString;
        for flag in ["--direct", "--config", "--backup"] {
            for args in [
                vec![flag, "post"],
                vec!["post", flag],
                vec!["post", "body", flag],
            ] {
                let args: Vec<OsString> = args.into_iter().map(Into::into).collect();
                assert_eq!(super::fiber_role_flag(true, &args), Some(flag));
                assert_eq!(super::fiber_role_flag(false, &args), None);
            }
            let args = [OsString::from(format!("{flag}=x"))];
            assert_eq!(super::fiber_role_flag(true, &args), Some(flag));
        }
        assert_eq!(
            super::fiber_role_flag(true, &["--configuration".into()]),
            None
        );
    }

    #[test]
    fn binary_output_is_written_without_text_conversion_or_newline() -> std::io::Result<()> {
        let mut bytes = Vec::new();
        super::write_binary_output(&mut bytes, &serde_json::json!({"output_base64":"AP8K"}))?;
        assert_eq!(bytes, [0, 255, 10]);
        assert!(super::write_binary_output(&mut bytes, &serde_json::json!({})).is_err());
        Ok(())
    }
}
