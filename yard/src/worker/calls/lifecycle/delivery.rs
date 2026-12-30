//! Durable receipts for remote role deliveries. A reserved delivery without a
//! receipt is uncertain: never replay it after a worker crash or a lost reply.
//! Holds: worker-side, immutable-route message deduplication.
//! Edit it for: remote delivery reconciliation, not lane sends.

use super::*;
use std::fs::OpenOptions;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

pub(super) fn deliver(
    state: &std::path::Path,
    route: &RelayRoute,
    envelope: &str,
    post: impl FnOnce(&str) -> Result<String, String>,
) -> Result<String, String> {
    let (delivery, text): (i64, String) =
        serde_json::from_str(envelope).map_err(|_| "remote send requires a durable delivery id")?;
    if delivery <= 0 {
        return Err("invalid delivery id".into());
    }
    let directory = state.join("role-deliveries").join(&route.key);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)
        .map_err(|e| e.to_string())?;
    for parent in [state, state.join("role-deliveries").as_path()] {
        fs::File::open(parent)
            .and_then(|f| f.sync_all())
            .map_err(|e| e.to_string())?;
    }
    let claim = directory.join(format!("{delivery}.json"));
    let receipt = directory.join(format!("{delivery}.ack"));
    let binding = serde_json::to_vec(&(route, &text)).map_err(|e| e.to_string())?;
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&claim)
    {
        Ok(mut file) => {
            file.write_all(&binding).map_err(|e| e.to_string())?;
            file.sync_all().map_err(|e| e.to_string())?;
            fs::File::open(&directory)
                .and_then(|f| f.sync_all())
                .map_err(|e| e.to_string())?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if fs::read(&claim).map_err(|e| e.to_string())? != binding {
                return Err("delivery id belongs to another route or message".into());
            }
            return fs::read_to_string(&receipt).map_err(|_| {
                "delivery uncertain; durable acknowledgement not yet available".into()
            });
        }
        Err(e) => return Err(e.to_string()),
    }
    // From this point, every error leaves a claim. An unknown outcome must
    // never authorize another post, even after a worker process restart.
    let answer = post(&text)?;
    if !matches!(answer.as_str(), "sent" | "held" | "ended") {
        return Err("invalid delivery acknowledgement".into());
    }
    let temporary = directory.join(format!("{delivery}.ack-new"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)
        .map_err(|e| e.to_string())?;
    file.write_all(answer.as_bytes())
        .map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    fs::rename(temporary, receipt).map_err(|e| e.to_string())?;
    fs::File::open(&directory)
        .and_then(|f| f.sync_all())
        .map_err(|e| e.to_string())?;
    Ok(answer)
}
