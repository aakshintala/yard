//! Pull logs from role runners using the immutable marks in yardd's own
//! state. All socket I/O runs off the tick, including a runner's 60s timeout.
//! Edit for: role-runner ingestion, retry and completion.

use super::*;
use crate::StoreConfig;
use crate::ports::job_runner::role::RoleAccount;

impl Dispatcher {
    pub(super) fn keep_role_logs(&self) {
        let mut task = self.role_logs.borrow_mut();
        if task.as_ref().is_some_and(|task| !task.is_finished()) {
            return;
        }
        if let Some(old) = task.take()
            && old.join().is_err()
        {
            eprintln!("yardd: role session log reader panicked; retrying");
        }
        let mut due = Vec::new();
        if let Ok(dirs) = std::fs::read_dir(&self.config.jobs.state) {
            for dir in dirs.flatten() {
                let path = dir.path();
                if !path.join("runner").is_file() || self.whole_role_logs.borrow().contains(&path) {
                    continue;
                }
                let seen = self.bad_role_marks.lock().unwrap().get(&path).copied();
                if seen.is_some() && seen == runner_stamp(&path) {
                    continue;
                }
                let key = dir.file_name().to_string_lossy().into_owned();
                if crate::worker::key_kind(&key).is_none() {
                    continue;
                }
                match self.store.session_log_whole(&key) {
                    Ok(false) => due.push((key, path)),
                    Ok(true) => {
                        self.whole_role_logs.borrow_mut().insert(path);
                    }
                    Err(error) => eprintln!("yardd: checking the session log of {key}: {error}"),
                }
            }
        }
        if due.is_empty() {
            if let Err(error) = self.store.alert_missing_session_logs() {
                eprintln!("yardd: checking for missing session logs: {error}");
            }
            return;
        }
        let config = self.config.clone();
        let clock = self.clock.clone();
        let work = self.shared.work.clone();
        let bad_marks = self.bad_role_marks.clone();
        match std::thread::Builder::new()
            .name("role-session-logs".into())
            .spawn(move || {
                let _cpu = work.cpu_span("role session log read");
                let result = (|| -> Result<(), String> {
                    let store =
                        Store::open_configured(&config, clock).map_err(|e| e.to_string())?;
                    let mut failed_sockets = std::collections::HashSet::new();
                    for (key, path) in due {
                        // Stamped before the read, so a rewrite during it is read again.
                        let stamp = runner_stamp(&path);
                        let socket = match RoleAccount::marked_socket(&path) {
                            Ok(socket) => socket,
                            Err(error) => {
                                eprintln!("yardd: reading the runner mark of {key}: {error}");
                                if let Some(stamp) = stamp {
                                    bad_marks.lock().unwrap().insert(path, stamp);
                                }
                                continue;
                            }
                        };
                        if failed_sockets.contains(&socket) {
                            continue;
                        }
                        if let Err((unreachable, error)) = pull(&store, &key, &path) {
                            if unreachable {
                                failed_sockets.insert(socket);
                            }
                            eprintln!("yardd: storing the runner session log of {key}: {error}");
                        }
                    }
                    store
                        .alert_missing_session_logs()
                        .map_err(|e| e.to_string())?;
                    Ok(())
                })();
                if let Err(error) = result {
                    eprintln!("yardd: reading role session logs: {error}");
                }
            }) {
            Ok(handle) => *task = Some(handle),
            Err(error) => eprintln!("yardd: starting role session log reader: {error}"),
        }
    }
}

/// The size and write time of a job's runner mark, which change when it is rewritten.
fn runner_stamp(dir: &std::path::Path) -> Option<(u64, std::time::SystemTime)> {
    let meta = std::fs::metadata(dir.join("runner")).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

fn pull(store: &Store, key: &str, dir: &std::path::Path) -> Result<(), (bool, String)> {
    let store_error = |error: crate::store::StoreError| (false, error.to_string());
    if store.session_log_whole(key).map_err(store_error)? {
        return Ok(());
    }
    let mut next = store.log_next(key).map_err(store_error)?;
    loop {
        let (batch, ended) = RoleAccount::marked_events(dir, key, next)?;
        let expected = next + batch.lines.len() as u64;
        next = store
            .log_append(key, next, &batch.lines)
            .map_err(store_error)?;
        if next != expected {
            return Ok(());
        }
        // A partial trailing line is not an event; preserve the worker's
        // rule that it prevents calling the log whole.
        if batch.eof && ended && !batch.partial {
            store.complete_session_log(key).map_err(store_error)?;
        }
        if batch.eof || batch.lines.is_empty() {
            return Ok(());
        }
    }
}
