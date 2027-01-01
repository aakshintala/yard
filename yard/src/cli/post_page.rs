//! `yard post --page`: a page file checked, filled with the posting role's
//! rights and drawn as text, ready to be kept with its post
//! (`docs/design/pages.md`, "A page on a post"). It runs before the post's
//! transaction, so a slow query holds no write lock.
//!
//! Edit it for: what a posted page must pass, and what is kept of it.

use super::*;
use crate::pages::Page;
use crate::store::{FILLED_PAGE_BYTES, FilledPage};

/// `file` as a page, or every reason it is not one, a line each.
pub(super) fn parse(file: &[u8]) -> Result<Page, CliError> {
    crate::pages::parse(file).map_err(|errors| {
        CliError::Usage(
            errors
                .iter()
                .map(|e| format!("{}: {}", e.path, e.reason))
                .collect::<Vec<_>>()
                .join("\n"),
        )
    })
}

/// A page file's text; refused past the size a page may have.
pub(super) fn read(path: &std::path::Path) -> Result<String, CliError> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(CliError::Body)?
        .take(512 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(CliError::Body)?;
    if bytes.len() > 512 * 1024 {
        return Err(CliError::Usage("$: file exceeds 512 KiB".into()));
    }
    String::from_utf8(bytes).map_err(|e| CliError::Usage(format!("$: invalid UTF-8: {e}")))
}

/// The page in `file` as a `kind` of post from `role` keeps it; refused,
/// naming the reason, when any part of it does not fill.
pub(super) fn snapshot(
    store: &Store,
    role: &str,
    kind: PostKind,
    file: &str,
) -> Result<FilledPage, CliError> {
    store.may_post_page(role, kind)?;
    let page = parse(file.as_bytes())?;
    crate::pages::publishable(&page).map_err(|why| CliError::Usage(format!("--page: {why}")))?;
    let filled = crate::pages::fill_as(&page, store, role).map_err(CliError::Service)?;
    let mut failed = Vec::new();
    for (query, why) in filled["errors"].as_object().into_iter().flatten() {
        failed.push(format!("query {query}: {}", why.as_str().unwrap_or("")));
    }
    part_errors(&filled["parts"], "$.parts", &mut failed);
    if !failed.is_empty() {
        return Err(CliError::Usage(format!(
            "--page: the page did not fill, so nothing was posted\n{}",
            failed.join("\n")
        )));
    }
    let json = store.redacted_page(filled)?;
    if json.to_string().len() > FILLED_PAGE_BYTES {
        return Err(CliError::Usage(
            "--page: the filled page exceeds 512 KiB".into(),
        ));
    }
    let mut shown = json.clone();
    if let Some(shown) = shown.as_object_mut() {
        shown.remove("filled_at");
        shown.remove("errors");
    }
    let text = crate::pages::plain_text(&serde_json::from_value(shown)?)?;
    Ok(FilledPage { json, text })
}

/// Each part under `parts` that did not fill, by its path.
fn part_errors(parts: &Value, path: &str, failed: &mut Vec<String>) {
    for (index, part) in parts.as_array().into_iter().flatten().enumerate() {
        let path = format!("{path}[{index}]");
        if let Some(why) = part["error"].as_str() {
            failed.push(format!("{path}: {why}"));
        }
        part_errors(&part["parts"], &format!("{path}.parts"), failed);
        for (index, item) in part["items"].as_array().into_iter().flatten().enumerate() {
            let path = format!("{path}.items[{index}].parts");
            part_errors(&item["parts"], &path, failed);
        }
    }
}
