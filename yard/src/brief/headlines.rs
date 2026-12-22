//! Headlines and write lines for a role’s sessions.

use super::*;

/// One headline: the write's kind and id, its ticket or topic, its age and
/// the first 150 bytes of its text, on one line.
fn headline(write: &crate::store::Write, now: Timestamp) -> String {
    let place = match (write.ticket, write.topic) {
        (Some(ticket), _) => format!(" on {ticket}"),
        (None, Some(topic)) => format!(" in topic P-{topic}"),
        (None, None) => String::new(),
    };
    format!(
        "- {} {}{place}, {} ago: {}\n",
        write.what,
        write.name,
        crate::store::age_words(now.0 - write.at.0),
        crate::cli::escape(&first_bytes(write.text.trim(), HEADLINE_TEXT_MAX))
    )
}

/// One write as `yard read --by` lists it: its headline with the whole
/// text.
pub fn write_line(write: &crate::store::Write, now: Timestamp) -> String {
    let place = match (write.ticket, write.topic) {
        (Some(ticket), _) => format!(" on {ticket}"),
        (None, Some(topic)) => format!(" in topic P-{topic}"),
        (None, None) => String::new(),
    };
    format!(
        "{} {} {}{place}, {} ago: {}",
        when(write.at),
        write.what,
        write.name,
        crate::store::age_words(now.0 - write.at.0),
        crate::cli::escape(write.text.trim())
    )
}

/// The headlines part (section 10, Headlines): one line per write of the
/// role's other sessions than `session`, after `after` when given; in a
/// full brief (no `after`) the newest writes, journal lines left out
/// because the journal part carries them. Writes on the subject's ticket
/// first, then on tickets joined to it by a blocker edge, then in its repo,
/// then the rest, newest first within each; whole lines within
/// `headlines_max_bytes`, then the left-out line. `skip` names writes shown
/// elsewhere in the prompt.
pub(super) fn headlines(
    store: &Store,
    name: &str,
    role: &Role,
    about: &About,
    session: Option<i64>,
    after: Option<i64>,
    skip: &std::collections::BTreeSet<String>,
) -> Result<Part, BriefError> {
    let joined = match about.ticket {
        Some(ticket) => store.joined_tickets(ticket)?,
        None => Vec::new(),
    };
    let mut writes: Vec<crate::store::Write> = store
        .role_writes(name, session, after)?
        .into_iter()
        .filter(|write| after.is_some() || write.kind != crate::store::WriteKind::Journal)
        .filter(|write| !skip.contains(&write.name))
        .collect();
    let group = |write: &crate::store::Write| -> u8 {
        match write.ticket {
            Some(ticket) if Some(ticket) == about.ticket => 0,
            Some(ticket) if joined.contains(&ticket) => 1,
            _ if write.repo.is_some() && write.repo == about.repo => 2,
            _ => 3,
        }
    };
    writes.sort_by_key(|write| (group(write), std::cmp::Reverse(write.seq)));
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
            when(since)
        )
    };
    Ok(fit(
        HEADLINES,
        &entries,
        role.headlines_max_bytes,
        "None.\n",
        left_out,
    )
    .0)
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
pub fn delivered_post_revisions(store: &Store, text: &str) -> Result<Vec<(i64, i64)>, StoreError> {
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
pub fn shown_posts(text: &str) -> Vec<i64> {
    text.lines()
        .filter_map(|line| line.strip_prefix("### P-")?.split(' ').next()?.parse().ok())
        .collect()
}
