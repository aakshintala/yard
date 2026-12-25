//! The block of a Direct conversation's recent posts that the full brief of
//! a thread there holds, in part 6 (`docs/design/roles.md` section 6, row 6;
//! t-1928, rule 3).
//!
//! Context only: its entries are no `### P-` heads, so no post in it counts
//! as shown, read or answered.
//!
//! Holds: which posts the block shows, their cuts and its budget.
//!
//! Edit it for: what a new Direct thread is told of the others.

use super::{cut, plain, when};
use crate::store::{Post, Store, StoreError};

/// The owner's earlier messages the block always holds, when it has room.
const MESSAGES: usize = 5;
/// The most bytes shown of one of those messages, and of its reply.
const MESSAGE_MAX: usize = 600;
const REPLY_MAX: usize = 800;
/// The most bytes of the block, and the share of `subject_max_bytes` it
/// keeps to when that is less.
const BLOCK_MAX: usize = 8_000;
const SHARE: usize = 3;

const HEADING: &str = "### Recent posts in your other Direct threads with the owner\n\
                       Context only: do not answer them here.\n\n";

/// One entry: the first post it shows, for the order, how many posts it
/// holds and its text.
struct Entry {
    first: i64,
    posts: usize,
    text: String,
}

/// `text` within `max` bytes, the cut naming the command that reads `id`.
fn cut_naming(text: &str, max: usize, id: i64) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mark = format!(" [`yard read --id {id}`]");
    cut(text, max - mark.len()) + &mark
}

fn shown(post: &Post, max: Option<usize>) -> String {
    let words = plain(post.brief_body().trim_end());
    let words = match max {
        Some(max) => cut_naming(&words, max, post.id),
        None => words,
    };
    let thread = match post.topic {
        Some(root) => format!(" in thread P-{root}"),
        None => String::new(),
    };
    format!(
        "P-{} from {}{thread}, {}:\n{words}\n\n",
        post.id,
        post.sender,
        when(post.at)
    )
}

/// The block for the thread of `root` in `name`'s Direct, for a subject part
/// of `subject_max` bytes. Empty when the thread is not Direct with `name`,
/// or the conversation holds nothing else.
pub(super) fn block(
    store: &Store,
    name: &str,
    root: i64,
    subject_max: usize,
) -> Result<String, StoreError> {
    let Some(recent) = store.direct_recent(name, root, MESSAGES)? else {
        return Ok(String::new());
    };
    let total = recent.posts.len();
    if total == 0 {
        return Ok(String::new());
    }
    let max = BLOCK_MAX.min(subject_max / SHARE);
    let footer = |left_out: usize| match left_out {
        0 => String::new(),
        n => format!(
            "{n} other posts left out; `yard read --for {name} --open-topics` lists the threads, \
             `yard read --topic <id>` reads one\n\n"
        ),
    };
    let mut room = max.saturating_sub(HEADING.len() + footer(total).len());
    let mut entries: Vec<Entry> = Vec::new();
    let mut held = Vec::new();
    // Newest first, so with less room the oldest messages go first.
    let mut full = false;
    for (message, reply) in &recent.messages {
        // Held whether or not it fits: a dropped pair is not shown in part.
        held.push(message.id);
        held.extend(reply.iter().map(|reply| reply.id));
        let answer = match reply {
            Some(reply) => shown(reply, Some(REPLY_MAX)),
            None => format!("No reply from you to P-{} yet.\n\n", message.id),
        };
        let text = shown(message, Some(MESSAGE_MAX)) + &answer;
        full |= text.len() > room;
        if !full {
            room -= text.len();
            entries.push(Entry {
                first: message.id,
                posts: 1 + usize::from(reply.is_some()),
                text,
            });
        }
    }
    // What room is left, for the other posts: whole or not at all.
    for id in recent.posts.iter().filter(|id| !held.contains(id)) {
        let post = store.post(*id)?;
        let text = shown(&post, None);
        if text.len() > room {
            break;
        }
        room -= text.len();
        entries.push(Entry {
            first: *id,
            posts: 1,
            text,
        });
    }
    let left_out = total - entries.iter().map(|entry| entry.posts).sum::<usize>();
    entries.sort_by_key(|entry| entry.first);
    let shown: String = entries.iter().map(|entry| entry.text.as_str()).collect();
    let text = format!("{HEADING}{shown}{}", footer(left_out));
    // A budget too small for the left-out line gets no block.
    Ok(match text.len() <= max {
        true => text,
        false => String::new(),
    })
}

#[cfg(test)]
mod tests;
