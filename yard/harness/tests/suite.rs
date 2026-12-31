//! The harness crate's integration tests, built and linked as one program:
//! each file of `tests/` is a module here.
//!
//! Edit it for: a new file under `tests/`, or what more than one file uses.

#[path = "../../store/src/testing/hermetic.rs"]
mod hermetic;

mod antigravity;
mod canary_config;
mod codex;
mod contract;
mod fiber;
mod grok;
mod pi;
mod run;
mod send;

/// One stand-in test at a time. A stand-in script is written and then run:
/// another test's spawn, forking in between, can carry the script's write
/// handle into its child and make the exec fail with "text file busy".
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}
