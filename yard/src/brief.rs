//! An activation's brief (`docs/design/roles.md`, sections 3 and 6): nine
//! parts assembled from the store, each cut to its budget when rendered,
//! so nothing the store holds can push a brief past `brief_max_bytes`.
//!
//! Between parts 6 and 7a, when there is one, the list of the posts that
//! did not start the role takes its room out of 7a's.
//!
//! Parts 1 to 3 are the stable part: the same bytes for every activation
//! of a role until the preamble, the charter or an `always` lesson changes.
//!
//! Holds: An activation's brief: ten parts, each cut to its budget; parts 1 to
//! 3 the stable part. Fixed-part comparison lives in `brief/fixed.rs`;
//! subject rendering and restoration live in `brief/subject.rs`; triage
//! briefs live in `brief/triage.rs`.
//!
//! Edit it for: `yard activation brief` (`docs/design/roles.md`, sections 3
//! and 6).

mod alerts;
mod decisions;
mod direct;
mod fixed;
mod headlines;
mod lessons;
mod owner;
mod prompts;
mod reminders;
mod status_prep;
mod subject;
mod sweeps;
mod triage;
mod unstarted;

use decisions::decisions;
pub(crate) use decisions::{
    new_repo_decision_lines, repo_decision_lines, role_decision_line, ticket_decision_lines,
    topic_decision_lines,
};
#[allow(unused_imports)] // Preserve the existing rendering path.
pub(crate) use decisions::{repo_entry, shown_decision_posts};
use fixed::ALWAYS_PART;
use headlines::{Since, first_and_newest, headlines};
pub(crate) use headlines::{delivered_post_revisions, shown_posts, write_line};
pub(crate) use lessons::matched_lessons;
pub(crate) use lessons::met_line;
use lessons::{always, commitments, live_commitments, matched};
pub(crate) use owner::Owners;
pub(crate) use prompts::met_part;
pub(crate) use prompts::{Resuming, resume_prompt_shown, stopped_prompt, unsettled_prompt};
pub(crate) use reminders::reminders_over;
use subject::{restore_subject, returning, subject_part};
pub(crate) use sweeps::sweep_over;
#[cfg(test)]
use triage::role_entries;
#[allow(unused_imports)] // Keep the existing crate-visible paths for triage inputs.
pub(crate) use triage::{RoleLine, TRIAGE_FILE, Triage, role_lines, triage_for};
use triage::{triage_ask, triage_note, triage_subject};
pub(crate) use unstarted::UNSTARTED_PART;

use crate::config::authority::AUTHORITY_TITLE;
use crate::config::{ASK_MAX_BYTES, PREAMBLE_MAX_BYTES, Role};
use crate::store::{
    ALWAYS_HEADING, Commitment, CommitmentState, Decision, DecisionKind, Lesson, Matched,
    OwnerAnswer, Post, PostKind, RepoDecision, Store, StoreError, Subject, SubjectKind, Wake,
    always_part_len, render_always,
};
use crate::types::{TicketId, Timestamp};

/// Part 1's file, in the briefs dir.
pub(crate) const PREAMBLE_FILE: &str = "activation.md";
/// Part 1's heading.
pub(crate) const PREAMBLE_HEADING: &str = "How an activation works";

/// Same-ticket decisions shown at most, then those on joined tickets.
const SAME_TICKET_CAP: usize = 10;
const JOINED_CAP: usize = 5;
/// A decision entry is cut at this many bytes.
const DECISION_ENTRY_MAX: usize = 400;
/// A parked ticket's title is cut at this many bytes, so it cannot push the
/// park report out of the subject.
const TITLE_MAX: usize = 200;
/// The ticket events a `park` subject lists.
const EVENTS_CAP: usize = 40;
/// The least of an entry a cut piece shows: enough for its id.
const ENTRY_MIN: usize = 10;
/// The role's activations part 8 lists.
const ACTIVATIONS_CAP: usize = 10;
/// A headline, and a line for a post that is not the role's business,
/// shows this many bytes of its text (section 10, Headlines).
const HEADLINE_TEXT_MAX: usize = 150;
/// A correction shows this many bytes of the correcting decision.
const CORRECTION_MAX: usize = 400;
/// The part of the full brief and of a boundary prompt that holds the
/// headlines.
pub(crate) const HEADLINES: &str = "What your other sessions wrote";
pub(crate) use crate::values::text::FIXED_CLOSE;
/// The lines the fixed part sits between, at a session's start and after
/// each compaction (section 10, Two kinds of state).
pub(crate) use crate::values::text::FIXED_OPEN;
/// The subject header `restore` puts in place of part 6 (section 10).
pub(crate) const SUBJECT_HEADER_MAX: usize = 4000;
/// What `yard activation compact-note` prints: the harness's instruction
/// for the summary (section 10, After a compaction).
pub(crate) const COMPACT_NOTE: &str = "When you summarise this session: leave out everything between \
the lines <yard-fixed> and </yard-fixed>, which is put back whole after the compaction. Keep the \
id of every record named (P-, D-, J-, C-, L-, E-, A- and S- ids, and ticket ids). Keep every \
item the session said it is holding.\n";

#[derive(Debug, thiserror::Error)]
pub(crate) enum BriefError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("an improve or status subject has its own brief (tickets R8, t-1181)")]
    Improve,
    #[error("briefs/activation.md is {0} bytes with its heading, more than {PREAMBLE_MAX_BYTES}")]
    Preamble(usize),
    #[error("the charter is {size} bytes with its heading, more than charter_max_bytes {max}")]
    Charter { size: usize, max: usize },
    #[error(
        "the authority file is {size} bytes with its heading, more than authority_max_bytes {max}"
    )]
    Authority { size: usize, max: usize },
    #[error(
        "briefs/triage.md is {size} bytes, more than half of the triage role's \
         subject_max_bytes {max}"
    )]
    TriageText { size: usize, max: usize },
    #[error(
        "the roles' lines are {size} bytes without their charters, more than the {max} bytes \
         the triage role's subject_max_bytes leaves for them"
    )]
    TriageRoles { size: usize, max: usize },
    #[error(
        "the pieces of work and the owner's threads are {size} bytes at one line each, more \
         than the {max} bytes the triage role's subject_max_bytes leaves for them"
    )]
    TriageLists { size: usize, max: usize },
}

/// One rendered part: its heading and body, within `budget` bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Part {
    pub(crate) name: &'static str,
    pub(crate) text: String,
    pub(crate) budget: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Brief {
    /// The skills the brief's text includes (`with_thread_skills`).
    pub skills_given: crate::store::HeldSkills,
    pub(crate) parts: Vec<Part>,
    /// The bytes of parts 1 to 3.
    pub(crate) stable_bytes: usize,
    /// End of the common system prompt, when shorter than the tracked fixed part.
    pub(crate) cache_bytes: Option<usize>,
    /// The matched lessons rendered, and those the budget cut.
    pub(crate) lessons_applied: Vec<i64>,
    pub(crate) lessons_left_out: Vec<i64>,
    /// The `always` lessons rendered in part 3.
    pub(crate) lessons_always: Vec<i64>,
    /// Each of those by id, with its line as part 3 renders it: what a
    /// session's record of the fixed part hashes lesson by lesson.
    pub(crate) always_lines: Vec<(i64, String)>,
    /// Part 3's left-out line ("" when every always lesson fit), and the
    /// ids of the always lessons the budget cut.
    pub(crate) always_footer: String,
    pub(crate) always_cut: Vec<i64>,
    /// The posts the subject part shows, each by its entry's `### P-<id>`
    /// head: what the role picks up with this brief (console-api.md,
    /// ticket 23).
    pub(crate) posts: Vec<i64>,
    /// The newest ticket event the subject part lists, for a park: what a
    /// session started on this brief has been shown of the ticket's events.
    pub(crate) shown_event: Option<i64>,
    /// The owner's posts given after the text as messages of their own
    /// (roles.md section 10, "The owner's words").
    pub(crate) owners: Owners,
}

impl Brief {
    pub(crate) fn text(&self) -> String {
        self.parts.iter().map(|part| part.text.as_str()).collect()
    }

    /// The brief as a session gets it: the fixed part, parts 1 to 3,
    /// between [`FIXED_OPEN`] and [`FIXED_CLOSE`], then the rest.
    pub(crate) fn framed(&self) -> String {
        let text = self.text();
        if let Some(end) = self.cache_bytes {
            format!(
                "{FIXED_OPEN}{}{FIXED_CLOSE}{FIXED_OPEN}{}{FIXED_CLOSE}{}",
                &text[..end],
                &text[end..self.stable_bytes],
                &text[self.stable_bytes..]
            )
        } else {
            format!(
                "{FIXED_OPEN}{}{FIXED_CLOSE}{}",
                &text[..self.stable_bytes],
                &text[self.stable_bytes..]
            )
        }
    }
}

/// Parts 1 to 3, the fixed part, with what part 3 records of its lessons.
struct Fixed {
    parts: Vec<Part>,
    always_lines: Vec<(i64, String)>,
    always_footer: String,
    always_cut: Vec<i64>,
}

fn fixed(
    store: &Store,
    name: &str,
    role: &Role,
    preamble: &str,
    authority: &str,
    charter: &str,
) -> Result<Fixed, BriefError> {
    let preamble_part = whole(PREAMBLE_HEADING, preamble, PREAMBLE_MAX_BYTES);
    if preamble_part.text.len() > PREAMBLE_MAX_BYTES + crate::briefs::PATH_MAX_BYTES {
        return Err(BriefError::Preamble(preamble_part.text.len()));
    }
    let authority_part = whole(AUTHORITY_TITLE, authority, role.authority_max_bytes);
    if authority_part.text.len() > role.authority_max_bytes {
        return Err(BriefError::Authority {
            size: authority_part.text.len(),
            max: role.authority_max_bytes,
        });
    }
    let charter_part = whole("Charter", charter, role.charter_max_bytes);
    if charter_part.text.len() > role.charter_max_bytes {
        return Err(BriefError::Charter {
            size: charter_part.text.len(),
            max: role.charter_max_bytes,
        });
    }
    let (always_part, always_lines, always_footer, always_cut) = always(store, name, role)?;
    Ok(Fixed {
        parts: vec![
            preamble_part,
            authority_part,
            charter_part,
            hold(always_part),
        ],
        always_lines,
        always_footer,
        always_cut,
    })
}

/// The fixed part alone, between its two lines: byte for byte what leads a
/// subject brief of the role now ([`Brief::framed`]).
pub(crate) fn framed_fixed(
    store: &Store,
    name: &str,
    role: &Role,
    preamble: &str,
    authority: &str,
    charter: &str,
) -> Result<String, BriefError> {
    let text: String = fixed(store, name, role, preamble, authority, charter)?
        .parts
        .into_iter()
        .map(|part| part.text)
        .collect();
    Ok(format!("{FIXED_OPEN}{text}{FIXED_CLOSE}"))
}

/// The shared system frame, with no member-specific charter or lessons.
pub(crate) fn framed_shared_fixed(
    store: &Store,
    name: &str,
    role: &Role,
    preamble: &str,
    authority: &str,
    charter: &str,
    shared: &str,
) -> Result<String, BriefError> {
    let fixed = fixed(store, name, role, preamble, authority, charter)?;
    Ok(format!(
        "{FIXED_OPEN}{}{}{shared}{FIXED_CLOSE}",
        fixed.parts[0].text, fixed.parts[1].text
    ))
}

/// The display names of the configured roles, each as its id and its name,
/// in config order. A role with no name, or no longer configured, is not
/// listed (console-api.md, Display names).
pub(crate) fn role_names(
    store: &Store,
    config: &crate::config::Config,
) -> Result<Vec<(String, String)>, StoreError> {
    let names = store.role_names()?;
    Ok(config
        .role_names()
        .into_iter()
        .filter_map(|id| names.get(id).map(|name| (id.to_string(), name.clone())))
        .collect())
}

/// What the subject is about, read once.
struct About {
    ticket: Option<TicketId>,
    /// The topic root, for a topic subject.
    topic: Option<i64>,
    /// The root of the thread the subject's posts are in, if it has one.
    thread: Option<i64>,
    repo: Option<String>,
    /// The subject is a post or thread `yardd` opened as an alert.
    alert: bool,
}

/// How much of the role's other business a brief gives (roles.md section 3).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Context {
    /// A park, post or thread: what touches the subject, and a count of the
    /// rest.
    Focused,
    /// A triage pass or an alert post: everything.
    Whole,
    /// Every other subject.
    Usual,
}

/// Build the brief `role` would get for `subject`. `preamble` is
/// `briefs/activation.md`, `authority` the authority file and `charter` the
/// role's charter; `triage` is what a triage brief adds. Reads only.
#[allow(clippy::too_many_arguments)] // the fixed texts are read by the caller, fresh each brief
pub(crate) fn build(
    store: &Store,
    name: &str,
    role: &Role,
    subject: Subject,
    preamble: &str,
    authority: &str,
    charter: &str,
    triage: &Triage,
) -> Result<Brief, BriefError> {
    build_carrying(
        store,
        name,
        role,
        subject,
        preamble,
        authority,
        charter,
        triage,
        None,
        Owners::fresh(store, name, subject)?,
        store.write_seq()?,
        // A preview on a stand-up's topic is of the role's turn there.
        true,
    )
}

/// [`build`] for an activation whose session is handed off `carried`'s final
/// text whole (roles.md section 10): the returning-subject block leaves that
/// activation's final text out, so it is not sent twice. `None` leaves
/// nothing out. `owners` says which owner posts are given as messages of
/// their own; the default gives none, each whole in the subject part.
/// `read_at` is the write sequence number the prompt will record as its
/// session's `shown_seq`, taken before anything was read: no "For your
/// information" post after it is listed, since the next prompt lists it.
/// `turn` is whether it is for a stand-up's run, whose session on the topic
/// is not an ordinary run's.
#[allow(clippy::too_many_arguments)] // the fixed texts are read by the caller, fresh each brief
pub(crate) fn build_carrying(
    store: &Store,
    name: &str,
    role: &Role,
    subject: Subject,
    preamble: &str,
    authority: &str,
    charter: &str,
    triage: &Triage,
    carried: Option<i64>,
    owners: Owners,
    read_at: i64,
    turn: bool,
) -> Result<Brief, BriefError> {
    if subject.kind.own_brief() {
        return Err(BriefError::Improve);
    }
    let about = about(store, subject)?;
    let note = triage_note(store, name, subject)?;
    let context = match subject.kind {
        _ if note.is_some() || about.alert => Context::Whole,
        SubjectKind::Park | SubjectKind::Post | SubjectKind::Topic => Context::Focused,
        _ => Context::Usual,
    };
    let Fixed {
        mut parts,
        always_lines,
        always_footer,
        always_cut,
    } = fixed(store, name, role, preamble, authority, charter)?;
    let lessons_always = always_lines.iter().map(|(id, _)| *id).collect();
    let stable_bytes = parts.iter().map(|part| part.text.len()).sum();
    parts.push(hold(commitments(
        store, name, role, subject, &about, context,
    )?));
    // The subject first: a `tool:` lesson matches the subject as rendered.
    let mut shown_event = None;
    let subject_part = hold(match &note {
        Some(note) => triage_subject(store, name, role, subject, note, triage, carried, &owners)?,
        None => {
            let (part, shown) =
                subject_part(store, name, role, subject, &about, Some(carried), &owners)?;
            shown_event = shown;
            part
        }
    });
    let mut posts = shown_posts(&subject_part.text);
    for message in &owners.below {
        if !posts.contains(&message.post) {
            posts.push(message.post);
        }
    }
    // A `tool:` lesson matches the owner's words wherever they are given.
    let about_text = subject_part.text.clone() + &owners.texts().join("\n");
    let (lessons, cut) = matched(store, name, role, subject, &about_text)?;
    let ids = |lessons: &[Lesson]| lessons.iter().map(|lesson| lesson.id).collect();
    let (applied, left_out) = (ids(&cut.kept), ids(&cut.left_out));
    parts.push(hold(lessons));
    parts.push(subject_part);
    parts.push(hold(decisions(store, name, role, &about, None, &owners)?));
    // The session the subject has, if any yet: its own writes are no
    // headlines, and its journal lines are listed again below.
    let session = store.find_session(name, subject, about.ticket, turn)?;
    // What the parts above give, which the headlines do not repeat.
    let mut given: String = parts.iter().map(|part| part.text.as_str()).collect();
    // A reminder batch lists its members in its subject and names no other
    // live reminder, one the role lately added included.
    let skip = match subject.wake {
        Some(Wake::Reminders | Wake::Sweep) => live_commitments(store, name)?
            .iter()
            .map(|commitment| commitment.name())
            .collect(),
        _ => std::collections::BTreeSet::new(),
    };
    // The posts that did not start the role take their room out of the
    // headlines' (D-1464-1), and are not listed beside themselves.
    let mut rendered = posts.clone();
    rendered.extend(owners.texts().iter().flat_map(|text| shown_posts(text)));
    let unstarted = unstarted::part(store, name, role, subject, &rendered, read_at)?;
    let room = role.headlines_max_bytes - unstarted.as_ref().map_or(0, |part| part.text.len());
    given.extend(unstarted.iter().map(|part| part.text.as_str()));
    given.push_str(&owners.texts().join("\n"));
    parts.extend(unstarted);
    parts.push(hold(headlines(
        store,
        name,
        room,
        &about,
        session.as_ref().map(|session| session.id),
        None,
        &skip,
        &given,
    )?));
    let key = match &session {
        Some(session) => Some(session.key.clone()),
        None => crate::store::session_of(about.ticket, subject.kind, subject.id),
    };
    let touching = (context == Context::Focused).then_some(&about);
    parts.push(hold(journal(store, name, role, key.as_deref(), touching)?));
    let narrowed = about.ticket.filter(|_| context != Context::Whole);
    parts.push(hold(factory(store, name, role, narrowed)?));
    let kept = kept_helpers(store, name, subject)?;
    parts.push(match note {
        Some(_) => triage_ask(subject, &kept),
        None => {
            let repeating = subject.kind == SubjectKind::Due
                && match (subject.wake, subject.id) {
                    (Some(Wake::Fire), _) => true,
                    (None, Some(id)) => store.commitment(id)?.repeat,
                    _ => false,
                };
            ask(subject, &about, repeating, &kept)
        }
    });
    Ok(Brief {
        parts,
        stable_bytes,
        cache_bytes: None,
        lessons_applied: applied,
        lessons_left_out: left_out,
        lessons_always,
        always_lines,
        always_footer,
        always_cut,
        posts,
        shown_event,
        owners,
        skills_given: Default::default(),
    })
}

/// The roots of the threads whose skills a run on `subject` is given: its
/// subject's thread, or each of its batch's alerts', shown or left out.
pub(crate) fn skill_threads(store: &Store, subject: Subject) -> Result<Vec<i64>, BriefError> {
    if subject.kind != SubjectKind::Alerts {
        return Ok(prompts::thread_of(store, subject)?.into_iter().collect());
    }
    store
        .current_alert_batch_members(subject.id.unwrap_or_default())?
        .into_iter()
        .map(|id| {
            let post = store.post(id)?;
            Ok(post.topic.unwrap_or(post.id))
        })
        .collect()
}

/// `brief` with every skill of its threads as a part of its own after the
/// fixed part, for a conversation that starts from it.
pub(crate) fn with_thread_skills(
    store: &Store,
    subject: Subject,
    mut brief: Brief,
) -> Result<Brief, BriefError> {
    let roots = skill_threads(store, subject)?;
    let due = store.skills_due(&roots, &Default::default())?;
    let skills = due.text;
    brief.skills_given = due.given;
    if skills.is_empty() {
        return Ok(brief);
    }
    let mut bytes = 0;
    let at = brief
        .parts
        .iter()
        .position(|part| {
            let after = bytes >= brief.stable_bytes;
            bytes += part.text.len();
            after
        })
        .unwrap_or(brief.parts.len());
    brief.parts.insert(
        at,
        Part {
            name: "Skills",
            budget: skills.len(),
            text: skills,
        },
    );
    Ok(brief)
}

/// What `yard activation restore` prints after a compaction (section 10,
/// After a compaction): `brief`, built now for `subject`, framed, with a
/// subject header in place of part 6, then the subject's newest posts,
/// whole, within `restore_posts_max_bytes`. The header is the ticket's id,
/// title, state and done-when list, or a topic's root post, within
/// [`SUBJECT_HEADER_MAX`] bytes with the command for the rest; a subject
/// with neither has its part 6 cut to that size.
pub(crate) fn restore(
    store: &Store,
    role: &Role,
    brief: &Brief,
    subject: Subject,
) -> Result<String, BriefError> {
    // The self-improvement run and a status note have no subject part:
    // the brief as built now is what is put back.
    if subject.kind.own_brief() {
        return Ok(brief.framed());
    }
    let about = about(store, subject)?;
    let part = restore_subject(store, role, brief, subject, &about)?;
    let mut brief = brief.clone();
    // Restore the complete tracked state inside the summary-exclusion frame.
    brief.cache_bytes = None;
    if let Some(slot) = brief.parts.iter_mut().find(|part| part.name == "Subject") {
        *slot = part;
    }
    Ok(brief.framed())
}

/// One ticket event as a subject part lists it.
fn event_line(event: &crate::store::EventRow) -> String {
    format!(
        "- E-{} {} {}: {}\n",
        event.seq,
        when(event.at),
        event.name,
        cut(&event.payload.to_string(), 200)
    )
}

/// The first `max` bytes of `text`, at a character boundary, uncut by any
/// mark.
fn first_bytes(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// `text` with each line that opens `### P-` marked with a backslash, and
/// each that opens `<yard-fixed>` or `</yard-fixed>` (after any spaces)
/// with that marker written `\<yard-fixed\>`, so text written outside the
/// team (a post body, a ticket's text, an activation's final text) cannot
/// pass for the head of a post entry, which [`shown_posts`] counts a post
/// as shown by alone, nor for a line the fixed part sits between, which
/// [`COMPACT_NOTE`] tells the summariser to leave out what is between.
pub(crate) use crate::values::text::plain;

/// `part` cut to its budget at a character boundary, whatever its text
/// holds: the brief's cap is hard. Config load keeps every budget above
/// what a part's heading and left-out lines need, so this cuts nothing in
/// practice.
pub(crate) fn hold(mut part: Part) -> Part {
    if part.text.len() > part.budget {
        let mut end = part.budget;
        while !part.text.is_char_boundary(end) {
            end -= 1;
        }
        part.text.truncate(end);
    }
    part
}

fn about(store: &Store, subject: Subject) -> Result<About, BriefError> {
    let id = subject.id.unwrap_or_default();
    let (ticket, topic, post_repo) = match subject.kind {
        SubjectKind::Topic => {
            let topic = store.topic(id)?;
            (topic.root.ticket, Some(topic.root.id), None)
        }
        SubjectKind::Post => {
            let post = store.post(id)?;
            let repo = post.decision.and_then(|reach| reach.repo);
            (post.ticket, None, repo)
        }
        SubjectKind::Park => (Some(park_event(store, id)?.ticket), None, None),
        SubjectKind::Due => (store.subject_ticket(subject)?, None, None),
        SubjectKind::Alerts => (None, None, None),
        SubjectKind::StatusPrep => (None, None, Some(store.status_prep(id)?.repo)),
        SubjectKind::Improve | SubjectKind::Status => return Err(BriefError::Improve),
    };
    let repo = match ticket {
        Some(ticket) => Some(store.ticket(ticket)?.repo),
        None => post_repo,
    };
    Ok(About {
        ticket,
        topic,
        thread: prompts::thread_of(store, subject)?,
        repo,
        alert: match (subject.kind, subject.id) {
            (SubjectKind::Post, Some(id)) => store.post(id)?.kind == PostKind::Alert,
            (SubjectKind::Topic, Some(id)) => store.topic(id)?.root.kind == PostKind::Alert,
            _ => false,
        },
    })
}

pub(crate) fn park_event(store: &Store, seq: i64) -> Result<crate::store::EventRow, BriefError> {
    store
        .event_at(seq)?
        .filter(|event| crate::store::is_stop_event(&event.name))
        .ok_or_else(|| StoreError::NoParkEvent(seq).into())
}

pub(crate) use crate::values::text::heading;

/// A fixed text part: the heading and the text, cut at `budget` only by
/// the caller's check.
pub(crate) fn whole(name: &'static str, body: &str, budget: usize) -> Part {
    let mut text = heading(name);
    text.push_str(body.trim_end());
    text.push_str("\n\n");
    Part { name, text, budget }
}

/// Entries kept whole, in order, while they and the left-out line for the
/// rest fit `budget` bytes with the heading. Returns the text and how many
/// entries were kept.
pub(crate) fn fit(
    name: &'static str,
    entries: &[String],
    budget: usize,
    empty: &str,
    left_out: impl Fn(usize) -> String,
) -> (Part, usize) {
    let head = heading(name);
    let total: usize = entries.iter().map(String::len).sum();
    let mut kept = entries.len();
    if head.len() + total + 1 > budget {
        let mut used = head.len() + 1;
        kept = 0;
        for entry in entries {
            let line = left_out(entries.len() - kept - 1);
            if used + entry.len() + line.len() > budget {
                break;
            }
            used += entry.len();
            kept += 1;
        }
    }
    let mut text = head;
    if entries.is_empty() {
        text.push_str(empty);
    }
    for entry in &entries[..kept] {
        text.push_str(entry);
    }
    if kept < entries.len() {
        text.push_str(&left_out(entries.len() - kept));
    }
    text.push('\n');
    (Part { name, text, budget }, kept)
}

/// `text` cut to at most `max` bytes at a character boundary, marked when
/// cut.
pub(crate) use crate::values::text::cut;

pub(crate) use crate::values::text::when;

pub(crate) fn post_head(post: &Post, revision: i64, mark: &str) -> String {
    format!(
        "### P-{} {} from {} to {}, {}{mark} [revision {revision}]",
        post.id,
        post.kind.word(),
        post.sender,
        post.addressee_shown(),
        when(post.at),
    )
}

/// `post` as yard's text shows it: its head, then its words, or what stands
/// for them when `owners` gives them in a message of their own.
fn post_entry(post: &Post, new_since: Option<Timestamp>, owners: &Owners) -> String {
    let new = match new_since {
        Some(since) if post.at > since => " (new)",
        _ => "",
    };
    let words = match owners.stand_in(post.id) {
        Some(line) => line.to_string(),
        None => plain(post.brief_body().trim_end()),
    };
    format!("{}\n{words}\n\n", post_head(post, post.revision, new))
}

pub(crate) fn post_headline_head(post: &Post, revision: i64, age: &str) -> String {
    format!(
        "- P-{} {} from {} to {}, {age} ago [revision {revision}]: ",
        post.id,
        post.kind.word(),
        post.sender,
        post.addressee_shown()
    )
}

/// An entry ending in a blank line, cut to `max` bytes when it is longer.
/// Empty when `max` cannot hold the cut mark and `ENTRY_MIN` bytes of the
/// entry, so it never passes `max` and a piece shown names its entry.
fn cut_entry(entry: &str, max: usize) -> String {
    if entry.len() <= max {
        return entry.to_string();
    }
    if max < ENTRY_MIN + " [cut]\n\n".len() {
        return String::new();
    }
    format!("{}\n\n", cut(entry.trim_end(), max.saturating_sub(2)))
}

/// One journal line as a brief shows it: its id, the activation and
/// session that lead to its source, its age, and its text on one line.
fn journal_entry(line: &crate::store::JournalLine, now: Timestamp) -> String {
    format!(
        "- {}{}, {} ago: {}\n",
        line.name(),
        line.source(),
        crate::store::age_words(now.0 - line.at.0),
        crate::cli::escape(&line.text)
    )
}

/// Whether a journal line touches the subject: written on its ticket, thread
/// or session, or naming its ticket.
fn touches(line: &crate::store::JournalLine, about: &About, session: Option<&str>) -> bool {
    let ticket = about.ticket.is_some_and(|ticket| {
        line.ticket == Some(ticket) || crate::store::whole_word(&line.text, &ticket.to_string())
    });
    let topic = about.thread.is_some() && line.topic == about.thread;
    ticket || topic || (session.is_some() && line.session_id.as_deref() == session)
}

/// The journal part (section 10): the role's newest open lines, whole,
/// within `journal_max_bytes`, heading included; then the newest open lines
/// written on `session` that the first list left out, within
/// `journal_session_max_bytes`, which also holds the left-out line. With
/// `touching`, only the lines that touch that subject are listed; the
/// left-out line counts the rest too.
fn journal(
    store: &Store,
    name: &str,
    role: &Role,
    session: Option<&str>,
    touching: Option<&About>,
) -> Result<Part, BriefError> {
    let part = "Your journal";
    let now = store.now();
    let lines = store.open_journal(name)?;
    let mut text = heading(part);
    if lines.is_empty() {
        text.push_str("None.\n\n");
        return Ok(Part {
            name: part,
            text,
            budget: role.journal_max_bytes + role.journal_session_max_bytes,
        });
    }
    let mut shown = vec![false; lines.len()];
    let listed = |line| touching.is_none_or(|about| touches(line, about, session));
    for (index, line) in lines.iter().enumerate() {
        if !listed(line) {
            continue;
        }
        let entry = journal_entry(line, now);
        if text.len() + entry.len() > role.journal_max_bytes {
            break;
        }
        text.push_str(&entry);
        shown[index] = true;
    }
    let left_out = |n: usize| match n {
        0 => String::new(),
        n => format!("{n} lines left out; `yard journal list --role {name}`\n"),
    };
    // The left-out line, at its longest, is reserved before any line of
    // the session's own list.
    let reserve = left_out(lines.len()).len();
    let room = role.journal_session_max_bytes.saturating_sub(reserve + 1);
    if let Some(session) = session {
        let head = "### Also on this session\n";
        let mut own = String::new();
        for (index, line) in lines.iter().enumerate() {
            if shown[index] || line.session_id.as_deref() != Some(session) {
                continue;
            }
            let entry = journal_entry(line, now);
            if head.len() + own.len() + entry.len() > room {
                break;
            }
            own.push_str(&entry);
            shown[index] = true;
        }
        if !own.is_empty() {
            text.push_str(head);
            text.push_str(&own);
        }
    }
    text.push_str(&left_out(shown.iter().filter(|shown| !**shown).count()));
    text.push('\n');
    Ok(Part {
        name: part,
        text,
        budget: role.journal_max_bytes + role.journal_session_max_bytes,
    })
}

/// The factory part, narrowed to `ticket` when the brief is about one.
fn factory(
    store: &Store,
    name: &str,
    role: &Role,
    ticket: Option<TicketId>,
) -> Result<Part, BriefError> {
    let mut lines: Vec<String> = store
        .factory_lines(ticket)?
        .into_iter()
        .map(|line| format!("- {line}\n"))
        .collect();
    // With a ticket the last line counts what the part leaves out: it keeps
    // its room whatever the budget cuts.
    let counts = ticket.and_then(|_| lines.pop()).unwrap_or_default();
    for activation in store
        .earlier_activations(name, None, None)?
        .iter()
        .take(ACTIVATIONS_CAP)
        .filter(|activation| ticket.is_none() || activation.ticket == ticket)
    {
        lines.push(format!(
            "- activation A-{} on {}: {}\n",
            activation.id, activation.subject, activation.end_reason
        ));
    }
    let left_out = |n| format!("{n} lines left out; `yard status`\n");
    let empty = match counts.is_empty() {
        true => "Nothing running or parked.\n",
        false => "",
    };
    let (mut part, _) = fit(
        "The factory now",
        &lines,
        role.factory_max_bytes.saturating_sub(counts.len()),
        empty,
        left_out,
    );
    // Before the blank line that ends the part.
    part.text.insert_str(part.text.len() - 1, &counts);
    part.budget = role.factory_max_bytes;
    Ok(part)
}

/// What the ask says of the kept helper jobs `role` started for `subject`
/// (`yard job run --keep`) and has not read, at most
/// [`crate::store::KEPT_NAMED`]; empty with none. The ones this activation
/// was started for lead ([`Store::kept_for`]), so they are all named.
fn kept_helpers(store: &Store, role: &str, subject: Subject) -> Result<String, BriefError> {
    let mut helpers = store.kept_for(role, subject)?;
    helpers.truncate(crate::store::KEPT_NAMED);
    let (ended, running): (Vec<_>, Vec<_>) =
        helpers.iter().partition(|helper| helper.state.is_some());
    let mut parts = Vec::new();
    if !ended.is_empty() {
        let waits: Vec<String> = ended
            .iter()
            .map(|helper| format!("`yard job wait {}`", helper.id.0))
            .collect();
        parts.push(format!(
            "Your kept helper job for this has ended, read it: {} (files: `yard job output <id>`).",
            waits.join(", ")
        ));
    }
    if !running.is_empty() {
        let ids: Vec<String> = running
            .iter()
            .map(|helper| format!("job {}", helper.id.0))
            .collect();
        parts.push(format!(
            "Still running for this, its end starts you here again: {}.",
            ids.join(", ")
        ));
    }
    Ok(parts.join("\n"))
}

fn ask(subject: Subject, about: &About, repeating: bool, kept: &str) -> Part {
    let id = subject.id.unwrap_or_default();
    let ticket = about
        .ticket
        .map_or(String::new(), |ticket| format!(" on {ticket}"));
    let body = match subject.kind {
        SubjectKind::Topic => format!(
            "Settle topic P-{id}{ticket}: post the reply, answer or decision it needs, \
             or end your activation with `yard activation end --settled --why <line>`. Stop once you have ended it or the other party owes the next post."
        ),
        SubjectKind::Post => format!(
            "Act on post P-{id}{ticket} and any later posts shown in its thread: answer it, ratify or object to the decision, or \
             reply to the note. Stop once you have posted."
        ),
        SubjectKind::Park => format!(
            "Settle the park E-{id}{ticket}: answer, settle or unpark it, or post why it stays \
             parked. Stop once it runs again or you wait on someone."
        ),
        // A repeating commitment stays open through its fires: `done` is
        // refused, and a clean exit settles the fire.
        SubjectKind::Due if subject.wake == Some(Wake::Sweep) => sweeps::ASK.to_string(),
        SubjectKind::Due if subject.wake == Some(Wake::Reminders) => reminders::ASK.to_string(),
        SubjectKind::Due if repeating => format!(
            "A repeating commitment of yours fired ({}){ticket}: do what its `due` post asks. \
             Stop once you have acted, or when it needs nothing: a clean exit settles this fire \
             and the commitment stays open. To end the commitment run \
             `yard commitment drop C-<n> --why <reason>`, with the C-<n> in the post; \
             `yard commitment done` is refused for it.",
            subject.written_id().unwrap_or_default()
        ),
        SubjectKind::Due if subject.wake.is_some() => format!(
            "A `wake_on` trigger of yours matched {}{ticket}: do what your charter asks of it. \
             Stop once you have acted, or when it needs nothing; a reaction report asks no reply.",
            subject.written_id().unwrap_or_default()
        ),
        SubjectKind::Due => format!(
            "Do what C-{id} asks{ticket}, then run `yard commitment done C-{id}`, or \
             `yard commitment drop C-{id} --why <reason>` when it no longer applies."
        ),
        SubjectKind::Alerts => alerts::ASK.to_string(),
        SubjectKind::StatusPrep => status_prep::ASK.to_string(),
        SubjectKind::Improve | SubjectKind::Status => String::new(),
    };
    let body = match kept {
        "" => body,
        kept => format!("{body}\n\n{kept}"),
    };
    let mut part = whole("The ask", &body, ASK_MAX_BYTES);
    part.text = format!("{}\n", part.text.trim_end());
    part
}

/// What a due post holds from its `trigger:` line on: the trigger and what
/// matched. The post is fitted to the template, so its body may hold the
/// trigger and its detail the match, or the other way, and a line shown cut
/// is whole in the detail: the lines are put back together, each cut one
/// replaced by its whole, and the commitment's own lines before the trigger
/// left out.
fn due_match(body: &str, detail: &str) -> String {
    let mut lines: Vec<String> = body
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(str::to_string)
        .collect();
    let mut extra: Vec<&str> = detail
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    for line in &mut lines {
        let Some(stem) = line.strip_suffix('…') else {
            continue;
        };
        let stem = stem.to_string();
        if let Some(at) = extra.iter().position(|more| more.starts_with(&stem)) {
            *line = extra.remove(at).to_string();
        }
    }
    // The headline is the first line; the rest is the commitment's text, the
    // trigger and the match.
    let mut all: Vec<String> = lines.into_iter().skip(1).collect();
    all.extend(extra.into_iter().map(str::to_string));
    match all.iter().rposition(|line| line.starts_with("trigger: ")) {
        Some(at) => all[at..].join("\n"),
        None => all.join("\n"),
    }
}

#[cfg(test)]
mod tests;
