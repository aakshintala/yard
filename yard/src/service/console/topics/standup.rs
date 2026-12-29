//! A stand-up's thread as the owner reads it (console-api.md, Stand-ups):
//! which posts are for the owner, which fold, and the line and text its list
//! entry shows.
//! Edit it for: What a stand-up's thread and entry show and count as unread.

use serde_json::{Value, json};

use super::Thread;
use crate::store::{OWNER, Post, PostKind, StandupState, Topic};

/// The line of an open stand-up with no summary.
pub(crate) const WAITING: &str = "The roles are reading each other's reports. A summary follows.";
/// The line of a stand-up closed without one.
pub(crate) const NO_SUMMARY: &str = "This stand-up ended without a summary.";

/// Whether `post` is under the folded row: not the owner's, not for the
/// owner and not written after the summary.
pub(crate) fn folded(state: StandupState, topic: &Topic, post: &Post) -> bool {
    post.sender != OWNER
        && !state.for_owner(topic, post)
        && state.summary.is_none_or(|summary| post.id < summary)
}

/// The stand-up's line in a list: the newest post for the owner since the
/// summary, the summary included; with no summary, since the open or, once
/// closed, since the close. With none, the post is `None`.
pub(crate) fn line(state: StandupState, topic: &Topic) -> (Option<&Post>, String) {
    let floor = state.summary.unwrap_or_else(|| {
        let closing = topic.settled_by.as_ref().filter(|_| state.closed);
        closing.map_or(0, |post| post.id)
    });
    let shown = topic
        .replies
        .iter()
        .rev()
        .find(|post| post.id >= floor && post.sender != OWNER && state.for_owner(topic, post));
    let text = match shown {
        Some(post) => post.headline(),
        None if state.closed => NO_SUMMARY.to_string(),
        None => WAITING.to_string(),
    };
    (shown, text)
}

/// The post a stand-up's entry takes its text from, and that text's first
/// line or the fixed line: the summary, whatever follows it, and until there
/// is one what [`line`] gives.
pub(crate) fn text(state: StandupState, topic: &Topic) -> (Option<&Post>, String) {
    let summary = std::iter::once(&topic.root)
        .chain(&topic.replies)
        .find(|post| state.summary == Some(post.id));
    match summary {
        Some(post) => (Some(post), post.headline()),
        None => line(state, topic),
    }
}

/// A thread's `standup`, null off a stand-up: its summary, its list line,
/// the post its entry's text is from, how many posts fold and whether it closed without a summary.
pub(super) fn json(thread: &Thread) -> Value {
    let Some(state) = thread.standup else {
        return Value::Null;
    };
    let topic = &thread.topic;
    let posts = || std::iter::once(&topic.root).chain(&topic.replies);
    // Past the owner's read mark, so the app opens the thread on it (D-1513-1).
    let read = thread.read.map_or(0, |(post, _)| post);
    let summary = posts()
        .find(|post| state.summary == Some(post.id))
        .map(|post| {
            json!({
                "id": post.id,
                "at": post.at.0,
                "sender": post.sender,
                "text": post.body,
                "unread": post.sender != OWNER && post.id > read,
            })
        });
    let (_, line) = line(state, topic);
    let (shown, _) = text(state, topic);
    let count = posts()
        .filter(|post| !post.turn && post.kind != PostKind::Event)
        .filter(|post| folded(state, topic, post))
        .count();
    json!({
        "summary": summary,
        "line": line,
        "post": shown.map(|post| post.id),
        "post_sender": shown.map(|post| &post.sender),
        "post_at": shown.map(|post| post.at.0),
        "folded": count,
        "ended_without_summary": state.closed && state.summary.is_none(),
    })
}
