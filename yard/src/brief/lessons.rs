//! Lessons and commitments rendered in an activation brief.

use super::*;

/// Part 3, and the ids of the lessons it renders.
#[allow(clippy::type_complexity)]
pub(super) fn always(
    store: &Store,
    name: &str,
    role: &Role,
) -> Result<(Part, Vec<(i64, String)>, String, Vec<i64>), BriefError> {
    let lessons: Vec<Lesson> = store
        .live_lessons(name)?
        .into_iter()
        .filter(Lesson::always)
        .collect();
    let mut sorted = lessons.clone();
    sorted.sort_by_key(|lesson| (lesson.kind, lesson.id));
    // Whole lessons in render order to the budget.
    let head = ALWAYS_HEADING.to_string();
    let mut kept: Vec<Lesson> = Vec::new();
    // When the whole set fits there is no footer to reserve room for.
    let complete = always_part_len(&sorted) <= role.lessons_always_max_bytes;
    for (index, lesson) in sorted.iter().enumerate() {
        if complete {
            kept = sorted.clone();
            break;
        }
        let mut next = kept.clone();
        next.push(lesson.clone());
        let rest = sorted.len() - index - 1;
        let line = match rest {
            0 => String::new(),
            n => always_left_out(n, name),
        };
        if head.len() + render_always(&next).len() + line.len() + 1 > role.lessons_always_max_bytes
        {
            break;
        }
        kept = next;
    }
    let mut text = head;
    if sorted.is_empty() {
        text.push_str("None.\n");
    }
    text.push_str(&render_always(&kept));
    let footer = match sorted.len() - kept.len() {
        0 => String::new(),
        n => always_left_out(n, name),
    };
    text.push_str(&footer);
    text.push('\n');
    let part = Part {
        name: ALWAYS_PART,
        text,
        budget: role.lessons_always_max_bytes,
    };
    Ok((
        part,
        kept.iter()
            .map(|lesson| (lesson.id, lesson.line()))
            .collect(),
        footer,
        sorted[kept.len()..]
            .iter()
            .map(|lesson| lesson.id)
            .collect(),
    ))
}

fn always_left_out(n: usize, role: &str) -> String {
    format!("{n} always lessons left out; `yard lesson list --role {role}`\n")
}

/// The characters of a matched lesson a brief or prompt gives at most.
const SUBJECT_LESSON_CHARS: usize = 300;

/// A matched lesson's text, cut to [`SUBJECT_LESSON_CHARS`] with a mark.
pub(super) fn subject_lesson(text: &str) -> String {
    match text.char_indices().nth(SUBJECT_LESSON_CHARS) {
        None => text.to_string(),
        Some(_) => {
            let first: String = text.chars().take(SUBJECT_LESSON_CHARS - 3).collect();
            format!("{first}...")
        }
    }
}

/// The characters of its text an open commitment off the subject is listed
/// with.
const OTHER_COMMITMENT_CHARS: usize = 80;

/// Whether a commitment is on the subject's ticket or topic.
fn on_subject(commitment: &Commitment, about: &About) -> bool {
    let ticket = about.ticket.is_some()
        && (commitment.ticket == about.ticket || commitment.about_ticket == about.ticket);
    let topic = about
        .thread
        .is_some_and(|id| commitment.trigger.starts_with(&format!("topic:{id}:")));
    ticket || topic
}

/// The commitments of role `name` that are open or fired.
pub(super) fn live_commitments(store: &Store, name: &str) -> Result<Vec<Commitment>, StoreError> {
    let live = [CommitmentState::Open, CommitmentState::Fired];
    store.commitments(Some(name), &live)
}

/// The one line a brief lists a `met` commitment on: what a run's brief
/// carried is read back from its text by this line.
pub(crate) fn met_line(commitment: &Commitment) -> String {
    let text = plain(&commitment.text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "- {} (met, closed by yardd) {}: {text}\n",
        commitment.name(),
        commitment.closed_text.as_deref().unwrap_or_default(),
    )
}

/// The role's open and fired commitments, and the met ones not yet listed.
/// A batch of timed reminders is only about its members, which its subject
/// lists: its brief has the met ones alone here. A focused brief lists the
/// fired ones and those on the subject, and counts the rest.
pub(super) fn commitments(
    store: &Store,
    name: &str,
    role: &Role,
    subject: Subject,
    about: &About,
    context: Context,
) -> Result<Part, BriefError> {
    let mut list = match subject.wake {
        Some(Wake::Reminders | Wake::Sweep) => Vec::new(),
        _ => live_commitments(store, name)?,
    };
    let live = list.len();
    if context == Context::Focused {
        list.retain(|commitment| {
            commitment.state == CommitmentState::Fired || on_subject(commitment, about)
        });
    }
    let elsewhere = match live - list.len() {
        0 => String::new(),
        n => format!(
            "{n} commitments not about this subject left out; `yard commitment list --role {name}`\n"
        ),
    };
    list.sort_by_key(|commitment| {
        (
            commitment.state != CommitmentState::Fired,
            !on_subject(commitment, about),
            commitment.id,
        )
    });
    let mut shortened = false;
    let mut entries: Vec<String> = list
        .iter()
        .map(|commitment| {
            let fired = commitment.state == CommitmentState::Fired;
            if fired || on_subject(commitment, about) {
                return format!(
                    "- {} ({}) when {}: {}\n",
                    commitment.name(),
                    if fired { "fired" } else { "open" },
                    crate::store::shown_trigger(&commitment.trigger),
                    plain(&commitment.text)
                );
            }
            let text = plain(&commitment.text)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let first: String = text.chars().take(OTHER_COMMITMENT_CHARS).collect();
            shortened |= first != text;
            let ticket = match commitment.ticket {
                Some(ticket) => format!(", {ticket}"),
                None => String::new(),
            };
            format!(
                "- {} (open) when {}{ticket}: {first}\n",
                commitment.name(),
                crate::store::shown_trigger(&commitment.trigger),
            )
        })
        .collect();
    // After the fired ones, which are owed: each is told once, so the cut
    // falls on the open ones, which every brief lists, before these.
    let fired = list
        .iter()
        .filter(|commitment| commitment.state == CommitmentState::Fired)
        .count();
    let met: Vec<String> = store.unlisted_met(name)?.iter().map(met_line).collect();
    entries.splice(fired..fired, met);
    let left_out = |n| format!("{n} commitments left out; `yard commitment list --role {name}`\n");
    // The line that says where the whole texts are, which the left-out line
    // says too.
    let full = match shortened {
        true => format!("Full text: `yard commitment list --role {name}`\n"),
        false => String::new(),
    };
    let budget = role.commitments_max_bytes;
    let empty = match elsewhere.is_empty() {
        true => "None.\n",
        false => "None on this subject.\n",
    };
    let (mut part, kept) = fit(
        "Commitments",
        &entries,
        budget.saturating_sub(full.len() + elsewhere.len()),
        empty,
        left_out,
    );
    part.budget = budget;
    if kept == entries.len() && !full.is_empty() {
        // Before the blank line that ends the part.
        part.text.insert_str(part.text.len() - 1, &full);
    }
    part.text.insert_str(part.text.len() - 1, &elsewhere);
    Ok(part)
}

/// The matched lessons of `subject` as part 5 cuts them: the same set, order
/// and cut for the brief and for `yard lesson list --subject`. `rendered` is
/// the subject part as the brief shows it, which a `tool:` scope matches
/// against. The `Matched` it returns counts the part's bytes, heading and
/// left-out line included.
pub(super) fn matched(
    store: &Store,
    name: &str,
    role: &Role,
    subject: Subject,
    rendered: &str,
) -> Result<(Part, Matched), BriefError> {
    let all = store.matched_lessons_in(name, subject, rendered)?.kept;
    let mut shortened = false;
    let entries: Vec<String> = all
        .iter()
        .map(|lesson| {
            let text = subject_lesson(&lesson.text);
            shortened |= text != lesson.text;
            format!("- {}: {text}\n", lesson.name())
        })
        .collect();
    let full = match shortened {
        true => format!("Full text: `yard lesson list --role {name} --subject {subject}`\n"),
        false => String::new(),
    };
    let left_out = |n| {
        format!(
            "{n} matched lessons left out; `yard lesson list --role {name} --subject {subject}`\n"
        )
    };
    let budget = role.lessons_matched_max_bytes;
    let (mut part, kept) = fit(
        "Lessons for this subject",
        &entries,
        budget.saturating_sub(full.len()),
        "None.\n",
        left_out,
    );
    part.budget = budget;
    if kept == entries.len() {
        part.text.insert_str(part.text.len() - 1, &full);
    }
    let mut all = all;
    let left_out = all.split_off(kept);
    let cut = Matched {
        kept: all,
        left_out,
        bytes: part.text.len(),
        budget: part.budget,
    };
    Ok((part, cut))
}

/// What `yard lesson list --role <r> --subject <s>` shows: the lessons the
/// brief of `role` for `subject` carries in part 5 and those its budget cuts.
pub(crate) fn matched_lessons(
    store: &Store,
    name: &str,
    role: &Role,
    subject: Subject,
) -> Result<Matched, BriefError> {
    if subject.kind.own_brief() {
        return Ok(store.matched_lessons(name, subject, role.lessons_matched_max_bytes)?);
    }
    let about = about(store, subject)?;
    let rendered = hold(
        subject_part(
            store,
            name,
            role,
            subject,
            &about,
            Some(None),
            &Owners::default(),
        )?
        .0,
    );
    Ok(matched(store, name, role, subject, &rendered.text)?.1)
}
