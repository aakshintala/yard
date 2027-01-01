//! The store's one error type, `StoreError`, and how each case reads.
//!
//! Edit it for: A new way a store call can fail, or the words one reads
//! with. Re-exported from `store/mod.rs` as `crate::store::StoreError`.

use super::{Post, commitments, lessons};
use crate::values::ids::{TicketId, Timestamp};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(
        "yardd{} owns the store {}: it is the one writer, so run this without --direct, \
         or stop yardd first",
        .pid.map(|pid| format!(" (pid {pid})")).unwrap_or_default(),
        .path.display()
    )]
    Owned {
        path: std::path::PathBuf,
        pid: Option<u32>,
    },
    #[error(
        "another process has the store {} open for writing, such as a `yard --direct` command: \
         wait for it to end, then start yardd",
        .path.display()
    )]
    OpenElsewhere { path: std::path::PathBuf },
    #[error("the store's owner lock {} cannot be used: {source}", path.display())]
    OwnerLock {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("the backup before a migration could not be made in {}: {source}", path.display())]
    PreMigrationBackup {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    #[error("the migration marker {} could not be written or removed: {source}", path.display())]
    MigrationMarker {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    #[error(
        "the database {} has a migration pending: open it with yardd or the yard CLI first, which keep a copy",
        .0.display()
    )]
    MigrationPending(std::path::PathBuf),
    #[error("the database could not be put in WAL mode (journal mode is {0})")]
    NotWal(String),
    #[error(
        "the database is older than migration 0000_baseline ({0}): open it first with a build from before the squash, then with this one"
    )]
    BeforeBaseline(String),
    #[error("the database has migration {0} applied, which this build does not know: it is newer")]
    UnknownMigration(String),
    /// A ticket's event row that does not parse, read by a brake or a stop
    /// (t-1090).
    #[error("ticket {ticket}'s event {seq} ({name}) cannot be read: {source}")]
    BadEvent {
        ticket: TicketId,
        seq: i64,
        name: String,
        source: serde_json::Error,
    },
    /// A ticket's kept state is another version's, or behind its events.
    #[error(
        "{}the kept ticket state is not ready for this build: start yardd, which rebuilds it, \
         or with yardd running use `yard state rebuild {}`",
        .ticket.map(|ticket| format!("ticket {ticket}: ")).unwrap_or_default(),
        .ticket.map(|ticket| ticket.to_string()).unwrap_or("--all".to_string())
    )]
    StateNotReady { ticket: Option<TicketId> },
    #[error("the check of the kept ticket state was stopped before it ended")]
    StateCheckStopped,
    #[error("ticket {0} does not exist")]
    NoTicket(TicketId),
    #[error("ticket {0} is closed")]
    Closed(TicketId),
    #[error("ticket {ticket} is blocked by {}", list(.by))]
    Blocked { ticket: TicketId, by: Vec<TicketId> },
    #[error("ticket {0} is held: `yard ticket hold {0} --clear` lifts it")]
    Held(TicketId),
    #[error("ticket {ticket} is claimed by {holder} until {}", .expires_at.0)]
    AlreadyClaimed {
        ticket: TicketId,
        holder: String,
        expires_at: Timestamp,
    },
    #[error("ticket {ticket} cannot be blocked by {by}: {by} already waits on {ticket}")]
    Cycle { ticket: TicketId, by: TicketId },
    #[error("{holder} no longer holds the claim on ticket {ticket}")]
    ClaimLost { ticket: TicketId, holder: String },
    #[error("finding {finding} is not an open finding of ticket {ticket}")]
    NotOpen {
        ticket: TicketId,
        finding: crate::values::ids::FindingId,
    },
    #[error("{reason}")]
    Refused { ticket: TicketId, reason: String },
    /// An owner answer recorded in session, or its retraction, refused.
    #[error("{0}")]
    OwnerSaid(String),
    #[error(
        "\"{0}\" is not a name: use lowercase letters, digits, hyphens and underscores, starting with a letter"
    )]
    BadName(String),
    #[error("all names everyone, so it cannot be a sender")]
    ReservedSender,
    #[error("the body is blank")]
    BlankPost,
    #[error("--major, --reach, --repo, --doc, --doc-ticket and --replaces are for a decision only")]
    ReachNotDecision,
    #[error("{0}")]
    ReachRefused(String),
    /// A text edit named an older revision; clients can reapply to this text.
    #[error("post {post} is at revision {revision}: {text}")]
    PostRevision {
        post: i64,
        revision: i64,
        text: String,
    },
    /// An edit failed a board rule: author, protected, no_change or size.
    #[error("{reason}")]
    PostEdit { code: &'static str, reason: String },
    #[error("post {0} does not exist")]
    NoPost(i64),
    #[error("an answer must name the question it replies to, with --reply-to")]
    AnswerWithoutQuestion,
    #[error("post {0} is not a question, so an answer cannot reply to it")]
    NotAQuestion(i64),
    #[error("open questions are questions: no other kind can be filtered as open")]
    OpenNotQuestion,
    #[error("post {0} is in no topic: a topic starts at a root post")]
    NotInTopic(i64),
    #[error("thread {0} is settled already: its question is answered or yardd resolved it")]
    Settled(i64),
    #[error("question {0} is settled already: it was answered, dismissed, closed or withdrawn")]
    QuestionSettled(i64),
    /// A post into a topic written against a stale read: `newer` are the
    /// topic's posts after `seen`, `newest` the topic's newest post.
    #[error("newer posts since {seen}; read them and post again with --seen {newest}")]
    Stale {
        seen: i64,
        newest: i64,
        newer: Vec<Post>,
    },
    /// A `--seen` that names no post of the topic, or is on a root post.
    #[error("{0}")]
    BadSeen(String),
    #[error("{name} is not a party to topic {topic}, so cannot write in it")]
    NotAParty { name: String, topic: i64 },
    #[error("a post in topic {topic} by this sender goes to {derived}, not {given}")]
    WrongAddressee {
        given: String,
        derived: String,
        topic: i64,
    },
    #[error(
        "name who the post is for, with --to; a role names a role on a plain post with --ask or --fyi"
    )]
    NoAddressee,
    #[error("only yardd writes a post of kind due, when a commitment fires")]
    DueByPost,
    #[error("only yardd writes a post of kind park, when a ticket parks")]
    ParkByPost,
    /// A board rule of threads with several members refused the post.
    #[error("{0}")]
    Board(String),
    /// A channel's name or slug that another place already has.
    #[error("{0}")]
    Taken(String),
    /// A picture was refused: `code` is `type`, `size` or `dimensions`.
    #[error("{reason}")]
    Picture { code: &'static str, reason: String },
    /// A file was refused: `code` is `kind`, `size`, `files` or `missing`.
    #[error("{reason}")]
    File { code: &'static str, reason: String },
    /// A shelf write was refused (console-api.md, The channel's shelf):
    /// `code` is `ref`, `title`, `duplicate`, `work` or `missing`.
    #[error("{reason}")]
    Shelf { code: &'static str, reason: String },
    /// A write of a named page was refused (docs/design/pages.md, Named pages).
    #[error("{0}")]
    LivePage(String),
    /// `files/` beside the database could not be read or written.
    #[error("files: {0}")]
    Files(String),
    #[error(
        "\"{0}\" is not a trigger; the forms are: {forms}; for example at:2027-01-07T09:00",
        forms = commitments::TRIGGER_FORMS
    )]
    BadTrigger(String),
    #[error(
        "at:{0} is skipped: the clocks go forward past it and never read it; name another \
         time"
    )]
    SkippedTime(String),
    #[error("{0} is not in the future: act now instead")]
    PastTime(String),
    #[error("{role} has {cap} open commitments, the cap: mark one done or drop it first")]
    CommitmentCap { role: String, cap: u32 },
    /// A limit on repeating commitments (roles.md section 2a) refused it.
    #[error("{0}")]
    Repeat(String),
    /// A rule of `count:` commitments (roles.md section 2a) refused it.
    #[error("{0}")]
    Count(String),

    /// `--on-time` on a trigger that is not `at:` or `in:` (D-1476-1).
    #[error("{0}")]
    OnTime(String),
    /// `--ticket` on a trigger that is not timed (D-1477-1).
    #[error("{0}")]
    ReminderTicket(String),
    /// `at:` or `in:` without `--no-event`, or `--no-event` elsewhere.
    #[error("{0}")]
    NoEvent(String),
    /// `done` on a commitment with a time trigger that has not fired
    /// (roles.md section 2a).
    #[error("{0}")]
    NotFired(String),
    #[error("the text is blank")]
    BlankCommitmentText,
    #[error(
        "\"its role read it\" is the text yard writes when a read closes a commitment; say how this one was finished"
    )]
    ReservedCommitmentText,
    #[error("the text is {0} bytes; at most {max} are allowed", max = commitments::TEXT_MAX_BYTES)]
    CommitmentTextTooLong(usize),
    #[error("commitment C-{0} does not exist")]
    NoCommitment(i64),
    #[error(
        "commitment C-{id} is {state}: only an open or fired one can be marked done or dropped"
    )]
    CommitmentNotLive { id: i64, state: String },
    #[error("\"{0}\" is not a scope; the forms are: {forms}", forms = lessons::SCOPE_FORMS)]
    BadScope(String),
    #[error(
        "\"park:{0}\" names no park reason; the reasons are: {reasons}",
        reasons = lessons::park_reasons().join(", ")
    )]
    BadParkReason(String),
    #[error("name at least one scope with --scope")]
    NoScope,
    #[error("the scope always cannot be combined with another scope")]
    AlwaysWithOthers,
    #[error(
        "\"{0}\" is not evidence: name a post P-<id>, an event E-<seq>, a miss M-<id>, an \
         activation A-<id>, a journal line J-<id> or a refusal R-<id>"
    )]
    BadEvidence(String),
    #[error("evidence {0} does not exist")]
    NoEvidence(String),
    /// `yard host resume` named no dispatch stop in force.
    #[error("{0}")]
    NoDispatchStop(String),
    #[error("a command lesson holds its command in a code span: `like this`")]
    NoCodeSpan,
    #[error("the text is blank")]
    BlankLessonText,
    #[error("the text is {0} bytes; at most {max} are allowed", max = commitments::TEXT_MAX_BYTES)]
    LessonTextTooLong(usize),
    #[error("a lesson is one paragraph on one line: the text has a line break")]
    LessonTextLines,
    #[error("lesson L-{0} does not exist")]
    NoLesson(i64),
    #[error("lesson L-{0} is retired: only a live lesson can be replaced, rescoped or retired")]
    LessonNotLive(i64),
    #[error("lesson L-{id} is {owner}'s, not {role}'s")]
    NotOwnLesson {
        id: i64,
        role: String,
        owner: String,
    },
    #[error(
        "lessons_always_max_bytes is {max}: the always part of a brief is {size} bytes now and \
         would be {with} bytes with this one; retire or narrow one first"
    )]
    AlwaysBudget {
        max: usize,
        size: usize,
        with: usize,
    },
    #[error(
        "\"{0}\" is not a subject: write topic:<id>, post:<id>, park:<seq>, due:<id> or improve"
    )]
    BadSubject(String),
    #[error("event E-{0} is not a parked event")]
    NoParkEvent(i64),
    #[error("no activation A-{0}")]
    NoActivation(i64),
    #[error("no session S-{0}")]
    NoSession(i64),
    #[error("journal line J-{0} does not exist")]
    NoJournalLine(i64),
    /// A journal rule refused the call (roles.md, section 10).
    #[error("{0}")]
    Journal(String),
    /// An entry rule refused the call (roles.md, section 2d).
    #[error("{0}")]
    Entry(String),
    #[error("no entry {0}")]
    NoEntry(String),
    /// `yard search` or `yard query` refused or stopped the call
    /// (roles.md, section 10, Looking things up).
    #[error("{0}")]
    Lookup(String),
    /// `yard milestone rank` refused (console-api.md, Amendment 25).
    #[error("{0}")]
    Milestone(String),
    /// The session log's readers (harness.md section 3) refused the call.
    #[error("{0}")]
    SessionRefused(String),
    /// `yard set` refused: the value is out of bounds, fails the load
    /// check, or was set by admin (`docs/design/settings.md`).
    #[error("{0}")]
    SettingRefused(String),
    /// An activation or topic attach rule refused the call.
    #[error("{0}")]
    Activation(String),
    /// The decision guard refused a decision (roles.md section 5).
    #[error("{0}")]
    UnreadDecisions(String),
    #[error("\"{0}\" is not a kind of miss: context or commitment")]
    BadMissKind(String),
    #[error("say why, with --why")]
    BlankWhy,
    #[error("\"{0}\" is not a day: write YYYY-MM-DD")]
    BadDay(String),
    #[error("a count cannot be negative")]
    NegativeCount,
    #[error("{0} is not a role: the roles are surveyor, flywheel and switchyard")]
    UnknownRole(String),
    #[error("say what the role is doing: --doing is blank")]
    BlankDoing,
    /// The text could not be cleaned of secrets, so nothing was written; the
    /// chief is alerted ([`crate::store::Store::remover_failed`]).
    #[error(transparent)]
    RemoverFailed(#[from] crate::values::redact::RemoverFailed),
}

fn list(tickets: &[TicketId]) -> String {
    let names: Vec<String> = tickets.iter().map(TicketId::to_string).collect();
    names.join(", ")
}
