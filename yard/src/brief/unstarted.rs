//! The brief's list of the posts that reached the role without starting it
//! (roles.md section 3, t-1464).
//!
//! Edit it for: what that list says and how much room it takes.

use super::*;

pub(crate) const UNSTARTED_PART: &str = "For your information";
/// The list takes at most this of `headlines_max_bytes`, which it shares
/// with the headlines (D-1464-1).
const UNSTARTED_MAX: usize = 2000;
/// A post's headline is cut at this many bytes.
const LINE_TEXT_MAX: usize = 150;

/// One line a post, newest first, whole lines within the list's room, then
/// the count of the rest and the command that reads them; `None` when there
/// is nothing to list. `rendered` are the posts the prompt already shows.
pub(super) fn part(
    store: &Store,
    name: &str,
    role: &Role,
    rendered: &[i64],
) -> Result<Option<Part>, BriefError> {
    let posts: Vec<Post> = store
        .unshown_fyi(name)?
        .into_iter()
        .filter(|post| !rendered.contains(&post.id))
        .collect();
    if posts.is_empty() {
        return Ok(None);
    }
    let entries: Vec<String> = posts
        .iter()
        .map(|post| {
            let body = post.brief_body();
            let headline = body.trim().lines().next().unwrap_or("");
            format!(
                "- P-{} in thread P-{} from {}: {}\n",
                post.id,
                post.topic.unwrap_or(post.id),
                post.sender,
                crate::cli::escape(&first_bytes(headline, LINE_TEXT_MAX))
            )
        })
        .collect();
    let room = UNSTARTED_MAX.min(role.headlines_max_bytes * 2 / 3);
    let left_out = |n: usize| {
        // Newest first: the ones left out are the oldest, at the end.
        let after = posts.last().map_or(0, |post| post.id - 1);
        format!("{n} more; `yard read --for {name} --after {after}`\n")
    };
    let mut part = fit(UNSTARTED_PART, &entries, room, "", left_out).0;
    part.budget = part.text.len();
    Ok(Some(part))
}
