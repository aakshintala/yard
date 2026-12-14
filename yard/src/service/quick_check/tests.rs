use std::sync::Arc;

use super::*;
use crate::ports::clock::SystemClock;
use crate::store::PostFilter;

fn dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("quick-check-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A store whose second page has its b-tree header overwritten, closed so
/// that nothing of it is left in the WAL.
fn corrupt_store(database: &Path) {
    drop(Store::open(database, Arc::new(SystemClock)).unwrap());
    let mut bytes = std::fs::read(database).unwrap();
    let page = u16::from_be_bytes([bytes[16], bytes[17]]) as usize;
    assert!(bytes.len() >= 3 * page, "the store has a second page");
    bytes[page..page + 64].fill(0xff);
    std::fs::write(database, bytes).unwrap();
}

#[test]
fn a_store_that_fails_quick_check_is_left_alone_and_marked() {
    let dir = dir("fails");
    let database = dir.join("yard.db");
    corrupt_store(&database);
    let before = std::fs::read(&database).unwrap();
    let error = at_start(&database, Timestamp(0)).unwrap_err();
    assert!(error.contains(&database.display().to_string()), "{error}");
    assert!(!error.contains('\n'), "one line: {error}");
    assert_eq!(std::fs::read(&database).unwrap(), before);
    let marker = std::fs::read_to_string(marker(&database)).unwrap();
    assert!(marker.starts_with("1970-01-01T00:00:00Z\n"), "{marker}");
    assert!(marker.lines().count() >= 2, "{marker}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_good_store_and_a_missing_one_pass() {
    let dir = dir("passes");
    let database = dir.join("yard.db");
    assert_eq!(at_start(&database, Timestamp(0)), Ok(()));
    drop(Store::open(&database, Arc::new(SystemClock)).unwrap());
    assert_eq!(at_start(&database, Timestamp(0)), Ok(()));
    assert!(!marker(&database).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_earlier_failure_is_posted_once_and_its_marker_kept() {
    let dir = dir("alert");
    let database = dir.join("yard.db");
    std::fs::write(
        marker(&database),
        "2026-12-13T18:05:00Z\nTree 20 page 94638: btreeInitPage() returns error code 11\n",
    )
    .unwrap();
    let store = Store::open(&database, Arc::new(SystemClock)).unwrap();
    let alerts = |store: &Store, to: &str| {
        store
            .read_posts(&PostFilter {
                addressee: to,
                after: 0,
                kind: Some(PostKind::Alert),
                open_questions: false,
            })
            .unwrap()
    };
    alert_earlier(&store, &database, Timestamp(42)).unwrap();
    alert_earlier(&store, &database, Timestamp(43)).unwrap();
    let posts = alerts(&store, OWNER);
    assert_eq!(posts.len(), 1);
    assert_eq!(alerts(&store, "coordinator").len(), 1);
    assert_eq!(posts[0].sender, YARDD);
    assert_eq!(posts[0].addressee, OWNER);
    assert!(
        posts[0]
            .body
            .starts_with("The store failed quick_check at 2026-12-13T18:05:00Z; it passes now."),
        "{}",
        posts[0].body
    );
    assert!(posts[0].body.contains("Tree 20 page 94638"));
    assert!(!marker(&database).exists());
    let mut kept = marker(&database).into_os_string();
    kept.push(".42");
    assert!(PathBuf::from(kept).exists());
    let _ = std::fs::remove_dir_all(&dir);
}
