use std::sync::Arc;

use super::*;
use crate::ports::clock::SystemClock;
use crate::store::PostFilter;

fn dir(name: &str) -> PathBuf {
    let dir = crate::testing::temp_path(&format!("quick-check-{name}"));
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

/// SQLite can answer one row of several lines; the stderr line stays one
/// line and the marker keeps the row whole (D-745-1).
#[test]
fn a_quick_check_row_of_several_lines_is_one_stderr_line_and_kept_whole_in_the_marker() {
    let dir = dir("multiline");
    let database = dir.join("yard.db");
    let row = "*** in database main ***\nTree 2 page 2 cell 0: Offset 4095 out of range 4073..4092";
    let line = failed(
        &database,
        Timestamp(0),
        &[row.to_string(), "second".to_string()],
    );
    assert!(!line.contains('\n'), "one line: {line:?}");
    assert!(
        line.contains("*** in database main *** Tree 2 page 2 cell 0: Offset 4095"),
        "{line}"
    );
    assert!(!line.contains("second"), "{line}");
    let marker = std::fs::read_to_string(marker(&database)).unwrap();
    assert!(marker.contains(&format!("{row}\nsecond\n")), "{marker}");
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
            .starts_with("The store failed quick_check at 2026-12-13T18:05:00Z; it passes now\n\n"),
        "{}",
        posts[0].body
    );
    crate::store::cards::tests::assert_budget("quick_check", &posts[0].body);
    assert!(posts[0].body.contains("Tree 20 page 94638"));
    assert!(!marker(&database).exists());
    let mut kept = marker(&database).into_os_string();
    kept.push(".42");
    assert!(PathBuf::from(kept).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

fn count(store: &Store, to: &str) -> usize {
    store
        .read_posts(&PostFilter {
            addressee: to,
            after: 0,
            kind: Some(PostKind::Alert),
            open_questions: false,
        })
        .unwrap()
        .len()
}

const SAVED: &str =
    "2026-12-13T18:05:00Z\nTree 20 page 94638: btreeInitPage() returns error code 11\n";

#[test]
fn a_marker_left_after_both_alerts_posts_nothing_again() {
    let dir = dir("retained");
    let database = dir.join("yard.db");
    let store = Store::open(&database, Arc::new(SystemClock)).unwrap();
    std::fs::write(marker(&database), SAVED).unwrap();
    alert_earlier(&store, &database, Timestamp(1)).unwrap();
    // The rename that failed, or a start cut off before it, leaves the
    // marker where it was.
    std::fs::write(marker(&database), SAVED).unwrap();
    alert_earlier(&store, &database, Timestamp(2)).unwrap();
    assert_eq!(count(&store, OWNER), 1);
    assert_eq!(count(&store, "coordinator"), 1);
    assert!(!marker(&database).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_start_cut_off_after_the_owners_alert_posts_only_the_coordinators() {
    let dir = dir("half");
    let database = dir.join("yard.db");
    let store = Store::open(&database, Arc::new(SystemClock)).unwrap();
    store
        .new_post(&NewPost {
            sender: YARDD.to_string(),
            addressee: Some(OWNER.to_string()),
            kind: PostKind::Alert,
            ticket: None,
            reply_to: None,
            body: earlier_body(SAVED),
        })
        .unwrap();
    std::fs::write(marker(&database), SAVED).unwrap();
    alert_earlier(&store, &database, Timestamp(1)).unwrap();
    assert_eq!(count(&store, OWNER), 1);
    assert_eq!(count(&store, "coordinator"), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_marker_that_cannot_be_read_is_said_to_both_and_left_in_place() {
    let dir = dir("unreadable");
    let database = dir.join("yard.db");
    let store = Store::open(&database, Arc::new(SystemClock)).unwrap();
    // A directory in the marker's place: reading it fails, whoever asks.
    std::fs::create_dir(marker(&database)).unwrap();
    alert_earlier(&store, &database, Timestamp(1)).unwrap();
    alert_earlier(&store, &database, Timestamp(2)).unwrap();
    assert_eq!(count(&store, OWNER), 1);
    assert_eq!(count(&store, "coordinator"), 1);
    let posts = store
        .read_posts(&PostFilter {
            addressee: OWNER,
            after: 0,
            kind: Some(PostKind::Alert),
            open_questions: false,
        })
        .unwrap();
    assert!(posts[0].body.contains("cannot read"), "{}", posts[0].body);
    assert!(marker(&database).is_dir());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_marker_that_is_not_utf8_is_read_with_its_bad_bytes_replaced() {
    let dir = dir("bytes");
    let database = dir.join("yard.db");
    let store = Store::open(&database, Arc::new(SystemClock)).unwrap();
    std::fs::write(marker(&database), b"2026-12-13T18:05:00Z\nrow \xff\n").unwrap();
    alert_earlier(&store, &database, Timestamp(1)).unwrap();
    assert_eq!(count(&store, OWNER), 1);
    assert!(!marker(&database).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_report_that_differs_only_past_the_body_is_posted_again() {
    let dir = dir("past-body");
    let database = dir.join("yard.db");
    let store = Store::open(&database, Arc::new(SystemClock)).unwrap();
    let rows = |last: &str| {
        format!("2026-12-13T18:05:00Z\nrow one\nrow two\nrow three\nrow four\n{last}\n")
    };
    std::fs::write(marker(&database), rows("page 1")).unwrap();
    alert_earlier(&store, &database, Timestamp(1)).unwrap();
    std::fs::write(marker(&database), rows("page 2")).unwrap();
    alert_earlier(&store, &database, Timestamp(2)).unwrap();
    assert_eq!(count(&store, OWNER), 2);
    assert_eq!(count(&store, "coordinator"), 2);
    let _ = std::fs::remove_dir_all(&dir);
}
