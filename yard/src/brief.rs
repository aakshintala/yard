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
//! 3 the stable part.
//!
//! Edit it for: `yard activation brief` (`docs/design/roles.md`, sections 3
//! and 6).

mod alerts;
mod decisions;
mod direct;
mod headlines;
mod lessons;
mod owner;
mod prompts;
mod reminders;
mod status_prep;
mod sweeps;
mod unstarted;

use decisions::decisions;
pub(crate) use decisions::repo_entry;
pub use decisions::{
    new_repo_decision_lines, repo_decision_lines, role_decision_line, ticket_decision_lines,
    topic_decision_lines,
};
use headlines::{Since, first_and_newest, headlines};
pub use headlines::{delivered_post_revisions, shown_posts, write_line};
pub use lessons::matched_lessons;
pub(crate) use lessons::met_line;
use lessons::{always, commitments, live_commitments, matched};
pub use owner::{OwnerMessage, Owners};
pub(crate) use prompts::met_part;
pub use prompts::{Resuming, resume_prompt, resume_prompt_shown, stopped_prompt, unsettled_prompt};
pub use reminders::reminders_over;
pub use sweeps::sweep_over;
pub(crate) use unstarted::UNSTARTED_PART;

use crate::config::authority::AUTHORITY_TITLE;
use crate::config::{ASK_MAX_BYTES, PREAMBLE_MAX_BYTES, Role};
use crate::store::{
    ALWAYS_HEADING, Commitment, CommitmentState, Decision, DecisionKind, EarlierActivation, Lesson,
    Matched, OwnerAnswer, Post, PostKind, RepoDecision, Store, StoreError, Subject, SubjectKind,
    Wake, always_part_len, render_always,
};
use crate::types::{TicketId, Timestamp};

/// Part 1's file, in the briefs dir.
pub const PREAMBLE_FILE: &str = "activation.md";
/// Part 1's heading.
pub const PREAMBLE_HEADING: &str = "How an activation works";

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
    /// End of the common system prompt, when shorter than the tracked fixed part.
    pub cache_bytes: Option<usize>,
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
    /// The owner's posts given after the text as messages of their own
    /// (roles.md section 10, "The owner's words").
    pub owners: Owners,
}

impl Brief {
    pub fn text(&self) -> String {
        self.parts.iter().map(|part| part.text.as_str()).collect()
    }

    /// The brief as a session gets it: the fixed part, parts 1 to 3,
    /// between [`FIXED_OPEN`] and [`FIXED_CLOSE`], then the rest.
    pub fn framed(&self) -> String {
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
    if preamble_part.text.len() > PREAMBLE_MAX_BYTES {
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
    /// The role's display name (console-api.md, Display names); empty with
    /// none.
    pub display: String,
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
    let names = store.role_names().map_err(|error| error.to_string())?;
    let mut roles = role_lines(config, &names);
    if let Some(group) = config
        .shared_charters
        .values()
        .find(|group| group.members.iter().any(|member| member == name))
    {
        for role in &mut roles {
            if role.name != name && group.members.contains(&role.name) {
                role.charter.clear();
            }
        }
    }
    Ok(Triage { text, roles })
}

/// The display names of the configured roles, each as its id and its name,
/// in config order. A role with no name, or no longer configured, is not
/// listed (console-api.md, Display names).
pub fn role_names(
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

/// Each configured role, in config order, with its display name from
/// `names` and its charter's one line. A charter that cannot be read gives
/// an empty line.
pub fn role_lines(
    config: &crate::config::Config,
    names: &std::collections::BTreeMap<String, String>,
) -> Vec<RoleLine> {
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
                display: names.get(name).cloned().unwrap_or_default(),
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
pub fn build_carrying(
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
    // Restore the complete tracked state inside the summary-exclusion frame.
    brief.cache_bytes = None;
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

pub(crate) fn when(at: Timestamp) -> String {
    crate::store::shown_at(at)
}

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

/// The returning-subject block: earlier activations on the subject or its
/// ticket, and the newest one's final text.
fn returning(earlier: &[EarlierActivation], carried: Option<i64>) -> String {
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

fn subject_part(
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
            let post = store.post(id)?;
            (
                String::new(),
                vec![post_entry(&post, since, owners)],
                String::new(),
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
#[allow(clippy::too_many_arguments)] // each is one input of the subject, read by the caller
fn triage_subject(
    store: &Store,
    name: &str,
    role: &Role,
    subject: Subject,
    note: &Post,
    triage: &Triage,
    carried: Option<i64>,
    owners: &Owners,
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
    text += &cut_entry(&post_entry(note, since, owners), each);
    text += &cut_entry(&returning(&earlier, carried), each);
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
            let shown = match role.display.is_empty() {
                true => String::new(),
                false => format!(" ({})", role.display),
            };
            let budget = match role.budget {
                true => "",
                false => " (no daily budget: ask the owner to tag it)",
            };
            format!("- {}{shown}{budget}:", role.name)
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

/// The ask of a triage brief.
fn triage_ask(subject: Subject, kept: &str) -> Part {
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
    let body = match kept {
        "" => body,
        kept => format!("{body}\n\n{kept}"),
    };
    let mut part = whole("The ask", &body, ASK_MAX_BYTES);
    part.text = format!("{}\n", part.text.trim_end());
    part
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
            "Act on post P-{id}{ticket}: answer it, ratify or object to the decision, or \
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
