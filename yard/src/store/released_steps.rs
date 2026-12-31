//! Release-step fixtures catch removed Rust data changes before an old store is upgraded.

use std::collections::BTreeSet;
use std::path::Path;

use super::*;
use crate::store::testing::{dump_conn, store};

fn check(
    manifest: &str,
    root: &Path,
    migrations: &[(&str, &str)],
    has_step: impl Fn(&str) -> bool,
    run_step: impl Fn(&Connection, &str, Timestamp) -> Result<(), StoreError> + Copy,
) -> Result<(), String> {
    let paths: BTreeSet<&str> = manifest
        .lines()
        .filter_map(|line| {
            if line.starts_with('#') {
                None
            } else {
                line.split_whitespace().nth(1)
            }
        })
        .collect();
    let fixture_names: BTreeSet<&str> = paths
        .iter()
        .filter_map(|path| {
            path.strip_prefix("testdata/releases/steps/")?
                .strip_suffix(".db")
        })
        .collect();
    for name in &fixture_names {
        if !has_step(name)
            || !paths.contains(format!("testdata/releases/steps/{name}.txt").as_str())
        {
            return Err(format!("released Rust step or its rows missing: {name}"));
        }
    }
    for (index, (name, _)) in migrations.iter().enumerate() {
        if !paths.contains(format!("migrations/{name}.sql").as_str()) || !has_step(name) {
            continue;
        }
        if !fixture_names.contains(name) {
            return Err(format!("released Rust step has no store: {name}"));
        }
        let db = root.join(format!("testdata/releases/steps/{name}.db"));
        let rows = root.join(format!("testdata/releases/steps/{name}.txt"));
        let source = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| format!("{}: {e}", db.display()))?;
        let (mut copy, _) = store();
        let backup =
            rusqlite::backup::Backup::new(&source, &mut copy.conn).map_err(|e| e.to_string())?;
        backup
            .run_to_completion(128, std::time::Duration::ZERO, None)
            .map_err(|e| e.to_string())?;
        drop(backup);
        copy.migrate_with_step(&migrations[..=index], run_step)
            .map_err(|e| format!("{name}: {e}"))?;
        let expected =
            std::fs::read_to_string(&rows).map_err(|e| format!("{}: {e}", rows.display()))?;
        if dump_conn(&copy.conn) != expected {
            return Err(format!("rows after {name} differ"));
        }
    }
    Ok(())
}

#[test]
fn released_rust_steps_have_tested_stores() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/store");
    check(
        include_str!("migrations/released.txt"),
        &root,
        MIGRATIONS,
        |name| step_for(name).is_some(),
        data_step,
    )
    .unwrap();
}

#[test]
fn fixture_checks_a_made_up_step_before_later_steps() {
    let root = crate::store::testing::temp_path("released-steps");
    let dir = root.join("testdata/releases/steps");
    std::fs::create_dir_all(&dir).unwrap();
    let db = Connection::open(dir.join("step.db")).unwrap();
    db.execute_batch("CREATE TABLE migrations(name TEXT PRIMARY KEY, applied_at INTEGER NOT NULL); CREATE TABLE value(n INTEGER); INSERT INTO value VALUES (2);").unwrap();
    drop(db);
    std::fs::write(dir.join("step.txt"), "value:\nInteger(3)|\n").unwrap();
    let manifest = "1.0.0 migrations/step.sql x\n1.0.0 testdata/releases/steps/step.db x\n1.0.0 testdata/releases/steps/step.txt x\n";
    let migrations = [("step", ""), ("later", "UPDATE value SET n=99;")];
    let step = |tx: &Connection, _: &str, _: Timestamp| {
        tx.execute_batch("UPDATE value SET n=n+1;")?;
        Ok(())
    };
    assert!(check(manifest, &root, &migrations, |n| n == "step", step).is_ok());
    assert!(check(manifest, &root, &migrations, |_| false, step).is_err());
    std::fs::remove_file(dir.join("step.db")).unwrap();
    assert!(check(manifest, &root, &migrations, |n| n == "step", step).is_err());
    let _ = std::fs::remove_dir_all(root);
}
