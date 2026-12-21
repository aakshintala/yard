//! Widening the subject/session constraints preserves populated activation state.
use rusqlite::{Connection, types::Value};

fn rows(conn: &Connection, table: &str) -> Vec<Vec<Value>> {
    conn.prepare(&format!("SELECT * FROM {table} ORDER BY id"))
        .unwrap()
        .query_map([], |r| {
            (0..r.as_ref().column_count()).map(|i| r.get(i)).collect()
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn late_status_upgrade_preserves_existing_alert_activations() {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    for (name, sql) in crate::store::MIGRATIONS {
        if *name == "202612210401_status_notes" || *name == "202612210402_status_note_marks" {
            continue;
        }
        let tx = conn.transaction().unwrap();
        tx.execute_batch(sql).unwrap();
        tx.commit().unwrap();
        if *name == "202612210601_alert_subjects" {
            break;
        }
    }
    conn.execute_batch(
        "INSERT INTO activations (id, role, subject_kind, subject_id, state, queued_at)
        VALUES (1, 'surveyor', 'alerts', '1', 'queued', 1000);",
    )
    .unwrap();
    let activations = rows(&conn, "activations");
    let tx = conn.transaction().unwrap();
    tx.execute_batch(include_str!("../migrations/202612210401_status_notes.sql"))
        .unwrap();
    tx.commit().unwrap();
    assert_eq!(rows(&conn, "activations"), activations);
    conn.execute_batch(
        "INSERT INTO activations (role, subject_kind, subject_id, state, queued_at)
        VALUES ('surveyor', 'status', '1', 'queued', 2000);",
    )
    .unwrap();
    assert!(
        !conn
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .exists([])
            .unwrap()
    );
}

#[test]
fn alert_subject_upgrade_preserves_sessions_activations_and_foreign_keys() {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    for (name, sql) in crate::store::MIGRATIONS {
        if *name == "202612210601_alert_subjects" {
            break;
        }
        let tx = conn.transaction().unwrap();
        tx.execute_batch(sql).unwrap();
        tx.commit().unwrap();
    }
    conn.execute_batch("INSERT INTO sessions (id, role, kind, key, created_at, shown_event, transcript_tokens, transcript_estimated)
        VALUES (1, 'surveyor', 'post', 'post:1', 1000, 9, 100, 0);
        INSERT INTO activations (id, role, subject_kind, subject_id, state, queued_at, session_id, pass_post,
            wait_ticket, wait_why, declared, declared_on, declared_why, declared_at)
        VALUES (1, 'surveyor', 'post', '1', 'queued', 1000, 1, 7, 12, 'waiting', 'waiting', 'design', 'asked', 900);
        INSERT INTO activations (id, role, subject_kind, subject_id, state, end_reason, queued_at, session_id, retry_of, resumes)
        VALUES (2, 'surveyor', 'post', '1', 'ended', 'interrupted', 2000, 1, 1, 1);
        INSERT INTO activations (id, role, subject_kind, subject_id, state, queued_at)
        VALUES (3, 'surveyor', 'status', '1', 'queued', 2500);").unwrap();
    let activations = rows(&conn, "activations");
    let sessions = rows(&conn, "sessions");
    let tx = conn.transaction().unwrap();
    tx.execute_batch(include_str!(
        "../migrations/202612210601_alert_subjects.sql"
    ))
    .unwrap();
    tx.commit().unwrap();
    assert_eq!(rows(&conn, "activations"), activations);
    assert_eq!(rows(&conn, "sessions"), sessions);
    assert!(
        !conn
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .exists([])
            .unwrap()
    );
    conn.execute_batch("INSERT INTO sessions (id, role, kind, key, created_at) VALUES (3, 'surveyor', 'alerts', 'activation:3', 3000);
        INSERT INTO activations (role, subject_kind, subject_id, state, queued_at, session_id)
        VALUES ('surveyor', 'alerts', '1', 'queued', 3000, 3);").unwrap();
}
