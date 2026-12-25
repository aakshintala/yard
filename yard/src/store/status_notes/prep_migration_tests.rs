//! Widening `subject_kind` to `status_prep` keeps every activation row, its
//! id and what refers to it.
use rusqlite::{Connection, types::Value};

const NAME: &str = "202612250630_status_prep";

fn rows(conn: &Connection, sql: &str) -> Vec<Vec<Value>> {
    conn.prepare(sql)
        .unwrap()
        .query_map([], |r| {
            (0..r.as_ref().column_count()).map(|i| r.get(i)).collect()
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn apply(conn: &mut Connection, sql: &str) {
    let tx = conn.transaction().unwrap();
    tx.execute_batch(sql).unwrap();
    tx.commit().unwrap();
}

#[test]
fn the_status_prep_migration_keeps_activations_their_ids_and_references() {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    let at = crate::store::MIGRATIONS
        .iter()
        .position(|(name, _)| *name == NAME)
        .unwrap();
    for (_, sql) in &crate::store::MIGRATIONS[..at] {
        apply(&mut conn, sql);
    }
    let prep = "INSERT INTO activations (role, subject_kind, subject_id, state, queued_at)
                VALUES ('surveyor', 'status_prep', '1', 'queued', 999)";
    assert!(conn.execute(prep, []).is_err());
    conn.execute_batch(
        "INSERT INTO sessions (id, role, kind, key, created_at)
         VALUES (1, 'surveyor', 'post', 'post:1', 1000);
         INSERT INTO activations (id, role, subject_kind, subject_id, state, queued_at, session_id,
             call1_input, call1_cache_write, call1_cache_read, for_kept, prompt_cache)
         VALUES (4, 'surveyor', 'post', '1', 'queued', 1000, 1, 7, 8, 9, 1, '1h');
         INSERT INTO activations (id, role, subject_kind, subject_id, state, end_reason, queued_at,
             session_id, retry_of, resumes)
         VALUES (9, 'surveyor', 'status', '1', 'ended', 'settled', 2000, 1, 4, 4);
         INSERT INTO commitments (role, trigger, text, state, created_at, created_by, closed_activation)
         VALUES ('surveyor', 'at:1', 'look again', 'done', 1, 'surveyor', 9);",
    )
    .unwrap();
    let read = [
        "SELECT * FROM activations ORDER BY id",
        "SELECT * FROM commitments",
        "SELECT name, sql FROM sqlite_master WHERE tbl_name = 'activations' AND type <> 'table'
         ORDER BY name",
        "SELECT name, type, \"notnull\", dflt_value FROM pragma_table_info('activations')",
    ];
    let before = read.map(|sql| rows(&conn, sql));
    apply(&mut conn, crate::store::MIGRATIONS[at].1);
    assert_eq!(read.map(|sql| rows(&conn, sql)), before);
    assert_eq!(
        rows(&conn, "PRAGMA foreign_key_check"),
        Vec::<Vec<Value>>::new()
    );
    conn.execute(prep, []).unwrap();
}
