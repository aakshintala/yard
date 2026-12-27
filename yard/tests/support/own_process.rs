//! A test that changes what is the whole process's, such as its time zone,
//! runs in a child of its own: `cargo test` runs every module of `suite` in
//! one process. Under nextest, which gives each test a process, it does the
//! same.
//!
//! Edit it for: how such a test is started.

use crate::hermetic;

/// The variable that names the test a child was started for.
const CHILD: &str = "YARD_TEST_OWN_PROCESS";

/// Whether this process was started for `name`, a test of `module`
/// (`module_path!()` there). If not, this starts one with `env` added, and
/// fails unless that one test ran and passed: the caller then returns.
pub fn is_child(module: &str, name: &str, env: &[(&str, &str)]) -> bool {
    let (_, module) = module.split_once("::").unwrap();
    let test = format!("{module}::{name}");
    // hermetic: the variable this function set for its child.
    if std::env::var_os(CHILD).is_some_and(|started| started == *test) {
        return true;
    }
    let mut command = hermetic::command(std::env::current_exe().unwrap());
    command.args(["--exact", &test, "--test-threads=1"]);
    command.env(CHILD, &test).envs(env.iter().copied());
    let out = command.output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && text.contains("test result: ok. 1 passed"),
        "{test} in its own process: {text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    false
}
