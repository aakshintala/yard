//! Turning a post, a question or a thread into the console API's JSON
//! (`docs/design/console-api.md`): the thread summary the lists share, the
//! posts and pointers of one thread, and its `ci_failed`
//! field. Edit this file to change how one of them reads. Which threads a
//! list shows, and `one`'s assembly of a whole thread, are in `topics.rs`.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::{
    REPLIERS_MAX, ROOT_TEXT_MAX, SIGHTINGS_MS, Thread, closing, cut, question_of, replies_shown,
    resolution, standup, summary_with,
};
use crate::store::{
    OWNER, Pickup, Post, PostKind, QuestionBody, QuestionOption, QuestionState, Store, StoreError,
    Topic,
};

pub(super) fn question_json(question: &QuestionBody) -> Value {
    let mut value = json!({
        "context": question.context,
        "options": question.options.iter().map(|option| {
            let mut value = json!({
                "key": option.key,
                "label": option.label,
                "recommended": option.recommended,
                "for": option.for_.clone().unwrap_or_default(),
                "against": option.against.clone().unwrap_or_default(),
            });
            // An option written in prose (console-api.md Amendment 20).
            if !option.body.is_empty() {
                value["body"] = json!(option.body);
            }
            value
        }).collect::<Vec<_>>(),
        "recommendation": question.recommendation,
    });
    // Only a workflow-permissions question carries its diffs
    // (console-api.md Amendment 14, "The whole change").
    if !question.diffs.is_empty() {
        value["diffs"] = json!(
            question
                .diffs
                .iter()
                .map(|diff| json!({
                    "path": diff.path,
                    "text": diff.text,
                    "shown": diff.shown,
                }))
                .collect::<Vec<_>>()
        );
    }
    value
}

/// A post's text: a question's title, else its body.
fn text_of(post: &Post) -> String {
    match question_of(post) {
        Some(question) => question.title,
        None => post.body.clone(),
    }
}

/// Whether `post` is a question of `topic` that ended with no answer while
/// its thread can go on: one inside it, or the root of a thread still open.
/// An app from before `question_state` takes any unanswered question of an
/// open thread as waiting, so a read gives such a one as text and never as a
/// card. The root of a settled thread stays the card it was.
pub(super) fn ended_inside(topic: &Topic, post: &Post) -> bool {
    post.kind == PostKind::Question
        && (post.id != topic.root.id || topic.open)
        && !matches!(
            topic.question_state(post),
            QuestionState::Open | QuestionState::Answered
        )
}

/// The line under a waiting question given as text to an app that offers an
/// answer to a thread's latest waiting question alone.
const UPDATE_TO_ANSWER: &str =
    "This question still waits for your answer. Update Yard to answer it here.";

/// Whether `post` is a question to the owner that waits while a later one in
/// `topic` does too, and has no form card. An app from before
/// `open_question` draws the controls of a thread's latest waiting question
/// and of every form card, so this one would be a card with none.
fn behind_another(topic: &Topic, post: &Post) -> bool {
    post.kind == PostKind::Question
        && post.addressee == OWNER
        && post.card.is_none()
        && topic.awaits_answer(post)
        && topic.replies.iter().any(|later| {
            later.id > post.id
                && later.kind == PostKind::Question
                && later.addressee == OWNER
                && topic.awaits_answer(later)
        })
}

/// A question as Markdown text, with everything its card held: its title,
/// context, options with their prose or arguments, recommendation and diffs,
/// then its form card's text form.
fn question_text(post: &Post, question: &QuestionBody) -> String {
    let options: Vec<String> = question.options.iter().map(option_text).collect();
    let mut parts = vec![question.title.clone()];
    parts.extend(question.context.iter().cloned());
    parts.push(options.join("\n"));
    parts.push(question.recommendation.clone());
    for diff in &question.diffs {
        // Longer than any run of backticks in the diff, so none ends it.
        let runs = diff.text.split(|c| c != '`').map(str::len);
        let fence = "`".repeat(runs.max().unwrap_or(0).max(2) + 1);
        let text = diff.text.trim_end_matches('\n');
        parts.push(format!("`{}`:\n\n{fence}diff\n{text}\n{fence}", diff.path));
    }
    parts.extend(post.card_text.clone());
    parts.retain(|part| !part.trim().is_empty());
    parts.join("\n\n")
}

/// An option as a list item, its paragraphs indented under it.
fn option_text(option: &QuestionOption) -> String {
    let mut text = format!("- {}. {}", option.key, option.label);
    if option.recommended {
        text.push_str(" (recommended)");
    }
    let argued = [
        ("", Some(&option.body)),
        ("For: ", option.for_.as_ref()),
        ("Against: ", option.against.as_ref()),
    ];
    for (label, lines) in argued {
        for line in lines.into_iter().flatten() {
            text.push_str(&format!("\n\n  {label}{}", line.replace('\n', "\n  ")));
        }
    }
    text
}

/// Post `post`'s reactions as a read draws them: `{emoji, by}` in the order
/// each emoji was first used (console-api.md Amendment 22).
fn reactions_of(store: &Store, post: i64) -> Result<Value, StoreError> {
    let mut on = store.reactions_on(&[post])?;
    Ok(json!(on.remove(&post).unwrap_or_default()))
}

/// The `topics[]` rows of `GET /api/topics` and a role's Direct read: each
/// thread's summary with its root's pick-ups, read for all the roots at once.
pub(super) fn topic_rows(
    store: &Store,
    roles: &[&str],
    threads: &[Thread],
    jobs: Option<&[crate::store::Activation]>,
) -> Result<Vec<Value>, StoreError> {
    let roots: Vec<i64> = threads
        .iter()
        .map(|thread| thread.topic.shown_root().id)
        .collect();
    let pickups = store.pickups_of(&roots)?;
    threads
        .iter()
        .map(|thread| {
            let mut row = thread_summary_with(store, roles, thread, jobs)?;
            let (picked, by_all) =
                picked_up(store, thread.topic.shown_root(), &thread.topic, &pickups)?;
            row["root_picked_up"] = picked;
            row["root_picked_up_by_all"] = json!(by_all);
            Ok(row)
        })
        .collect()
}

/// The thread summary
pub(super) fn thread_summary(
    store: &Store,
    roles: &[&str],
    thread: &Thread,
) -> Result<Value, StoreError> {
    thread_summary_with(store, roles, thread, None)
}

pub(super) fn thread_summary_with(
    store: &Store,
    roles: &[&str],
    thread: &Thread,
    jobs: Option<&[crate::store::Activation]>,
) -> Result<Value, StoreError> {
    let topic = &thread.topic;
    let mut value = summary_with(store, topic, jobs)?;
    let last = thread.last();
    let closing = closing(topic);
    let owes: Vec<&str> = match thread.owed() {
        true => vec![OWNER],
        false => Vec::new(),
    };
    let since = store.now().0 - SIGHTINGS_MS;
    // A sighting is the root or a reply from a configured role, in the last
    // 7 days. A reply carries no key; the owner's posts and yardd's events
    // are not sightings, the root's included.
    let sightings = thread.key.is_some().then(|| {
        std::iter::once(&topic.root)
            .chain(&topic.replies)
            .filter(|post| roles.contains(&post.sender.as_str()) && post.at.0 >= since)
            .count()
    });
    let first = topic.shown_root();
    // A stand-up's row line follows the newest post for the owner; its text
    // stays the summary's, or until there is one the line in its place.
    let shown = thread.standup.map(|state| standup::line(state, topic));
    let text = thread.standup.map(|state| standup::text(state, topic));
    // A turn message is never shown.
    let full = match &text {
        Some((Some(post), _)) => post.body.clone(),
        Some((None, line)) => line.clone(),
        None if thread.hides(first) => String::new(),
        None => text_of(first),
    };
    let (headline, last_from) = match &shown {
        Some((post, line)) => (
            line.clone(),
            post.map_or_else(|| first.sender.clone(), |post| post.sender.clone()),
        ),
        None => (thread.line_of(last), last.sender.clone()),
    };
    let (root_text, root_more) = cut(&full, ROOT_TEXT_MAX);
    let mut repliers: Vec<&str> = Vec::new();
    for post in topic.replies.iter().rev() {
        let sender = post.sender.as_str();
        if roles.contains(&sender) && !repliers.contains(&sender) {
            repliers.push(sender);
        }
    }
    repliers.truncate(REPLIERS_MAX);
    let fields = json!({
        "last_at": last.at.0,
        "owes": owes,
        "replies": replies_shown(topic),
        "last": headline,
        "closed_at": closing.map(|post| post.at.0),
        "closed_by": closing.map(|post| post.sender.clone()),
        "resolution": resolution(topic),
        "work": thread.work.as_ref().map(|work| work.slug.clone()),
        "headline": headline,
        "standup": standup::json(thread),
        // Where the row's thread sits, so a row's menu can tell a conversation (none) from a
        // thread inside one (Move alone) and one split out of it (the full menu) (t-1517).
        "place": thread.place(),
        "direct_role": thread.split_role.clone(),
        "subscribers": topic.subscribers,
        "root_tags": first.tags,
        "for": for_names(first, first.id == topic.root.id),
        "fyi": first.fyi,
        "triage_note": thread.triage_note,
        "sightings_7d": sightings,
        "last_id": last.id,
        "last_from": last_from,
        "root_text": root_text,
        "root_more": root_more,
        "root_edited": first.edited && !thread.hides(first),
        "repliers": repliers,
        "unread": thread.unread(),
        "marked": thread.marked(),
        "reactions": reactions_of(store, first.id)?,
        "root_files": store.post_files(&[first.id])?.remove(&first.id).unwrap_or_default(),
    });
    if let (Value::Object(value), Value::Object(fields)) = (&mut value, fields) {
        value.extend(fields);
    }
    Ok(value)
}

/// On the owner's post, who picked it up and whether every role whose
/// pick-up counts has: each role subscribed when it was written
/// (`Topic::subscribed_at_post`) that the post went to. `[]` and `false` on
/// every other post.
fn picked_up(
    store: &Store,
    post: &Post,
    topic: &Topic,
    pickups: &HashMap<i64, Vec<Pickup>>,
) -> Result<(Value, bool), StoreError> {
    if post.sender != OWNER {
        return Ok((json!([]), false));
    }
    let picked = pickups.get(&post.id).map_or(&[][..], Vec::as_slice);
    let mut counted = topic.subscribed_at_post(post.id);
    store.keep_gone_to(post, &mut counted)?;
    let all = !counted.is_empty()
        && counted
            .iter()
            .all(|name| picked.iter().any(|pickup| pickup.role == *name));
    let list: Vec<Value> = picked
        .iter()
        .map(|pickup| json!({ "role": pickup.role, "at": pickup.at.0 }))
        .collect();
    Ok((json!(list), all))
}

/// The most a quote line holds of the quoted post's headline or first line.
const QUOTE_LINE_MAX: usize = 140;

/// What `post` quotes, as a thread shows it: `{id, sender, line}`, the
/// quoted post's sender and its headline or first line cut at 140 bytes;
/// null when it quotes none (console-cards.md, A quoted post).
fn quote_json(post: &Post, topic: &Topic, quotes: &HashMap<i64, i64>) -> Value {
    let Some(quoted) = quotes.get(&post.id).and_then(|id| {
        std::iter::once(&topic.root)
            .chain(&topic.replies)
            .find(|post| post.id == *id && !post.turn)
    }) else {
        return Value::Null;
    };
    json!({
        "id": quoted.id,
        "sender": quoted.sender,
        "line": cut(&quoted.headline(), QUOTE_LINE_MAX).0,
    })
}

/// Names a post is for, with a root's or special post's addressee first.
fn for_names(post: &Post, root: bool) -> Vec<String> {
    let mut names = Vec::new();
    if (root || matches!(post.kind, PostKind::Question | PostKind::Decision))
        && !post.addressee.is_empty()
    {
        names.push(post.addressee.clone());
    }
    for name in &post.tags {
        if !names.contains(name) {
            names.push(name.clone());
        }
    }
    names
}

/// A post as a thread shows it. `answers` are the topic's answers, each
/// with the question it answers; `pickups` the topic's pick-ups by post;
/// `quotes` what each of its posts that quotes one quotes.
pub(super) fn post_json(
    store: &Store,
    post: &Post,
    answers: &[(i64, i64)],
    topic: &Topic,
    pickups: &HashMap<i64, Vec<Pickup>>,
    files: &[crate::store::FileRow],
    quotes: &HashMap<i64, i64>,
) -> Result<Value, StoreError> {
    let (picked, by_all) = picked_up(store, post, topic, pickups)?;
    let question = question_of(post);
    let behind = behind_another(topic, post);
    let as_text = question
        .as_ref()
        .filter(|_| behind || ended_inside(topic, post))
        .map(|question| match behind {
            true => format!("{}\n\n{UPDATE_TO_ANSWER}", question_text(post, question)),
            false => question_text(post, question),
        });
    let answered = question.as_ref().and_then(|_| {
        answers
            .iter()
            .find(|(question, _)| *question == post.id)
            .map(|(_, answer)| *answer)
    });
    let mut value = json!({
        "id": post.id,
        "at": post.at.0,
        "sender": post.sender,
        "kind": post.kind.word(),
        "text": as_text.clone().unwrap_or_else(|| text_of(post)),
        "revision": post.revision,
        "edited": post.edited,
        "repo": post.decision.as_ref().and_then(|reach| reach.repo.clone()),
        "headline": post.headline(),
        "tags": post.tags,
        "for": for_names(post, post.id == topic.root.id),
        "fyi": post.fyi,
        "reply_to": post.reply_to,
        "quote": quote_json(post, topic, quotes),
        "question": question.as_ref().filter(|_| as_text.is_none()).map(question_json),
        "answered": answered,
        "question_state": question.as_ref().map(|_| topic.question_state(post).word()),
        "to": question.as_ref().map(|_| post.addressee.clone()),
        "picked_up": picked,
        "picked_up_by_all": by_all,
        "files": files,
    });
    // The card itself, for an app that answers each question on its own.
    if behind {
        value["open_question"] = json!({
            "text": text_of(post),
            "question": question.as_ref().map(question_json),
        });
    }
    Ok(value)
}

/// Each answer in `topic` with the question it answers: the question inside
/// the topic its `reply_to` names, else the root.
pub(super) fn answers(topic: &Topic) -> Vec<(i64, i64)> {
    topic
        .replies
        .iter()
        .filter(|post| post.kind == PostKind::Answer)
        .map(|answer| {
            let inner = topic
                .replies
                .iter()
                .find(|post| Some(post.id) == answer.reply_to && post.kind == PostKind::Question);
            (
                inner.map_or(topic.root.id, |question| question.id),
                answer.id,
            )
        })
        .collect()
}

/// `{id, title}` of the topic of root `root`.
pub(super) fn pointer(store: &Store, root: i64) -> Result<Value, StoreError> {
    let topic = store.topic(root)?;
    Ok(json!({ "id": topic.root.id, "title": topic.shown_title() }))
}

/// `{pr, pr_url}` of the topic's ticket while its last record is a
/// `ci_failed` park, else null. The console adds its line on merging past
/// a failing check under a question to the owner in such a thread
/// (console-api.md, the cards table): the words are the console's.
pub(super) fn ci_failed(store: &Store, topic: &Topic) -> Result<Value, StoreError> {
    let Some(id) = topic.root.ticket else {
        return Ok(Value::Null);
    };
    // A row that does not parse is left out.
    let kept = store.lenient(id)?;
    let parked = kept
        .record
        .as_ref()
        .is_some_and(|row| row.name == "parked" && row.payload["reason"] == "ci_failed");
    if !parked {
        return Ok(Value::Null);
    }
    let pr = kept.facts.pr.map(|pr| pr.0);
    let repo = store.ticket(id)?.repo;
    Ok(json!({
        "pr": pr,
        "pr_url": pr.map(|n| format!("https://github.com/{repo}/pull/{n}")),
    }))
}
