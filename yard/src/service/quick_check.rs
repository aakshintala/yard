//! `pragma quick_check` on the store at `yardd`'s start (t-745, D-745-1).
//! A store that fails it is left as it is: `yardd` writes nothing to it,
//! leaves a marker file beside it and exits 3. The next start that passes
//! posts the saved failure as one alert and renames the marker.
//!
//! Holds: `pragma quick_check` on the store at `yardd`'s start (D-745-1),
//! through `Store::quick_check`: before anything writes the store, a failure
//! writes `<store>.quick_check_failed` beside it and exits 3; the next start
//! that passes alerts the owner and the coordinator and renames the marker to
//! `<store>.quick_check_failed.<unix ms>`. The alert posts are the record that
//! it was sent: a start finding an alert already posted to an addressee does
//! not post it again, and a failed rename is retried at the next start. A
//! marker that cannot be read is alerted as unreadable and left in place.
//!
//! Edit it for: What `yardd` checks of the store before it opens it.

use std::path::{Path, PathBuf};

use crate::store::{NewPost, OWNER, PostFilter, PostKind, Store, StoreError, YARDD, format_stamp};
use crate::types::Timestamp;

/// The exit code of a `yardd` whose store fails quick_check.
pub const EXIT: u8 = 3;

/// How many quick_check rows the marker keeps.
const KEPT: usize = 20;

/// The marker a failed check leaves: `<store>.quick_check_failed`.
pub fn marker(database: &Path) -> PathBuf {
    let mut name = database.as_os_str().to_owned();
    name.push(".quick_check_failed");
    PathBuf::from(name)
}

/// Run quick_check on the store, read-only, before anything writes it.
/// Passes when there is no store yet. On a failure it writes the marker,
/// holding `now` and the first rows, and returns one line naming the store
/// and the first row.
pub(crate) fn at_start(database: &Path, now: Timestamp) -> Result<(), String> {
    if !database.exists() {
        return Ok(());
    }
    let rows = match Store::quick_check(database) {
        Ok(rows) if rows == ["ok"] => return Ok(()),
        Ok(rows) => rows,
        Err(error) => vec![error.to_string()],
    };
    Err(failed(database, now, &rows))
}

/// Write the marker for a failed check and say it in one line. A row can
/// itself span lines (SQLite's `*** in database main ***` header comes with
/// its finding in one row), so the line flattens them; the marker keeps each
/// row whole.
fn failed(database: &Path, now: Timestamp, rows: &[String]) -> String {
    let first = rows
        .first()
        .map(|row| {
            row.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    let mut text = format!("{}\n", format_stamp(now));
    for row in rows.iter().take(KEPT) {
        text.push_str(row);
        text.push('\n');
    }
    let marker = marker(database);
    let written = match std::fs::write(&marker, text) {
        Ok(()) => String::new(),
        Err(error) => format!(
            " (the marker {} cannot be written: {error})",
            marker.display()
        ),
    };
    format!(
        "the store {} fails quick_check, so nothing was written to it: {first}{written}",
        database.display()
    )
}

/// After a passing check and the store's open: when a marker is left from
/// an earlier failure, post it as an alert from `yardd` to the owner and
/// one to the coordinator, and rename the marker to
/// `<marker>.<unix ms>` so it is kept and not posted again.
///
/// An alert is posted to an addressee only when the store does not already
/// hold it from `yardd`: a start cut short after one post, or after both
/// and before the rename, or a rename that failed, posts nothing twice and
/// the next start finishes the rename. A marker that cannot be read is
/// said in an alert of its own and left in place; one that is not UTF-8 is
/// read with its bad bytes replaced.
pub(crate) fn alert_earlier(
    store: &Store,
    database: &Path,
    now: Timestamp,
) -> Result<(), StoreError> {
    let marker = marker(database);
    let (body, readable) = match std::fs::read(&marker) {
        Ok(bytes) => (earlier_body(&String::from_utf8_lossy(&bytes)), true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            eprintln!(
                "yardd: the marker {} cannot be read: {error}",
                marker.display()
            );
            // The template's short headline; the path and error after it.
            let body = format!(
                "yardd cannot read the quick_check marker\n\nThe store failed quick_check \
                 earlier and left {}, which yardd cannot read: {error}. The store passes now.",
                marker.display()
            );
            (body, false)
        }
    };
    // `yardd` may not copy names in, so each gets the alert addressed.
    for addressee in [OWNER, "coordinator"] {
        if posted(store, addressee, &body)? {
            continue;
        }
        store.new_post(&NewPost {
            sender: YARDD.to_string(),
            addressee: Some(addressee.to_string()),
            kind: PostKind::Alert,
            ticket: None,
            reply_to: None,
            body: body.clone(),
        })?;
    }
    if !readable {
        return Ok(());
    }
    let mut kept = marker.clone().into_os_string();
    kept.push(format!(".{}", now.0));
    // Both alerts are posted; a marker that will not move is said, not
    // fatal, and moved at a later start, which posts nothing again.
    if let Err(error) = std::fs::rename(&marker, PathBuf::from(kept)) {
        eprintln!(
            "yardd: the marker {} cannot be renamed: {error}",
            marker.display()
        );
    }
    Ok(())
}

/// The alert's text for the marker's contents: the time, then the rows.
fn earlier_body(text: &str) -> String {
    let (at, saved) = text.split_once('\n').unwrap_or((text, ""));
    format!(
        "The store failed quick_check at {}; it passes now\n\nWhat it said then:\n{}",
        at.trim(),
        saved.trim_end()
    )
}

/// Whether `yardd` already posted `body` to `addressee` as an alert: the
/// post holds it as the one template fits it, the rest in its detail:
/// both are compared, so a report that differs only past the body is new.
fn posted(store: &Store, addressee: &str, body: &str) -> Result<bool, StoreError> {
    let (body, over) = crate::store::fit_text(body);
    let alerts = store.read_posts(&PostFilter {
        addressee,
        after: 0,
        kind: Some(PostKind::Alert),
        open_questions: false,
    })?;
    Ok(alerts.iter().any(|post| {
        post.sender == YARDD
            && post.body == body
            && post.detail.as_deref().unwrap_or_default() == over
    }))
}

#[cfg(test)]
mod tests;
