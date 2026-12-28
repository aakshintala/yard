//! Decision entries and the decisions part of an activation brief.

use super::*;

/// A decision post or row, newest first by time, as one entry.
struct Entry {
    at: Timestamp,
    /// Breaks a tie in time so the order is the same on every read: posts
    /// by post id and decision rows by row id, each its table's insertion
    /// order, and a row after every post of that millisecond. Posts and rows
    /// share no counter, so this is not insertion order across the two; it
    /// is the written order when one transaction writes posts then a row.
    rank: (u8, i64),
    ticket: TicketId,
    text: String,
}

impl Entry {
    fn newest_first(entries: &mut [Entry]) {
        entries.sort_by_key(|entry| std::cmp::Reverse((entry.at, entry.rank)));
    }
}

/// How a reader marks an owner answer: whether it holds on its subject.
fn mark(holds: bool) -> &'static str {
    if holds { "holds" } else { "replaced" }
}

/// One decision row as a line. An owner answer recorded in session is
/// shown as the owner's, in session, recorded by its role, at the time the
/// owner said it (identities.md section 4a); it sorts by when it was
/// recorded, as every other row does.
fn decision_entry(
    decision: &Decision,
    ticket: TicketId,
    (recorded, row): (Timestamp, i64),
    answer: Option<&crate::store::SessionAnswer>,
) -> Entry {
    let (said, by) = match decision.kind {
        DecisionKind::OwnerSession => (
            decision.said_at.unwrap_or(recorded),
            format!(
                "owner, in session, recorded by {}",
                decision.recorded_by.as_deref().unwrap_or("-")
            ),
        ),
        _ => (
            recorded,
            decision.decided_by.as_deref().unwrap_or("-").to_string(),
        ),
    };
    let doc = decision
        .doc
        .as_deref()
        .map(|doc| format!(" ({doc})"))
        .unwrap_or_default();
    // A reader's list gives a record's state, what was asked, what it
    // covers and its life.
    let held = answer.map(|answer| format!(" ({})", answer.state.word()));
    let only = answer
        .filter(|answer| answer.record.recorder_only)
        .map(|_| {
            let recorder = decision.recorded_by.as_deref().unwrap_or_default();
            format!("; {}", crate::store::recorder_only_note(recorder))
        });
    let life = answer.map(|answer| {
        format!(
            " [asked: {}; covers: {}; life: {}{}]",
            answer.record.asked_line(),
            answer.record.covers_line(),
            answer.record.life_line(),
            only.unwrap_or_default()
        )
    });
    Entry {
        at: recorded,
        rank: (1, row),
        ticket,
        text: format!(
            "- {} by {by}, {}{}: {}{doc}{}",
            decision.name(),
            when(said),
            held.unwrap_or_default(),
            decision.text,
            life.unwrap_or_default()
        ),
    }
}

/// A recorder-only record as another role reads it: one line with none of
/// its words, sorted as the record is.
fn withheld_entry(
    withheld: &crate::store::Withheld,
    ticket: TicketId,
    (at, row): (Timestamp, i64),
) -> Entry {
    Entry {
        at,
        rank: (1, row),
        ticket,
        text: withheld.line(),
    }
}

/// ` (holds; signed, phone)`: whether a console answer holds, and how the
/// console made it.
fn answer_mark(answer: &OwnerAnswer) -> String {
    format!(
        " ({}; {}, {})",
        mark(answer.holds),
        answer.how(),
        answer.passkey.as_deref().unwrap_or("-")
    )
}

/// One post as a decision line. For a console answer, `answer` adds whether
/// it holds and how the console made it: `signed`, `session` or `unsigned`
/// and the label of the passkey behind it, or `-` (identities.md section 4).
fn decision_post_entry(
    post: &Post,
    ticket: TicketId,
    by: &str,
    answer: Option<&OwnerAnswer>,
) -> Entry {
    let held = answer.map(answer_mark);
    Entry {
        at: post.at,
        rank: (0, post.id),
        ticket,
        text: format!(
            "- P-{} on {ticket} by {by}, {}{}: {}",
            post.id,
            when(post.at),
            held.unwrap_or_default(),
            post.body.trim()
        ),
    }
}

/// The decision posts rendered in `text`. Validate the stored post's head,
/// rather than treating a quoted id or an omission notice as owner words.
/// Decision lines intentionally have no revision marker.
pub fn shown_decision_posts(store: &Store, text: &str) -> Result<Vec<i64>, StoreError> {
    let mut posts = Vec::new();
    for line in text.lines() {
        let line = if let Some(rest) = line.strip_prefix("- awaiting ") {
            match rest.split_once(": ") {
                Some((_, head)) => format!("- {head}"),
                None => continue,
            }
        } else {
            line.to_string()
        };
        let Some(id) = line
            .strip_prefix("- P-")
            .and_then(|head| head.split_once(" on "))
            .and_then(|(id, _)| id.parse::<i64>().ok())
        else {
            continue;
        };
        let post = match store.post(id) {
            Ok(post) => post,
            Err(StoreError::NoPost(_)) => continue,
            Err(error) => return Err(error),
        };
        if post.kind != PostKind::Decision {
            continue;
        }
        let Some(ticket) = post.ticket else { continue };
        let entry = decision_post_entry(&post, ticket, &post.sender, None);
        if let Some((head, _)) = entry.text.split_once(": ")
            && line.starts_with(&format!("{head}: "))
        {
            posts.push(id);
        }
    }
    Ok(posts)
}

/// Who a list of a ticket's decisions is for.
#[derive(Clone, Copy)]
enum Reader<'a> {
    /// The activation brief of this role.
    Brief(&'a str),
    /// The caller of `yard read --decisions`.
    Caller,
}

/// The decisions of `ticket`, newest first. For a brief, only those that
/// count: an owner answer recorded in session while it holds, with a later
/// console answer that replaced it in its place, and a record for its
/// recorder only whole to that role and as one line to `Reader::Brief`'s
/// other roles. For `Reader::Caller`, a reader's list, every owner answer on
/// the ticket, each marked as holding or replaced.
fn ticket_entries(
    store: &Store,
    ticket: TicketId,
    reader: Reader<'_>,
) -> Result<Vec<Entry>, StoreError> {
    let mut entries: Vec<Entry> = Vec::new();
    for post in store.ticket_decision_posts(ticket)? {
        let mut entry = decision_post_entry(&post, ticket, &post.sender, None);
        // A major decision not yet ratified is shown as a proposal, under
        // the role it waits on (roles.md section 2b).
        if let crate::store::DecisionStanding::Awaiting(role) = store.decision_standing(&post)? {
            entry.text = awaiting(&entry.text, &role);
        }
        entries.push(entry);
    }
    let times = store.decision_times(ticket)?;
    let recorded =
        |decision: &Decision| times.get(&decision.n).copied().unwrap_or((Timestamp(0), 0));
    // A team decision no second role has ratified is a proposal, not yet a
    // ruling (spec 4.8): it is not shown, so it cannot displace one that is.
    let (console, session) = store.ticket_owner_answers(ticket)?;
    if let Reader::Brief(role) = reader {
        let (settled, console) = store.holding_decisions(ticket)?;
        entries.extend(
            console
                .iter()
                .map(|post| decision_post_entry(post, ticket, "the owner on the console", None)),
        );
        for decision in settled {
            entries.push(decision_entry(&decision, ticket, recorded(&decision), None));
        }
        for answer in session
            .iter()
            .filter(|answer| answer.record.recorder_only && answer.holds)
        {
            let decision = &answer.decision;
            entries.push(match decision.recorded_by.as_deref() == Some(role) {
                true => decision_entry(decision, ticket, recorded(decision), Some(answer)),
                false => withheld_entry(
                    &crate::store::Withheld::of(decision),
                    ticket,
                    recorded(decision),
                ),
            });
        }
    } else {
        entries.extend(console.iter().map(|answer| {
            decision_post_entry(
                &answer.post,
                ticket,
                "the owner on the console",
                Some(answer),
            )
        }));
        entries.extend(session.iter().map(|answer| {
            let at = recorded(&answer.decision);
            match store.withheld(answer) {
                Some(withheld) => withheld_entry(&withheld, ticket, at),
                None => decision_entry(&answer.decision, ticket, at, Some(answer)),
            }
        }));
        // A decision post's minted id is carried by the post (t-1231).
        let posted = store.posted_decisions(ticket)?;
        for decision in store.decisions(ticket)? {
            if decision.settled()
                && decision.kind != DecisionKind::OwnerSession
                && !posted.contains(&decision.n)
            {
                entries.push(decision_entry(&decision, ticket, recorded(&decision), None));
            }
        }
    }
    Entry::newest_first(&mut entries);
    Ok(entries)
}

/// The decisions of `ticket` and those of the tickets joined to it by a
/// blocker edge, each group newest first: what part 7's same-ticket and
/// joined groups draw from.
fn ticket_groups(
    store: &Store,
    ticket: TicketId,
    reader: Reader<'_>,
) -> Result<(Vec<Entry>, Vec<Entry>), StoreError> {
    let same = ticket_entries(store, ticket, reader)?;
    let mut joined = Vec::new();
    for other in store.joined_tickets(ticket)? {
        joined.extend(ticket_entries(store, other, reader)?);
    }
    Entry::newest_first(&mut joined);
    Ok((same, joined))
}

/// Every decision on `ticket`, newest first, then those on the tickets
/// joined to it, newest first, one uncut line each, with every owner answer
/// marked as holding or replaced: what part 7's "decisions left out" line
/// sends a role to read.
pub(crate) fn ticket_decision_lines(
    store: &Store,
    ticket: TicketId,
) -> Result<Vec<String>, StoreError> {
    let (same, joined) = ticket_groups(store, ticket, Reader::Caller)?;
    Ok(same
        .into_iter()
        .chain(joined)
        .map(|entry| entry.text)
        .collect())
}

/// One decision `role` recorded, as `yard read --decisions --by` lists it:
/// its name, ticket, time, whether it stands, and its text.
pub(crate) fn role_decision_line(role: &str, decision: &crate::store::RoleDecision) -> String {
    let ticket = decision
        .ticket
        .map_or("-".to_string(), |ticket| ticket.to_string());
    format!(
        "- {} on {ticket} by {role}, {} ({}): {}",
        decision.name,
        when(decision.at),
        decision.standing.word(),
        decision
            .text
            .trim()
            .replace('\n', "\\n")
            .replace('\r', "\\r")
            .replace('\t', "\\t")
    )
}

/// Every owner answer on the topic of post `post`, console or in session,
/// whoever asked and whichever role recorded it, newest recorded first, one
/// uncut line each, marked as holding or replaced.
pub(crate) fn topic_decision_lines(store: &Store, post: i64) -> Result<Vec<String>, StoreError> {
    let (console, session) = store.topic_owner_answers(post)?;
    let none = TicketId(0);
    let mut entries: Vec<Entry> = console
        .iter()
        .map(|answer| {
            let post = &answer.post;
            Entry {
                at: post.at,
                rank: (0, post.id),
                ticket: post.ticket.unwrap_or(none),
                text: format!(
                    "- P-{} by the owner on the console, {}{}: {}",
                    post.id,
                    when(post.at),
                    answer_mark(answer),
                    post.body.trim()
                ),
            }
        })
        .collect();
    entries.extend(session.iter().map(|(answer, recorded)| {
        let ticket = answer.decision.ticket.unwrap_or(none);
        match store.withheld(answer) {
            Some(withheld) => withheld_entry(&withheld, ticket, *recorded),
            None => decision_entry(&answer.decision, ticket, *recorded, Some(answer)),
        }
    }));
    Entry::newest_first(&mut entries);
    Ok(entries.into_iter().map(|entry| entry.text).collect())
}

/// Every live `repo` decision of `repo`, newest first, one uncut line each.
pub(crate) fn repo_decision_lines(store: &Store, repo: &str) -> Result<Vec<String>, StoreError> {
    Ok(store
        .live_repo_decisions(repo)?
        .iter()
        .map(repo_entry)
        .collect())
}

/// The `repo` decisions recorded since an activation last read decisions,
/// in any repo, each marked new and naming its repo: what every form of
/// `yard read --decisions` prints first for an activation (roles.md
/// section 5).
pub(crate) fn new_repo_decision_lines(decisions: &[RepoDecision]) -> Vec<String> {
    decisions
        .iter()
        .map(|decision| {
            let repo = decision
                .post
                .decision
                .as_ref()
                .and_then(|reach| reach.repo.as_deref())
                .unwrap_or("?");
            format!("new: in {repo}: {}", repo_entry(decision))
        })
        .collect()
}

/// A decision line marked as awaiting `role`'s ratification: `- awaiting
/// <role>: ` in place of `- `.
fn awaiting(text: &str, role: &str) -> String {
    format!(
        "- awaiting {role}: {}",
        text.strip_prefix("- ").unwrap_or(text)
    )
}

pub(crate) fn repo_entry(decision: &RepoDecision) -> String {
    let post = &decision.post;
    let reach = post.decision.as_ref();
    let doc = reach.and_then(|reach| reach.doc.as_deref()).unwrap_or("-");
    let doc_ticket = reach
        .and_then(|reach| reach.doc_ticket)
        .map_or("-".to_string(), |ticket| ticket.to_string());
    let state = crate::cli::word(&decision.state).unwrap_or_default();
    if decision.state == crate::store::RepoDecisionState::Awaiting {
        let line = format!(
            "- P-{} by {}, {} ({doc}, {doc_ticket}): {}",
            post.id,
            post.sender,
            when(post.at),
            post.body.trim()
        );
        return awaiting(&line, &post.addressee);
    }
    format!(
        "- P-{} by {}, {} ({state}; {doc}, {doc_ticket}): {}",
        post.id,
        post.sender,
        when(post.at),
        post.body.trim()
    )
}

/// Part 7. With `new`, the boundary prompt's form: only the decisions
/// recorded since the session's cursor, named in `new` by (0, post) or
/// (1, decision row), each whole, with the part's left-out lines counting
/// those.
pub(super) fn decisions(
    store: &Store,
    role_name: &str,
    role: &Role,
    about: &About,
    new: Option<&std::collections::BTreeSet<(u8, i64)>>,
    owners: &Owners,
) -> Result<Part, BriefError> {
    let name = match new {
        Some(_) => "Decisions since you last ran",
        None => "Decisions",
    };
    let budget = role.decisions_max_bytes;
    let head = heading(name);
    let line = |text: &str| match new {
        Some(_) => format!("{text}\n"),
        None => format!("{}\n", cut(text, DECISION_ENTRY_MAX - 1)),
    };
    // A decision given as the owner's own message is named here, not repeated.
    let once = |post: Option<i64>, text: &str| match post.and_then(|id| owners.below_line(id)) {
        Some(stand_in) => {
            let head = text.split_once(": ").map_or(text, |(head, _)| head);
            line(&format!("{head}: {stand_in}"))
        }
        None => line(text),
    };
    let fresh = |rank: &(u8, i64)| new.is_none_or(|new| new.contains(rank));
    // Each ticket whose decisions qualify, with how many: the subject first,
    // then each joined ticket in the joined group's order.
    let mut tickets: Vec<(TicketId, usize)> = Vec::new();
    // Each entry with its ticket, or none for a `repo` decision.
    let mut entries: Vec<(Option<TicketId>, String)> = Vec::new();
    if let Some(ticket) = about.ticket {
        let (mut same, mut joined) = ticket_groups(store, ticket, Reader::Brief(role_name))?;
        same.retain(|entry| fresh(&entry.rank));
        joined.retain(|entry| fresh(&entry.rank));
        tickets.push((ticket, same.len()));
        for entry in &joined {
            match tickets.iter_mut().find(|(id, _)| *id == entry.ticket) {
                Some((_, total)) => *total += 1,
                None => tickets.push((entry.ticket, 1)),
            }
        }
        let shown = same
            .iter()
            .take(SAME_TICKET_CAP)
            .chain(joined.iter().take(JOINED_CAP));
        entries.extend(shown.map(|e| {
            let post = (e.rank.0 == 0).then_some(e.rank.1);
            (Some(e.ticket), once(post, &e.text))
        }));
    }
    let mut repo = match &about.repo {
        Some(repo) => store.live_repo_decisions(repo)?,
        None => Vec::new(),
    };
    repo.retain(|decision| fresh(&(0, decision.post.id)));
    entries.extend(
        repo.iter()
            .map(|decision| (None, once(Some(decision.post.id), &repo_entry(decision)))),
    );
    let repo_total = repo.len();
    let repo_arg = about.repo.clone().unwrap_or_default();
    let count = |shown: &[(Option<TicketId>, String)], of: Option<TicketId>| {
        shown.iter().filter(|(id, _)| *id == of).count()
    };
    // What is left out when `shown` are the entries kept and `room` bytes
    // are left for it: one line per ticket with any left out, each with its
    // own count, the subject first, then the repo line. When the ticket
    // lines would not fit, as many as fit are kept and one closing line,
    // reserved first and never cut, counts the rest: the subject's reader
    // returns the joined group too, each decision named with its ticket.
    let footer = |shown: &[(Option<TicketId>, String)], room: usize| {
        let n = repo_total - count(shown, None);
        let repo_line = if n > 0 {
            format!("{n} repo decisions left out; `yard read --decisions --repo {repo_arg}`\n")
        } else {
            String::new()
        };
        let left: Vec<(TicketId, usize)> = tickets
            .iter()
            .map(|&(ticket, total)| (ticket, total - count(shown, Some(ticket))))
            .filter(|&(_, n)| n > 0)
            .collect();
        let ticket_line = |&(ticket, n): &(TicketId, usize)| {
            format!("{n} decisions left out; `yard read --decisions --ticket {ticket}`\n")
        };
        let closing = |rest: &[(TicketId, usize)]| {
            let n: usize = rest.iter().map(|&(_, n)| n).sum();
            format!(
                "{n} decisions left out on {} more tickets; `yard read --decisions --ticket {}`\n",
                rest.len(),
                tickets[0].0
            )
        };
        let room = room.saturating_sub(repo_line.len());
        let all: String = left.iter().map(ticket_line).collect();
        let mut text = String::new();
        if all.len() <= room {
            text = all;
        } else {
            // The closing line with every count is the longest it can be.
            let reserve = closing(&left).len();
            let mut listed = 0;
            for entry in &left {
                let line = ticket_line(entry);
                if text.len() + line.len() + reserve > room {
                    break;
                }
                text += &line;
                listed += 1;
            }
            text += &closing(&left[listed..]);
        }
        text + &repo_line
    };
    // When every line fits with nothing kept, the footer is reserved whole and
    // entries are kept only beside all of it. Otherwise entries share the
    // room with the lines that fit and the closing line.
    let whole = head.len() + 1 + footer(&[], usize::MAX).len() <= budget;
    let left_out = |shown: &[(Option<TicketId>, String)], room: usize| {
        footer(shown, if whole { usize::MAX } else { room })
    };
    let mut kept = 0;
    let mut used = head.len() + 1;
    // The complete set is kept when it fits with the footer its caps leave:
    // a prefix's longer footer is no reason to drop an entry the whole set
    // holds.
    let everything: usize = entries.iter().map(|(_, entry)| entry.len()).sum();
    let room = budget.saturating_sub(used + everything);
    if used + everything + left_out(&entries, room).len() <= budget {
        kept = entries.len();
        used += everything;
    } else {
        for (index, (_, entry)) in entries.iter().enumerate() {
            let room = budget.saturating_sub(used + entry.len());
            if used + entry.len() + left_out(&entries[..=index], room).len() > budget {
                break;
            }
            used += entry.len();
            kept += 1;
        }
    }
    let mut text = head;
    if entries.is_empty() {
        text.push_str("None.\n");
    }
    entries[..kept]
        .iter()
        .for_each(|(_, entry)| text.push_str(entry));
    text.push_str(&left_out(&entries[..kept], budget.saturating_sub(used)));
    text.push('\n');
    Ok(Part { name, text, budget })
}
