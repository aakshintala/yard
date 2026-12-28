//! Test-only accounting for one operation across all connections to its database.
//!
//! Edit for: scope lifetime, SQLite work hooks and their coverage tests. Legacy
//! `testing::count_work` keeps its own hooks and units; do not combine the two
//! counters on a connection in one measurement. `search::run_query` opens its
//! own raw connection, outside these hooks.
//!
//! D-2100-3: writes are a signal, not a statement count. Each authorizer
//! Insert/Delete/Update on the store's own tables adds one; multi-column UPDATEs
//! and upserts may add more than one. Zero means no write was prepared. Temporary
//! tables and SQLite's schema tables are excluded.
//!
//! Event content must be read with a plain SELECT, never through a UNION:
//! SQLite reports only the first arm's column origins, so UNION content is not
//! counted correctly. Each result row counts once for each of `events` and
//! `session_events` it carries content from; a self-join's row counts once.

use std::collections::HashMap;
use std::ffi::{CStr, c_int, c_uint, c_void};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use rusqlite::hooks::{AuthAction, Authorization};
use rusqlite::{Connection, ffi};

use super::Store;

#[derive(Default)]
struct Database {
    claimed: AtomicBool,
    active: AtomicBool,
    selects: AtomicUsize,
    steps: AtomicUsize,
    writes: AtomicUsize,
    event_rows: AtomicUsize,
    write_tables: Mutex<std::collections::BTreeMap<String, usize>>,
}

/// Exact SQL VM steps (not thousands), prepared SELECTs, write signals and
/// event content rows returned to Rust. Read only after participating threads end.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Taken {
    pub(crate) selects: usize,
    pub(crate) steps: usize,
    pub(crate) writes: usize,
    pub(crate) event_rows: usize,
    /// Authorizer write signals, by table, for diagnosing a GET's writes.
    pub write_tables: std::collections::BTreeMap<String, usize>,
}

/// A database-scoped measurement. Dropping it ends the measurement; a later
/// scope on the same database starts at zero. Concurrent scopes need separate
/// databases, just as concurrent operations in the cost fixtures do.
pub(crate) struct Operation(Arc<Database>);

impl Operation {
    pub(crate) fn taken(&self) -> Taken {
        Taken {
            selects: self.0.selects.load(Relaxed),
            steps: self.0.steps.load(Relaxed),
            writes: self.0.writes.load(Relaxed),
            event_rows: self.0.event_rows.load(Relaxed),
            write_tables: self.0.write_tables.lock().unwrap().clone(),
        }
    }
}

impl Drop for Operation {
    fn drop(&mut self) {
        self.0.active.store(false, Relaxed);
        self.0.claimed.store(false, Relaxed);
    }
}

fn database(conn: &Connection) -> Arc<Database> {
    static DATABASES: OnceLock<Mutex<HashMap<String, Weak<Database>>>> = OnceLock::new();
    let key = match conn.path() {
        Some(path) if !path.is_empty() => std::fs::canonicalize(path)
            .expect("counter database exists")
            .to_string_lossy()
            .into_owned(),
        // Private in-memory stores have no second opener.
        _ => format!("memory:{:p}", unsafe { conn.handle() }),
    };
    let mut databases = DATABASES.get_or_init(Default::default).lock().unwrap();
    databases.retain(|_, value| value.strong_count() != 0);
    if let Some(existing) = databases.get(&key).and_then(Weak::upgrade) {
        return existing;
    }
    let state = Arc::new(Database::default());
    databases.insert(key, Arc::downgrade(&state));
    state
}

/// Begin one tick/request measurement, including previously opened connections.
/// No scope token needs to cross a thread boundary: all openers share file state.
pub(crate) fn count_operation(store: &mut Store) -> Operation {
    let state = database(&store.conn);
    assert!(
        state
            .claimed
            .compare_exchange(false, true, Relaxed, Relaxed)
            .is_ok(),
        "one scope per database at a time"
    );
    let operation = Operation(state.clone());
    // Restore this connection's hooks if a previous legacy count replaced them.
    install(&mut store.conn);
    state.selects.store(0, Relaxed);
    state.steps.store(0, Relaxed);
    state.writes.store(0, Relaxed);
    state.event_rows.store(0, Relaxed);
    state.write_tables.lock().unwrap().clear();
    state.active.store(true, Relaxed);
    operation
}

/// Every Store connection is instrumented, even before a scope exists. The
/// disabled path is one atomic load; the VM callback interval of one preserves
/// short statements' work instead of rounding each connection down to 1,000.
pub(super) fn install(conn: &mut Connection) {
    let state = database(conn);
    let prepared = state.clone();
    conn.authorizer(Some(move |context: rusqlite::hooks::AuthContext<'_>| {
        if prepared.active.load(Relaxed) {
            match context.action {
                AuthAction::Select => {
                    prepared.selects.fetch_add(1, Relaxed);
                }
                AuthAction::Insert { table_name }
                | AuthAction::Update { table_name, .. }
                | AuthAction::Delete { table_name }
                    if context.database_name == Some("main") && !schema_table(table_name) =>
                {
                    prepared.writes.fetch_add(1, Relaxed);
                    *prepared
                        .write_tables
                        .lock()
                        .unwrap()
                        .entry(table_name.to_string())
                        .or_default() += 1;
                }
                _ => {}
            }
        }
        Authorization::Allow
    }))
    .unwrap();
    let running = state.clone();
    conn.progress_handler(
        1,
        Some(move || {
            if running.active.load(Relaxed) {
                running.steps.fetch_add(1, Relaxed);
            }
            false
        }),
    )
    .unwrap();

    // rusqlite's safe trace Row wrapper does not expose column origins. SQLite
    // owns this boxed Arc through clientdata, including when hooks are replaced
    // or the connection closes. Only ROW callbacks use it, never CLOSE callbacks.
    unsafe {
        let context = Box::into_raw(Box::new(state)).cast::<c_void>();
        let db = conn.handle();
        assert_eq!(
            ffi::sqlite3_set_clientdata(db, c"yard_work".as_ptr(), context, Some(free_state)),
            ffi::SQLITE_OK
        );
        assert_eq!(
            ffi::sqlite3_trace_v2(db, ffi::SQLITE_TRACE_ROW, Some(row), context),
            ffi::SQLITE_OK
        );
    }
}

fn schema_table(name: &str) -> bool {
    [
        "sqlite_master",
        "sqlite_schema",
        "sqlite_temp_master",
        "sqlite_temp_schema",
    ]
    .iter()
    .any(|schema| name.eq_ignore_ascii_case(schema))
}

unsafe extern "C" fn free_state(context: *mut c_void) {
    // SAFETY: install gives SQLite exactly one Box<Arc<Database>> to free.
    unsafe {
        drop(Box::from_raw(context.cast::<Arc<Database>>()));
    }
}

unsafe fn named(pointer: *const std::ffi::c_char, name: &CStr) -> bool {
    // SAFETY: SQLite's column metadata strings live as long as this callback.
    !pointer.is_null() && unsafe { CStr::from_ptr(pointer) == name }
}

unsafe extern "C" fn row(
    _: c_uint,
    context: *mut c_void,
    statement: *mut c_void,
    _: *mut c_void,
) -> c_int {
    // Do not let a Rust panic unwind through SQLite's C frames.
    let _ = std::panic::catch_unwind(|| unsafe {
        let state = &*context.cast::<Arc<Database>>();
        if !state.active.load(Relaxed) {
            return;
        }
        let statement = statement.cast::<ffi::sqlite3_stmt>();
        let mut events = false;
        let mut sessions = false;
        for column in 0..ffi::sqlite3_column_count(statement) {
            if !named(
                ffi::sqlite3_column_database_name(statement, column),
                c"main",
            ) {
                continue;
            }
            let table = ffi::sqlite3_column_table_name(statement, column);
            let origin = ffi::sqlite3_column_origin_name(statement, column);
            events |= named(table, c"events") && named(origin, c"payload");
            sessions |= named(table, c"session_events")
                && (named(origin, c"text") || named(origin, c"meta"));
        }
        state
            .event_rows
            .fetch_add(usize::from(events) + usize::from(sessions), Relaxed);
    });
    ffi::SQLITE_OK
}

#[cfg(test)]
mod tests;
