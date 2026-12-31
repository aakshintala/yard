//! The app's own flags at the binary: a `--measure-state` it does not know, a flag with no
//! value, or an empty `--data-dir` exits 2 before any window opens, and a non-UTF-8 directory is
//! not a panic (`app.md`, The toolkit). Parsing itself is tested in `src/flags.rs`.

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
fn an_ordinary_headless_launch_writes_no_timing_line() {
    let dir = std::env::temp_dir().join(format!("yard-app-no-timing-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_yard-app"))
        .arg("--data-dir")
        .arg(&dir)
        .arg("--snap")
        .arg(dir.join("screen.png"))
        .args(["--size", "390x844"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!String::from_utf8_lossy(&out.stderr).contains("yard-app-measure "));
    let _ = std::fs::remove_dir_all(dir);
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

#[test]
fn an_empty_data_dir_exits_2_and_writes_nothing() {
    // An unset shell variable is not the current directory: the app stops before it writes.
    let dir = std::env::temp_dir().join(format!("yard-app-empty-dir-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_yard-app"))
        .args(["--data-dir", ""])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--data-dir needs a directory"));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "wrote a file");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A path that is not UTF-8 is an argument like another: the app does not panic reading it.
#[cfg(unix)]
#[test]
fn a_directory_that_is_not_utf8_is_read_without_a_panic() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let out = Command::new(env!("CARGO_BIN_EXE_yard-app"))
        .arg("--data-dir")
        .arg(OsStr::from_bytes(b"/tmp/yard-\xff-copy"))
        .args(["--measure-state", "minimized"])
        .output()
        .unwrap();
    // The bad state is what stops it (a panic exits 101).
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--measure-state minimized"));
}
