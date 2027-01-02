//! The arguments of `yard ticket` and of the board's commands (`post`, `read`,
//! `answer`, `react`, `unpark`, `search`, ...): what clap parses for each.
//!
//! Edit it for: A new `yard ticket` subcommand or a new flag on one of these
//! commands.

use super::*;

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TicketCommand {
    /// Create a ticket.
    #[command(visible_alias = "file")]
    New(NewArgs),
    /// Print one ticket and the open tickets that block it.
    Show(TicketShowArgs),

    /// Print the parts a ticket's body opens with: the repo's `ticket.md`
    /// with `--repo`, else the one in `[jobs] templates`.
    Template(TicketTemplateArgs),

    /// Print every ticket, or those that carry every `--label` and the
    /// `--milestone`. Exact matches.
    List(TicketListArgs),

    /// Add a label to a ticket, or take it off with --remove.
    Label(TicketLabelArgs),

    /// Set a ticket's milestone, or clear it with --clear.
    Milestone(TicketMilestoneArgs),

    /// Hold a ticket off the ready list until a condition that ends by
    /// itself. --clear alone removes every such hold; with a kind, that one.
    /// --merge-only instead lets every step run and holds the merge until
    /// --merge-only --clear; a plain --clear leaves it.
    Hold(HoldArgs),
    /// Rule on a `cause_not_found` park that more evidence is needed
    /// (`docs/design/move.md`, section 4a): file an internal task for the
    /// change that captures it, whose PR says `Refs` the ticket's issue and
    /// closes none, and hold the ticket until the next sighting, when it
    /// diagnoses again. Refused, writing nothing, unless the ticket's open
    /// park is `cause_not_found`.
    Capture(TicketCaptureArgs),

    /// Put a ticket at a node of its pipeline (`docs/design/pipeline.md`,
    /// "How the position is derived"): the walk starts there from now on.
    /// The remedy for a `pipeline_changed` park, which it releases. A role's,
    /// under a decision recorded on the ticket. A ticket placed at a job
    /// node (build, fix, repair) runs that node's job next, after any merge
    /// of main owed first, even on a pushed head or with no open finding;
    /// the job's brief carries the decision. A ticket placed at a review
    /// (or a group) runs that review (or all the group's) in full on the
    /// head, and each code or behaviour review after it, under a merge hold
    /// too; the earlier reviews stand, and the merge waits for the new ones.
    /// `second_review` is refused where that review is not due on the head,
    /// with the reason. The merge guard still reads
    /// the head: a ticket placed at the merge merges only a reviewed head
    /// with no open finding. A placement stops a merge not yet sent, and is
    /// refused while the merge call is under way and after the merge.
    Place(TicketPlaceArgs),

    /// Print the ready list: open tickets with no open blocker and no live claim.
    Ready,
    /// Send a ticket back to the old tools (`docs/design/move.md`, section
    /// 6): its saved head pushed to its branch, one comment on its issue with
    /// its blockers, park, decisions and notes, a process label put back and
    /// the trial label taken off. Then the ticket closes, reason `returned`;
    /// its issue stays open. Refused on a running ticket and one with no
    /// issue.
    Return(TicketReturnArgs),

    /// Ask for a ticket to close with no merge, and drop any claim on it.
    /// The next `yard run` posts the note on the issue and closes it.
    Close(TicketCloseArgs),

    /// Open again a closed flake ticket that noted a failure of its test
    /// without reopening (`docs/design/move.md`, section 4a). It starts
    /// again at diagnose.
    Reopen(TicketReopenArgs),

    /// Set the tier for build, fix and review models. A conductor raise for a
    /// deep path changes reviews only and never lowers the tier a role set.
    Tier(TicketTierArgs),

    /// Change an open ticket's title or body. Any role or admin may, whoever
    /// filed it; the event keeps the text it replaced. Blockers, holds and
    /// marks keep their own commands.
    Edit(EditArgs),
    /// Set a ticket's priority: urgent starts before every ticket that is
    /// not, low only when no other ticket of its repo is ready. A level the
    /// owner set is changed only by the owner.
    Priority(TicketPriorityArgs),

    /// Mark a ticket as the fix for its repo's red main, or clear the mark.
    /// While main is red a marked ticket is urgent, starts, and merges in
    /// spite of the hold; while main is green the mark adds nothing. The
    /// mark is cleared when the ticket closes.
    FixesMain(TicketFixesMainArgs),

    /// Mark a ticket for the one host it runs on, `host:<name>`, replacing
    /// any host mark it had; `host --clear` removes it. A marked ticket runs
    /// on no other host, and a host whose worker sets `only_marked` takes
    /// only tickets marked for it whose text came from inside the team. A
    /// host not in [hosts], one that does not list the ticket's repo, and an
    /// `outside` ticket for an `only_marked` host are refused.
    ///
    /// `not-harness:<name>` keeps every job of the ticket, reviews and
    /// verifies included, off the model list entries whose `harness` is that
    /// name; with none left the ticket waits. A name no entry carries is
    /// refused. `--clear` removes it from the ticket, and `--clear
    /// not-harness:<name> --all <repo>` from every ticket of the repo.
    ///
    /// `run` marks a ticket roles work by hand: it is never placed, no job
    /// of it starts, and it closes only by hand. Refused while a job of it
    /// has not ended; setting it releases the ticket's claim and lane.
    /// `run --clear` puts it back on the ready list.
    Mark(MarkArgs),
    /// Make a ticket wait on another. Refuses a cycle.
    Block(TicketBlockArgs),

    /// Remove a ticket's wait on another.
    Unblock(TicketUnblockArgs),
}

/// The flags of `yard react`, in a struct of their own so clap's builder for
/// them gets a frame of its own (see `a_ticket_command_parses_in_a_bounded_stack`).
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct ReactArgs {
    /// The post reacted to, `P-<n>` or `<n>`.
    #[arg(value_parser = lessons::parse_post)]
    pub(crate) post: i64,
    /// One emoji, or `+1`.
    pub(crate) emoji: String,
    /// Who reacts: a member of the post's thread. Checked against the
    /// caller's token: it must be the caller's own name.
    #[arg(long)]
    pub(crate) from: String,
    /// Take the reaction back; one that is not there does nothing.
    #[arg(long)]
    pub(crate) remove: bool,
}

// `yard post`'s page. Boxed there, to keep `Command` small. A doc comment here
// would replace the command's own help.
#[derive(Debug, Clone, Default, Args, Serialize, Deserialize)]
pub(crate) struct PostPageArgs {
    /// A page file, JSON v1, to go with a configured role's message or
    /// question: filled once with that role's rights and never changed
    /// after. See `yard page check`.
    #[arg(long = "page", value_name = "PAGE")]
    #[serde(default)]
    pub(crate) file: Option<PathBuf>,
    /// The page file's text: what `--page` becomes once the client has
    /// read it.
    #[arg(long = "page-body", hide = true)]
    #[serde(default)]
    pub(crate) body: Option<String>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct PostArgs {
    /// Who writes it: a name.
    #[arg(long)]
    pub(crate) from: String,
    /// Who it is for: a name, or `all` alone. Repeat for each name. On a
    /// thread's root each name is an addressee and is subscribed; with
    /// more than one, each is a configured role or `owner`. In a thread
    /// each name not yet subscribed is brought in and gets this post and
    /// the rest. A configured role names a role on a plain post with
    /// `--ask` or `--fyi`, never here; `owner`, `all` and `lane` stay
    /// here. An answer goes
    /// to its question's writer, so needs none, and when given it must
    /// be that. Only a role or the owner names a recipient of a reply
    /// or several of a root; nothing in the body does. `lane` with
    /// `--kind post --ticket <id>` is a note for the job doing the
    /// ticket's work now: sent to it while it runs, or put in the next
    /// author-side job's brief, once. A role or the owner writes one,
    /// never a lane.
    #[arg(long)]
    #[serde(default, deserialize_with = "one_or_many")]
    pub(crate) to: Vec<String>,
    /// A role that must act or answer: it is sent the post and started.
    /// Repeat for each. The same recipient `--to` writes; on a plain post
    /// from a configured role it is how a role is named, and `--to <role>`
    /// is refused there.
    #[arg(long)]
    #[serde(default, deserialize_with = "one_or_many")]
    pub(crate) ask: Vec<String>,
    /// A configured role to inform without starting it: it is subscribed to
    /// the thread and sent the post, and its next run's brief lists it.
    /// Repeat for each. Not a name `--ask` or `--to` gives, and not `owner`.
    /// On a topic root or a reply; a role's root may name roles with
    /// `--fyi` alone.
    #[arg(long)]
    #[serde(default, deserialize_with = "one_or_many")]
    pub(crate) fyi: Vec<String>,
    /// question, answer, decision, alert or post, the kinds a role or the
    /// owner writes. A reply is a post with `--reply-to`; the kinds
    /// `report`, `note` and `reply` are gone. Only yardd writes due, park
    /// or event.
    #[arg(long, value_parser = parse_post_kind)]
    pub(crate) kind: PostKind,
    /// The ticket it is about.
    #[arg(long, value_parser = parse_ticket)]
    pub(crate) ticket: Option<TicketId>,
    /// The post it replies to. A reply must name a post in a topic, and
    /// an answer one in a question's topic.
    #[arg(long, value_parser = lessons::parse_post)]
    pub(crate) reply_to: Option<i64>,
    /// The body, in Markdown, not blank. Open with the point in a normal
    /// sentence; write no title or heading line above the message. A
    /// diagram, a table aligned by spaces or a command goes inside a ```
    /// fence.
    #[arg(
        long,
        required_unless_present = "text_file",
        conflicts_with = "text_file"
    )]
    pub(crate) text: Option<String>,
    /// A file holding the body, or `-` for stdin. The body is Markdown,
    /// not blank. Open with the point in a normal sentence; write no title
    /// or heading line above the message. A diagram, a table aligned by
    /// spaces or a command goes inside a ``` fence.
    #[arg(long, conflicts_with = "text")]
    pub(crate) text_file: Option<PathBuf>,
    /// A decision's reach: ticket (default), which settles its ticket,
    /// or repo, a rule every ticket in the repo must follow.
    #[arg(long, value_parser = parse_reach)]
    pub(crate) reach: Option<ReachKind>,
    /// A repo decision's repo, `owner/name`. Default: the ticket's.
    #[arg(long)]
    pub(crate) repo: Option<String>,
    /// The document a repo decision's rule belongs in, from the repo
    /// root. Required with --reach repo.
    #[arg(long)]
    pub(crate) doc: Option<String>,
    /// The open ticket whose PR writes the rule into --doc. Without it,
    /// yardd files one.
    #[arg(long, value_parser = parse_ticket)]
    pub(crate) doc_ticket: Option<TicketId>,
    /// The decision this one supersedes, `P-<n>`.
    #[arg(long, value_parser = lessons::parse_post)]
    pub(crate) replaces: Option<i64>,
    /// A major decision: it takes effect when the role --to names
    /// ratifies it. A charter diff is major without it. With no --to,
    /// the default ratifier of roles.md section 2b, when the author has
    /// one.
    #[arg(long)]
    pub(crate) major: bool,
    /// Deprecated: the older name of `--to`, taken as `--to` for one
    /// release with a line on stderr saying so.
    #[arg(long = "tag", hide = true)]
    pub(crate) tags: Vec<String>,
    /// On a topic root: the channel, by slug, the topic opens in.
    #[arg(long)]
    pub(crate) work: Option<String>,
    /// With `--work`: what the thread is about, such as a test id or a PR
    /// number. Refused while the channel holds an open
    /// thread with the same key, which the refusal names.
    #[arg(long)]
    pub(crate) key: Option<String>,
    /// The newest post in the thread you have read (`seen:` of `yard
    /// read --topic` or `yard wait`): a reply, answer or question in a
    /// thread is refused, exit 3, while a newer post by someone else
    /// is there.
    #[arg(long, value_parser = lessons::parse_post)]
    pub(crate) seen: Option<i64>,
    /// A file to put on the post: an image or PDF, or UTF-8 text such as
    /// HTML, SVG, Markdown, CSV or JSON. Repeat for each, at most 10.
    /// Each is uploaded first; the post is written only if every one
    /// was taken.
    #[arg(long = "file")]
    #[serde(default)]
    pub(crate) files: Vec<PathBuf>,
    /// Uploads to put on the post, by id: what `--file` becomes once its
    /// files are sent.
    #[arg(long = "file-id", hide = true)]
    #[serde(default)]
    pub(crate) file_ids: Vec<i64>,
    /// A skill of the pack that whoever this post reaches follows for the
    /// rest of its thread (`yard skill list <words>`). Repeat for each, at most 5.
    #[arg(long = "skill")]
    #[serde(default)]
    pub(crate) skills: Vec<String>,
    /// On a role's question to `owner`: a card file, a JSON object of
    /// fields, buttons and starting values the owner answers by a button
    /// (docs/design/console-cards.md). Check it first with `yard card
    /// check`. With a card the question's options may be empty.
    #[arg(long)]
    #[serde(default)]
    pub(crate) card: Option<PathBuf>,
    /// The card file's text: what `--card` becomes once the client has
    /// read it.
    #[arg(long = "card-body", hide = true)]
    #[serde(default)]
    pub(crate) card_body: Option<String>,
    #[command(flatten)]
    #[serde(default)]
    pub(crate) page: Box<PostPageArgs>,
    /// An earlier post of the same thread that this one answers, shown
    /// above it as a quote line. Only for a post inside a thread; use it
    /// when the post answered is not the latest in a long thread.
    #[arg(long, value_parser = lessons::parse_post)]
    #[serde(default)]
    pub(crate) quote: Option<i64>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct UnparkArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    /// The role unparking it. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub(crate) by: Option<String>,
    /// The ruling the ticket goes on with: recorded as a `role` decision
    /// the briefs and the PR body carry, naming the open `spec_gap`
    /// findings it answers. Required on a `spec_gap` park. On a `surveyor`
    /// park it also closes the open findings held for
    /// surveyor whose text starts `UNDECIDED:`, as `yard settle` does: no
    /// fix round runs for them and the ticket goes on. A ruling that needs a
    /// code change is kept as the decision; send the ticket back to fix
    /// citing it, as from any park. Other open findings stay open. At most
    /// 2,000 characters. `--note` is its older name.
    #[arg(long, visible_alias = "note", conflicts_with = "ruling_file")]
    pub(crate) ruling: Option<String>,
    /// A file holding the ruling, or `-` for stdin. `--note-file` is its
    /// older name.
    #[arg(long, visible_alias = "note-file")]
    pub(crate) ruling_file: Option<PathBuf>,
    /// The document that settles the question, relative to the repo:
    /// recorded on the ruling's decision. Needs a ruling.
    #[arg(long)]
    pub(crate) doc: Option<String>,
    /// A file holding the ticket's new body, or `-` for stdin: the
    /// ruling changes what the ticket asks. The old body is kept in
    /// `ticket.body_changed`, and every later brief is built from the
    /// new one. Needs a ruling.
    #[arg(long)]
    #[serde(default)]
    pub(crate) body: Option<PathBuf>,
    /// On a `spec_gap` park: `--doc` already settled the question, so it
    /// was no gap and the review gave the wrong cause. The findings take
    /// cause `implementation`, and the miss counts against the review.
    /// Needs `--doc`, a file on the repo's base branch. Refused on a
    /// `surveyor` park: rule it with `--ruling` alone.
    #[arg(long, requires = "doc")]
    pub(crate) not_a_gap: bool,
    /// On a `no_ci_job` park: the CI job whose `success` on the head
    /// proves the fix, by the name GitHub shows for its check run. It
    /// must run on the pull request. Letters, digits, `.`, `_`, ` ` and
    /// `-`, at most 100 bytes. Needs a ruling.
    #[arg(long, value_parser = parse_ci_job, conflicts_with = "waive_proof")]
    #[serde(default)]
    pub(crate) ci_job: Option<String>,
    /// On a `no_ci_job` park: the fix may merge with no CI job proving
    /// it; the ruling says why. Needs a ruling.
    #[arg(long)]
    #[serde(default)]
    pub(crate) waive_proof: bool,
    /// On a `job_failed` park at the check step: the host, not the
    /// change, failed the check, so it runs again before any repair. A
    /// pass goes on to push and leaves a ruling unused; a failure sends
    /// the job that made the head to repair it, with the ruling. Refused
    /// on any other park.
    #[arg(long)]
    #[serde(default)]
    pub(crate) recheck: bool,
    /// Override a `denied` park: a guard refused the command and a
    /// ratified team decision, `--decision`, rules the refusal false.
    /// The next job runs the recorded command once, word for word.
    #[arg(
        long = "override",
        id = "override",
        requires = "decision",
        conflicts_with_all = ["ruling", "ruling_file", "doc", "body", "ci_job", "waive_proof", "recheck"]
    )]
    #[serde(default)]
    pub(crate) overrides: bool,
    /// The decision, `D-<ticket>-<n>`: a team decision on this ticket,
    /// ratified by a role other than the one that made it, whose text
    /// holds the refused command as a post masks it, byte for byte.
    #[arg(long, requires = "override")]
    #[serde(default)]
    pub(crate) decision: Option<String>,
    /// The role ran the command itself, from outside the lane's
    /// worktree: recorded as `override.ran`, and the job goes on
    /// without running it.
    #[arg(long, requires = "override")]
    #[serde(default)]
    pub(crate) ran: bool,
    /// What the role ran, when it differs from the park's recorded
    /// command (a push from its own clone names the commit by its
    /// hash): recorded in `override.ran` as `ran`, and never checked.
    #[arg(long, requires = "ran", value_parser = parse_text)]
    #[serde(default)]
    pub(crate) ran_as: Option<String>,
    /// On a `job_failed`, `finding_stuck`, `round_limit` or `no_progress`
    /// park: the entry, `<model>[:<effort>]`, of any tier's list of the
    /// parked step that the step's later jobs on this ticket run on, until
    /// it merges or closes (models.md, section 3). The effort is needed
    /// when the list holds the model at more than one. A later `--model`
    /// replaces it. With `--ruling` or `--ruling-file` the ruling is
    /// recorded as for any unpark, and the next job's brief carries it.
    #[arg(
        long,
        conflicts_with_all = ["doc", "body", "not_a_gap", "ci_job", "waive_proof", "recheck", "override"]
    )]
    #[serde(default)]
    pub(crate) model: Option<String>,
    /// Why the ticket goes on: recorded on the unpark's Activity entry
    /// (console-api.md, "A stop's notice"). A park opens no thread, so
    /// this is where the reason is kept, such as the sha of a held
    /// workflow commit pushed by hand. A bare unpark's, with or without
    /// `--recheck`: a ruling says why already.
    #[arg(
        long,
        value_parser = parse_text,
        conflicts_with_all = ["ruling", "ruling_file", "doc", "body", "not_a_gap", "ci_job", "waive_proof", "override"]
    )]
    #[serde(default)]
    pub(crate) why: Option<String>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct ReadArgs {
    /// The name reading.
    #[arg(long = "for", required_unless_present_any = ["id", "topic", "work", "ticket", "repo", "by", "owner"])]
    pub(crate) for_name: Option<String>,
    /// Only posts with an id above this, `P-<n>` or `<n>`; 0 is the start.
    /// With `--topic`: only the thread's posts above it, the root too when
    /// it is above, else left out (`root` is `null` in `--json`). Takes no
    /// `--decisions`.
    #[arg(long, value_parser = lessons::parse_post_cursor)]
    pub(crate) after: Option<i64>,
    /// Only posts of this kind.
    #[arg(long, value_parser = parse_post_kind)]
    pub(crate) kind: Option<PostKind>,
    /// Only questions whose topic is open.
    #[arg(long)]
    pub(crate) open_questions: bool,
    /// The open topics the name takes part in, oldest first: root id,
    /// kind, ticket, the other party, who owes the next post and the
    /// root's first line.
    #[arg(long, conflicts_with_all = ["after", "kind", "open_questions"])]
    pub(crate) open_topics: bool,
    /// With `--open-topics`: every open topic in this channel, whoever its
    /// members are. `--for` is then optional, and
    /// sorts the ones it owes in first.
    #[arg(long, requires = "open_topics")]
    pub(crate) work: Option<String>,
    /// The owner's answers to the name's questions, oldest first: each in
    /// the `read` format, then `signed`, `session` or `unsigned` and the
    /// label of the passkey behind it, or `-`, then `holds` or
    /// `replaced`. A `signed` or `session` answer approves the keep-list
    /// item its question asks about; `session` is one the console made
    /// with `[console] signed_writes` off. An answer to a question
    /// without `keep_list` approves nothing. Then the owner's answers
    /// recorded in a role's session that the name recorded or that
    /// answer its questions, not retracted, oldest said first: name,
    /// said at, `owner`, the recording role, `owner_session`, ticket,
    /// topic and words, then `in_session` and `holds` or `replaced`.
    /// Every form gives a keep-list record for its recorder only whole to
    /// that role alone, and to another as one line with no words: it
    /// needs a confirmed record.
    /// From an activation, every form first prints each `repo` decision
    /// recorded in any repo since it last read decisions, marked `new:`,
    /// and moves that point to now, so a decision the guard refused can
    /// be made again (roles.md section 5).
    #[arg(long, conflicts_with_all = ["after", "kind", "open_questions", "open_topics"])]
    pub(crate) decisions: bool,
    /// With `--decisions`: every live decision on this ticket and on
    /// the tickets joined to it, newest recorded first, one line each,
    /// with every owner answer on them, whoever asked and whichever
    /// role recorded it, at the time the owner gave it and marked
    /// `holds` or `replaced`. Takes no `--for`.
    #[arg(long, requires = "decisions", conflicts_with = "for_name", value_parser = parse_ticket)]
    pub(crate) ticket: Option<TicketId>,
    /// With `--decisions`: every live `repo` decision of this repo,
    /// newest first, one line each. Takes no `--for`.
    #[arg(long, requires = "decisions", conflicts_with = "for_name")]
    pub(crate) repo: Option<String>,
    /// With `--decisions`: the owner's rulings as one list, newest said
    /// first, one line each: every owner answer recorded in session and
    /// every console answer that holds, each with its id, when the owner
    /// said it, its subject (`ticket <id>`, `topic <post>` or `-`), where
    /// it came from and the owner's words whole. Takes no `--for`,
    /// `--ticket`, `--repo`, `--topic` or `--by`.
    #[arg(long, requires = "decisions", conflicts_with_all = ["for_name", "ticket", "repo", "topic", "by"])]
    #[serde(default)]
    pub(crate) owner: bool,
    /// With `--owner`: also the answers that do not hold (pending, used,
    /// expired, ended, replaced or retracted), each marked with its state
    /// and naming what replaced or ended it.
    #[arg(long, requires = "owner")]
    #[serde(default)]
    pub(crate) all: bool,
    /// Without `--decisions`: every write of this role's activations a
    /// headline reports, newest first, one line each (roles.md, section
    /// 10): its decisions, journal lines (a role reads only its own),
    /// commitments added, done or dropped, lessons added, replaced or
    /// retired, and topics opened. With `--decisions`: every decision
    /// this role recorded, newest first, one line each, marked `holds`,
    /// `replaced` or `awaiting its ratifier`: its decision posts and its
    /// rulings on tickets. An owner answer it recorded in session is not
    /// listed; that is `--for`. Takes no `--for`, `--ticket`, `--repo`
    /// or `--topic`.
    #[arg(long, conflicts_with_all = ["for_name", "ticket", "repo", "topic", "id", "after", "kind", "open_questions", "open_topics"])]
    pub(crate) by: Option<String>,
    /// With `--by`: only what was recorded in the last `<n>h` or `<n>d`,
    /// or at or after a time, `YYYY-MM-DDTHH:MMZ`.
    #[arg(long, requires = "by", value_parser = parse_since_or_at)]
    pub(crate) since: Option<Since>,
    /// One post by id, `P-<n>` or `<n>`, unfiltered.
    #[arg(long, value_parser = lessons::parse_post, conflicts_with_all = ["for_name", "after", "kind", "open_questions", "open_topics", "decisions"])]
    pub(crate) id: Option<i64>,
    /// Earlier texts of --id, oldest first, with revision, editor and time.
    #[arg(long, requires = "id", conflicts_with_all = ["for_name", "topic", "work", "ticket", "repo", "by", "owner", "after", "kind", "open_questions", "open_topics", "decisions", "all", "since"])]
    #[serde(default)]
    pub(crate) history: bool,
    /// The topic this post is in: a line with its root, state and who
    /// owes the next post, then the root and every reply in order, then
    /// `seen: <id>`, the newest post's id, to pass as `--seen`. With
    /// `--decisions`: every owner answer on that topic, console or in
    /// session, whoever asked and whichever role recorded it, newest
    /// recorded first, one line each, at the time the owner gave it and
    /// marked `holds` or `replaced`. Takes no `--for`. With `--after`:
    /// only the posts above it, and `seen:` still the newest post.
    #[arg(long, value_parser = lessons::parse_post, conflicts_with_all = ["for_name", "kind", "open_questions", "open_topics", "id"])]
    pub(crate) topic: Option<i64>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct AnswerArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    /// The role answering. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub(crate) by: Option<String>,
    /// The answer.
    #[arg(
        long,
        required_unless_present_any = ["text_file", "owner_said"],
        conflicts_with_all = ["text_file", "owner_said"]
    )]
    pub(crate) text: Option<String>,
    /// A file holding the answer, or `-` for stdin.
    #[arg(long, conflicts_with = "owner_said")]
    pub(crate) text_file: Option<PathBuf>,
    /// The owner's answer, given in this role's session: their words,
    /// quoted, with nothing added. Recorded as the owner's answer
    /// (kind `owner_session`), with the caller as `recorded_by`. A role
    /// only. An answer to a `keep_list` question is pending until the
    /// owner confirms it; when the caller asked it, the answer is for the
    /// caller only and the ticket stays parked.
    #[arg(long)]
    pub(crate) owner_said: Option<String>,
    /// When the owner said it: RFC 3339 with an offset, or Unix
    /// milliseconds. Default: now.
    #[arg(long, requires = "owner_said")]
    pub(crate) said_at: Option<String>,
    /// For a job's `question` park: the earlier job node of the
    /// ticket's pipeline to run next, as when the answer shows the
    /// diagnosis was wrong. Default: the node that asked runs again.
    #[arg(long)]
    pub(crate) then: Option<String>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct SearchArgs {
    /// The words; a record matches when it holds every one.
    #[arg(required = true)]
    pub(crate) words: Vec<String>,
    #[arg(long, value_parser = ["post", "decision", "journal", "lesson", "commitment"])]
    pub(crate) kind: Option<String>,
    /// Records written by this role: a post's sender, a decision's maker.
    #[arg(long)]
    pub(crate) role: Option<String>,
    #[arg(long, value_parser = parse_ticket)]
    pub(crate) ticket: Option<TicketId>,
    /// Only records written within `<n>h` or `<n>d`.
    #[arg(long, value_parser = parse_since)]
    pub(crate) since: Option<i64>,
    /// At most this many. Default 50.
    #[arg(long)]
    pub(crate) limit: Option<usize>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
#[command(group(clap::ArgGroup::new("text").required(true).multiple(true).args(["title", "body_file", "labels", "summary", "visible"])))]
pub struct EditArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    /// The revision the edit was written from, as `yard ticket show`
    /// prints it. Required: an edit from another revision, or with none,
    /// is refused, and the refusal names the current one.
    #[arg(long)]
    pub(crate) at: Option<i64>,
    /// The new title.
    #[arg(long)]
    pub(crate) title: Option<String>,
    /// A file holding the new body, or `-` for stdin.
    #[arg(long)]
    pub(crate) body_file: Option<PathBuf>,
    /// The new summary: one plain line of at most 140 bytes saying what
    /// the change does for the owner or the team. Alone, it changes no
    /// text and needs no --at.
    #[arg(long)]
    #[serde(default)]
    pub(crate) summary: Option<String>,
    /// Whether the owner will notice the change, `yes` or `no`; the flag
    /// alone is `yes`. Alone, it changes no text and needs no --at.
    #[arg(long, num_args = 0..=1, default_missing_value = "yes", value_parser = parse_yes_no)]
    #[serde(default)]
    pub(crate) visible: Option<bool>,
    /// Edit while a job of the ticket runs. That job keeps the brief it
    /// started with; the next job reads the new text.
    #[arg(long)]
    pub(crate) running: bool,
    /// A label to add, free text such as `area:console`. Repeat for
    /// each. Alone, it changes no text and needs no --at.
    #[arg(long = "label")]
    #[serde(default)]
    pub(crate) labels: Vec<String>,
    /// The role editing it. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub(crate) by: Option<String>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct MarkArgs {
    /// The ticket, then the mark: `host:<name>`, `host` with --clear,
    /// `not-harness:<name>` or `run`. With --all, the mark alone.
    #[arg(required = true, num_args = 1..=2, value_names = ["TICKET", "MARK"])]
    pub(crate) args: Vec<String>,
    /// Remove the mark.
    #[arg(long)]
    pub(crate) clear: bool,
    /// On a placed ticket: move it even though its last job's work is not
    /// saved, giving that work up. The new host starts from the pushed
    /// branch, else the newest save, else fresh from the base.
    #[arg(long, conflicts_with = "clear")]
    pub(crate) from_branch: bool,
    /// With --clear and a `not-harness:` mark: remove it from every
    /// ticket of this repo.
    #[arg(long, requires = "clear", value_name = "REPO")]
    pub(crate) all: Option<String>,
    /// The role setting it. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub(crate) by: Option<String>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct HoldArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    /// Until 00:00 of this day in the owner's time zone, YYYY-MM-DD; replaces any date hold.
    /// With --clear, no day. With --merge-only, a one-shot trigger
    /// (`ticket:<id>:merged`, `main:<owner>/<name>:green:<sha>` and the rest)
    /// that clears the merge hold when it fires, with no run.
    #[arg(long, num_args = 0..=1, default_missing_value = "")]
    pub(crate) until: Option<String>,
    /// Until a sighting comment lands on the ticket's issue.
    #[arg(long)]
    pub(crate) sighting: bool,
    /// Until this issue of the repo closes. Repeat for several.
    #[arg(long)]
    pub(crate) issue: Vec<i64>,
    /// Hold until cleared, on another repo's GitHub issue or pull request
    /// (`https://github.com/<owner>/<repo>/issues/<n>` or `/pull/<n>`);
    /// repeatable
    #[arg(long, value_name = "URL")]
    #[serde(default)]
    pub external: Vec<String>,
    #[arg(long)]
    pub(crate) clear: bool,
    /// Hold the merge only: jobs, checks, reviews and fix rounds run, and
    /// the ticket waits at merge until --merge-only --clear or its --until
    /// fires. Takes --why when set; may be set on a running ticket.
    #[arg(long, conflicts_with_all = ["sighting", "issue", "external"])]
    pub(crate) merge_only: bool,
    /// Why the merge waits, one line of at most 200 bytes. With
    /// --merge-only only.
    #[arg(long)]
    pub(crate) why: Option<String>,
    /// The role setting it. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub(crate) by: Option<String>,
}

impl HoldArgs {
    /// Whether this sets an external hold, which GitHub is read for first.
    pub(crate) fn reads_github(&self) -> bool {
        !self.external.is_empty() && !self.clear && !self.merge_only
    }
}

/// `yard set`'s arguments, in their own struct so the subcommands' parser
/// keeps its stack frame (a debug build's is near a test thread's stack).
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct SetArgs {
    /// The key, such as `models.fix` or `waits.ci_minutes`.
    pub(crate) key: String,
    /// The value, as TOML: `3`, `"x"`, `["model-a", "model-b"]`. A model
    /// list names models only; each entry is the file's.
    #[arg(required_unless_present = "clear", conflicts_with = "clear")]
    pub(crate) value: Option<String>,
    /// Put the file's value back.
    #[arg(long)]
    pub(crate) clear: bool,
    /// Check the change and print the old and new state, writing nothing.
    /// For the `repos.<name>.*` keys.
    #[arg(long)]
    #[serde(default)]
    pub(crate) dry_run: bool,
    /// The caller's ratified major decision, for a change that needs one.
    #[arg(long, value_parser = lessons::parse_post)]
    #[serde(default)]
    pub(crate) decision: Option<i64>,
    /// Why, at most 200 bytes. Required without `--dry-run`.
    #[arg(long, required_unless_present = "dry_run")]
    pub(crate) why: Option<String>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
#[command(group(clap::ArgGroup::new("why_for").args(["priority", "fixes_main"]).multiple(true)))]
pub struct NewArgs {
    /// The repository the ticket's change lands in, as owner/name.
    #[arg(long)]
    pub(crate) repo: String,
    #[arg(long)]
    pub(crate) title: String,
    /// What the change does for the owner or the team, in one plain line
    /// of at most 140 bytes with no code names (descriptions.md, section
    /// 3). Required.
    #[arg(long)]
    pub(crate) summary: String,
    /// The owner will notice the change: app behaviour, cost, alerts they
    /// get, what they must do. `yes` or `no`; the flag alone is `yes`.
    /// Default no.
    #[arg(long, num_args = 0..=1, default_value = "no", default_missing_value = "yes", value_parser = parse_yes_no)]
    #[serde(default)]
    pub(crate) visible: bool,
    /// A file holding the body, or `-` for stdin. No file means no body.
    #[arg(long)]
    pub(crate) body_file: Option<PathBuf>,
    /// File even when the opening parts have warnings.
    #[arg(long)]
    #[serde(default)]
    pub(crate) as_is: bool,
    /// task, bug or sweep.
    #[arg(long, default_value = "task", value_parser = parse_kind)]
    pub(crate) kind: TicketKind,
    /// small, normal or deep. Default normal.
    #[arg(long, value_parser = parse_tier)]
    pub(crate) tier: Option<Tier>,
    /// urgent, normal or low. Default normal, set by nobody.
    #[arg(long, value_parser = parse_priority)]
    pub(crate) priority: Option<Priority>,
    /// Why the priority or the mark, one line of at most 200 bytes.
    /// Required for urgent and for --fixes-main.
    #[arg(long, requires = "why_for")]
    pub(crate) why: Option<String>,
    /// Mark the ticket as the fix for its repo's red main.
    #[arg(long)]
    #[serde(default)]
    pub(crate) fixes_main: bool,
    /// Mark the ticket for the one host it runs on, `host:<name>` or the
    /// bare `<name>`, as it is filed (a role or admin; it needs yardd).
    /// Refused, filing nothing, as `yard ticket mark` refuses the mark: a
    /// host not in [hosts], one that does not list the repo, and an
    /// `outside` ticket for an `only_marked` host.
    #[arg(long)]
    #[serde(default)]
    pub(crate) host: Option<String>,
    /// Never publish this ticket to GitHub.
    #[arg(long)]
    pub(crate) internal: bool,
    /// The ticket's GitHub issue, when it has one.
    #[arg(long)]
    pub(crate) github_issue: Option<i64>,
    /// A ticket that must close first. Repeat for several.
    #[arg(long = "blocked-by", value_parser = parse_ticket)]
    pub(crate) blocked_by: Vec<TicketId>,
    /// Diagnose before the build, whatever the kind.
    #[arg(long)]
    #[serde(default)]
    pub(crate) diagnose_first: bool,
    /// The repo milestone it is filed in, set in the same write (order.md,
    /// section 3). A name the repo does not have is refused, filing
    /// nothing, and the command lists the repo's unfinished milestones.
    /// Without it, a repo with milestones says the ticket has none.
    #[arg(long)]
    #[serde(default)]
    pub(crate) milestone: Option<String>,
    /// A label to give it, free text such as `area:console`. Repeat for
    /// each.
    #[arg(long = "label")]
    #[serde(default)]
    pub(crate) labels: Vec<String>,
    /// Who files it, recorded as the ticket's filer. Checked against the
    /// caller's token: it must be the caller's own name. Default: the caller.
    #[arg(long)]
    pub(crate) by: Option<String>,
}

/// `yes` or `no`, for `--visible`.
pub(super) fn parse_yes_no(value: &str) -> Result<bool, String> {
    match value {
        "yes" => Ok(true),
        "no" => Ok(false),
        other => Err(format!("yes or no, not {other}")),
    }
}

/// `yard settle`'s arguments, in a struct of their own so the root
/// parser's frame stays small (`a_ticket_command_parses_in_a_bounded_stack`).
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct SettleArgs {
    #[arg(value_parser = parse_ticket)]
    pub(crate) ticket: TicketId,
    /// The role ruling. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub(crate) by: Option<String>,
    /// The findings settled, by id.
    #[arg(required = true)]
    pub(crate) findings: Vec<i64>,
    /// The ruling: why the findings are settled, in one line. Recorded as
    /// a `role` decision and stored as `ruling` on `findings.settled`. A
    /// role must give it; the owner and admin need not. `--text` is its
    /// older name.
    #[arg(long, visible_alias = "text")]
    #[serde(default, alias = "text")]
    pub(crate) ruling: Option<String>,
}

/// `--to`, `--ask` or `--fyi` as sent to yardd: a list, or from an older client one name or
/// none.
fn one_or_many<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum To {
        One(String),
        Many(Vec<String>),
    }
    Ok(match Option::<To>::deserialize(deserializer)? {
        None => Vec::new(),
        Some(To::One(name)) => vec![name],
        Some(To::Many(names)) => names,
    })
}

#[cfg(test)]
mod help_tests {
    use super::*;

    #[test]
    fn every_post_kind_the_help_names_parses() {
        let cmd = PostArgs::augment_args(clap::Command::default().name("post"));
        let arg = cmd.get_arguments().find(|a| a.get_id() == "kind").unwrap();
        let help = arg.get_help().unwrap().to_string();
        let list = |text: &str| -> Vec<String> {
            text.replace(" or ", ",")
                .split(',')
                .map(|s| s.trim().to_string())
                .collect()
        };
        let first = help.split(", the kinds").next().unwrap();
        let mut names = list(first);
        let tail = help
            .split("Only yardd writes ")
            .nth(1)
            .expect("yardd kinds");
        names.extend(list(tail.trim_end_matches('.')));
        for want in ["due", "event", "post"] {
            assert!(names.iter().any(|n| n == want), "help omits {want}: {help}");
        }
        for name in &names {
            assert!(
                parse_post_kind(name).is_ok(),
                "help names `{name}`, which does not parse"
            );
        }
    }
}
