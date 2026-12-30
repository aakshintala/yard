//! The subject entries and the ask of one part of the shared role sweep: its
//! stopped tickets, role asks, reminders and alerts; posts retain their own threads.
use super::*;
use crate::store::SweepItem;

/// The newest ticket events a stopped ticket's entry lists: a part holds
/// several, so fewer than a run of its own shows.
const STOP_EVENTS: usize = 8;
/// The most of a stop's payload its entry shows.
const STOP_MAX: usize = 2000;

pub(super) fn lead(store: &Store, batch: i64) -> Result<String, BriefError> {
    let handed = match store.handed_why(batch)? {
        Some(why) => format!(
            "A run on a cheaper model handed these up: {}\n",
            plain(&why)
        ),
        None => String::new(),
    };
    Ok(format!(
        "Stopped tickets, role posts, reminders and alerts waiting for you, sweep batch {batch}.\n{handed}\n"
    ))
}

/// The open members of part `batch` that its subject has no room to list
/// whole, in order: they get a further part. The first is always listed, cut
/// when it is larger than the budget alone.
pub(crate) fn sweep_over(
    store: &Store,
    role: &Role,
    batch: i64,
) -> Result<Vec<SweepItem>, BriefError> {
    let mut used = heading("Subject").len() + lead(store, batch)?.len();
    let mut kept = 0;
    let items = store.current_sweep_items(batch)?;
    for item in &items {
        used += entry(store, item)?.len();
        if kept > 0 && used >= role.subject_max_bytes {
            break;
        }
        kept += 1;
    }
    Ok(items.into_iter().skip(kept).collect())
}

pub(super) fn entries(store: &Store, batch: i64) -> Result<Vec<String>, BriefError> {
    store
        .current_sweep_items(batch)?
        .iter()
        .map(|item| entry(store, item))
        .collect()
}

fn entry(store: &Store, item: &SweepItem) -> Result<String, BriefError> {
    match item {
        SweepItem::Reminder(one) => {
            let mut text = reminders::entry(store, one)?;
            // An event reminder shows what it waited for.
            if one.fire_at.is_none()
                && !one.repeat
                && let Some(post) = one.fired_post
            {
                text += &matched(store, post)?;
            }
            Ok(text)
        }
        SweepItem::Fire(post, one) => Ok(reminders::entry(store, one)? + &matched(store, *post)?),
        SweepItem::Post(post) | SweepItem::Alert(post) => alerts::entry(store, *post),
        SweepItem::Stop { seq, ticket, .. } => stop(store, *seq, *ticket),
    }
}

fn stop(store: &Store, seq: i64, ticket: TicketId) -> Result<String, BriefError> {
    let event = store.stop_event(seq)?.ok_or(StoreError::NoParkEvent(seq))?;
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
    let last: String = store
        .last_events(ticket.id, STOP_EVENTS)?
        .iter()
        .map(event_line)
        .collect();
    Ok(format!(
        "### Stopped ticket {} ({}): {}\n\nDone when:\n{}\n\nPark E-{seq}, {}:\n{}\n\n\
         Its last events; `yard events {}` lists all:\n{last}\n",
        ticket.id,
        ticket.repo,
        cut(&ticket.title, TITLE_MAX),
        plain(&done_when),
        when(event.at),
        cut(&event.payload.to_string(), STOP_MAX),
        ticket.id,
    ))
}

fn matched(store: &Store, post: i64) -> Result<String, BriefError> {
    let due = store.post(post)?;
    let rest = due_match(&due.body, due.detail.as_deref().unwrap_or_default());
    Ok(format!(
        "What matched, P-{post}:\n{}\n",
        plain(rest.trim_end())
    ))
}

pub(super) const ASK: &str = "Handle each listed item on its own, and write what you decided about a ticket on that ticket. A stopped ticket: act on its stop as you would in a run of its own: answer, settle or unpark it, move it or close it, or write on the ticket why it stays stopped. A reminder: do what it asks, then `yard commitment done C-<n>`, or `yard commitment drop C-<n> --why <reason>` when it no longer applies; a repeating one stays open, so drop it only to end it. A role post: answer it in its own thread with `yard post --reply-to <post id>`, not in the batch, or use `yard topic pass <post id> --why <reason>` when you have nothing to add. An alert: act on it in its own thread with `yard post --reply-to <alert post id>`; only that reply answers it. A reply does not resolve it: once its cause ends, run `yard resolve <alert post id> --by <role>` on one a role resolves. Stop after the listed items. Told you are on a cheaper model, `yard activation hand-up --only C-<n>`, `t-<n>` (a stopped ticket) or `P-<n>` (a role post, an alert, or one match of a repeating reminder) with `--why <s>` hands up that item alone; do the rest. One left open comes back with a later sweep, at most once after a clean run.";
