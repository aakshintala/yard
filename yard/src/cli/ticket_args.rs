use super::*;

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TicketCommand {
    /// Create a ticket.
    #[command(visible_alias = "file")]
    New(NewArgs),
    /// Print one ticket and the open tickets that block it.
    Show {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
    },
    /// Print the parts a ticket's body opens with: the repo's `ticket.md`
    /// with `--repo`, else the one in `[jobs] templates`.
    Template {
        /// `<owner>/<name>`, a configured repo.
        #[arg(long)]
        repo: Option<String>,
    },
    /// Print every ticket, or those that carry every `--label` and the
    /// `--milestone`. Exact matches.
    List {
        /// A label the ticket carries. Repeat for several: all must match.
        #[arg(long)]
        label: Vec<String>,
        #[arg(long)]
        milestone: Option<String>,
    },
    /// Add a label to a ticket, or take it off with --remove.
    Label {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        label: String,
        #[arg(long)]
        remove: bool,
    },
    /// Set a ticket's milestone, or clear it with --clear.
    Milestone {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        #[arg(required_unless_present = "clear", conflicts_with = "clear")]
        milestone: Option<String>,
        #[arg(long)]
        clear: bool,
    },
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
    Capture {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// The capture ticket's title.
        #[arg(long)]
        title: String,
        /// A file holding the capture ticket's body, or `-` for stdin: what
        /// to capture and why. yardd adds the ticket's id, `Refs #<issue>`
        /// and what the diagnoses ruled out.
        #[arg(long, required = true)]
        body_file: Option<PathBuf>,
        /// The role ruling. Checked against the caller's token: it must be
        /// the caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Put a ticket at a node of its pipeline (`docs/design/pipeline.md`,
    /// "How the position is derived"): the walk starts there from now on.
    /// The remedy for a `pipeline_changed` park, which it releases. A role's,
    /// under a decision recorded on the ticket. The merge guard still reads
    /// the head: a ticket placed at the merge merges only a reviewed head
    /// with no open finding.
    Place {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// A node of the ticket's pipeline (`yard pipeline show`).
        node: String,
        /// The decision on this ticket that says why, `D-<ticket>-<n>`.
        #[arg(long)]
        decision: String,
        /// The role placing it. Checked against the caller's token: it must
        /// be the caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Print the ready list: open tickets with no open blocker and no live claim.
    Ready,
    /// Send a ticket back to the old tools (`docs/design/move.md`, section
    /// 6): its saved head pushed to its branch, one comment on its issue with
    /// its blockers, park, decisions and notes, a process label put back and
    /// the trial label taken off. Then the ticket closes, reason `returned`;
    /// its issue stays open. Refused on a running ticket and one with no
    /// issue.
    Return {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// Why it goes back. Written into the comment.
        #[arg(long, value_parser = parse_why)]
        why: String,
        /// The role sending it back. Checked against the caller's token: it
        /// must be the caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Ask for a ticket to close with no merge, and drop any claim on it.
    /// The next `yard run` posts the note on the issue and closes it.
    Close {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// Why it closes: won't-do, duplicate, split, abandoned.
        #[arg(long, value_parser = parse_note)]
        note: String,
        /// The role deciding the close. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Set a ticket's review tier. The conductor may raise it to deep later,
    /// when the diff touches a deep path; a tier here never lowers that.
    Tier {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// small, normal or deep.
        #[arg(value_parser = parse_tier)]
        tier: Tier,
        /// The role setting the tier. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Change an open ticket's title or body. Any role or admin may, whoever
    /// filed it; the event keeps the text it replaced. Blockers, holds and
    /// marks keep their own commands.
    Edit(EditArgs),
    /// Set a ticket's priority: urgent starts before every ticket that is
    /// not, low only when no other ticket of its repo is ready. A level the
    /// owner set is changed only by the owner.
    Priority {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// urgent, normal or low.
        #[arg(value_parser = parse_priority)]
        level: Priority,
        /// Why, one line of at most 200 bytes. Required for urgent.
        #[arg(long)]
        why: Option<String>,
        /// The role setting it. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Mark a ticket as the fix for its repo's red main, or clear the mark.
    /// While main is red a marked ticket is urgent, starts, and merges in
    /// spite of the hold; while main is green the mark adds nothing. The
    /// mark is cleared when the ticket closes.
    FixesMain {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// Clear the mark instead of setting it.
        #[arg(long)]
        clear: bool,
        /// Why, one line of at most 200 bytes. Required when setting.
        #[arg(long)]
        why: Option<String>,
        /// The role setting it. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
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
    Block {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// The ticket that must close first.
        #[arg(long, value_parser = parse_ticket)]
        by: TicketId,
    },
    /// Remove a ticket's wait on another.
    Unblock {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        #[arg(long, value_parser = parse_ticket)]
        by: TicketId,
    },
}

/// The flags of `yard react`, in a struct of their own so clap's builder for
/// them gets a frame of its own (see `a_ticket_command_parses_in_a_bounded_stack`).
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct ReactArgs {
    /// The post reacted to.
    pub post: i64,
    /// One emoji, or `+1`.
    pub emoji: String,
    /// Who reacts: a member of the post's thread. Checked against the
    /// caller's token: it must be the caller's own name.
    #[arg(long)]
    pub from: String,
    /// Take the reaction back; one that is not there does nothing.
    #[arg(long)]
    pub remove: bool,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct PostArgs {
    /// Who writes it: a name.
    #[arg(long)]
    pub from: String,
    /// Who it is for: a name, or `all`. A reply or answer goes to the
    /// other party of its topic, so needs none; when given it must be
    /// that party. `lane` with `--kind note --ticket <id>` is a note for
    /// the job doing the ticket's work now: sent to it while it runs, or
    /// put in the next author-side job's brief, once. A role or the
    /// owner writes one, never a lane.
    #[arg(long)]
    pub to: Option<String>,
    /// question, answer, decision, alert, report, note or reply.
    #[arg(long, value_parser = parse_post_kind)]
    pub kind: PostKind,
    /// The ticket it is about.
    #[arg(long, value_parser = parse_ticket)]
    pub ticket: Option<TicketId>,
    /// The post it replies to. A reply must name a post in a topic, and
    /// an answer one in a question's topic.
    #[arg(long)]
    pub reply_to: Option<i64>,
    /// The body, in Markdown: a diagram, a table aligned by spaces or a
    /// command goes inside a ``` fence.
    #[arg(
        long,
        required_unless_present = "text_file",
        conflicts_with = "text_file"
    )]
    pub text: Option<String>,
    /// A file holding the body, or `-` for stdin. The body is Markdown: a
    /// diagram, a table aligned by spaces or a command goes inside a ```
    /// fence.
    #[arg(long, conflicts_with = "text")]
    pub text_file: Option<PathBuf>,
    /// A decision's reach: ticket (default), which settles its ticket,
    /// or repo, a rule every ticket in the repo must follow.
    #[arg(long, value_parser = parse_reach)]
    pub reach: Option<ReachKind>,
    /// A repo decision's repo, `owner/name`. Default: the ticket's.
    #[arg(long)]
    pub repo: Option<String>,
    /// The document a repo decision's rule belongs in, from the repo
    /// root. Required with --reach repo.
    #[arg(long)]
    pub doc: Option<String>,
    /// The open ticket whose PR writes the rule into --doc. Without it,
    /// yardd files one.
    #[arg(long, value_parser = parse_ticket)]
    pub doc_ticket: Option<TicketId>,
    /// The decision this one supersedes, `P-<n>`.
    #[arg(long, value_parser = lessons::parse_post)]
    pub replaces: Option<i64>,
    /// A major decision: it takes effect when the role --to names
    /// ratifies it. A repo decision and a charter diff are major
    /// without it. With no --to, the default ratifier of roles.md
    /// section 2b, when the author has one.
    #[arg(long)]
    pub major: bool,
    /// Tag a configured role or `owner`: it must answer, and becomes a
    /// member of the topic. Repeat for each. Only a role or the owner,
    /// as a member, may tag; nothing in the body tags.
    #[arg(long = "tag")]
    pub tags: Vec<String>,
    /// Copy in a configured role or `owner`: it becomes a member and owes
    /// nothing. Repeat for each.
    #[arg(long = "cc")]
    pub cc: Vec<String>,
    /// On a topic root: the piece of work or stream, by slug, the topic
    /// opens in, current or finished.
    #[arg(long)]
    pub work: Option<String>,
    /// With `--work` naming a stream: what the thread is about, such as
    /// a test id or a PR number. Refused while the stream holds an open
    /// thread with the same key, which the refusal names.
    #[arg(long)]
    pub key: Option<String>,
    /// One line of at most 140 bytes saying in plain words what the post
    /// changes for its reader. Needed on a role's post unless the body
    /// is one such line. A question's headline is its title, and the
    /// owner's posts carry none: both refuse it.
    #[arg(long)]
    pub headline: Option<String>,
    /// A reply that asks nothing: addressed to `all`, it makes no one
    /// owe and starts no one. Only a role's `--kind reply`, with no
    /// `--tag`, not to a question, and not while a question to the
    /// writer in the topic is unanswered.
    #[arg(long)]
    pub quiet: bool,
    /// The newest post in the thread you have read (`seen:` of `yard
    /// read --topic` or `yard wait`): a reply, answer or question in a
    /// thread is refused, exit 3, while a newer post by someone else
    /// is there.
    #[arg(long)]
    pub seen: Option<i64>,
    /// A file to put on the post: an image or PDF, or UTF-8 text such as
    /// HTML, SVG, Markdown, CSV or JSON. Repeat for each, at most 10.
    /// Each is uploaded first; the post is written only if every one
    /// was taken.
    #[arg(long = "file")]
    #[serde(default)]
    pub files: Vec<PathBuf>,
    /// Uploads to put on the post, by id: what `--file` becomes once its
    /// files are sent.
    #[arg(long = "file-id", hide = true)]
    #[serde(default)]
    pub file_ids: Vec<i64>,
    /// On a role's question to `owner`: a card file, a JSON object of
    /// fields, buttons and starting values the owner answers by a button
    /// (docs/design/console-cards.md). Check it first with `yard card
    /// check`. With a card the question's options may be empty.
    #[arg(long)]
    #[serde(default)]
    pub card: Option<PathBuf>,
    /// The card file's text: what `--card` becomes once the client has
    /// read it.
    #[arg(long = "card-body", hide = true)]
    #[serde(default)]
    pub card_body: Option<String>,
    /// An earlier post of the same thread that this one answers, shown
    /// above it as a quote line. Only for a post inside a thread; use it
    /// when the post answered is not the latest in a long thread.
    #[arg(long)]
    #[serde(default)]
    pub quote: Option<i64>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct UnparkArgs {
    #[arg(value_parser = parse_ticket)]
    pub ticket: TicketId,
    /// The role unparking it. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub by: Option<String>,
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
    pub ruling: Option<String>,
    /// A file holding the ruling, or `-` for stdin. `--note-file` is its
    /// older name.
    #[arg(long, visible_alias = "note-file")]
    pub ruling_file: Option<PathBuf>,
    /// The document that settles the question, relative to the repo:
    /// recorded on the ruling's decision. Needs a ruling.
    #[arg(long)]
    pub doc: Option<String>,
    /// A file holding the ticket's new body, or `-` for stdin: the
    /// ruling changes what the ticket asks. The old body is kept in
    /// `ticket.body_changed`, and every later brief is built from the
    /// new one. Needs a ruling.
    #[arg(long)]
    #[serde(default)]
    pub body: Option<PathBuf>,
    /// On a `spec_gap` park: `--doc` already settled the question, so it
    /// was no gap and the review gave the wrong cause. The findings take
    /// cause `implementation`, and the miss counts against the review.
    /// Needs `--doc`, a file on the repo's base branch. Refused on a
    /// `surveyor` park: rule it with `--ruling` alone.
    #[arg(long, requires = "doc")]
    pub not_a_gap: bool,
    /// On a `no_ci_job` park: the CI job whose `success` on the head
    /// proves the fix, by the name GitHub shows for its check run. It
    /// must run on the pull request. Letters, digits, `.`, `_`, ` ` and
    /// `-`, at most 100 bytes. Needs a ruling.
    #[arg(long, value_parser = parse_ci_job, conflicts_with = "waive_proof")]
    #[serde(default)]
    pub ci_job: Option<String>,
    /// On a `no_ci_job` park: the fix may merge with no CI job proving
    /// it; the ruling says why. Needs a ruling.
    #[arg(long)]
    #[serde(default)]
    pub waive_proof: bool,
    /// On a `job_failed` park at the check step: the host, not the
    /// change, failed the check, so it runs again before any repair. A
    /// pass goes on to push and leaves a ruling unused; a failure sends
    /// the job that made the head to repair it, with the ruling. Refused
    /// on any other park.
    #[arg(long)]
    #[serde(default)]
    pub recheck: bool,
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
    pub overrides: bool,
    /// The decision, `D-<ticket>-<n>`: a team decision on this ticket,
    /// ratified by a role other than the one that made it, whose text
    /// holds the refused command byte for byte.
    #[arg(long, requires = "override")]
    #[serde(default)]
    pub decision: Option<String>,
    /// The role ran the command itself, from outside the lane's
    /// worktree: recorded as `override.ran`, and the job goes on
    /// without running it.
    #[arg(long, requires = "override")]
    #[serde(default)]
    pub ran: bool,
    /// What the role ran, when it differs from the park's recorded
    /// command (a push from its own clone names the commit by its
    /// hash): recorded in `override.ran` as `ran`, and never checked.
    #[arg(long, requires = "ran", value_parser = parse_text)]
    #[serde(default)]
    pub ran_as: Option<String>,
    /// On a `job_failed`, `finding_stuck`, `round_limit` or `no_progress`
    /// park: the entry, `<model>[:<effort>]`, of any tier's list of the
    /// parked step that the step's later jobs on this ticket run on, until
    /// it merges or closes (models.md, section 3). The effort is needed
    /// when the list holds the model at more than one. A later `--model`
    /// replaces it.
    #[arg(
        long,
        conflicts_with_all = ["ruling", "ruling_file", "doc", "body", "not_a_gap", "ci_job", "waive_proof", "recheck", "override"]
    )]
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct ReadArgs {
    /// The name reading.
    #[arg(long = "for", required_unless_present_any = ["id", "topic", "work", "ticket", "repo", "by"])]
    pub for_name: Option<String>,
    /// Only posts with an id above this.
    #[arg(long)]
    pub after: Option<i64>,
    /// Only posts of this kind.
    #[arg(long, value_parser = parse_post_kind)]
    pub kind: Option<PostKind>,
    /// Only questions whose topic is open.
    #[arg(long)]
    pub open_questions: bool,
    /// The open topics the name takes part in, oldest first: root id,
    /// kind, ticket, the other party, who owes the next post and the
    /// root's first line.
    #[arg(long, conflicts_with_all = ["after", "kind", "open_questions"])]
    pub open_topics: bool,
    /// With `--open-topics`: every open topic in this piece of work or
    /// stream, whoever its members are. `--for` is then optional, and
    /// sorts the ones it owes in first.
    #[arg(long, requires = "open_topics")]
    pub work: Option<String>,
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
    /// From an activation, every form first prints each `repo` decision
    /// recorded in any repo since it last read decisions, marked `new:`,
    /// and moves that point to now, so a decision the guard refused can
    /// be made again (roles.md section 5).
    #[arg(long, conflicts_with_all = ["after", "kind", "open_questions", "open_topics"])]
    pub decisions: bool,
    /// With `--decisions`: every live decision on this ticket and on
    /// the tickets joined to it, newest recorded first, one line each,
    /// with every owner answer on them, whoever asked and whichever
    /// role recorded it, at the time the owner gave it and marked
    /// `holds` or `replaced`. Takes no `--for`.
    #[arg(long, requires = "decisions", conflicts_with = "for_name", value_parser = parse_ticket)]
    pub ticket: Option<TicketId>,
    /// With `--decisions`: every live `repo` decision of this repo,
    /// newest first, one line each. Takes no `--for`.
    #[arg(long, requires = "decisions", conflicts_with = "for_name")]
    pub repo: Option<String>,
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
    pub by: Option<String>,
    /// With `--by`: only what was recorded in the last `<n>h` or `<n>d`,
    /// or at or after a time, `YYYY-MM-DDTHH:MMZ`.
    #[arg(long, requires = "by", value_parser = parse_since_or_at)]
    pub since: Option<Since>,
    /// One post by id, unfiltered.
    #[arg(long, conflicts_with_all = ["for_name", "after", "kind", "open_questions", "open_topics", "decisions"])]
    pub id: Option<i64>,
    /// The topic this post is in: a line with its root, state and who
    /// owes the next post, then the root and every reply in order, then
    /// `seen: <id>`, the newest post's id, to pass as `--seen`. With
    /// `--decisions`: every owner answer on that topic, console or in
    /// session, whoever asked and whichever role recorded it, newest
    /// recorded first, one line each, at the time the owner gave it and
    /// marked `holds` or `replaced`. Takes no `--for`.
    #[arg(long, conflicts_with_all = ["for_name", "after", "kind", "open_questions", "open_topics", "id"])]
    pub topic: Option<i64>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct AnswerArgs {
    #[arg(value_parser = parse_ticket)]
    pub ticket: TicketId,
    /// The role answering. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub by: Option<String>,
    /// The answer.
    #[arg(
        long,
        required_unless_present_any = ["text_file", "owner_said"],
        conflicts_with_all = ["text_file", "owner_said"]
    )]
    pub text: Option<String>,
    /// A file holding the answer, or `-` for stdin.
    #[arg(long, conflicts_with = "owner_said")]
    pub text_file: Option<PathBuf>,
    /// The owner's answer, given in this role's session: their words,
    /// quoted, with nothing added. Recorded as the owner's answer
    /// (kind `owner_session`), with the caller as `recorded_by`. A role
    /// only.
    #[arg(long)]
    pub owner_said: Option<String>,
    /// When the owner said it: RFC 3339 with an offset, or Unix
    /// milliseconds. Default: now.
    #[arg(long, requires = "owner_said")]
    pub said_at: Option<String>,
    /// For a job's `question` park: the earlier job node of the
    /// ticket's pipeline to run next, as when the answer shows the
    /// diagnosis was wrong. Default: the node that asked runs again.
    #[arg(long)]
    pub then: Option<String>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct SearchArgs {
    /// The words; a record matches when it holds every one.
    #[arg(required = true)]
    pub words: Vec<String>,
    #[arg(long, value_parser = ["post", "decision", "journal", "lesson", "commitment"])]
    pub kind: Option<String>,
    /// Records written by this role: a post's sender, a decision's maker.
    #[arg(long)]
    pub role: Option<String>,
    #[arg(long, value_parser = parse_ticket)]
    pub ticket: Option<TicketId>,
    /// Only records written within `<n>h` or `<n>d`.
    #[arg(long, value_parser = parse_since)]
    pub since: Option<i64>,
    /// At most this many. Default 50.
    #[arg(long)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
#[command(group(clap::ArgGroup::new("text").required(true).multiple(true).args(["title", "body_file", "work", "labels"])))]
pub struct EditArgs {
    #[arg(value_parser = parse_ticket)]
    pub ticket: TicketId,
    /// The revision the edit was written from, as `yard ticket show`
    /// prints it. Required: an edit from another revision, or with none,
    /// is refused, and the refusal names the current one.
    #[arg(long)]
    pub at: Option<i64>,
    /// The new title.
    #[arg(long)]
    pub title: Option<String>,
    /// A file holding the new body, or `-` for stdin.
    #[arg(long)]
    pub body_file: Option<PathBuf>,
    /// Edit while a job of the ticket runs. That job keeps the brief it
    /// started with; the next job reads the new text.
    #[arg(long)]
    pub running: bool,
    /// Put the ticket in this piece of work, by slug (console-api.md,
    /// Amendment 13). Alone, it changes no text and needs no --at.
    #[arg(long)]
    #[serde(default)]
    pub work: Option<String>,
    /// A label to add, free text such as `area:console`. Repeat for
    /// each. Alone, it changes no text and needs no --at.
    #[arg(long = "label")]
    #[serde(default)]
    pub labels: Vec<String>,
    /// The role editing it. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub by: Option<String>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct MarkArgs {
    /// The ticket, then the mark: `host:<name>`, `host` with --clear,
    /// `not-harness:<name>` or `run`. With --all, the mark alone.
    #[arg(required = true, num_args = 1..=2, value_names = ["TICKET", "MARK"])]
    pub args: Vec<String>,
    /// Remove the mark.
    #[arg(long)]
    pub clear: bool,
    /// On a placed ticket: move it even though its last job's work is not
    /// saved, giving that work up. The new host starts from the pushed
    /// branch, else the newest save, else fresh from the base.
    #[arg(long, conflicts_with = "clear")]
    pub from_branch: bool,
    /// With --clear and a `not-harness:` mark: remove it from every
    /// ticket of this repo.
    #[arg(long, requires = "clear", value_name = "REPO")]
    pub all: Option<String>,
    /// The role setting it. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub by: Option<String>,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct HoldArgs {
    #[arg(value_parser = parse_ticket)]
    pub ticket: TicketId,
    /// Until 00:00 UTC of this day, YYYY-MM-DD; replaces any date hold.
    /// With --clear, no day.
    #[arg(long, num_args = 0..=1, default_missing_value = "")]
    pub until: Option<String>,
    /// Until a sighting comment lands on the ticket's issue.
    #[arg(long)]
    pub sighting: bool,
    /// Until this issue of the repo closes. Repeat for several.
    #[arg(long)]
    pub issue: Vec<i64>,
    #[arg(long)]
    pub clear: bool,
    /// Hold the merge only: jobs, checks, reviews and fix rounds run, and
    /// the ticket waits at merge until --merge-only --clear. Takes
    /// --why when set; may be set on a running ticket.
    #[arg(long, conflicts_with_all = ["until", "sighting", "issue"])]
    pub merge_only: bool,
    /// Why the merge waits, one line of at most 200 bytes. With
    /// --merge-only only.
    #[arg(long)]
    pub why: Option<String>,
    /// The role setting it. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub by: Option<String>,
}

/// `yard set`'s arguments, in their own struct so the subcommands' parser
/// keeps its stack frame (a debug build's is near a test thread's stack).
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct SetArgs {
    /// The key, such as `models.fix` or `waits.ci_minutes`.
    pub key: String,
    /// The value, as TOML: `3`, `"x"`, `["model-a", "model-b"]`. A model
    /// list names models only; each entry is the file's.
    #[arg(required_unless_present = "clear", conflicts_with = "clear")]
    pub value: Option<String>,
    /// Put the file's value back.
    #[arg(long)]
    pub clear: bool,
    /// Why, at most 200 bytes. Required.
    #[arg(long)]
    pub why: String,
}

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
#[command(group(clap::ArgGroup::new("why_for").args(["priority", "fixes_main"]).multiple(true)))]
pub struct NewArgs {
    /// The repository the ticket's change lands in, as owner/name.
    #[arg(long)]
    pub repo: String,
    #[arg(long)]
    pub title: String,
    /// A file holding the body, or `-` for stdin. No file means no body.
    #[arg(long)]
    pub body_file: Option<PathBuf>,
    /// task, bug or sweep.
    #[arg(long, default_value = "task", value_parser = parse_kind)]
    pub kind: TicketKind,
    /// small, normal or deep. Default normal.
    #[arg(long, value_parser = parse_tier)]
    pub tier: Option<Tier>,
    /// urgent, normal or low. Default normal, set by nobody.
    #[arg(long, value_parser = parse_priority)]
    pub priority: Option<Priority>,
    /// Why the priority or the mark, one line of at most 200 bytes.
    /// Required for urgent and for --fixes-main.
    #[arg(long, requires = "why_for")]
    pub why: Option<String>,
    /// Mark the ticket as the fix for its repo's red main.
    #[arg(long)]
    #[serde(default)]
    pub fixes_main: bool,
    /// Never publish this ticket to GitHub.
    #[arg(long)]
    pub internal: bool,
    /// The ticket's GitHub issue, when it has one.
    #[arg(long)]
    pub github_issue: Option<i64>,
    /// A ticket that must close first. Repeat for several.
    #[arg(long = "blocked-by", value_parser = parse_ticket)]
    pub blocked_by: Vec<TicketId>,
    /// Diagnose before the build, whatever the kind.
    #[arg(long)]
    #[serde(default)]
    pub diagnose_first: bool,
    /// The piece of work the ticket belongs to, by slug (console-api.md,
    /// Amendment 13). An unknown slug is refused and nothing is filed.
    #[arg(long)]
    #[serde(default)]
    pub work: Option<String>,
    /// A label to give it, free text such as `area:console`. Repeat for
    /// each.
    #[arg(long = "label")]
    #[serde(default)]
    pub labels: Vec<String>,
    /// Who files it, recorded as the ticket's filer. Checked against the
    /// caller's token: it must be the caller's own name. Default: the caller.
    #[arg(long)]
    pub by: Option<String>,
}

/// `yard settle`'s arguments, in a struct of their own so the root
/// parser's frame stays small (`a_ticket_command_parses_in_a_bounded_stack`).
#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct SettleArgs {
    #[arg(value_parser = parse_ticket)]
    pub ticket: TicketId,
    /// The role ruling. Checked against the caller's token: it must be the caller's own name.
    /// Default: the caller.
    #[arg(long)]
    pub by: Option<String>,
    /// The findings settled, by id.
    #[arg(required = true)]
    pub findings: Vec<i64>,
    /// The ruling.
    #[arg(long)]
    pub text: String,
}
