//! Run a staged build’s config check with bounded time and drained pipes.
//! Edit for process limits and interpreting config check output.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

pub(super) fn config_check(yard: &Path, path: &Path, limit: Duration) -> Result<(), String> {
    let mut child = Command::new(yard)
        .args(["--json", "--config"])
        .arg(path)
        .args(["config", "check"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("it did not start: {error}"))?;
    let (out, err) = (reading(child.stdout.take()), reading(child.stderr.take()));
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < limit => std::thread::sleep(Duration::from_millis(50)),
            other => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(match other {
                    Err(error) => format!("it could not be waited for: {error}"),
                    _ => format!("it did not end in {} seconds", limit.as_secs()),
                });
            }
        }
    }
    let text = |thread: std::thread::JoinHandle<Vec<u8>>| thread.join().unwrap_or_default();
    let (out, err) = (text(out), text(err));
    // Every build's check prints `alerts` (older ones with `changed` too), so
    // it marks output that a check wrote, whatever its exit code.
    let read = serde_json::from_slice::<serde_json::Value>(&out)
        .is_ok_and(|said| said.get("alerts").is_some());
    if read {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&err).trim().to_string();
    Err(match err.is_empty() {
        true => "it gave no reason".to_string(),
        false => err,
    })
}

/// Read `from` to its end on a thread, so a full pipe never holds the child.
pub(super) fn reading(
    from: Option<impl std::io::Read + Send + 'static>,
) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut all = Vec::new();
        if let Some(mut from) = from {
            let _ = from.read_to_end(&mut all);
        }
        all
    })
}
