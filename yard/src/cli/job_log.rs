//! The client's side of `yard job log --out`: it reads the log from `yardd`
//! in chunks and writes the file itself, so `yardd` is told no path.

use std::io::Write as _;
use std::path::Path;

use base64::Engine as _;
use serde_json::json;

use super::{CliError, Command, JobCommand, Output};

pub(crate) fn write_out(
    job: i64,
    out: &Path,
    ask: &mut dyn FnMut(Command, String) -> Result<Output, CliError>,
) -> Result<Output, CliError> {
    let io = |error: std::io::Error| CliError::Usage(format!("{}: {error}", out.display()));
    // Opened only once yardd has answered, so a refusal leaves no file.
    let mut file = None;
    let mut offset: u64 = 0;
    loop {
        let answer = ask(
            Command::Job {
                command: JobCommand::Log {
                    job,
                    out: None,
                    offset: Some(offset),
                },
            },
            String::new(),
        )?;
        let data = base64::engine::general_purpose::STANDARD
            .decode(answer.value["chunk"].as_str().unwrap_or_default())
            .map_err(|error| CliError::Service(format!("a log chunk: {error}")))?;
        let file = match &mut file {
            Some(file) => file,
            none => none.insert(std::fs::File::create(out).map_err(io)?),
        };
        file.write_all(&data).map_err(io)?;
        offset += data.len() as u64;
        if answer.value["eof"].as_bool().unwrap_or(true) || data.is_empty() {
            let still = if answer.value["running"].as_bool() == Some(true) {
                "; the job is still running"
            } else {
                ""
            };
            return Ok(Output {
                value: json!({"out": out.display().to_string(), "bytes": offset}),
                text: format!("wrote {offset} bytes to {}{still}", out.display()),
                code: 0,
                raw: false,
                notes: Vec::new(),
            });
        }
    }
}
