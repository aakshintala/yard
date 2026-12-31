//! A post's page in the console API (`docs/design/console-api.md`, "A post's
//! page"): its plain form inside the fields every app already draws, and
//! `GET /api/posts/{id}/page`, the filled page for an app that draws pages.

use serde_json::{Value, json};

use crate::store::{Store, StoreError};

/// `text` as Markdown that keeps its lines and reads no mark in it: a code
/// block whose fence is longer than any run of backticks inside.
fn shown(text: &str) -> String {
    let longest = text
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}text\n{text}\n{fence}")
}

/// Show `page`, a page's plain form, on `post`, a post of a thread read:
/// after a message's text, or as the last of a question's context.
/// `page_text` is exactly what was added.
pub(super) fn show(post: &mut Value, page: &str) {
    if post["question"].is_object() {
        show_in_question(&mut post["question"], page);
    } else {
        let text = post["text"].as_str().unwrap_or_default();
        post["text"] = json!(format!("{text}\n\n{}", shown(page)).trim_start());
    }
    post["page_text"] = json!(shown(page));
}

/// [`show`] on a question's own fields.
pub(super) fn show_in_question(question: &mut Value, page: &str) {
    if let Some(context) = question["context"].as_array_mut() {
        context.push(json!(shown(page)));
    }
}

/// Say on each post of `thread` that has a page whether the filled page can
/// be read: `page`, true while `service.pages` is on. `page_text` is null on
/// a post without one.
pub(super) fn offer(thread: &mut Value, on: bool) {
    for post in thread["posts"].as_array_mut().into_iter().flatten() {
        let text = post.get("page_text").cloned().unwrap_or_default();
        post["page"] = json!(on && text.is_string());
        post["page_text"] = text;
    }
}

/// The id of `GET /api/posts/{id}/page`, with no extra path segments.
pub(super) fn page_id(path: &str) -> Option<i64> {
    path.strip_prefix("/api/posts/")?
        .strip_suffix("/page")?
        .parse()
        .ok()
}

/// The filled page on post `id`; `None` with none, and with pages off.
pub(super) fn page(store: &Store, id: i64, on: bool) -> Result<Option<Value>, StoreError> {
    let page = match on {
        true => store.post_page(id)?,
        false => None,
    };
    Ok(page.map(|page| serde_json::from_str(&page)).transpose()?)
}
