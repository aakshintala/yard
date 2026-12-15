//! The app's own flags at the binary: a `--measure-state` it does not know, or a flag with no
//! value, exits 2 before any window opens (`app.md`, The toolkit). Parsing itself is tested in
//! `src/flags.rs`.

use std::process::Command;

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_yard-app"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn an_unknown_state_exits_2() {
    let out = run(&["--measure-state", "minimized"]);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("--measure-state minimized"), "{err}");
}

#[test]
fn a_flag_with_no_value_exits_2() {
    assert_eq!(run(&["--data-dir"]).status.code(), Some(2));
    assert_eq!(run(&["--measure-state"]).status.code(), Some(2));
}

#[test]
fn a_flag_followed_by_a_flag_exits_2() {
    // `--measure-state` is not the directory, and `scrolling` is not silently dropped.
    let out = run(&["--data-dir", "--measure-state", "scrolling"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--data-dir needs a directory"));
}
