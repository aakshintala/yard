//! A new daemon opens a historical-schema store and serves its history.
//!
//! `fixtures/previous_store.db` starts with `src/store/testdata/pre_squash.db`,
//! written by the build before the squash (see contracts.md). It adds sample
//! history in that schema, not with the new build. To refresh, copy a store
//! written by the preceding release, add a ticket, post and decision with
//! that release's `yard`, stop its daemon, then copy the database here and
//! update the three literals below. Never use a real store or private data.

use crate::{hermetic, restarts::harness::Yard};
use std::path::Path;

#[test]
fn a_new_daemon_reads_history_from_the_previous_store() {
    let mut yard = Yard::new("previous-store", 1, |text| text);
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/previous_store.db"),
        &yard.config.database,
    )
    .unwrap();
    yard.start();

    for (args, expected) in [
        (&["ticket", "show", "t-1"][..], "kept"),
        (&["read", "--id", "1"][..], "History from the old store"),
        (
            &["read", "--decisions", "--ticket", "t-1"][..],
            "Keep the old decision",
        ),
    ] {
        let output = hermetic::command(env!("CARGO_BIN_EXE_yard"))
            .env("YARD_CONFIG", yard.root.join("yard.toml"))
            .args(args)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{args:?}: {stderr}\n{stdout}");
        assert!(stdout.contains(expected), "{args:?}: {stdout}\n{stderr}");
    }
}
