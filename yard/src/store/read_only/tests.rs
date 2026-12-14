use std::sync::Arc;

use super::*;
use crate::ports::clock::SystemClock;
use crate::store::{NewPost, OWNER, PostKind};

fn dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("read-only-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_read_only_store_reads_what_is_there_and_refuses_a_write() {
    let dir = dir("reads");
    let path = dir.join("yard.db");
    let store = Store::open(&path, Arc::new(SystemClock)).unwrap();
    let post = |store: &Store| {
        store.new_post(&NewPost {
            sender: OWNER.to_string(),
            addressee: Some("coordinator".to_string()),
            kind: PostKind::Note,
            ticket: None,
            reply_to: None,
            body: "x".to_string(),
        })
    };
    post(&store).unwrap();
    let reader = Store::open_read_only(&path, Arc::new(SystemClock)).unwrap();
    assert!(reader.tokens_of("worker:none").unwrap().is_empty());
    assert!(post(&reader).is_err());
    assert_eq!(Store::quick_check(&path).unwrap(), ["ok"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_read_only_open_migrates_nothing() {
    let dir = dir("migrates");
    let path = dir.join("yard.db");
    // A database file with no schema: `Store::open` would build one.
    drop(Connection::open(&path).unwrap());
    let reader = Store::open_read_only(&path, Arc::new(SystemClock)).unwrap();
    assert!(reader.tokens_of("worker:none").is_err());
    let tables: i64 = Connection::open(&path)
        .unwrap()
        .query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))
        .unwrap();
    assert_eq!(tables, 0);
    let _ = std::fs::remove_dir_all(&dir);
}
