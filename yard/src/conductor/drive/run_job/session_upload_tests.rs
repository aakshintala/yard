//! The conductor completes a denied job's log despite concurrent uploads.

use super::*;
use std::cell::{Cell, RefCell};

#[test]
fn concurrent_upload_retries_from_the_new_cursor_before_marking_complete() {
    let cursor = Cell::new(0u64);
    let complete = Cell::new(false);
    let requested = RefCell::new(Vec::new());
    finish_session_log(
        || Ok(cursor.get()),
        |from| {
            requested.borrow_mut().push(from);
            Some((
                if from == 0 {
                    vec![json!({}), json!({}), json!({})]
                } else {
                    vec![json!({}), json!({})]
                },
                from != 0,
            ))
        },
        |from, events| {
            if from == 0 {
                cursor.set(1);
            } else {
                cursor.set(from + events.len() as u64);
            }
            Ok(cursor.get())
        },
        || Ok(complete.get()),
        || {
            complete.set(true);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(*requested.borrow(), [0, 1]);
    assert_eq!(cursor.get(), 3);
    assert!(complete.get());
}

#[test]
fn persistent_upload_contention_stops_without_claiming_a_complete_log() {
    let cursor = Cell::new(0u64);
    let complete = Cell::new(false);
    finish_session_log(
        || Ok(cursor.get()),
        |_| Some((vec![json!({}), json!({})], true)),
        |from, _| {
            cursor.set(from + 1);
            Ok(cursor.get())
        },
        || Ok(false),
        || {
            complete.set(true);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(cursor.get(), 8);
    assert!(!complete.get());
}
