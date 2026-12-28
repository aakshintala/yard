//! Headlines and write lines for a role’s sessions.

use std::collections::BTreeSet;

use super::*;
use crate::store::WriteKind;

/// One headline: the write's kind and id, its ticket or topic, its age and
/// the first 150 bytes of its text, on one line. A ticket action has no id
/// and no text.
fn headline(write: &crate::store::Write, now: Timestamp) -> String {
    let age = crate::store::age_words(now.0 - write.at.0);
    if write.kind == WriteKind::Action {
        return format!("- {}{}, {age} ago\n", write.what, place(write));
    }
    format!(
        "- {} {}{}, {age} ago: {}\n",
        write.what,
        write.name,
        place(write),
        crate::cli::escape(&first_bytes(write.text.trim(), HEADLINE_TEXT_MAX))
    )
}

fn place(write: &crate::store::Write) -> String {
    match (write.ticket, write.topic) {
        (Some(ticket), _) => format!(" on {ticket}"),
        (None, Some(topic)) => format!(" in topic P-{topic}"),
        (None, None) => String::new(),
    }
}

/// One write as `yard read --by` lists it: its headline with the whole
/// text.
pub(crate) fn write_line(write: &crate::store::Write, now: Timestamp) -> String {
    let age = crate::store::age_words(now.0 - write.at.0);
    let at = when(write.at);
    if write.kind == WriteKind::Action {
        return format!("{at} {}{}, {age} ago", write.what, place(write));
    }
    format!(
        "{at} {} {}{}, {age} ago: {}",
        write.what,
        write.name,
        place(write),
        crate::cli::escape(write.text.trim())
    )
}

/// Where a boundary prompt's headlines start: after the session's
/// cursors into the store's writes and into ticket actions, which keep a
/// sequence of their own.
pub(super) struct Since {
    pub(crate) seq: i64,
    pub(crate) action: i64,
}

/// The headlines part (section 10, Headlines): one line per write of the
/// role's other sessions than `session`, after `after` when given; whole
/// lines within `budget`, what the unstarted posts leave of
/// `headlines_max_bytes`, then the left-out line. `skip` names writes shown
/// elsewhere in the prompt.
///
/// For a subject with a ticket or a topic: only what is on them, newest
/// first, being decisions, topics opened, replies and the ticket actions
/// that change what happens next, less what `shown`, the prompt's other
/// parts, gives already. A ticket of split work also has the decisions on
/// the tickets that block it, ahead of the rest. For any other subject:
/// every write but a reply, journal lines left out of a full brief because
/// the journal part carries them, those in its repo first.
#[allow(clippy::too_many_arguments)] // one brief and one boundary prompt call it
pub(super) fn headlines(
    store: &Store,
    name: &str,
    budget: usize,
    about: &About,
    session: Option<i64>,
    after: Option<Since>,
    skip: &BTreeSet<String>,
    shown: &str,
) -> Result<Part, BriefError> {
    let seq = after.as_ref().map(|since| since.seq);
    let mut writes: Vec<crate::store::Write>;
    if about.ticket.is_some() || about.thread.is_some() {
        let blockers = match about.ticket {
            Some(ticket) if store.is_split_work(ticket)? => store.blocked_by(ticket)?,
            _ => Vec::new(),
        };
        let of_blocker = |write: &crate::store::Write| {
            write.kind == WriteKind::Decision
                && write
                    .ticket
                    .is_some_and(|ticket| blockers.contains(&ticket))
        };
        writes = store.role_posts(name, session, seq)?;
        for write in &mut writes {
            if write.kind == WriteKind::Reply
                && write.ticket.is_none()
                && let Some(topic) = write.topic
            {
                write.ticket = store.post(topic)?.ticket;
            }
        }
        writes.retain(|write| {
            (about.ticket.is_some() && write.ticket == about.ticket)
                || (about.thread.is_some() && write.topic == about.thread)
                || of_blocker(write)
        });
        if let Some(ticket) = about.ticket {
            let action = after.as_ref().map(|since| since.action);
            writes.extend(store.role_actions(name, session, Some(ticket), action, None)?);
        }
        let given = given(shown);
        writes.retain(|write| match write.kind {
            WriteKind::Action => !listed_event(shown, write),
            _ => !given.contains(write.name.as_str()),
        });
        writes.sort_by_key(|write| (!of_blocker(write), std::cmp::Reverse((write.at, write.seq))));
    } else {
        writes = store.role_writes(name, session, seq)?;
        writes.retain(|write| after.is_some() || write.kind != WriteKind::Journal);
        writes.sort_by_key(|write| {
            let elsewhere = write.repo.is_none() || write.repo != about.repo;
            (elsewhere, std::cmp::Reverse(write.seq))
        });
    }
    writes.retain(|write| !skip.contains(&write.name));
    let now = store.now();
    let entries: Vec<String> = writes.iter().map(|write| headline(write, now)).collect();
    let left_out = |n: usize| {
        let since = writes[writes.len() - n.min(writes.len())..]
            .iter()
            .map(|write| write.at)
            .min()
            .unwrap_or(now);
        format!(
            "{n} writes left out; `yard read --by {name} --since {}`\n",
            crate::store::format_at(since)
        )
    };
    Ok(fit(HEADLINES, &entries, budget, "None.\n", left_out).0)
}

/// The posts and decisions `text` gives: the name at the head of each entry
/// or one-line listing.
fn given(text: &str) -> BTreeSet<&str> {
    text.lines()
        .filter_map(|line| {
            let head = line
                .strip_prefix("### ")
                .or_else(|| line.strip_prefix("- "))?;
            let name = head.split([' ', ',', ':']).next()?;
            (name.starts_with("P-") || name.starts_with("D-")).then_some(name)
        })
        .collect()
}

/// Whether `text` lists the event a ticket action is, as a subject part
/// lists a ticket's events. By the event's own seq: two of one kind can fall
/// in one minute, and `text` may hold only one of them.
fn listed_event(text: &str, action: &crate::store::Write) -> bool {
    action.event.is_some_and(|seq| {
        let event = format!("- E-{seq} {} {}: ", when(action.at), action.name);
        text.lines().any(|line| line.starts_with(&event))
    })
}

/// `entries`, each ending in a blank line, within `room` bytes: the first
/// and the newest ones, and in place of the middle a line counting the posts
/// left out with `left_out` (section 6). The newest is cut before it is left
/// out, so what came last always shows.
pub(super) fn first_and_newest(entries: &[String], room: usize, left_out: &str) -> String {
    let total: usize = entries.iter().map(String::len).sum();
    if total <= room {
        return entries.concat();
    }
    let n = entries.len();
    let line = |left: usize| match left {
        0 => String::new(),
        left => format!("{left} {left_out}\n\n"),
    };
    let free = room.saturating_sub(if n > 1 { line(n).len() } else { 0 });
    let first = cut_entry(&entries[0], if n > 1 { free / 2 } else { free });
    let mut used = first.len();
    let mut newest: Vec<String> = Vec::new();
    for entry in entries[1..].iter().rev() {
        let remaining = free.saturating_sub(used);
        if entry.len() <= remaining {
            used += entry.len();
            newest.push(entry.clone());
        } else {
            let piece = cut_entry(entry, remaining);
            if newest.is_empty() && !piece.is_empty() {
                newest.push(piece);
            }
            break;
        }
    }
    let shown = usize::from(!first.is_empty()) + newest.len();
    let mut text = first;
    if n > 1 {
        text += &line(n - shown);
    }
    newest.iter().rev().for_each(|entry| text.push_str(entry));
    text
}

/// Validate rendered heads against their posts while retaining the revision
/// rendered before a possible racing edit. Exact quoted heads may count.
pub(crate) fn delivered_post_revisions(
    store: &Store,
    text: &str,
) -> Result<Vec<(i64, i64)>, StoreError> {
    let mut delivered = std::collections::BTreeMap::new();
    for line in text.lines() {
        let Some((is_full, head)) = line
            .strip_prefix("### P-")
            .map(|s| (true, s))
            .or_else(|| line.strip_prefix("- P-").map(|s| (false, s)))
        else {
            continue;
        };
        let Some(id) = head.split(' ').next().and_then(|s| s.parse::<i64>().ok()) else {
            continue;
        };
        let Some(revision) = head
            .split_once(" [revision ")
            .and_then(|(_, s)| s.split_once(']'))
            .and_then(|(s, _)| s.parse::<i64>().ok())
        else {
            continue;
        };
        let post = match store.post(id) {
            Ok(post) => post,
            Err(StoreError::NoPost(_)) => continue,
            Err(error) => return Err(error),
        };
        if revision < 1 || revision > post.revision {
            continue;
        }
        let valid = if is_full {
            ["", " (new)", " (edited)"]
                .iter()
                .any(|mark| line == post_head(&post, revision, mark))
        } else {
            let template = post_headline_head(&post, revision, "");
            let Some((prefix, suffix)) = template.split_once(" ago [revision ") else {
                unreachable!()
            };
            line.strip_prefix(prefix)
                .and_then(|rest| rest.split_once(" ago [revision "))
                .is_some_and(|(_, rest)| rest.starts_with(suffix))
        };
        if valid {
            delivered
                .entry(id)
                .and_modify(|old: &mut i64| *old = (*old).max(revision))
                .or_insert(revision);
        }
    }
    Ok(delivered.into_iter().collect())
}

/// The ids of the post entries in `text`: each line that opens with
/// `### P-<id> `, the head [`post_entry`] writes and a cut entry keeps.
/// Free text is passed through [`plain`] first, so only a head [`post_entry`]
/// wrote opens a line this way.
pub(crate) fn shown_posts(text: &str) -> Vec<i64> {
    text.lines()
        .filter_map(|line| line.strip_prefix("### P-")?.split(' ').next()?.parse().ok())
        .collect()
}
