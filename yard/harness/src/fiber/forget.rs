//! Deleting the Fiber sessions a worktree ran, once after-merge removes it
//! (`docs/design/pipeline.md`, section 4). Fiber keeps its sessions in its
//! hub's home, not in a directory named for the worktree, and a session is
//! deleted through the hub (Fiber's docs/invocation.md, "Deleting and
//! pruning"): the hub's `sessions` lists every exited session with the
//! `workspace` it ran in, archived ones when asked, and `delete` removes
//! one with its log and artifacts. A running session is listed apart and
//! not deleted; after merge none of the ticket's runs.
//!
//! The hub takes about a second to list its sessions, so a caller removing
//! many worktrees in a row runs them inside [`one_listing`]: the hub is
//! listed once for all of them, not twice for each (t-1121).

use super::hub;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long one answer from the hub may take.
const WAIT: Duration = Duration::from_secs(30);

/// Each exited session a hub listed, as its id and workspace.
type Listed = Vec<(String, String)>;

thread_local! {
    /// Inside [`one_listing`], each hub's sessions as listed at the first
    /// [`forget`] that asked it, keyed by the hub's socket; `None` outside.
    static LISTINGS: RefCell<Option<HashMap<PathBuf, Listed>>> = const { RefCell::new(None) };
}

thread_local! {
    /// Inside [`reuse_listing_within`], how old a listing in [`RECENT`] may
    /// be and still serve this thread; `None` outside.
    static WINDOW: Cell<Option<Duration>> = const { Cell::new(None) };
}

/// Each hub's last listing for [`reuse_listing_within`], with when it was
/// read, shared by every thread of the process.
static RECENT: Mutex<Option<HashMap<PathBuf, (Instant, Listed)>>> = Mutex::new(None);

/// Run `f` with every [`forget`] it makes on this thread, outside a
/// [`one_listing`], reusing a listing of the hub up to `window` old, from
/// any thread, before listing it again; each use renews the listing. For a worker host, where each
/// removal of a sweep is its own call and no one scope spans them
/// (t-1121). A session that exits in a worktree within `window` after the
/// listing is not seen by a removal that reuses it.
pub fn reuse_listing_within<R>(window: Duration, f: impl FnOnce() -> R) -> R {
    let before = WINDOW.with(|w| w.replace(Some(window)));
    let result = f();
    WINDOW.with(|w| w.set(before));
    result
}

/// Run `f` with every [`forget`] it makes on this thread reading each hub's
/// sessions once, at the first that asks it, and not twice per call. For a
/// sweep of worktrees no session runs in any more: a session that exits in
/// one of them after the listing is not seen. Inside another, the outer
/// listing holds.
pub fn one_listing<R>(f: impl FnOnce() -> R) -> R {
    /// Ends the listing as `f` returns or unwinds.
    struct End(bool);
    impl Drop for End {
        fn drop(&mut self) {
            if self.0 {
                LISTINGS.with(|listings| listings.borrow_mut().take());
            }
        }
    }
    let outer = LISTINGS.with(|listings| {
        let mut listings = listings.borrow_mut();
        let outer = listings.is_some();
        listings.get_or_insert_with(HashMap::new);
        outer
    });
    let _end = End(!outer);
    f()
}

/// Every exited session `hub` lists, archived or not.
fn list(hub: &mut Hub) -> Result<Listed, String> {
    let mut rows = Vec::new();
    for archived in [false, true] {
        let listed = hub
            .ask("sessions", json!({ "archived": archived }))?
            .map_err(|(code, message)| format!("the hub refused sessions: {code}: {message}"))?;
        let exited = listed.get("exited").and_then(Value::as_array);
        for row in exited.into_iter().flatten() {
            if let (Some(id), Some(workspace)) = (
                row.get("session_id").and_then(Value::as_str),
                row.get("workspace").and_then(Value::as_str),
            ) {
                rows.push((id.to_string(), workspace.to_string()));
            }
        }
    }
    Ok(rows)
}

/// The exited sessions of the hub at `socket`: those [`one_listing`] holds
/// for it, else listed now, and held when inside it.
fn listed(hub: &mut Hub, socket: &Path) -> Result<Listed, String> {
    let held = LISTINGS.with(|listings| {
        let listings = listings.borrow();
        listings.as_ref().map(|held| held.get(socket).cloned())
    });
    match held {
        Some(Some(rows)) => Ok(rows),
        Some(None) => {
            let rows = list(hub)?;
            LISTINGS.with(|listings| {
                if let Some(held) = listings.borrow_mut().as_mut() {
                    held.insert(socket.to_path_buf(), rows.clone());
                }
            });
            Ok(rows)
        }
        None => match WINDOW.with(Cell::get) {
            None => list(hub),
            Some(window) => {
                let mut recent = RECENT.lock().unwrap_or_else(|e| e.into_inner());
                let recent = recent.get_or_insert_with(HashMap::new);
                // A use renews the listing: a sweep whose removals each come
                // within `window` of the last keeps one listing however long
                // it runs; an idle gap longer than `window` ends it.
                if let Some((at, rows)) = recent.get_mut(socket)
                    && at.elapsed() < window
                {
                    *at = Instant::now();
                    return Ok(rows.clone());
                }
                let rows = list(hub)?;
                recent.insert(socket.to_path_buf(), (Instant::now(), rows.clone()));
                Ok(rows)
            }
        },
    }
}

/// Drop `gone` from the listing [`one_listing`] holds for `socket`, if any.
fn drop_listed(socket: &Path, gone: &[String]) {
    if let Some((_, rows)) = RECENT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .and_then(|recent| recent.get_mut(socket))
    {
        rows.retain(|(id, _)| !gone.contains(id));
    }
    LISTINGS.with(|listings| {
        if let Some(rows) = listings
            .borrow_mut()
            .as_mut()
            .and_then(|held| held.get_mut(socket))
        {
            rows.retain(|(id, _)| !gone.contains(id));
        }
    });
}

/// Delete every exited Fiber session whose workspace is `cwd`, through the
/// hub of the Fiber home `var` names (`FIBER_HOME`, else `~/.fiber`). No
/// hub listening there is nothing to delete: Fiber has not run on this
/// host, or its hub is stopped and a later merge's call finds them. A
/// session the hub cannot find is already gone.
pub(crate) fn forget(cwd: &Path, var: &dyn Fn(&str) -> Option<String>) -> Result<(), String> {
    let home = match var("FIBER_HOME") {
        Some(value) => hub::fiber_home_from(Some(value.into()))?,
        None => match var("HOME") {
            Some(home) => PathBuf::from(home).join(".fiber"),
            None => return Ok(()),
        },
    };
    let socket = hub::hub_socket_path(&home)?;
    let stream = match UnixStream::connect(&socket) {
        Ok(stream) => stream,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {
            // A stopped hub does not mean no sessions: they persist in its
            // home. Only a home that never recorded the worktree has
            // nothing to delete; otherwise the error is retryable.
            let recent = std::fs::read_to_string(home.join("recent.jsonl")).unwrap_or_default();
            let quoted = json!(cwd.to_string_lossy()).to_string();
            return if recent.contains(&quoted) {
                Err(format!(
                    "Fiber's hub at {} is not running and its sessions for {} remain; start it and retry",
                    socket.display(),
                    cwd.display()
                ))
            } else {
                Ok(())
            };
        }
        Err(e) => return Err(format!("cannot connect to {}: {e}", socket.display())),
    };
    let mut hub = Hub::new(stream)?;
    let workspace = cwd.to_string_lossy();
    let ids: Vec<String> = listed(&mut hub, &socket)?
        .into_iter()
        .filter(|(_, ran)| *ran == *workspace)
        .map(|(id, _)| id)
        .collect();
    // A cascade follows forks, rewinds and moves, even into other
    // workspaces: preview it, and delete only when it stays inside the
    // selected set. The delete then names that set in `expect`.
    let mut kept = Vec::new();
    for id in &ids {
        let preview = match hub.ask(
            "delete",
            json!({ "session": id, "cascade": true, "dry_run": true }),
        )? {
            Ok(preview) => preview,
            Err((code, _)) if code == "session_not_found" => {
                drop_listed(&socket, std::slice::from_ref(id));
                continue;
            }
            Err((code, message)) => {
                return Err(format!("the hub refused to delete {id}: {code}: {message}"));
            }
        };
        let would: Vec<String> = preview
            .get("sessions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| {
                v.as_str()
                    .or_else(|| v.get("session_id").and_then(Value::as_str))
                    .map(String::from)
            })
            .collect();
        if let Some(outside) = would.iter().find(|w| !ids.contains(w)) {
            kept.push(format!("{id} (a cascade would remove {outside})"));
            continue;
        }
        let args = json!({ "session": id, "cascade": true, "expect": would });
        match hub.ask("delete", args)? {
            Ok(_) => drop_listed(&socket, &would),
            Err((code, _)) if code == "session_not_found" => {
                drop_listed(&socket, std::slice::from_ref(id))
            }
            Err((code, message)) => {
                return Err(format!("the hub refused to delete {id}: {code}: {message}"));
            }
        }
    }
    if kept.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "kept sessions other workspaces depend on: {}",
            kept.join(", ")
        ))
    }
}

/// One connection to the hub, past its `hub_hello`.
struct Hub {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    next: u32,
}

/// A rejection's code and message.
type Refused = (String, String);

impl Hub {
    fn new(stream: UnixStream) -> Result<Hub, String> {
        stream
            .set_read_timeout(Some(WAIT))
            .map_err(|e| e.to_string())?;
        let writer = stream.try_clone().map_err(|e| e.to_string())?;
        let mut hub = Hub {
            reader: BufReader::new(stream),
            writer,
            next: 0,
        };
        let hello = hub.line()?;
        if hello.get("kind").and_then(Value::as_str) != Some("hub_hello") {
            return Err(format!("the hub's first line is not hub_hello: {hello}"));
        }
        Ok(hub)
    }

    /// The next line, as JSON.
    fn line(&mut self) -> Result<Value, String> {
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(0) => Err("the hub closed the connection".to_string()),
            Ok(_) => serde_json::from_str(&line)
                .map_err(|e| format!("the hub sent a line that is not JSON ({e}): {line}")),
            Err(e) => Err(format!("no answer from the hub: {e}")),
        }
    }

    /// Send hub command `command` with `args`: its result when accepted,
    /// its code and message when rejected.
    fn ask(&mut self, command: &str, args: Value) -> Result<Result<Value, Refused>, String> {
        self.next += 1;
        let id = format!("c_forget_{}", self.next);
        let line = json!({ "id": id, "command": command, "args": args });
        writeln!(self.writer, "{line}").map_err(|e| format!("cannot write to the hub: {e}"))?;
        loop {
            let answer = self.line()?;
            let payload = answer.get("payload").cloned().unwrap_or(Value::Null);
            if payload.get("command_id").and_then(Value::as_str) != Some(&id) {
                continue;
            }
            let text = |key: &str| {
                payload
                    .get(key)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            };
            match answer.get("kind").and_then(Value::as_str) {
                Some("command_accepted") => {
                    return Ok(Ok(payload.get("result").cloned().unwrap_or(Value::Null)));
                }
                Some("command_rejected") => return Ok(Err((text("code"), text("message")))),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::sync::{Arc, Mutex};

    /// A short scratch Fiber home: a socket path has a 103-byte limit.
    fn home(name: &str) -> PathBuf {
        let dir = PathBuf::from("/tmp").join(format!("yf-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("run")).unwrap();
        dir
    }

    /// A fake hub that lists `exited` (and `archived` when asked for
    /// archived sessions), refuses a delete of `gone` as not found, and
    /// records the ids it was asked to delete.
    fn hub(
        home: &Path,
        exited: Value,
        archived: Value,
        gone: &'static str,
    ) -> Arc<Mutex<Vec<Value>>> {
        counted_hub(home, exited, archived, gone).0
    }

    /// [`hub`], taking one connection after another, and also counting the
    /// `sessions` commands it answered.
    fn counted_hub(
        home: &Path,
        exited: Value,
        archived: Value,
        gone: &'static str,
    ) -> (Arc<Mutex<Vec<Value>>>, Arc<Mutex<usize>>) {
        let listener = UnixListener::bind(home.join("run/hub")).unwrap();
        let deleted = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&deleted);
        let lists = Arc::new(Mutex::new(0));
        let listed = Arc::clone(&lists);
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let conn = conn.unwrap();
                let mut out = conn.try_clone().unwrap();
                writeln!(
                    out,
                    "{}",
                    json!({"kind":"hub_hello","schema_version":1,"payload":{}})
                )
                .unwrap();
                for line in BufReader::new(conn).lines() {
                    let cmd: Value = serde_json::from_str(&line.unwrap()).unwrap();
                    let id = cmd["id"].clone();
                    let id_of = |c: &Value| c["id"].clone();
                    let answer = match cmd["command"].as_str().unwrap() {
                        "sessions" => {
                            *listed.lock().unwrap() += 1;
                            let rows = if cmd["args"]["archived"] == true {
                                &archived
                            } else {
                                &exited
                            };
                            json!({"kind":"command_accepted","payload":{"command_id":id,
                            "result":{"live":[{"session_id":"s_live","status":{}}],"exited":rows}}})
                        }
                        "delete" if cmd["args"]["session"] == gone => {
                            json!({"kind":"command_rejected","payload":{"command_id":id,
                            "code":"session_not_found","message":"gone"}})
                        }
                        "delete" if cmd["args"]["dry_run"] == true => {
                            let id = cmd["args"]["session"].clone();
                            let mut would = vec![id.clone()];
                            if id == "s_fork" {
                                would.push(json!("s_elsewhere"));
                            }
                            json!({"kind":"command_accepted","payload":{"command_id":id_of(&cmd),
                            "result":{"sessions":would}}})
                        }
                        "delete" => {
                            log.lock().unwrap().push(cmd["args"].clone());
                            json!({"kind":"command_accepted","payload":{"command_id":id,"result":{}}})
                        }
                        _ => unreachable!(),
                    };
                    // A line for another command is skipped.
                    writeln!(out, "{}", json!({"kind":"notice","payload":{}})).unwrap();
                    writeln!(out, "{answer}").unwrap();
                }
            }
        });
        (deleted, lists)
    }

    /// Inside `one_listing`, forgetting several worktrees lists the hub once
    /// for all of them, and each still loses its own sessions only; outside
    /// it, each forget lists the hub again (t-1121).
    #[test]
    fn one_listing_lists_the_hub_once_for_many_worktrees() {
        let home = home("once");
        let row = |id: &str, workspace: &str| json!({"session_id": id, "workspace": workspace});
        let (deleted, lists) = counted_hub(
            &home,
            json!([
                row("s_7", "/w/t-7"),
                row("s_8", "/w/t-8"),
                row("s_keep", "/w/t-10")
            ]),
            json!([row("s_9", "/w/t-9")]),
            "none",
        );
        let fiber_home = home.display().to_string();
        let var = |name: &str| (name == "FIBER_HOME").then(|| fiber_home.clone());
        one_listing(|| {
            for ticket in [7, 8, 9] {
                forget(Path::new(&format!("/w/t-{ticket}")), &var).unwrap();
            }
            // A forget nested in the sweep keeps its listing.
            one_listing(|| forget(Path::new("/w/t-7"), &var).unwrap());
            forget(Path::new("/w/t-8"), &var).unwrap();
        });
        // One listing: the unarchived sessions and the archived ones.
        assert_eq!(*lists.lock().unwrap(), 2);
        let sessions: Vec<Value> = deleted
            .lock()
            .unwrap()
            .iter()
            .map(|args| args["session"].clone())
            .collect();
        // A session deleted earlier in the sweep is not asked for again.
        assert_eq!(sessions, vec![json!("s_7"), json!("s_8"), json!("s_9")]);
        // Past the sweep, each forget lists the hub again.
        forget(Path::new("/w/t-11"), &var).unwrap();
        assert_eq!(*lists.lock().unwrap(), 4);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Inside `reuse_listing_within`, forgets on different threads share
    /// one listing of the hub, as a worker's removals do (t-1121).
    #[test]
    fn a_window_lets_removals_on_other_threads_share_one_listing() {
        let home = home("window");
        let row = |id: &str, workspace: &str| json!({"session_id": id, "workspace": workspace});
        let (deleted, lists) = counted_hub(
            &home,
            json!([row("s_7", "/w/t-7"), row("s_8", "/w/t-8")]),
            json!([]),
            "none",
        );
        let fiber_home = home.display().to_string();
        let var = move |name: &str| (name == "FIBER_HOME").then(|| fiber_home.clone());
        for ticket in [7, 8] {
            let var = var.clone();
            std::thread::spawn(move || {
                reuse_listing_within(Duration::from_secs(60), || {
                    forget(Path::new(&format!("/w/t-{ticket}")), &var).unwrap()
                })
            })
            .join()
            .unwrap();
        }
        assert_eq!(*lists.lock().unwrap(), 2);
        assert_eq!(deleted.lock().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A sweep longer than the window, its removals each within the window
    /// of the last, lists once; a gap past the window lists again.
    #[test]
    fn a_sweep_longer_than_the_window_lists_once_and_an_idle_gap_lists_again() {
        let home = home("slide");
        let row = |id: &str, workspace: &str| json!({"session_id": id, "workspace": workspace});
        let (_, lists) = counted_hub(&home, json!([row("s_1", "/w/t-1")]), json!([]), "none");
        let fiber_home = home.display().to_string();
        let var = move |name: &str| (name == "FIBER_HOME").then(|| fiber_home.clone());
        let window = Duration::from_millis(400);
        reuse_listing_within(window, || {
            for ticket in 10..16 {
                forget(Path::new(&format!("/w/t-{ticket}")), &var).unwrap();
                std::thread::sleep(Duration::from_millis(150));
            }
        });
        // About 900 ms, over twice the window: still one listing.
        assert_eq!(*lists.lock().unwrap(), 2);
        std::thread::sleep(window * 2);
        reuse_listing_within(window, || {
            forget(Path::new("/w/t-20"), &var).unwrap();
        });
        assert_eq!(*lists.lock().unwrap(), 4);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_worktrees_sessions_are_deleted_in_the_hub_and_no_others() {
        let home = home("ours");
        let row = |id: &str, workspace: &str| json!({"session_id": id, "workspace": workspace});
        let deleted = hub(
            &home,
            json!([
                row("s_build", "/w/t-7"),
                row("s_other", "/w/t-8"),
                row("s_gone", "/w/t-7")
            ]),
            json!([row("s_old", "/w/t-7")]),
            "s_gone",
        );
        let fiber_home = home.display().to_string();
        let var = |name: &str| (name == "FIBER_HOME").then(|| fiber_home.clone());
        forget(Path::new("/w/t-7"), &var).unwrap();
        assert_eq!(
            *deleted.lock().unwrap(),
            vec![
                json!({"session": "s_build", "cascade": true, "expect": ["s_build"]}),
                json!({"session": "s_old", "cascade": true, "expect": ["s_old"]}),
            ]
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_cascade_into_another_workspace_deletes_nothing() {
        let home = home("fork");
        let row = |id: &str, workspace: &str| json!({"session_id": id, "workspace": workspace});
        let deleted = hub(
            &home,
            json!([row("s_fork", "/w/t-7"), row("s_ok", "/w/t-7")]),
            json!([]),
            "none",
        );
        let fiber_home = home.display().to_string();
        let var = |name: &str| (name == "FIBER_HOME").then(|| fiber_home.clone());
        let error = forget(Path::new("/w/t-7"), &var).unwrap_err();
        assert!(
            error.contains("s_fork") && error.contains("s_elsewhere"),
            "{error}"
        );
        let sent = deleted.lock().unwrap().clone();
        assert_eq!(
            sent,
            vec![json!({"session": "s_ok", "cascade": true, "expect": ["s_ok"]})]
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_stopped_hub_with_sessions_left_is_an_error() {
        let home = home("down");
        std::fs::write(home.join("recent.jsonl"), "{\"workspace\":\"/w/t-7\"}\n").unwrap();
        let fiber_home = home.display().to_string();
        let var = |name: &str| (name == "FIBER_HOME").then(|| fiber_home.clone());
        let error = forget(Path::new("/w/t-7"), &var).unwrap_err();
        assert!(error.contains("not running"), "{error}");
        // A worktree the home never recorded has nothing to delete.
        forget(Path::new("/w/t-9"), &var).unwrap();
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn no_hub_is_nothing_to_delete() {
        let home = home("none");
        let fiber_home = home.display().to_string();
        let var = |name: &str| (name == "FIBER_HOME").then(|| fiber_home.clone());
        forget(Path::new("/w/t-7"), &var).unwrap();
        // Neither FIBER_HOME nor HOME: no Fiber home to look in.
        forget(Path::new("/w/t-7"), &|_| None).unwrap();
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_refused_delete_is_an_error() {
        let home = home("held");
        let listener = UnixListener::bind(home.join("run/hub")).unwrap();
        std::thread::spawn(move || {
            let (conn, _) = listener.accept().unwrap();
            let mut out = conn.try_clone().unwrap();
            writeln!(out, "{}", json!({"kind":"hub_hello","payload":{}})).unwrap();
            for line in BufReader::new(conn).lines() {
                let cmd: Value = serde_json::from_str(&line.unwrap()).unwrap();
                let id = cmd["id"].clone();
                let answer = match cmd["command"].as_str().unwrap() {
                    "sessions" => json!({"kind":"command_accepted","payload":{"command_id":id,
                        "result":{"live":[],"exited":[{"session_id":"s_1","workspace":"/w/t-7"}]}}}),
                    "delete" if cmd["args"]["dry_run"] == true => {
                        json!({"kind":"command_accepted","payload":{"command_id":id,
                            "result":{"sessions":["s_1"]}}})
                    }
                    _ => json!({"kind":"command_rejected","payload":{"command_id":id,
                        "code":"session_held","message":"held"}}),
                };
                writeln!(out, "{answer}").unwrap();
            }
        });
        let fiber_home = home.display().to_string();
        let var = |name: &str| (name == "FIBER_HOME").then(|| fiber_home.clone());
        let error = forget(Path::new("/w/t-7"), &var).unwrap_err();
        assert!(error.contains("s_1: session_held"), "{error}");
        let _ = std::fs::remove_dir_all(&home);
    }
}
