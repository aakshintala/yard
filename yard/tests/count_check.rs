//! `yard count-check`, the process one `count:` commitment's check runs in.

use std::io::Write;
use std::process::Stdio;
use std::sync::Arc;

use yard::ports::clock::SystemClock;
use yard::store::Store;

use crate::hermetic;

#[test]
fn a_query_past_its_second_ends_with_its_process() {
    let dir = hermetic::TempDir::new("count-check", "stopped");
    let database = dir.path().join("yard.db");
    drop(Store::open(&database, Arc::new(SystemClock)).unwrap());
    let check = |sql: &str| {
        let mut child = hermetic::command(env!("CARGO_BIN_EXE_yard"))
            .arg("count-check")
            .arg(&database)
            .arg("flywheel")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(sql.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };

    let counted = check("select count(*) + 4 from tickets");
    assert_eq!(String::from_utf8_lossy(&counted.stdout), "4\n");

    // It never ends by itself: the wait below returns only if it is stopped.
    let stopped = check(
        "with recursive n(x) as (select 1 union all select x + 1 from n) \
         select count(*) from n",
    );
    assert!(!stopped.status.success());
    let said = String::from_utf8_lossy(&stopped.stderr);
    assert!(
        said.contains("ran past 1 seconds") || said.contains("interrupt"),
        "{said}"
    );
}
