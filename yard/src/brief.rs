//! An activation's brief (`docs/design/roles.md`, sections 3 and 6): nine
//! parts assembled from the store, each cut to its budget when rendered,
//! so nothing the store holds can push a brief past `brief_max_bytes`.
//!
//! Parts 1 to 3 are the stable part: the same bytes for every activation
//! of a role until the preamble, the charter or an `always` lesson changes.
//!
//! Holds: An activation's brief: ten parts, each cut to its budget; parts 1 to
//! 3 the stable part.
//!
//! Edit it for: `yard activation brief` (`docs/design/roles.md`, sections 3
//! and 6).

mod alerts;

use crate::config::authority::AUTHORITY_TITLE;
use crate::config::{ASK_MAX_BYTES, PREAMBLE_MAX_BYTES, Role};
use crate::store::{
    ALWAYS_HEADING, Commitment, CommitmentState, Decision, DecisionKind, EarlierActivation, Lesson,
    Matched, OwnerAnswer, Post, RepoDecision, Store, StoreError, Subject, SubjectKind, Wake,
    always_part_len, render_always,
};
use crate::types::{TicketId, Timestamp};

/// Part 1's file, in the briefs dir.
pub const PREAMBLE_FILE: &str = "activation.md";

/// What a triage brief says to do (console-api.md ticket 16), in the briefs
/// dir; shown in its subject part.
pub const TRIAGE_FILE: &str = "triage.md";
/// A charter's line in a triage brief is cut at this many bytes.
const CHARTER_LINE_MAX: usize = 200;
/// A thread's title in a triage brief is cut at this many bytes, and at
/// the second when the room is short.
const TITLE_LINE_MAX: usize = 140;
const SHORT_TITLE_MAX: usize = 40;

/// Same-ticket decisions shown at most, then those on joined tickets.
const SAME_TICKET_CAP: usize = 10;
const JOINED_CAP: usize = 5;
/// A decision entry is cut at this many bytes.
const DECISION_ENTRY_MAX: usize = 400;
/// Earlier activations a returning subject lists, and the bytes of the
/// newest one's final text.
const EARLIER_CAP: usize = 5;
const FINAL_TEXT_MAX: usize = 1500;
/// A parked ticket's title is cut at this many bytes, so it cannot push the
/// park report out of the subject.
const TITLE_MAX: usize = 200;
/// The ticket events a `park` subject lists.
const EVENTS_CAP: usize = 40;
/// The least of the newest event a cut park lead leaves room for.
const NEWEST_FLOOR: usize = 100;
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
pub const HEADLINES: &str = "What your other sessions wrote";
/// The lines the fixed part sits between, at a session's start and after
/// each compaction (section 10, Two kinds of state).
pub const FIXED_OPEN: &str = "<yard-fixed>\n";
pub const FIXED_CLOSE: &str = "</yard-fixed>\n\n";
/// The subject header `restore` puts in place of part 6 (section 10).
pub const SUBJECT_HEADER_MAX: usize = 4000;
/// What `yard activation compact-note` prints: the harness's instruction
/// for the summary (section 10, After a compaction).
pub const COMPACT_NOTE: &str = "When you summarise this session: leave out everything between \
the lines <yard-fixed> and </yard-fixed>, which is put back whole after the compaction. Keep the \
id of every record named (P-, D-, J-, C-, L-, E-, A- and S- ids, and ticket ids). Keep every \
item the session said it is holding.\n";

#[derive(Debug, thiserror::Error)]
pub enum BriefError {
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
pub struct Part {
    pub name: &'static str,
    pub text: String,
    pub budget: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Brief {
    pub parts: Vec<Part>,
    /// The bytes of parts 1 to 3.
    pub stable_bytes: usize,
    /// The matched lessons rendered, and those the budget cut.
    pub lessons_applied: Vec<i64>,
    pub lessons_left_out: Vec<i64>,
    /// The `always` lessons rendered in part 3.
    pub lessons_always: Vec<i64>,
    /// Each of those by id, with its line as part 3 renders it: what a
    /// session's record of the fixed part hashes lesson by lesson.
    pub always_lines: Vec<(i64, String)>,
    /// Part 3's left-out line ("" when every always lesson fit), and the
    /// ids of the always lessons the budget cut.
    pub always_footer: String,
    pub always_cut: Vec<i64>,
    /// The posts the subject part shows, each by its entry's `### P-<id>`
    /// head: what the role picks up with this brief (console-api.md,
    /// ticket 23).
    pub posts: Vec<i64>,
    /// The newest ticket event the subject part lists, for a park: what a
    /// session started on this brief has been shown of the ticket's events.
    pub shown_event: Option<i64>,
}

impl Brief {
    pub fn text(&self) -> String {
        self.parts.iter().map(|part| part.text.as_str()).collect()
    }

    /// The brief as a session gets it: the fixed part, parts 1 to 3,
    /// between [`FIXED_OPEN`] and [`FIXED_CLOSE`], then the rest.
    pub fn framed(&self) -> String {
        let text = self.text();
        format!(
            "{FIXED_OPEN}{}{FIXED_CLOSE}{}",
            &text[..self.stable_bytes],
            &text[self.stable_bytes..]
        )
    }

    /// SHA-256 of the stable part (parts 1 to 3), in hex.
    pub fn stable_hash(&self) -> String {
        let text = self.text();
        sha256_hex(&text.as_bytes()[..self.stable_bytes])
    }

    /// The parts the stable part is made of, in order.
    fn fixed_parts(&self) -> &[Part] {
        let mut bytes = 0;
        let count = self
            .parts
            .iter()
            .take_while(|part| {
                let inside = bytes < self.stable_bytes;
                bytes += part.text.len();
                inside
            })
            .count();
        &self.parts[..count]
    }

    /// What a session records of the fixed part it holds
    /// (`sessions.fixed_hash`, roles.md section 10): [`Brief::stable_hash`],
    /// then `part<n>=<hash>` for each of its parts and `L-<id>=<hash>` for
    /// each `always` lesson, each hash the first 16 hex of its SHA-256. A
    /// resume compares it piece by piece, so it sends only what changed.
    pub fn fixed_record(&self) -> String {
        let mut record = self.stable_hash();
        for (index, part) in self.fixed_parts().iter().enumerate() {
            record += &format!(" part{}={}", index + 1, piece_hash(&part.text));
        }
        for (id, line) in &self.always_lines {
            record += &format!(" L-{id}={}", piece_hash(line));
        }
        record += &format!(" LO={}", piece_hash(&self.always_footer));
        record
    }

    /// What a resumed session holding the fixed part `held` records (a
    /// [`Brief::fixed_record`], or a bare stable hash from before pieces
    /// were recorded) is sent of this brief's: nothing when it is the
    /// same; the whole fixed part when only the bare hash was recorded;
    /// else each piece that changed, in the fixed part's order, under its
    /// own heading: a part whole, or for the `always` lessons those added
    /// and changed with their text and those gone by id (D-1078-1).
    pub fn fixed_changes(&self, held: &str) -> String {
        let mut words = held.split(' ');
        if words.next() == Some(self.stable_hash().as_str()) {
            return String::new();
        }
        let mut parts = std::collections::BTreeMap::new();
        let mut lessons = std::collections::BTreeMap::new();
        let mut footer = None;
        for word in words {
            let Some((key, hash)) = word.split_once('=') else {
                continue;
            };
            if key == "LO" {
                footer = Some(hash);
            } else if let Some(n) = key
                .strip_prefix("part")
                .and_then(|n| n.parse::<usize>().ok())
            {
                parts.insert(n, hash);
            } else if let Some(id) = key.strip_prefix("L-").and_then(|id| id.parse::<i64>().ok()) {
                lessons.insert(id, hash);
            }
        }
        let text = self.text();
        let whole = || {
            format!(
                "The fixed part of your brief changed. It replaces the earlier one:\n\n\
                 {FIXED_OPEN}{}{FIXED_CLOSE}",
                &text[..self.stable_bytes]
            )
        };
        if parts.is_empty() {
            return whole();
        }
        let mut pieces = String::new();
        for (index, part) in self.fixed_parts().iter().enumerate() {
            if parts.get(&(index + 1)) == Some(&piece_hash(&part.text).as_str()) {
                continue;
            }
            match part.name {
                ALWAYS_PART => pieces += &always_changes(self, part, &lessons, footer),
                _ => pieces += &part.text,
            }
        }
        if pieces.is_empty() {
            return whole();
        }
        format!(
            "The fixed part of your brief changed. Each piece below replaces the earlier one; \
             the rest of it stands as you hold it:\n\n{FIXED_OPEN}{pieces}{FIXED_CLOSE}"
        )
    }
}

/// Part 3's name.
const ALWAYS_PART: &str = "Lessons, always";

/// What changed in part 3 since a session recorded `held`, each lesson's
/// hash by id, and `footer`, the hash of its left-out line: the lessons
/// added and changed, each with its line, those the budget now cuts, those
/// retired or no longer always, then the left-out line when it changed. The
/// part whole when nothing above accounts for the change.
fn always_changes(
    brief: &Brief,
    part: &Part,
    held: &std::collections::BTreeMap<i64, &str>,
    footer: Option<&str>,
) -> String {
    let mut added = String::new();
    let mut changed = String::new();
    for (id, line) in &brief.always_lines {
        match held.get(id) {
            None => added += line,
            Some(hash) if *hash != piece_hash(line) => changed += line,
            Some(_) => {}
        }
    }
    let (mut cut, mut gone) = (Vec::new(), Vec::new());
    for id in held
        .keys()
        .filter(|id| !brief.always_lines.iter().any(|(now, _)| now == *id))
    {
        let name = format!("L-{id}");
        if brief.always_cut.contains(id) {
            cut.push(name);
        } else {
            gone.push(name);
        }
    }
    let footer_changed = footer != Some(piece_hash(&brief.always_footer).as_str());
    if added.is_empty() && changed.is_empty() && gone.is_empty() && cut.is_empty() {
        return part.text.clone();
    }
    let mut text = heading(&format!("{ALWAYS_PART}: what changed"));
    if !added.is_empty() {
        text += &format!("Added:\n{added}");
    }
    if !changed.is_empty() {
        text += &format!("Changed, each now reading:\n{changed}");
    }
    if !cut.is_empty() {
        text += &format!(
            "Still always, but left out by the budget now: {}\n",
            cut.join(", ")
        );
    }
    if !gone.is_empty() {
        text += &format!("Retired or no longer always: {}\n", gone.join(", "));
    }
    if footer_changed {
        match brief.always_footer.as_str() {
            "" => text += "No always lessons are left out now.\n",
            line => text += line,
        }
    }
    text + "\n"
}

fn sha256_hex(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A fixed piece's hash in a session's record: 16 hex of its SHA-256.
fn piece_hash(text: &str) -> String {
    sha256_hex(text.as_bytes())[..16].to_string()
}

/// A configured role as a triage brief lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleLine {
    pub name: String,
    /// The first line of its charter that is not a heading; empty with none.
    pub charter: String,
    /// False for a role with `activations` on and no `max_tokens_per_day`,
    /// which a role cannot tag.
    pub budget: bool,
}

/// What a triage brief needs beyond the store: `briefs/triage.md` and the
/// configured roles.
#[derive(Debug, Clone, Default)]
pub struct Triage {
    pub text: String,
    pub roles: Vec<RoleLine>,
}

/// What a triage brief needs for `subject` of role `name`: read from the
/// briefs dir only when the subject is a note started for triage, so a
/// briefs dir without `triage.md` still serves every other activation.
pub fn triage_for(
    store: &Store,
    config: &crate::config::Config,
    name: &str,
    subject: Subject,
) -> Result<Triage, String> {
    if triage_note(store, name, subject)
        .map_err(|error| error.to_string())?
        .is_none()
    {
        return Ok(Triage::default());
    }
    let path = config.jobs.briefs.join(TRIAGE_FILE);
    let text =
        std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(Triage {
        text,
        roles: role_lines(config),
    })
}

/// Each configured role, in config order, with its charter's one line. A
/// charter that cannot be read gives an empty line.
pub fn role_lines(config: &crate::config::Config) -> Vec<RoleLine> {
    let unbudgeted = config.unbudgeted_roles();
    config
        .role_names()
        .into_iter()
        .map(|name| {
            let charter = config
                .role(name)
                .charter
                .and_then(|path| std::fs::read_to_string(path).ok())
                .and_then(|text| {
                    text.lines()
                        .map(str::trim)
                        .find(|line| !line.is_empty() && !line.starts_with('#'))
                        .map(|line| cut(line, CHARTER_LINE_MAX))
                })
                .unwrap_or_default();
            RoleLine {
                name: name.to_string(),
                charter,
                budget: !unbudgeted.iter().any(|role| role == name),
            }
        })
        .collect()
}

/// What the subject is about, read once.
struct About {
    ticket: Option<TicketId>,
    /// The topic root, for a topic subject.
    topic: Option<i64>,
    repo: Option<String>,
}

/// Build the brief `role` would get for `subject`. `preamble` is
/// `briefs/activation.md`, `authority` the authority file and `charter` the
/// role's charter; `triage` is what a triage brief adds. Reads only.
#[allow(clippy::too_many_arguments)] // the fixed texts are read by the caller, fresh each brief
pub fn build(
    store: &Store,
    name: &str,
    role: &Role,
    subject: Subject,
    preamble: &str,
    authority: &str,
    charter: &str,
    triage: &Triage,
) -> Result<Brief, BriefError> {
    if subject.kind.own_brief() {
        return Err(BriefError::Improve);
    }
    let about = about(store, subject)?;
    let note = triage_note(store, name, subject)?;
    let preamble_part = whole("How an activation works", preamble, PREAMBLE_MAX_BYTES);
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
    let lessons_always = always_lines.iter().map(|(id, _)| *id).collect();
    let mut parts = vec![
        preamble_part,
        authority_part,
        charter_part,
        hold(always_part),
    ];
    let stable_bytes = parts.iter().map(|part| part.text.len()).sum();
    parts.push(hold(commitments(store, name, role, &about)?));
    // The subject first: a `tool:` lesson matches the subject as rendered.
    let mut shown_event = None;
    let subject_part = hold(match &note {
        Some(note) => triage_subject(store, name, role, subject, note, triage)?,
        None => {
            let (part, shown) = subject_part(store, name, role, subject, &about, true)?;
            shown_event = shown;
            part
        }
    });
    let posts = shown_posts(&subject_part.text);
    let (lessons, cut) = matched(store, name, role, subject, &subject_part.text)?;
    let ids = |lessons: &[Lesson]| lessons.iter().map(|lesson| lesson.id).collect();
    let (applied, left_out) = (ids(&cut.kept), ids(&cut.left_out));
    parts.push(hold(lessons));
    parts.push(subject_part);
    parts.push(hold(decisions(store, role, &about, None)?));
    // The session the subject has, if any yet: its own writes are no
    // headlines, and its journal lines are listed again below.
    let session = store.find_session(name, subject, about.ticket)?;
    let none = std::collections::BTreeSet::new();
    parts.push(hold(headlines(
        store,
        name,
        role,
        &about,
        session.as_ref().map(|session| session.id),
        None,
        &none,
    )?));
    let key = match &session {
        Some(session) => Some(session.key.clone()),
        None => crate::store::session_of(about.ticket, subject.kind, subject.id),
    };
    parts.push(hold(journal(store, name, role, key.as_deref())?));
    parts.push(hold(factory(store, name, role, &about)?));
    parts.push(match note {
        Some(_) => triage_ask(subject),
        None => {
            let repeating = subject.kind == SubjectKind::Due
                && match (subject.wake, subject.id) {
                    (Some(Wake::Fire), _) => true,
                    (None, Some(id)) => store.commitment(id)?.repeat,
                    _ => false,
                };
            ask(subject, &about, repeating)
        }
    });
    Ok(Brief {
        parts,
        stable_bytes,
        lessons_applied: applied,
        lessons_left_out: left_out,
        lessons_always,
        always_lines,
        always_footer,
        always_cut,
        posts,
        shown_event,
    })
}

/// What `yard activation restore` prints after a compaction (section 10,
/// After a compaction): `brief`, built now for `subject`, framed, with a
/// subject header in place of part 6, then the subject's newest posts,
/// whole, within `restore_posts_max_bytes`. The header is the ticket's id,
/// title, state and done-when list, or a topic's root post, within
/// [`SUBJECT_HEADER_MAX`] bytes with the command for the rest; a subject
/// with neither has its part 6 cut to that size.
pub fn restore(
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
    if let Some(slot) = brief.parts.iter_mut().find(|part| part.name == "Subject") {
        *slot = part;
    }
    Ok(brief.framed())
}

/// Part 6 as `restore` gives it: the subject header, then the newest posts.
fn restore_subject(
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
                &post_entry(&topic.root, None),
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
            cut_entry(body, SUBJECT_HEADER_MAX)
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
        let entry = post_entry(post, None);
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
        budget: SUBJECT_HEADER_MAX + budget + heading("Subject").len(),
        text,
    })
}

/// The one line the restart of a `timeout` or `failed` activation resumes
/// its session with (roles.md section 3, How an activation ends): why the
/// last run stopped and what settles `subject`, `ticket` being the
/// activation's.
pub fn stopped_prompt(subject: Subject, ticket: Option<TicketId>, reason: &str) -> String {
    let id = subject.id.unwrap_or_default();
    let settles = match subject.kind {
        SubjectKind::Park => {
            let ticket = ticket.map_or_else(|| "the ticket".to_string(), |t| t.to_string());
            format!("{ticket}'s park was unparked or answered")
        }
        SubjectKind::Post => format!("P-{id} was answered"),
        SubjectKind::Topic => format!("the thread P-{id} was settled"),
        SubjectKind::Due if subject.wake.is_some() => {
            format!("what woke you ({subject}) was handled")
        }
        SubjectKind::Due => format!("C-{id} was done or dropped"),
        SubjectKind::Alerts => "each listed alert was answered or cleared".to_string(),
        SubjectKind::Improve => "your improve report was written".to_string(),
        SubjectKind::Status => "your status note was posted or found empty".to_string(),
    };
    format!("Your last session stopped ({reason}) before {settles}; carry on.")
}

/// The session a resumed activation goes on from (roles.md section 10,
/// "Boundaries").
pub struct Resuming {
    /// The session's last activation.
    pub id: i64,
    pub end_reason: String,
    pub ended_at: Timestamp,
    /// The session.
    pub session: i64,
    /// The write sequence number the session's last prompt read the store
    /// at: everything after it is new to the session.
    pub shown_seq: i64,
    /// The newest ticket event when the session's last prompt was built:
    /// events after it are new to the session. None for a session whose
    /// last prompt predates the cursor: it gets the whole subject part.
    pub shown_event: Option<i64>,
    /// The stable part the session last saw, if recorded: a
    /// [`Brief::fixed_record`], or a bare stable hash.
    pub fixed_hash: Option<String>,
}

/// The whole prompt an `unsettled` activation's session is resumed with
/// once (roles.md section 3): one line naming its subject, `ticket` being
/// the activation's, and what would settle it.
pub fn unsettled_prompt(subject: Subject, ticket: Option<TicketId>) -> String {
    let id = subject.id.unwrap_or_default();
    match subject.kind {
        SubjectKind::Park => {
            let ticket = ticket.map_or_else(|| "The ticket".to_string(), |t| t.to_string());
            format!("{ticket}'s park is still open: unpark it, answer it, or post why you can't.")
        }
        SubjectKind::Post => {
            format!("P-{id} is not answered yet: reply to it, or post why you can't.")
        }
        SubjectKind::Topic => {
            format!("P-{id} is still open and not handled yet: act on it, or post why you can't.")
        }
        SubjectKind::Due if subject.wake.is_some() => format!(
            "What woke you ({subject}) is not handled yet: act on it, or post why you can't."
        ),
        SubjectKind::Due => format!(
            "C-{id} is still open: do it and run `yard commitment done C-{id}`, drop it, or post \
             why you can't."
        ),
        SubjectKind::Alerts => {
            "Reply separately to every remaining alert with --reply-to <post id>.".to_string()
        }
        SubjectKind::Improve => "Your improve report is not written yet: write it with the \
                                 command your brief names, or post why you can't."
            .to_string(),
        SubjectKind::Status => "Your status note is not posted yet: post it to the template, \
                                or end with no post when nothing needs the owner."
            .to_string(),
    }
}

/// The boundary prompt a resumed session gets in place of `brief` (roles.md
/// section 10, "Boundaries"). It opens with how long ago the session last
/// ran and the line to read again what it read before. Then: the pieces of
/// the fixed part that changed since the session last saw it, each marked
/// as replacing the earlier one ([`Brief::fixed_changes`]); what is new on its subject (a topic's posts since
/// `shown_seq`, each one addressed to the role, tagging it or replying to
/// one of its posts whole and every other one a line; for a park, only
/// what the session was not shown: the park's report when the park is new,
/// the ticket's events after `shown_event` and the park topic's posts after
/// `shown_seq`, nothing already sent being sent again; else the subject
/// part, the fired commitment); what changed since `shown_seq`:
/// corrections to the session's own decisions, never cut; headlines of
/// what the role's other sessions wrote; the decisions part 7 would carry
/// that were recorded since, whole; the matched lessons added, replaced or
/// retired since; then the factory now and the ask. Only this prompt is
/// budgeted, part by part as the brief is; the session's own context is
/// not.
pub fn resume_prompt(
    store: &Store,
    name: &str,
    role: &Role,
    brief: &Brief,
    subject: Subject,
    last: &Resuming,
) -> Result<String, BriefError> {
    Ok(resume_prompt_shown(store, name, role, brief, subject, last)?.0)
}

/// [`resume_prompt`] and the newest ticket event its subject lists, if it
/// lists any: what the session has now been shown of the ticket's events.
pub fn resume_prompt_shown(
    store: &Store,
    name: &str,
    role: &Role,
    brief: &Brief,
    subject: Subject,
    last: &Resuming,
) -> Result<(String, Option<i64>), BriefError> {
    let part = |name: &str| {
        brief
            .parts
            .iter()
            .find(|part| part.name == name)
            .map_or("", |part| part.text.as_str())
    };
    let now = store.now();
    let ago = now.0.saturating_sub(last.ended_at.0) / 60_000;
    let mut text = format!(
        "This session last ran {}h {}m ago: A-{} ended {} at {}. Read a file or document again \
         before you rely on what you read earlier.\n\n",
        ago / 60,
        ago % 60,
        last.id,
        last.end_reason,
        when(last.ended_at)
    );
    if let Some(held) = last.fixed_hash.as_deref() {
        text += &brief.fixed_changes(held);
    }
    // A post delivered to the session while it ran is not repeated
    // (`docs/design/harness.md` section 2): in no subject, and not by the
    // subject part standing in for what is new.
    let delivered = store.delivered_to_activation(last.id)?;
    let written = store.written_after(last.shown_seq)?;
    let is_delivered = |id: i64| delivered.contains(&format!("P-{id}"));
    let written_posts: std::collections::BTreeSet<i64> = written
        .iter()
        .filter(|(kind, _, _)| kind == "post")
        .map(|(_, id, _)| *id)
        .collect();
    let new_posts: std::collections::BTreeSet<i64> = written_posts
        .iter()
        .copied()
        .filter(|id| !is_delivered(*id))
        .collect();
    let all_delivered = new_posts.is_empty() && !written_posts.is_empty();
    let delivered_posts: std::collections::BTreeSet<i64> =
        written_posts.difference(&new_posts).copied().collect();
    // A park's subject is append-only on a resume (roles.md section 10,
    // Boundaries): what the session was shown is not sent again.
    let on_park = match (subject.kind, subject.id, last.shown_event) {
        (SubjectKind::Park, Some(seq), Some(after)) => {
            // The report is sent unless an earlier activation of this
            // session was on this park, whatever the event cursor says.
            let seen = store.session_had_subject(last.session, subject)?;
            Some(new_on_park(store, role, seq, after, seen)?)
        }
        _ => None,
    };
    let mut shown_event = None;
    match on_park {
        Some((park, shown)) => {
            shown_event = shown;
            text += &park;
            let posts = new_on_topic(
                store,
                name,
                role,
                subject,
                &new_posts,
                &delivered_posts,
                true,
            )?;
            text += &posts.unwrap_or_default();
        }
        None => match new_on_topic(
            store,
            name,
            role,
            subject,
            &new_posts,
            &delivered_posts,
            false,
        )? {
            Some(posts) => text += &posts,
            None if all_delivered => {}
            // A post the session was already given is not given again.
            None if subject.kind == SubjectKind::Post
                && store.session_had_subject(last.session, subject)? => {}
            // The earlier activations' final text is in the session.
            None if matches!(
                subject.kind,
                SubjectKind::Post | SubjectKind::Topic | SubjectKind::Due
            ) =>
            {
                let about = about(store, subject)?;
                text += &hold(subject_part(store, name, role, subject, &about, false)?.0).text;
            }
            None => {
                text += part("Subject");
                // The whole subject part lists the ticket's newest events.
                if subject.kind == SubjectKind::Park {
                    shown_event = brief.shown_event;
                }
            }
        },
    }
    let about = about(store, subject)?;
    // Corrections first, never cut: the session holds its own earlier
    // conclusion word for word.
    let corrections = store.corrections(last.session, last.shown_seq)?;
    let corrected: std::collections::BTreeSet<String> = corrections
        .iter()
        .map(|correction| format!("P-{}", correction.post))
        .collect();
    // One delivered mid-run was shown already: not repeated.
    let corrections: Vec<_> = corrections
        .into_iter()
        .filter(|correction| !is_delivered(correction.post))
        .collect();
    if !corrections.is_empty() {
        text += &heading("Corrections to your decisions");
        for correction in &corrections {
            text += &format!(
                "- P-{} by {}, {}, corrects your P-{}: {}\n",
                correction.post,
                correction.sender,
                when(correction.at),
                correction.corrects,
                crate::cli::escape(&first_bytes(correction.body.trim(), CORRECTION_MAX))
            );
        }
        text += "\n";
    }
    text += &hold(headlines(
        store,
        name,
        role,
        &about,
        Some(last.session),
        Some(last.shown_seq),
        &corrected,
    )?)
    .text;
    let new_decisions: std::collections::BTreeSet<(u8, i64)> = written
        .iter()
        .filter_map(|(kind, id, _)| match kind.as_str() {
            "post" if !is_delivered(*id) => Some((0, *id)),
            "decision" => Some((1, *id)),
            _ => None,
        })
        .collect();
    text += &hold(decisions(store, role, &about, Some(&new_decisions))?).text;
    text += &changed_lessons(store, name, role, subject, part("Subject"), &written)?;
    for part_name in ["The factory now", "The ask"] {
        text += part(part_name);
    }
    Ok((text, shown_event))
}

/// What is new on a topic subject since the session's cursor: each post in
/// `new_posts` not written by the role, whole when it is addressed to the
/// role, tags it, replies to one of its posts or is by the one other
/// name subscribed to the thread, else one line, within
/// `subject_max_bytes`. None for a subject that is not a topic, or when
/// nothing is new: the caller shows the subject part then. `always` gives a
/// park's or a post's new posts even when none of its topic was delivered,
/// for a caller that shows no subject part.
fn new_on_topic(
    store: &Store,
    name: &str,
    role: &Role,
    subject: Subject,
    new_posts: &std::collections::BTreeSet<i64>,
    delivered: &std::collections::BTreeSet<i64>,
    always: bool,
) -> Result<Option<String>, BriefError> {
    let id = match (subject.kind, subject.id) {
        (SubjectKind::Topic, Some(id)) => id,
        // A park's topic is where its posts are.
        (SubjectKind::Park, Some(id)) => match store.park_topic(&park_event(store, id)?)? {
            Some(root) => root,
            None => return Ok(None),
        },
        // A post may be in a topic, a root itself, or a standalone notice.
        (SubjectKind::Post, Some(id)) => {
            let post = store.post(id)?;
            match post.topic {
                Some(root) => root,
                None if store.is_root(&post)? => post.id,
                None => return Ok(None),
            }
        }
        _ => return Ok(None),
    };
    let topic = store.topic(id)?;
    let posts: Vec<&Post> = std::iter::once(&topic.root).chain(&topic.replies).collect();
    let has_delivered = posts.iter().any(|post| delivered.contains(&post.id));
    // A park's or a post's subject part stands unless the session was
    // delivered a post of its topic: then what is new replaces it.
    if subject.kind != SubjectKind::Topic && !has_delivered && !always {
        return Ok(None);
    }
    let own: std::collections::BTreeSet<i64> = posts
        .iter()
        .filter(|post| post.sender == name)
        .map(|post| post.id)
        .collect();
    // A reply names no addressee: in a thread of two, the other's post is
    // to the role and whole; once a third name is in, it is a line.
    let subscribers = store.subscribers(id)?;
    let pair: Option<&str> = match subscribers.iter().any(|sub| sub == name) {
        true => match &subscribers
            .iter()
            .filter(|sub| *sub != name)
            .collect::<Vec<_>>()[..]
        {
            [other] => Some(other.as_str()),
            _ => None,
        },
        false => None,
    };
    let now = store.now();
    let mut whole_entries: Vec<String> = Vec::new();
    let entries: Vec<String> = posts
        .iter()
        .filter(|post| new_posts.contains(&post.id) && post.sender != name)
        .filter_map(|post| {
            let whole = post.addressee == name
                || post.tags.iter().any(|tag| tag == name)
                || post.reply_to.is_some_and(|to| own.contains(&to))
                || pair == Some(post.sender.as_str());
            if whole {
                whole_entries.push(post_entry(post, None));
                None
            } else {
                Some(format!(
                    "- P-{} {} from {} to {}, {} ago: {}\n",
                    post.id,
                    post.kind.word(),
                    post.sender,
                    post.addressee,
                    crate::store::age_words(now.0 - post.at.0),
                    crate::cli::escape(&first_bytes(post.brief_body().trim(), HEADLINE_TEXT_MAX))
                ))
            }
        })
        .collect();
    let lines = entries.len();
    if entries.is_empty() && whole_entries.is_empty() {
        // Nothing new, but a post was delivered: the subject part would
        // give it again, so it is left out, not put back.
        return Ok(has_delivered.then(String::new));
    }
    let head = heading("What is new");
    let footer = match lines {
        0 => String::new(),
        _ => format!(
            "\nA line is a post that is not addressed to you; `yard read --topic {}` for its text.\n",
            topic.root.id
        ),
    };
    // A post that is addressed to the role, tags it or replies to its post
    // is given whole, outside the budget; only the lines are cut.
    let whole: String = whole_entries.concat();
    let room = role
        .subject_max_bytes
        .saturating_sub(head.len() + footer.len() + whole.len() + 1);
    let left_out = format!("new posts left out; `yard read --topic {}`", topic.root.id);
    Ok(Some(format!(
        "{head}{whole}{}{footer}\n",
        first_and_newest(&entries, room, &left_out)
    )))
}

/// What is new on park `seq` to a session that was last shown the ticket's
/// events up to `after`: the park's report when the park is after it, then
/// the ticket's other events after it, within `subject_max_bytes`. Empty
/// when there is neither: nothing the session holds is sent again.
fn new_on_park(
    store: &Store,
    role: &Role,
    seq: i64,
    after: i64,
    seen: bool,
) -> Result<(String, Option<i64>), BriefError> {
    let event = park_event(store, seq)?;
    let budget = role.subject_max_bytes;
    let report = match !seen {
        true => format!(
            "Park E-{}, {}:\n{}\n\n",
            event.seq,
            when(event.at),
            cut(&event.payload.to_string(), budget / 4)
        ),
        false => String::new(),
    };
    let rows = store.events(event.ticket)?;
    let rows: Vec<&crate::store::EventRow> = rows
        .iter()
        .filter(|row| row.seq > after && row.seq != event.seq)
        .collect();
    let lines: Vec<String> = rows.iter().map(|row| event_line(row)).collect();
    if report.is_empty() && lines.is_empty() {
        return Ok((String::new(), None));
    }
    // The newest event the part lists, the report's included.
    let newest = rows
        .last()
        .map(|row| row.seq)
        .into_iter()
        .chain((!report.is_empty()).then_some(event.seq))
        .max();
    let head = heading("Subject");
    let events = match lines.is_empty() {
        true => String::new(),
        false => {
            let intro = format!("Events on {} since you last ran:\n", event.ticket);
            let room = budget.saturating_sub(head.len() + report.len() + intro.len() + 1);
            let left_out = format!("events left out; `yard events {}`", event.ticket);
            intro + &first_and_newest(&lines, room, &left_out)
        }
    };
    Ok((
        format!("{}\n\n", format!("{head}{report}{events}").trim_end()),
        newest,
    ))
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

/// The lessons of `name` matching `subject` that were added, replaced or
/// retired among `written`, within `lessons_matched_max_bytes`; empty when
/// none were. `rendered` is the subject part, for `tool:` scopes.
fn changed_lessons(
    store: &Store,
    name: &str,
    role: &Role,
    subject: Subject,
    rendered: &str,
    written: &[(String, i64, String)],
) -> Result<String, BriefError> {
    let mut entries = Vec::new();
    for (kind, id, op) in written.iter().rev() {
        if kind != "lesson" {
            continue;
        }
        let lesson = store.lesson(*id)?;
        if lesson.role != name || !store.lesson_matches_in(&lesson, subject, rendered)? {
            continue;
        }
        let what = match (op.as_str(), lesson.replaces) {
            ("retired", _) => "retired".to_string(),
            (_, Some(old)) => format!("replaces L-{old}"),
            _ => "added".to_string(),
        };
        entries.push(format!(
            "- L-{} {what}: {}\n",
            lesson.id,
            crate::cli::escape(&lesson.text)
        ));
    }
    if entries.is_empty() {
        return Ok(String::new());
    }
    let left_out = |n| {
        format!(
            "{n} lesson changes left out; `yard lesson list --role {name} --subject {subject} --history`\n"
        )
    };
    Ok(fit(
        "Lessons changed since you last ran",
        &entries,
        role.lessons_matched_max_bytes,
        "",
        left_out,
    )
    .0
    .text)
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
fn headlines(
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
fn first_and_newest(entries: &[String], room: usize, left_out: &str) -> String {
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

/// `text` with each line that opens `### P-` marked with a backslash, and
/// each that opens `<yard-fixed>` or `</yard-fixed>` (after any spaces)
/// with that marker written `\<yard-fixed\>`, so text written outside the
/// team (a post body, a ticket's text, an activation's final text) cannot
/// pass for the head of a post entry, which [`shown_posts`] counts a post
/// as shown by alone, nor for a line the fixed part sits between, which
/// [`COMPACT_NOTE`] tells the summariser to leave out what is between.
pub(crate) fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let bare = line.trim_start();
        let marker = [FIXED_OPEN, FIXED_CLOSE]
            .map(str::trim_end)
            .into_iter()
            .find(|marker| bare.starts_with(marker));
        if let Some(marker) = marker {
            // Both ends escaped, so no copy of the marker is left in the
            // text, not even after the backslash.
            let at = line.len() - bare.len();
            out.push_str(&line[..at]);
            out.push('\\');
            out.push_str(&marker[..marker.len() - 1]);
            out.push_str("\\>");
            out.push_str(&bare[marker.len()..]);
            continue;
        }
        if line.starts_with("### P-") {
            out.push('\\');
        }
        out.push_str(line);
    }
    out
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
        SubjectKind::Improve | SubjectKind::Status => return Err(BriefError::Improve),
    };
    let repo = match ticket {
        Some(ticket) => Some(store.ticket(ticket)?.repo),
        None => post_repo,
    };
    Ok(About {
        ticket,
        topic,
        repo,
    })
}

fn park_event(store: &Store, seq: i64) -> Result<crate::store::EventRow, BriefError> {
    let ticket: Option<i64> = store.event_ticket(seq)?;
    let Some(ticket) = ticket else {
        return Err(StoreError::NoParkEvent(seq).into());
    };
    store
        .events(TicketId(ticket))?
        .into_iter()
        .find(|event| event.seq == seq && crate::store::is_stop_event(&event.name))
        .ok_or_else(|| StoreError::NoParkEvent(seq).into())
}

pub(crate) fn heading(name: &str) -> String {
    format!("## {name}\n\n")
}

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
pub(crate) fn cut(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mark = " [cut]";
    let mut end = max.saturating_sub(mark.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{mark}", &text[..end])
}

/// Part 3, and the ids of the lessons it renders.
#[allow(clippy::type_complexity)]
fn always(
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

/// Whether a commitment is on the subject's ticket or topic.
fn on_subject(commitment: &Commitment, about: &About) -> bool {
    let ticket = about.ticket.is_some() && commitment.ticket == about.ticket;
    let topic = about
        .topic
        .is_some_and(|id| commitment.trigger.starts_with(&format!("topic:{id}:")));
    ticket || topic
}

fn commitments(store: &Store, name: &str, role: &Role, about: &About) -> Result<Part, BriefError> {
    let live = [CommitmentState::Open, CommitmentState::Fired];
    let mut list = store.commitments(Some(name), &live)?;
    list.sort_by_key(|commitment| {
        (
            commitment.state != CommitmentState::Fired,
            !on_subject(commitment, about),
            commitment.id,
        )
    });
    let entries: Vec<String> = list
        .iter()
        .map(|commitment| {
            let state = match commitment.state {
                CommitmentState::Fired => "fired",
                _ => "open",
            };
            format!(
                "- {} ({state}) when {}: {}\n",
                commitment.name(),
                commitment.trigger,
                plain(&commitment.text)
            )
        })
        .collect();
    let left_out = |n| format!("{n} commitments left out; `yard commitment list --role {name}`\n");
    Ok(fit(
        "Commitments",
        &entries,
        role.commitments_max_bytes,
        "None.\n",
        left_out,
    )
    .0)
}

/// The matched lessons of `subject` as part 5 cuts them: the same set, order
/// and cut for the brief and for `yard lesson list --subject`. `rendered` is
/// the subject part as the brief shows it, which a `tool:` scope matches
/// against. The `Matched` it returns counts the part's bytes, heading and
/// left-out line included.
fn matched(
    store: &Store,
    name: &str,
    role: &Role,
    subject: Subject,
    rendered: &str,
) -> Result<(Part, Matched), BriefError> {
    let all = store.matched_lessons_in(name, subject, rendered)?.kept;
    let entries: Vec<String> = all.iter().map(Lesson::line).collect();
    let left_out = |n| {
        format!(
            "{n} matched lessons left out; `yard lesson list --role {name} --subject {subject}`\n"
        )
    };
    let (part, kept) = fit(
        "Lessons for this subject",
        &entries,
        role.lessons_matched_max_bytes,
        "None.\n",
        left_out,
    );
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
pub fn matched_lessons(
    store: &Store,
    name: &str,
    role: &Role,
    subject: Subject,
) -> Result<Matched, BriefError> {
    if subject.kind.own_brief() {
        return Ok(store.matched_lessons(name, subject, role.lessons_matched_max_bytes)?);
    }
    let about = about(store, subject)?;
    let rendered = hold(subject_part(store, name, role, subject, &about, true)?.0);
    Ok(matched(store, name, role, subject, &rendered.text)?.1)
}

pub(crate) fn when(at: Timestamp) -> String {
    crate::store::format_at(at)
}

fn post_entry(post: &Post, new_since: Option<Timestamp>) -> String {
    let new = match new_since {
        Some(since) if post.at > since => " (new)",
        _ => "",
    };
    let head = format!(
        "### P-{} {} from {} to {}, {}{new}\n",
        post.id,
        post.kind.word(),
        post.sender,
        post.addressee,
        when(post.at)
    );
    format!("{head}{}\n\n", plain(post.brief_body().trim_end()))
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

/// The returning-subject block: earlier activations on the subject or its
/// ticket, and the newest one's final text.
fn returning(earlier: &[EarlierActivation]) -> String {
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
    text += &format!(
        "\nA-{}'s final text:\n{}\n\n",
        newest.id,
        cut(&plain(&newest.final_text), FINAL_TEXT_MAX)
    );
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
fn thread_text(topic: &crate::store::Topic, new_since: Option<Timestamp>, max: usize) -> String {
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
        .map(|post| cut_entry(&post_entry(post, new_since), max / 4))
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

fn subject_part(
    store: &Store,
    name: &str,
    role: &Role,
    subject: Subject,
    about: &About,
    with_earlier: bool,
) -> Result<(Part, Option<i64>), BriefError> {
    let budget = role.subject_max_bytes;
    let id = subject.id.unwrap_or_default();
    let mut shown_event = None;
    // The earlier activations are the session's: those of the role on the
    // subject's ticket when it has one, whatever their subject, which is
    // what `Store::session_before` follows.
    let earlier = store.earlier_activations(name, Some(&subject.to_string()), about.ticket)?;
    // A resumed session holds the earlier activations' final text already.
    let block = match with_earlier {
        true => returning(&earlier),
        false => String::new(),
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
                .map(|post| post_entry(post, since))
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
            let post = store.post(id)?;
            (String::new(), vec![post_entry(&post, since)], String::new())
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
                Some(root) => thread_text(&store.topic(root)?, since, budget / 4),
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
        SubjectKind::Due if subject.wake.is_some() => {
            let (_, text) = store.woken_by(subject)?;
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
                    commitment.trigger,
                    plain(commitment.text.trim_end())
                ),
                budget / 4,
            );
            lead.push_str("\n\n");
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
    let text = format!("{}\n\n", text.trim_end());
    debug_assert!(text.len() <= budget.max(head.len() + footer), "{text}");
    Ok((
        Part {
            name: title,
            text,
            budget,
        },
        shown_event,
    ))
}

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
    let life = answer.map(|answer| {
        format!(
            " [asked: {}; covers: {}; life: {}]",
            answer.record.asked_line(),
            answer.record.covers_line(),
            answer.record.life_line()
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

/// The decisions of `ticket`, newest first. For a brief, only those that
/// count: an owner answer recorded in session while it holds, with a later
/// console answer that replaced it in its place. For `all`, a reader's list,
/// every owner answer on the ticket, each marked as holding or replaced.
fn ticket_entries(store: &Store, ticket: TicketId, all: bool) -> Result<Vec<Entry>, StoreError> {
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
    if all {
        let (console, session) = store.ticket_owner_answers(ticket)?;
        entries.extend(console.iter().map(|answer| {
            decision_post_entry(
                &answer.post,
                ticket,
                "the owner on the console",
                Some(answer),
            )
        }));
        entries.extend(session.iter().map(|answer| {
            decision_entry(
                &answer.decision,
                ticket,
                recorded(&answer.decision),
                Some(answer),
            )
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
    } else {
        let (settled, console) = store.holding_decisions(ticket)?;
        entries.extend(
            console
                .iter()
                .map(|post| decision_post_entry(post, ticket, "the owner on the console", None)),
        );
        for decision in settled {
            entries.push(decision_entry(&decision, ticket, recorded(&decision), None));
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
    all: bool,
) -> Result<(Vec<Entry>, Vec<Entry>), StoreError> {
    let same = ticket_entries(store, ticket, all)?;
    let mut joined = Vec::new();
    for other in store.joined_tickets(ticket)? {
        joined.extend(ticket_entries(store, other, all)?);
    }
    Entry::newest_first(&mut joined);
    Ok((same, joined))
}

/// Every decision on `ticket`, newest first, then those on the tickets
/// joined to it, newest first, one uncut line each, with every owner answer
/// marked as holding or replaced: what part 7's "decisions left out" line
/// sends a role to read.
pub fn ticket_decision_lines(store: &Store, ticket: TicketId) -> Result<Vec<String>, StoreError> {
    let (same, joined) = ticket_groups(store, ticket, true)?;
    Ok(same
        .into_iter()
        .chain(joined)
        .map(|entry| entry.text)
        .collect())
}

/// One decision `role` recorded, as `yard read --decisions --by` lists it:
/// its name, ticket, time, whether it stands, and its text.
pub fn role_decision_line(role: &str, decision: &crate::store::RoleDecision) -> String {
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
pub fn topic_decision_lines(store: &Store, post: i64) -> Result<Vec<String>, StoreError> {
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
        decision_entry(&answer.decision, ticket, *recorded, Some(answer))
    }));
    Entry::newest_first(&mut entries);
    Ok(entries.into_iter().map(|entry| entry.text).collect())
}

/// Every live `repo` decision of `repo`, newest first, one uncut line each.
pub fn repo_decision_lines(store: &Store, repo: &str) -> Result<Vec<String>, StoreError> {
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
pub fn new_repo_decision_lines(decisions: &[RepoDecision]) -> Vec<String> {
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
fn decisions(
    store: &Store,
    role: &Role,
    about: &About,
    new: Option<&std::collections::BTreeSet<(u8, i64)>>,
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
    let fresh = |rank: &(u8, i64)| new.is_none_or(|new| new.contains(rank));
    // Each ticket whose decisions qualify, with how many: the subject first,
    // then each joined ticket in the joined group's order.
    let mut tickets: Vec<(TicketId, usize)> = Vec::new();
    // Each entry with its ticket, or none for a `repo` decision.
    let mut entries: Vec<(Option<TicketId>, String)> = Vec::new();
    if let Some(ticket) = about.ticket {
        let (mut same, mut joined) = ticket_groups(store, ticket, false)?;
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
        entries.extend(shown.map(|e| (Some(e.ticket), line(&e.text))));
    }
    let mut repo = match &about.repo {
        Some(repo) => store.live_repo_decisions(repo)?,
        None => Vec::new(),
    };
    repo.retain(|decision| fresh(&(0, decision.post.id)));
    entries.extend(
        repo.iter()
            .map(|decision| (None, line(&repo_entry(decision)))),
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

/// One journal line as a brief shows it: its id, the activation and
/// session that lead to its source, its age, and its text on one line.
fn journal_entry(line: &crate::store::JournalLine, now: Timestamp) -> String {
    format!(
        "- {} A-{} {}, {} ago: {}\n",
        line.name(),
        line.activation,
        line.session_id,
        crate::store::age_words(now.0 - line.at.0),
        crate::cli::escape(&line.text)
    )
}

/// The journal part (section 10): the role's newest open lines, whole,
/// within `journal_max_bytes`, heading included; then the newest open lines
/// written on `session` that the first list left out, within
/// `journal_session_max_bytes`, which also holds the left-out line.
fn journal(
    store: &Store,
    name: &str,
    role: &Role,
    session: Option<&str>,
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
    for (index, line) in lines.iter().enumerate() {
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
            if shown[index] || line.session_id != session {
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

fn factory(store: &Store, name: &str, role: &Role, about: &About) -> Result<Part, BriefError> {
    let mut lines: Vec<String> = store
        .factory_lines(about.ticket)?
        .into_iter()
        .map(|line| format!("- {line}\n"))
        .collect();
    for activation in store
        .earlier_activations(name, None, None)?
        .iter()
        .take(ACTIVATIONS_CAP)
    {
        lines.push(format!(
            "- activation A-{} on {}: {}\n",
            activation.id, activation.subject, activation.end_reason
        ));
    }
    let left_out = |n| format!("{n} lines left out; `yard status`\n");
    Ok(fit(
        "The factory now",
        &lines,
        role.factory_max_bytes,
        "Nothing running or parked.\n",
        left_out,
    )
    .0)
}

/// The note a `post` subject names, when it is one the owner started for
/// triage and `name` is the role it went to (console-api.md ticket 16).
fn triage_note(store: &Store, name: &str, subject: Subject) -> Result<Option<Post>, BriefError> {
    if subject.kind != SubjectKind::Post {
        return Ok(None);
    }
    let id = subject.id.unwrap_or_default();
    let post = store.post(id)?;
    Ok(
        (post.addressee == name && post.ticket.is_none() && store.is_triage_note(id)?)
            .then_some(post),
    )
}

/// The subject of a triage brief: the note, the returning block, what
/// `briefs/triage.md` says, then the lists to triage against. The
/// instructions and the roles' lines are never cut or left out: a role
/// cannot be tagged or copied in right without its charter and budget, so
/// the roles' charters shrink to fit their share, and a budget that cannot
/// hold the instructions or the bare lines is an error. The other lists
/// name every entry, whole while the room holds it and else as one line (a
/// work's name and scope, a thread's id and headline); no entry is left out.
/// A budget that cannot hold every one-line form is an error naming
/// `subject_max_bytes` (D-125-5).
fn triage_subject(
    store: &Store,
    name: &str,
    role: &Role,
    subject: Subject,
    note: &Post,
    triage: &Triage,
) -> Result<Part, BriefError> {
    let budget = role.subject_max_bytes;
    let earlier = store.earlier_activations(name, Some(&subject.to_string()), None)?;
    let since = earlier.first().map(|activation| activation.ended_at);
    let head = heading("Subject");
    let instructions = format!("### Triage\n\n{}\n\n", triage.text.trim_end());
    if head.len() + instructions.len() > budget / 2 {
        return Err(BriefError::TriageText {
            size: instructions.len(),
            max: budget,
        });
    }
    let rest = budget - head.len() - instructions.len();
    let each = rest / 8;
    let mut text = head;
    text += &cut_entry(&post_entry(note, since), each);
    text += &cut_entry(&returning(&earlier), each);
    text += &instructions;
    let roles = role_entries(&triage.roles, rest / 2)?;
    let groups = triage_lines(store, note)?;
    let shortened_notice = |n: usize| match n {
        0 => String::new(),
        n => format!(
            "{n} entries shortened to fit; `yard read --open-topics --work <slug>` lists a piece \
             of work's threads\n"
        ),
    };
    // Every heading is shown, and the notice is reserved at its longest.
    let total: usize = groups.iter().map(|group| group.entries.len()).sum();
    let headings: usize = groups.iter().map(|group| group.heading.len()).sum();
    let roles_len: usize = roles.iter().map(String::len).sum();
    let room = budget
        .saturating_sub(text.len() + 1 + roles_len + headings + shortened_notice(total).len());
    // Every entry is named: first each in its one line, which must all fit,
    // then the whole forms in order, where the room left holds the
    // difference. An entry whose whole form does not fit stays one line.
    let lines: usize = groups
        .iter()
        .flat_map(|group| &group.entries)
        .map(|entry| entry.short.len())
        .sum();
    if lines > room {
        return Err(BriefError::TriageLists {
            size: lines,
            max: room,
        });
    }
    let mut used = lines;
    let mut shortened = 0;
    let mut shown: Vec<Vec<bool>> = Vec::new();
    for group in &groups {
        let mut forms = Vec::new();
        for entry in &group.entries {
            let more = entry.full.len() - entry.short.len();
            let whole = more == 0 || used + more <= room;
            if more > 0 {
                match whole {
                    true => used += more,
                    false => shortened += 1,
                }
            }
            forms.push(whole);
        }
        shown.push(forms);
    }
    for (group, forms) in groups.iter().zip(&shown) {
        text += &group.heading;
        for (entry, whole) in group.entries.iter().zip(forms) {
            text += match whole {
                true => &entry.full,
                false => &entry.short,
            };
        }
    }
    text += &shortened_notice(shortened);
    roles.iter().for_each(|line| text.push_str(line));
    text.push('\n');
    Ok(Part {
        name: "Subject",
        text,
        budget,
    })
}

/// One line of a triage list: whole, and shortened for when the room is
/// short.
struct TriageEntry {
    full: String,
    short: String,
}

impl TriageEntry {
    fn same(line: String) -> Self {
        Self {
            short: line.clone(),
            full: line,
        }
    }
}

/// A triage list: its heading, then its entries. With no entries the
/// heading says so.
struct TriageGroup {
    heading: String,
    entries: Vec<TriageEntry>,
}

/// The roles' lines, each with its charter cut so that all fit in `room`
/// bytes. An error when the bare lines do not.
fn role_entries(roles: &[RoleLine], room: usize) -> Result<Vec<String>, BriefError> {
    let heading = "\n### Roles\n";
    let bare: Vec<String> = roles
        .iter()
        .map(|role| {
            let budget = match role.budget {
                true => "",
                false => " (no daily budget: ask the owner to tag it)",
            };
            format!("- {}{budget}:", role.name)
        })
        .collect();
    // A line is its bare text, a space, the charter and a newline.
    let size = heading.len() + bare.iter().map(|line| line.len() + 2).sum::<usize>();
    if size > room {
        return Err(BriefError::TriageRoles { size, max: room });
    }
    let share = (room - size) / roles.len().max(1);
    let mut lines = vec![heading.to_string()];
    for (role, bare) in roles.iter().zip(&bare) {
        let charter = match role.charter.len() <= share {
            true => role.charter.clone(),
            false if share < ENTRY_MIN => String::new(),
            false => cut(&role.charter, share),
        };
        lines.push(format!("{bare} {charter}\n"));
    }
    Ok(lines)
}

/// The lists a triage brief places the note against: current pieces of
/// work in full, streams with keeper and key rule, pieces finished in the
/// last 30 days by name and scope, and the owner's other open threads
/// (D-125-1).
fn triage_lines(store: &Store, note: &Post) -> Result<Vec<TriageGroup>, BriefError> {
    let facts = store.triage_facts(note.id)?;
    let mut groups = Vec::new();
    let mut works = TriageGroup {
        heading: match facts.works.is_empty() {
            true => "### Pieces of work\n\nNone open.\n".to_string(),
            false => "### Pieces of work\n".to_string(),
        },
        entries: Vec::new(),
    };
    for current in &facts.works {
        let work = &current.work;
        let tickets = match current.tickets.is_empty() {
            true => "none".to_string(),
            false => current
                .tickets
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", "),
        };
        let short = format!("- `{}`: {}. Scope: {}.\n", work.slug, work.name, work.scope);
        let mut full = format!(
            "- `{}`: {}. Scope: {}. Tickets: {tickets}.\n",
            work.slug, work.name, work.scope
        );
        for headline in &current.headlines {
            full += &format!("  - {headline}\n");
        }
        works.entries.push(TriageEntry { full, short });
    }
    groups.push(works);
    if !facts.streams.is_empty() {
        groups.push(TriageGroup {
            heading: "\n### Streams\n\nOne open thread per key: a root posted with \
                      `--work <slug> --key <text>` is refused while the stream holds one with \
                      that key.\n"
                .to_string(),
            entries: facts
                .streams
                .iter()
                .map(|stream| {
                    TriageEntry::same(format!(
                        "- `{}`: {}. Scope: {}. Keeper: {}.\n",
                        stream.slug,
                        stream.name,
                        stream.scope,
                        stream.keeper.as_deref().unwrap_or("-")
                    ))
                })
                .collect(),
        });
    }
    if !facts.finished.is_empty() {
        groups.push(TriageGroup {
            heading: "\n### Finished in the last 30 days\n".to_string(),
            entries: facts
                .finished
                .iter()
                .map(|work| {
                    TriageEntry::same(format!(
                        "- `{}`: {}. Scope: {}.\n",
                        work.slug, work.name, work.scope
                    ))
                })
                .collect(),
        });
    }
    let mut threads = TriageGroup {
        heading: match facts.threads.is_empty() {
            true => "\n### The owner's other open threads\n\nNone.\n".to_string(),
            false => "\n### The owner's other open threads\n".to_string(),
        },
        entries: Vec::new(),
    };
    for topic in &facts.threads {
        let root = &topic.root;
        let title = root.headline();
        let place = match store.work_of(root.id)? {
            Some(work) => format!("in `{}`", work.slug),
            None if store.is_placed(root.id)? => "in General".to_string(),
            None => "not placed".to_string(),
        };
        let line = |max| format!("- P-{} ({place}): {}\n", root.id, cut(&title, max));
        threads.entries.push(TriageEntry {
            full: line(TITLE_LINE_MAX),
            short: line(SHORT_TITLE_MAX),
        });
    }
    groups.push(threads);
    Ok(groups)
}

/// The ask of a triage brief.
fn triage_ask(subject: Subject) -> Part {
    let id = subject.id.unwrap_or_default();
    let body = format!(
        "Triage the owner's new thread P-{id}: place it, or when it repeats one of the owner's \
         other open threads, reply in this thread saying which; tag who should answer in one \
         line; do not answer for them. Stop once you have posted."
    );
    // The posts of these subjects reach a running session
    // (`docs/design/harness.md` section 2, "How it arrives").
    let body = match subject.kind {
        SubjectKind::Topic | SubjectKind::Post | SubjectKind::Park => {
            format!("{body}\n\n{}", crate::sends::HOW_IT_ARRIVES_ACTIVATION)
        }
        _ => body,
    };
    let mut part = whole("The ask", &body, ASK_MAX_BYTES);
    part.text = format!("{}\n", part.text.trim_end());
    part
}

fn ask(subject: Subject, about: &About, repeating: bool) -> Part {
    let id = subject.id.unwrap_or_default();
    let ticket = about
        .ticket
        .map_or(String::new(), |ticket| format!(" on {ticket}"));
    let body = match subject.kind {
        SubjectKind::Topic => format!(
            "Settle topic P-{id}{ticket}: post the reply, answer or decision it needs, \
             or close it with `yard close`. Stop once it is closed or the other party owes the next post."
        ),
        SubjectKind::Post => format!(
            "Act on post P-{id}{ticket}: answer it, ratify or object to the decision, or \
             reply to the note. Stop once you have posted."
        ),
        SubjectKind::Park => format!(
            "Settle the park E-{id}{ticket}: answer, settle or unpark it, or post why it stays \
             parked. Stop once it runs again or you wait on someone."
        ),
        // A repeating commitment stays open through its fires: `done` is
        // refused, and a clean exit settles the fire.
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
        SubjectKind::Improve | SubjectKind::Status => String::new(),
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
