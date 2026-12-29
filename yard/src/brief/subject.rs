//! Subject rendering and restoration for activation briefs.
//!
//! Edit it when the subject part or its restored form changes.

use super::*;
use crate::store::EarlierActivation;

/// Earlier activations a returning subject lists, and the bytes of the
/// newest one's final text.
const EARLIER_CAP: usize = 5;
const FINAL_TEXT_MAX: usize = 1500;
/// The least of the newest event a cut park lead leaves room for.
const NEWEST_FLOOR: usize = 100;

/// Part 6 as `restore` gives it: the subject header, then the newest posts.
pub(super) fn restore_subject(
    store: &Store,
    role: &Role,
    brief: &Brief,
    subject: Subject,
    about: &About,
) -> Result<Part, BriefError> {
    let id = subject.id.unwrap_or_default();
    // The topic whose posts are the subject's, besides its ticket's.
    let topic = match subject.kind {
        SubjectKind::Topic => about.topic,
        SubjectKind::Post => {
            let post = store.post(id)?;
            Some(post.topic.unwrap_or(post.id))
        }
        SubjectKind::Park => store.park_topic(&park_event(store, id)?)?,
        SubjectKind::Due if subject.wake.is_none() => store.commitment(id)?.fired_post,
        _ => None,
    };
    let mut root = None;
    // A reminder batch's list, and a preparation run's, is in no other part,
    // so it is put back whole.
    let header_max = match subject.wake {
        Some(Wake::Reminders | Wake::Sweep) => role.subject_max_bytes,
        _ if subject.kind == SubjectKind::StatusPrep => role.subject_max_bytes,
        _ => SUBJECT_HEADER_MAX,
    };
    let header = match (about.ticket, about.topic) {
        (Some(ticket), _) => {
            let ticket = store.ticket(ticket)?;
            let done_when: Vec<&str> = ticket
                .body
                .lines()
                .filter(|line| line.trim_start().starts_with("- ["))
                .collect();
            let done_when = match done_when.is_empty() {
                true => "(none listed)".to_string(),
                false => done_when.join("\n"),
            };
            let rest = format!("\n\nThe rest: `yard ticket show {}`.\n\n", ticket.id);
            let head = format!(
                "Ticket {} ({}, {}): {}\n\nDone when:\n{done_when}",
                ticket.id,
                ticket.repo,
                crate::cli::word(&ticket.state).unwrap_or_default(),
                plain(&ticket.title)
            );
            cut(&head, SUBJECT_HEADER_MAX - rest.len()) + &rest
        }
        (None, Some(topic)) => {
            let topic = store.topic(topic)?;
            root = Some(topic.root.id);
            let rest = format!("The rest: `yard read --topic {}`.\n\n", topic.root.id);
            cut_entry(
                &post_entry(&topic.root, None, &Owners::default()),
                SUBJECT_HEADER_MAX - rest.len(),
            ) + &rest
        }
        (None, None) => {
            let part = brief
                .parts
                .iter()
                .find(|part| part.name == "Subject")
                .map_or("", |part| part.text.as_str());
            let body = part.strip_prefix(&heading("Subject")).unwrap_or(part);
            cut_entry(body, header_max)
        }
    };
    let budget = role.restore_posts_max_bytes;
    let posts: Vec<Post> = store
        .subject_posts(about.ticket, topic)?
        .into_iter()
        .filter(|post| Some(post.id) != root)
        .collect();
    let head = "### The newest posts on the subject\n".to_string();
    let left_out = |n: usize, newest: Option<i64>| {
        let older = match (n, topic) {
            (0, _) => String::new(),
            (n, Some(topic)) => {
                format!("{n} older posts left out; `yard read --topic {topic}`\n\n")
            }
            (n, None) => format!("{n} older posts left out\n\n"),
        };
        // Posts are kept whole or not at all: a cut post could lose the
        // words the session was answering.
        match newest {
            Some(id) => format!(
                "The newest post, P-{id}, is larger than the budget and is left out; \
                 `yard read --id {id}`\n\n{older}"
            ),
            None => older,
        }
    };
    let mut kept: Vec<String> = Vec::new();
    let mut used = head.len();
    let mut newest_left = None;
    for (at, post) in posts.iter().enumerate() {
        let entry = post_entry(post, None, &Owners::default());
        // Room for the post and for the note of the older ones it leaves
        // out; the newest post's own omission note is only printed when it
        // does not fit, so it takes no room here.
        let after = left_out(posts.len() - kept.len() - 1, None).len();
        if used + entry.len() + after > budget {
            // A post that does not fit is passed over, not the end of the
            // list: a smaller older one may still fit beside it. The newest
            // one's note takes the room it needs from then on.
            if at == 0 {
                newest_left = Some(post.id);
                used += left_out(0, newest_left).len();
            }
            continue;
        }
        used += entry.len();
        kept.push(entry);
    }
    let mut text = heading("Subject") + &header;
    if !kept.is_empty() || newest_left.is_some() {
        text += &head;
        text += &left_out(
            posts.len() - kept.len() - usize::from(newest_left.is_some()),
            newest_left,
        );
        kept.iter().rev().for_each(|entry| text += entry);
    }
    let text = format!("{}\n\n", text.trim_end());
    Ok(Part {
        name: "Subject",
        budget: header_max + budget + heading("Subject").len(),
        text,
    })
}

/// The returning-subject block: earlier activations on the subject or its
/// ticket, and the newest one's final text.
pub(super) fn returning(earlier: &[EarlierActivation], carried: Option<i64>) -> String {
    if earlier.is_empty() {
        return String::new();
    }
    let mut text = "### Earlier activations on this subject\n".to_string();
    for activation in earlier.iter().take(EARLIER_CAP) {
        text += &format!(
            "- A-{} ({}): {}, ended {}\n",
            activation.id,
            activation.subject,
            activation.end_reason,
            when(activation.ended_at)
        );
    }
    let newest = &earlier[0];
    // The handoff carries this one whole when it is `carried`: not twice.
    if carried != Some(newest.id) {
        text += &format!(
            "\nA-{}'s final text:\n{}\n\n",
            newest.id,
            cut(&plain(&newest.final_text), FINAL_TEXT_MAX)
        );
    }
    // A resume that failed shows the text of the session it tried to go on.
    if let Some((id, final_text)) = &newest.resumed_text {
        text += &format!(
            "A-{id}'s final text, which A-{} tried to resume:\n{}\n\n",
            newest.id,
            cut(&plain(final_text), FINAL_TEXT_MAX)
        );
    }
    text
}

/// The replies in a park topic, newest kept: as many of the newest as fit
/// in `max` bytes, each cut to a quarter of it, and a line counting the
/// older ones left out. Empty when the topic has no reply.
fn thread_text(
    topic: &crate::store::Topic,
    new_since: Option<Timestamp>,
    max: usize,
    owners: &Owners,
) -> String {
    let left_out = |n: usize| match n {
        0 => String::new(),
        n => format!(
            "{n} older posts left out; `yard read --topic {}`\n\n",
            topic.root.id
        ),
    };
    let head = format!("Thread P-{}:\n", topic.root.id);
    let entries: Vec<String> = topic
        .replies
        .iter()
        .map(|post| cut_entry(&post_entry(post, new_since, owners), max / 4))
        .collect();
    let mut kept: Vec<&String> = Vec::new();
    let mut used = head.len() + left_out(entries.len()).len();
    for entry in entries.iter().rev() {
        if entry.is_empty() || used + entry.len() > max {
            break;
        }
        used += entry.len();
        kept.push(entry);
    }
    if kept.is_empty() {
        return String::new();
    }
    let rest = entries.len() - kept.len();
    let body: String = kept.into_iter().rev().map(String::as_str).collect();
    format!("{head}{}{body}", left_out(rest))
}

pub(super) fn subject_part(
    store: &Store,
    name: &str,
    role: &Role,
    subject: Subject,
    about: &About,
    with_earlier: Option<Option<i64>>,
    owners: &Owners,
) -> Result<(Part, Option<i64>), BriefError> {
    let id = subject.id.unwrap_or_default();
    // A session's first prompt on a Direct thread opens with the recent
    // posts of the others there; the rest of the part has what is left.
    let direct = match (with_earlier, about.ticket, about.thread, subject.kind) {
        (Some(_), None, Some(root), SubjectKind::Post | SubjectKind::Topic) => {
            direct::block(store, name, root, role.subject_max_bytes)?
        }
        _ => String::new(),
    };
    let budget = role.subject_max_bytes - direct.len();
    let mut shown_event = None;
    // The earlier activations are the session's: those of the role on the
    // subject's ticket when it has one, whatever their subject, which is
    // what `Store::session_before` follows.
    let earlier = store.earlier_activations(name, Some(&subject.to_string()), about.ticket)?;
    // A resumed session holds the earlier activations' final text already.
    let block = match with_earlier {
        Some(carried) => returning(&earlier, carried),
        None => String::new(),
    };
    let since = earlier.first().map(|activation| activation.ended_at);
    let title = "Subject";
    let entry_max = budget / 4;
    let (lead, entries, left_out_of): (String, Vec<String>, String) = match subject.kind {
        SubjectKind::Alerts => {
            let posts = alerts::entries(store, id)?;
            (
                format!("Alert sweep batch {id}. Reply to each alert separately.\n\n"),
                posts,
                format!("alerts left out; read batch {id}'s alert posts individually"),
            )
        }
        SubjectKind::Topic => {
            let topic = store.topic(id)?;
            let posts: Vec<String> = std::iter::once(&topic.root)
                .chain(&topic.replies)
                .map(|post| post_entry(post, since, owners))
                .collect();
            let state = match topic.open {
                true => format!("open; subscribed: {}", topic.others("")),
                false => "closed".to_string(),
            };
            let lead = format!("Topic P-{} ({state}).\n\n", topic.root.id);
            (
                lead,
                posts,
                format!("posts left out; `yard read --topic {}`", topic.root.id),
            )
        }
        SubjectKind::Post => {
            let posts = if with_earlier.is_some() {
                owner::fresh_post_thread(store, id)?
            } else {
                vec![store.post(id)?]
            };
            (
                String::new(),
                posts
                    .iter()
                    .map(|post| post_entry(post, since, owners))
                    .collect(),
                format!("posts left out; `yard read --topic {id}`"),
            )
        }
        SubjectKind::Park => {
            let event = park_event(store, id)?;
            let ticket = store.ticket(event.ticket)?;
            let done_when: Vec<&str> = ticket
                .body
                .lines()
                .filter(|line| line.trim_start().starts_with("- ["))
                .collect();
            let report = format!(
                "Park E-{}, {}:\n{}\n\n",
                event.seq,
                when(event.at),
                cut(&event.payload.to_string(), entry_max)
            );
            // The replies in the park's topic, the owner's instruction among
            // them, marked new since the newest earlier activation ended.
            let thread = match store.park_topic(&event)? {
                Some(root) => thread_text(&store.topic(root)?, since, budget / 4, owners),
                None => String::new(),
            };
            let lead_with = |done_when: &str| {
                format!(
                    "Ticket {} ({}): {}\n\nDone when:\n{done_when}\n\n{report}{thread}",
                    ticket.id,
                    ticket.repo,
                    cut(&ticket.title, TITLE_MAX.min(budget / 8))
                )
            };
            let done_when = match done_when.is_empty() {
                true => "(none listed)".to_string(),
                false => done_when.join("\n"),
            };
            let events = store.events(ticket.id)?;
            let last = &events[events.len().saturating_sub(EVENTS_CAP)..];
            shown_event = last.last().map(|event| event.seq);
            let lines: Vec<String> = last.iter().map(event_line).collect();
            // The whole lead stays when the subject fits the budget. Over
            // it, the done-when list gives way, down to half the budget
            // for the lead and leaving the complete left-out line and a
            // piece of the newest event; the park report stays whole.
            let mut lead = lead_with(&done_when);
            let total: usize = lines.iter().map(String::len).sum();
            let before = block.len() + heading(title).len() + 1;
            if lead.len() + 1 + total + before > budget {
                let others = lead_with("").len();
                let newest = lines.last().map_or(0, |line| line.len().min(NEWEST_FLOOR));
                let line = format!(
                    "{} events left out; `yard events {}`\n\n",
                    lines.len(),
                    ticket.id
                );
                let reserve = line.len() + newest;
                let room = (budget / 2)
                    .min(budget.saturating_sub(before + reserve))
                    .saturating_sub(others);
                lead = lead_with(&cut(&done_when, room.max(1)));
            }
            lead.push('\n');
            (
                lead,
                lines,
                format!("events left out; `yard events {}`", ticket.id),
            )
        }
        SubjectKind::Due if subject.wake == Some(Wake::Sweep) => (
            sweeps::lead(store, id)?,
            sweeps::entries(store, id)?,
            // A start gives these a further part first (`sweep_over`), so
            // only a preview prints this.
            "items left out; they go to a further run".to_string(),
        ),
        SubjectKind::Due if subject.wake == Some(Wake::Reminders) => (
            reminders::lead(id),
            reminders::entries(store, id)?,
            // A start leaves these to the next sweep first
            // (`reminders_over`), so only a preview prints this.
            "reminders left out; they wait for the next sweep".to_string(),
        ),
        SubjectKind::Due if subject.wake.is_some() => {
            let (_, text) = store.woken_by(subject)?;
            let text = match (subject.wake, owners.stand_in(id)) {
                (Some(Wake::Post), Some(line)) => line.to_string(),
                _ => text,
            };
            let written = subject.written_id().unwrap_or_default();
            let lead = cut(
                &format!("What woke you, {written}:\n{}", plain(&text)),
                budget / 2,
            );
            (format!("{lead}\n\n"), Vec::new(), String::new())
        }
        SubjectKind::Due => {
            let commitment = store.commitment(id)?;
            // The commitment and what matched it each keep a quarter of the
            // budget, so a long text cannot cut the match away.
            let mut lead = cut(
                &format!(
                    "{} ({}) when {}: {}",
                    commitment.name(),
                    crate::cli::word(&commitment.state).unwrap_or_default(),
                    crate::store::shown_trigger(&commitment.trigger),
                    plain(commitment.text.trim_end())
                ),
                budget / 4,
            );
            lead.push('\n');
            lead += &cut(&reminders::ticket_facts(store, &commitment)?, budget / 4);
            lead.push('\n');
            if let Some(post) = commitment.fired_post {
                // The due post opens with its headline and a blank line,
                // then the commitment's text, shown above: what follows it
                // is the trigger and the match. A text past the template's
                // lines is held whole in the detail, and the trigger line
                // may be there too.
                let due = store.post(post)?;
                let rest = due_match(&due.body, due.detail.as_deref().unwrap_or_default());
                let matched = format!("What matched, P-{post}:\n{}", plain(&rest));
                lead += &cut(matched.trim_end(), budget / 4);
                lead.push_str("\n\n");
            }
            (lead, Vec::new(), String::new())
        }
        SubjectKind::StatusPrep => (
            status_prep::lead(store, id)?,
            store.status_prep_items(id)?,
            status_prep::LEFT_OUT.to_string(),
        ),
        SubjectKind::Improve | SubjectKind::Status => return Err(BriefError::Improve),
    };
    // The block and the lead first, then the first entry and the newest
    // ones, the middle replaced by the left-out line. Over the budget the
    // part is laid out to fit, so nothing is cut after: the left-out line,
    // at its widest count, is reserved first, then a piece of the newest
    // entry, then a piece of the first; the block and the lead take what is
    // left, and the entries the rest. A budget that holds no more than the
    // left-out line keeps that line, with every entry counted in it.
    let head = heading(title);
    let line = |n: usize| match n {
        0 => String::new(),
        n => format!("{n} {left_out_of}\n\n"),
    };
    let n = entries.len();
    let footer = if n > 1 { line(n).len() } else { 0 };
    let total: usize = entries.iter().map(String::len).sum();
    // Every piece ends in a newline and the part in a blank line, one byte
    // more than the pieces at most.
    let mut text = head.clone();
    if head.len() + block.len() + lead.len() + total < budget {
        text.push_str(&block);
        text.push_str(&lead);
        entries.iter().for_each(|entry| text.push_str(entry));
    } else {
        let mut free = budget.saturating_sub(head.len() + 1 + footer);
        let mut reserve = |want: usize| {
            let kept = want.min(free);
            free -= kept;
            kept
        };
        let (newest_floor, first_floor) = match n {
            0 | 1 => (0, 0),
            n => (
                reserve(entries[n - 1].len().min(NEWEST_FLOOR)),
                reserve(entries[0].len().min(NEWEST_FLOOR / 2)),
            ),
        };
        let block = cut_entry(&block, free);
        let lead = cut_entry(&lead, free - block.len());
        text.push_str(&block);
        text.push_str(&lead);
        // The room holds the left-out line and both floors.
        let room = budget.saturating_sub(text.len() + 1);
        let tail = footer + newest_floor;
        if n > 0 {
            // The first entry keeps at most half of the room when others
            // follow it, and the newest ones take what is left, the newest
            // cut when it alone does not fit. An entry cut to nothing is
            // not shown, and is counted as left out.
            let first = cut_entry(
                &entries[0],
                if n > 1 {
                    (room.saturating_sub(tail) / 2).max(first_floor)
                } else {
                    room
                },
            );
            let first_shown = usize::from(!first.is_empty());
            let mut used = first.len();
            let mut newest: Vec<String> = Vec::new();
            for entry in entries[1..].iter().rev() {
                let rest = n - first_shown - newest.len() - 1;
                let remaining = room.saturating_sub(used + line(rest).len());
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
            text.push_str(&first);
            if n > 1 {
                text.push_str(&line(n - first_shown - newest.len()));
            }
            newest.iter().rev().for_each(|entry| text.push_str(entry));
        }
    }
    let mut text = format!("{}\n\n", text.trim_end());
    debug_assert!(text.len() <= budget.max(head.len() + footer), "{text}");
    text.insert_str(head.len(), &direct);
    Ok((
        Part {
            name: title,
            text,
            budget: role.subject_max_bytes,
        },
        shown_event,
    ))
}
