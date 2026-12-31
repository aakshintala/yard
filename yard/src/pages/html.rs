//! The queries an HTML file names, so that it can show live figures
//! (`docs/design/pages.md`, "HTML with live figures").
//!
//! Holds: whether a file is such a page, and its checked queries. How it is
//! served is in `service/console/files.rs`; how it fills, in
//! `service/console/pages.rs`.

use std::collections::BTreeMap;

use super::{check_queries, strings};

/// The `id` of the script block that names the queries.
const MARK: &str = "yard-queries";

/// Whether an HTML file is one with live figures. The mark anywhere in the
/// file is enough, so that whatever a browser or [`queries`] makes of the
/// markup, a file given figures is always one sealed for them.
pub(crate) fn is_live(html: &[u8]) -> bool {
    html.windows(MARK.len())
        .any(|part| part.eq_ignore_ascii_case(MARK.as_bytes()))
}

/// The queries by name of a file that [`is_live`], or why it has none that
/// can run: one `<script type="application/json" id="yard-queries">` holding
/// a JSON object, under the limits of a page's queries.
pub(crate) fn queries(html: &[u8]) -> Result<BTreeMap<String, String>, String> {
    let html = std::str::from_utf8(html).map_err(|_| "the file is not UTF-8")?;
    // Lower case in ASCII only, so a place in one is the same in the other.
    let lower = html.to_ascii_lowercase();
    let mut found = None;
    let mut at = 0;
    while let Some(start) = lower[at..].find("<script").map(|n| at + n) {
        let Some(open) = lower[start..].find('>').map(|n| start + n + 1) else {
            break;
        };
        let end = lower[open..]
            .find("</script")
            .map_or(html.len(), |n| open + n);
        if lower[start..open].contains(MARK) && found.replace(&html[open..end]).is_some() {
            return Err(format!("more than one script block has the id {MARK}"));
        }
        at = end;
    }
    let block = found.ok_or(format!("no script block has the id {MARK}"))?;
    let value: serde_json::Value =
        serde_json::from_str(block).map_err(|e| format!("{MARK} is not JSON: {e}"))?;
    let mut errors = Vec::new();
    strings(&value, MARK, &mut errors);
    let queries: BTreeMap<String, String> = serde_json::from_value(value)
        .map_err(|_| format!("{MARK} must be an object of query names and SQL text"))?;
    if queries.is_empty() {
        return Err(format!("{MARK} names no query"));
    }
    check_queries(&queries, &mut errors);
    match errors.first() {
        Some(error) => Err(format!("{}: {}", error.path, error.reason)),
        None => Ok(queries),
    }
}
