//! The `yard` command's subcommand enums and argument structs that are not a
//! ticket's or a post's (those are in `ticket_args.rs`): what clap parses, and
//! the JSON each is serialized to when the client sends it to `yardd`.
//!
//! Edit it for: A new subcommand or flag; its handler goes in the file for its
//! command.

use super::*;

#[cfg(test)]
mod output_tests {
    use super::*;

    #[test]
    fn output_requires_a_slot_and_defaults_off_for_older_requests() {
        let base = ["yard", "job", "run", "--model", "m", "--prompt-file", "-"];
        let parse =
            |extra: &[&str]| Cli::try_parse_from(base.iter().copied().chain(extra.iter().copied()));
        assert!(parse(&["--output"]).is_err());
        assert!(parse(&["--edit", "--repo", "o/r", "--output"]).is_err());
        assert!(parse(&["--host", "h"]).is_err());
        assert!(parse(&["--edit", "--repo", "o/r", "--host", "h"]).is_err());
        let command = parse(&["--slot", "--output"]).unwrap().command;
        assert!(matches!(
            command,
            Command::Job {
                command: JobCommand::Run {
                    output: true,
                    slot: true,
                    ..
                }
            }
        ));
        let old = serde_json::json!({"run": {"model": "m", "prompt_file": "-"}});
        let command: JobCommand = serde_json::from_value(old).unwrap();
        assert!(matches!(
            command,
            JobCommand::Run {
                output: false,
                keep: false,
                ..
            }
        ));
    }

    #[test]
    fn keep_goes_with_a_slot_and_output_and_not_with_edit() {
        let base = ["yard", "job", "run", "--model", "m", "--prompt-file", "-"];
        let parse =
            |extra: &[&str]| Cli::try_parse_from(base.iter().copied().chain(extra.iter().copied()));
        assert!(parse(&["--keep", "--edit", "--repo", "o/r"]).is_err());
        for extra in [&["--keep"][..], &["--keep", "--slot", "--output"][..]] {
            assert!(matches!(
                parse(extra).unwrap().command,
                Command::Job {
                    command: JobCommand::Run { keep: true, .. }
                }
            ));
        }
    }
}

#[cfg(test)]
mod post_id_tests {
    use super::*;

    /// Whether `yard <args>` parses, with the `--config` the CLI tests pass.
    fn parses(args: &[&str]) -> bool {
        let argv = ["yard", "--config", "unused.toml"]
            .into_iter()
            .chain(args.iter().copied());
        Cli::try_parse_from(argv).is_ok()
    }

    #[test]
    fn a_post_id_takes_its_p_prefix_and_a_cursor_takes_zero() {
        assert!(parses(&["read", "--topic", "P-5"]));
        assert!(parses(&["read", "--topic", "5"]));
        assert!(!parses(&["read", "--topic", "P-0"]));
        assert!(!parses(&["read", "--topic", "P-x"]));
        assert!(parses(&["wait", "--for", "owner", "--after", "0"]));
        assert!(parses(&["wait", "--for", "owner", "--after", "P-5"]));
        assert!(!parses(&["wait", "--for", "owner", "--after", "P-x"]));
    }

    /// `template` with each `ID` replaced by `id`.
    fn with_id<'a>(template: &[&'a str], id: &'a str) -> Vec<&'a str> {
        template
            .iter()
            .map(|arg| if *arg == "ID" { id } else { *arg })
            .collect()
    }

    /// One command per post-id argument the CLI takes, with `ID` for the id.
    const POST_ID_COMMANDS: &[&[&str]] = &[
        &[
            "post",
            "--from",
            "owner",
            "--kind",
            "post",
            "--reply-to",
            "ID",
            "--text",
            "x",
        ],
        &[
            "post", "--from", "owner", "--kind", "post", "--seen", "ID", "--text", "x",
        ],
        &[
            "post", "--from", "owner", "--kind", "post", "--quote", "ID", "--text", "x",
        ],
        &[
            "post",
            "--from",
            "owner",
            "--kind",
            "post",
            "--replaces",
            "ID",
            "--text",
            "x",
        ],
        &["edit", "ID", "--at", "1", "--text", "x"],
        &["react", "ID", "+1", "--from", "owner"],
        &["resolve", "ID", "--by", "owner"],
        &["miss", "ID", "--kind", "context", "--why", "x"],
        &["read", "--id", "ID"],
        &["read", "--topic", "ID"],
        &["read", "--for", "owner", "--after", "ID"],
        &["export", "--topic", "ID"],
        &["wait", "--for", "owner", "--after", "ID"],
        &["topic", "list", "--between", "roles", "--before", "ID"],
        &["topic", "place", "ID", "--work", "w"],
        &["topic", "rename", "ID", "--title", "t"],
        &["topic", "detach", "ID"],
        &["topic", "pass", "ID", "--why", "x"],
        &["topic", "subscribe", "ID"],
        &["topic", "unsubscribe", "ID"],
        &["alert", "hand", "ID", "--why", "x"],
        &["card", "withdraw", "ID", "--why", "x"],
    ];

    #[test]
    fn every_post_id_argument_takes_its_p_prefix_and_refuses_a_non_number() {
        for template in POST_ID_COMMANDS {
            assert!(
                parses(&with_id(template, "P-5")),
                "P-5 refused: {template:?}"
            );
            assert!(parses(&with_id(template, "5")), "5 refused: {template:?}");
            assert!(
                !parses(&with_id(template, "P-x")),
                "P-x taken: {template:?}"
            );
        }
    }
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlakeCommand {
    /// One line per test ever seen flaky: its open flake ticket or `-`, its
    /// sightings over the last 7 days by host, and its total, most recent
    /// sightings first.
    List,
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckCommand {
    /// Delete the receipts a ticket's passed checks left, so no later check
    /// of the same tree is taken as passed without running. A role's.
    Forget {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
    },
}

/// `yard card`'s arguments, in a struct of their own so the root parser's
/// frame holds one call and not the subcommand's builder
/// (`a_ticket_command_parses_in_a_bounded_stack`).
#[derive(Debug, Clone, clap::Args, Serialize, Deserialize)]
pub struct CardArgs {
    #[command(subcommand)]
    pub(crate) command: CardCommand,
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageCommand {
    /// Validate a page and print its text form without running queries.
    Check { file: PathBuf },
    /// Fill a checked page with current figures, without storing it.
    Fill {
        file: PathBuf,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Check a page and keep it under a name, running no query. A name you
    /// already own is replaced; one another role owns is refused.
    Put {
        /// Lowercase letters, digits and `-`, starting with a letter.
        name: String,
        file: PathBuf,
        /// The caller's own name, checked against its token. Default: the
        /// caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Remove a named page of your own; admin may remove any.
    Remove {
        name: String,
        /// The caller's own name, checked against its token. Default: the
        /// caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// List the named pages: name, role, revision and when last changed.
    List,
}

impl PageCommand {
    /// Whether it changes no named page.
    pub(crate) fn only_reads(&self) -> bool {
        match self {
            Self::Check { .. } | Self::Fill { .. } | Self::List => true,
            Self::Put { .. } | Self::Remove { .. } => false,
        }
    }
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CardCommand {
    /// Run the checks `yard post --card` runs on a card file, posting
    /// nothing, and print the card's text form.
    Check {
        /// The card file: a JSON object with fields, buttons and values.
        file: PathBuf,
    },
    /// Withdraw your own question to the owner when it stops mattering
    /// (console-api.md, Kinds, `question`): it leaves Needs you, nothing is
    /// recorded as an answer, and an answer to it is refused 409.
    Withdraw {
        /// The question, or any post in its thread, `P-<n>` or `<n>`.
        #[arg(value_parser = super::lessons::parse_post)]
        id: i64,
        /// Who withdraws it: the role that asked. Checked against the
        /// caller's token: it must be the caller's own name. Default: the
        /// caller.
        #[arg(long)]
        by: Option<String>,
        /// The line saying why; the card shows "Withdrawn by <role>: <why>".
        #[arg(long)]
        why: String,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelineCommand {
    /// Print a pipeline as a table of node, type and edges: the built-in
    /// `default`, today's order, or one config gives as
    /// `[pipeline.<name>]`.
    Show {
        /// The pipeline. Default: `default`.
        name: Option<String>,
    },
    /// Run the load rules of `docs/design/pipeline.md`, section 1, on the
    /// `[pipeline.<name>]` and `[forms.<name>]` tables of a file, and print
    /// each refusal. Exits non-zero when one is refused.
    Check {
        /// A config file, or one holding only those tables.
        file: PathBuf,
        /// Also list the open tickets the file's pipelines would park
        /// `pipeline_changed`, as `yardd` would refuse to start on it. A
        /// repo the file gives no `pipeline` keeps the one config gives it.
        /// A role's.
        #[arg(long)]
        #[serde(default)]
        against_open: bool,
        /// The file's text, which the client reads and sends.
        #[arg(skip)]
        #[serde(default)]
        text: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ExportCommand {
    /// For each open ticket of the repo: push its saved head to its branch,
    /// write its blockers, park, decisions and notes as one comment on its
    /// issue, and put back a process label the old tools read. Refuses, and
    /// writes nothing, while any ticket runs or any state has no label. A
    /// second run edits the same comments.
    Github {
        /// The repo, `owner/name`, as the config names it.
        repo: String,
        /// The role exporting. Checked against the caller's token. Default:
        /// the caller.
        #[arg(long)]
        by: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportCommand {
    /// Make a ticket of each open issue of the repo that has none, with
    /// its kind, labels, holds, edges, gates, park, rulings and plan. A
    /// second run writes nothing; a stopped run, run again, finishes.
    Github {
        /// The repo, `owner/name`, as the config names it.
        repo: String,
        /// A directory of park files, `<issue number>.md`: `for:`, `round:`
        /// and `branch:` lines, a blank line, then what the ticket waits on.
        #[arg(long)]
        parks: Option<PathBuf>,
        /// Print every ticket the run would make, and write nothing.
        #[arg(long)]
        dry_run: bool,
        /// The role importing: the tickets' filer. Checked against the
        /// caller's token. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MilestoneCommand {
    /// Move a milestone to place `n` of its repo's order; those between
    /// shift by one. A place past the end moves it to the end. The next
    /// dispatcher tick reads the new order; no running ticket stops.
    Rank {
        name: String,
        n: i64,
        /// Why the order changes.
        #[arg(long)]
        why: Option<String>,
        /// The repo, as `<owner>/<name>`: needed only when more than one
        /// repo has a milestone of that name.
        #[arg(long)]
        repo: Option<String>,
        /// The role ranking. Checked against the caller's token: it must be
        /// the caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Print each repo's milestones in order, with open and done counts.
    List {
        /// Only this repo, as `<owner>/<name>`.
        #[arg(long)]
        repo: Option<String>,
        /// Print finished milestones too: those with no open ticket.
        #[arg(long)]
        #[serde(default)]
        all: bool,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionCommand {
    /// Record an answer the owner gave in this role's session as the
    /// owner's (kind `owner_session`), on a ticket or a board topic. Of two
    /// owner answers on one subject, the one the owner said later holds.
    /// The owner can retract it under Settings on the console.
    ///
    /// For break-glass use: the owner works in this session and not on the
    /// board. On the board, ask a `keep_list` question in the thread they
    /// are in: yardd holds the question and the reply, so nothing is
    /// recorded or confirmed. A role acts on a keep-list item only after
    /// the owner's plain yes to one question that names the exact action
    /// and its target. After that yes, go ahead and do not ask twice. When
    /// the owner brought it up unasked or in loose words, ask once and wait
    /// for the yes. After a "yes, but", change the plan and ask again.
    Record {
        /// The owner's words, quoted, with nothing added.
        #[arg(long)]
        owner_said: String,
        /// When the owner said it: RFC 3339 with an offset, or Unix
        /// milliseconds. Default: now.
        #[arg(long)]
        said_at: Option<String>,
        /// What the owner was asked, in a line. With `--keep-list`, the exact
        /// question they said yes to, naming the action and its target.
        #[arg(long)]
        asked: String,
        /// What the answer covers: the actions it plainly allows.
        #[arg(long)]
        covers: String,
        /// How long it holds: `once` (until used, its ticket closes, or
        /// `[owner] once_days` pass on a topic), `until:<time>` (RFC 3339
        /// with an offset, or Unix milliseconds), or `standing` (until
        /// ended or replaced: only the owner's stated rule).
        #[arg(long)]
        life: String,
        /// What ends a `standing` record, in the owner's words.
        #[arg(long)]
        ends_when: Option<String>,
        /// The keep-list item it approves: credentials, spend, deletion,
        /// permissions, merge_override, user_visible, persistent or
        /// owner_rules. With no `--for`, or only this role's own name, the
        /// record holds at once, for this role only: another role, a job or
        /// a ticket's park needs a confirmed record. When `--for` names
        /// another role it is pending, and approves nothing, until the owner
        /// confirms it on the console.
        #[arg(long)]
        keep_list: Option<String>,
        /// A role that acts on it: alerted when it is written, or when the
        /// owner confirms a pending record. Repeat for each role. To add a
        /// role later, make a new record.
        #[arg(long = "for")]
        for_roles: Vec<String>,
        /// Open a topic with this title for it, as its subject.
        #[arg(long, conflicts_with_all = ["ticket", "topic"])]
        title: Option<String>,
        /// The ticket it is about.
        #[arg(long, value_parser = parse_ticket, required_unless_present_any = ["topic", "title"])]
        ticket: Option<TicketId>,
        /// Any post in the topic it answers.
        #[arg(long, value_parser = super::lessons::parse_post)]
        topic: Option<i64>,
        /// The role recording it. Checked against the caller's token: it
        /// must be the caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Say that this role ran a `once` record: what it did. The record is
    /// used when every role it is for has run it, or at its first use when
    /// it names none. A keep-list record made for its recorder only is
    /// refused to every other role: it needs a confirmed record.
    Use {
        /// The record, `D-<ticket>-<n>` or `D-P<topic>-<n>`.
        id: String,
        /// What the role did under it.
        #[arg(long)]
        did: String,
        /// The role. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// End a record that holds or is replaced: it no longer counts.
    End {
        /// The record, `D-<ticket>-<n>` or `D-P<topic>-<n>`.
        id: String,
        /// Why it ends.
        #[arg(long)]
        why: String,
        /// The role. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobCommand {
    /// List recent jobs, including helpers on their own execution machines.
    List {
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
    /// Stop every job of the ticket that has not ended. Its pass then parks
    /// the ticket `stopped` for flywheel, or the role whose `parks` list
    /// holds `stopped`, who gets a `report` with the reason; `yard unpark`
    /// lets it run again. `job cancel` is the same.
    #[command(visible_alias = "cancel")]
    Stop {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// Who stops it. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
        /// Why: recorded on `job.stopped` and sent to the role that takes the park.
        #[arg(long)]
        why: String,
        /// Unpark the ticket, with no run, when this one-shot trigger fires:
        /// any form of `yard commit`'s. Not the owner's.
        #[arg(long, value_name = "TRIGGER")]
        #[serde(default)]
        until: Option<String>,
    },
    /// Move a running job to another tools version: the host's current one,
    /// or `--to`. Appends `tools.changed` and reports to the chief of staff.
    Retool {
        /// The job's id.
        job: i64,
        /// The version to move to. Default: the host's current one.
        #[arg(long)]
        to: Option<String>,
        /// Why: recorded on `tools.changed`.
        #[arg(long)]
        why: String,
        /// Who moves it. Checked against the caller's token: it must be the
        /// caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Print the output of a check or build job, whichever host ran it: the
    /// end of its log and the tests it names as failed. The role that owns
    /// the ticket's repo, the chief and the owner may read it.
    Log {
        /// The job's id.
        job: i64,
        /// Write the whole log to this file instead.
        #[arg(long)]
        #[serde(default)]
        out: Option<PathBuf>,
        /// The client's own: where the next chunk for `--out` starts.
        #[arg(skip)]
        #[serde(default)]
        offset: Option<u64>,
    },
    /// A job's record: its ticket, host, state and tools version.
    Show {
        /// The job's id.
        job: i64,
    },
    /// End the job you are running with an outcome and its handoff form, a
    /// JSON file (`docs/design/pipeline.md`, sections 2 and 3). yardd checks
    /// the form against the job's node and stores it, or refuses with one
    /// line per fault: correct the file and run it again. An identical repeat
    /// is accepted; only the lane's own job can end itself.
    End {
        /// `done`, `question` or `blocked` for an author's job.
        outcome: String,
        /// The form, a JSON file; `-` reads it from stdin.
        #[arg(long, required = true)]
        form: Option<PathBuf>,
        /// The job, by the key it was started under. Default: `YARD_JOB`,
        /// which yard sets in every model job's environment.
        #[arg(long, env = "YARD_JOB")]
        job: String,
    },
    /// Start a helper job: a model session that reads and computes for you
    /// and writes nothing to the store (`docs/design/harness.md`, section
    /// 1). Prints its id and returns; `yard job wait <id>` reads its answer.
    /// It runs on the control host with `YARD_DELEGATED=1` and no token.
    /// From an activation it carries `YARD_ACTIVATION`, counts against your
    /// role's day and is stopped when the activation ends. The chief (a
    /// role with `chief = true`) and the owner token run one outside
    /// any activation: it counts against the chief's day, the owner's
    /// uncapped, and ends only by itself, at the job timeout or by `yard job
    /// kill`. Refused to anyone else, and for a model whose harness does not
    /// carry the environment (`carries_env = false`).
    /// With `--slot` it runs instead on a host that builds the repo, in a
    /// fresh worktree of the repo's base branch that is removed when it
    /// ends, with `YARD_JOB` set to its key so `yard slot run` builds in that
    /// host's build slots. Its token runs those builds and reads, and
    /// nothing else; it is given no credential to push or open a PR.
    /// The chief may use `--slot` outside any activation; the owner token
    /// may not. It goes to the host with the most free build slots, or to
    /// `--host`, which also takes an `only_marked` host; stderr names it.
    /// With `--keep`, from an activation only, it goes on running when the
    /// activation ends, until the job timeout, and a commitment on its end
    /// is recorded: the end starts your role on the same subject again.
    /// `yard activation stop` stops it. A role has at most `max_parallel`
    /// of them running.
    #[command(group(clap::ArgGroup::new("job_mode").args(["edit", "slot"])))]
    Run {
        /// The model it runs on, as a model list names it.
        #[arg(long)]
        model: String,
        /// Its prompt, a file; `-` reads it from stdin.
        #[arg(long = "prompt-file", required = true)]
        prompt_file: Option<PathBuf>,
        /// The directory it runs in, on the control host. Default: the
        /// one your activation runs in, or the caller's charter directory.
        #[arg(long, conflicts_with_all = ["edit", "slot"])]
        cwd: Option<PathBuf>,
        /// Build in a slot on a host serving the repo.
        #[arg(long, conflicts_with = "edit")]
        #[serde(default)]
        slot: bool,
        /// The host a `--slot` job runs on, refused when it cannot run it.
        /// Default: the host with the most free build slots.
        #[arg(long, requires = "slot", conflicts_with = "edit")]
        #[serde(default)]
        host: Option<String>,
        /// Keep bounded files written to YARD_OUTPUT_DIR.
        #[arg(long, requires = "slot", conflicts_with = "edit")]
        #[serde(default)]
        output: bool,
        /// Keep it running when your activation ends; its end starts you on
        /// the same subject again.
        #[arg(long, conflicts_with = "edit")]
        #[serde(default)]
        keep: bool,
        /// The repo to build or edit.
        #[arg(long, requires = "job_mode")]
        #[serde(default)]
        repo: Option<String>,
        /// Edit mode (harness.md, Edit mode), for the chief and the owner
        /// token only: the job runs in a fresh worktree of `--repo` on a new
        /// branch `job/<id>` and may edit and build there. Once it ended,
        /// yard runs `--gate` in the worktree, pushes the branch (never
        /// main, never forced), removes the worktree and keeps the branch;
        /// `yard job wait` prints the branch, the diff stat and the gate's
        /// result. No pull request is opened.
        #[arg(long, requires = "repo")]
        #[serde(default)]
        edit: bool,
        /// The ref its branch starts from. Default: the repo's base branch.
        #[arg(long, requires = "edit")]
        #[serde(default)]
        base: Option<String>,
        /// A command run with `sh -c` in the worktree once the job ended;
        /// its pass or fail and output tail are reported.
        #[arg(long, requires = "edit")]
        #[serde(default)]
        gate: Option<String>,
    },
    /// Wait for a helper job you started to end; admin waits for any.
    /// Done: prints its final text and exits 0; with no text, prints
    /// nothing and says so on stderr. Failed or cancelled: prints nothing,
    /// exits 1 and says on stderr `failed: <reason>` or `cancelled: <why>`.
    Wait {
        /// The id `yard job run` printed.
        job: i64,
    },
    /// List a helper's output manifest, or write one kept file to stdout.
    Output {
        /// The id `yard job run` printed.
        job: i64,
        /// The kept output name to write.
        #[arg(long)]
        file: Option<String>,
    },
    /// Cancel a helper job you started; admin cancels any. Its waiter gets
    /// `cancelled: by <you>`.
    Kill {
        /// The id `yard job run` printed.
        job: i64,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildCommand {
    /// Run a build in one of the host's build slots (repos.md section 3).
    Slot {
        #[command(subcommand)]
        command: SlotCommand,
    },
    /// A repo's build cache on a host. yardd only.
    Cache {
        #[command(subcommand)]
        command: CacheCommand,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotCommand {
    /// Run `<command>` in a build slot of the caller's host, waiting while
    /// every slot is held. Its environment gets the repo's `check_env`, filled
    /// for the slot by its `job_build_dir`. The slot is freed when the
    /// command exits; at the repo's check timeout, or when this process dies,
    /// the command's process group is killed and the slot freed once it is
    /// gone.
    Run {
        /// The job it runs for, by the key it was started under. Default:
        /// `YARD_JOB`, then the Fiber session's job file.
        #[arg(long, env = "YARD_JOB")]
        job: Option<String>,
        /// Give up, exit 75 and say to run it again, past this many seconds
        /// waiting before the command starts; 0: no cap (repos.md section 3).
        #[arg(long, env = "CARGO_SLOT_MAX_WAIT", default_value_t = super::slot_run::MAX_WAIT_SECS)]
        max_wait: u64,
        /// The command and its arguments, after `--`.
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// Take a slot for `slot run`, waiting a while for one. yardd only.
    #[command(hide = true)]
    Take {
        #[arg(long, env = "YARD_JOB")]
        job: String,
        /// Wait at most this many milliseconds, if under yardd's own bound.
        #[arg(long)]
        #[serde(default)]
        wait_ms: Option<u64>,
        /// Names one `slot run`: all its asks keep one place in the order.
        #[arg(long)]
        #[serde(default)]
        run: Option<String>,
    },
    /// Record why this job exhausted its slot-run wait. yardd only.
    #[command(hide = true)]
    Waited {
        #[arg(long, env = "YARD_JOB")]
        job: String,
        cause: String,
    },
    /// Claim the slot `slot run` took, as its guard; refused once it was
    /// given back. yardd only.
    #[command(hide = true)]
    Claim {
        key: String,
        /// The guard's process id, or its command's group once it runs,
        /// kept so a restart of yardd can tell a build still running from
        /// one gone.
        #[arg(long)]
        pid: Option<u32>,
    },
    /// Free the slot `slot run` took. yardd only.
    #[command(hide = true)]
    Free {
        key: String,
        /// The most memory the command's process group held at once, in MB,
        /// when a sample found it (repos.md section 6).
        #[arg(long)]
        #[serde(default)]
        peak_mem_mb: Option<u32>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheCommand {
    /// Remove the repo's whole build cache on a host. Refused while a build
    /// of the repo runs there.
    Clear {
        /// The repo, `owner/name`.
        #[arg(long)]
        repo: String,
        /// The host. Default: `[service] host`.
        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolsCommand {
    /// Ask every worker to install the tools repo at `sha`, a commit on its
    /// base branch, and make it the version new jobs start with.
    Deploy {
        sha: String,
        /// Who deploys. Checked against the caller's token: it must be the
        /// caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StateCommand {
    /// Compare the kept state of every open ticket with what its events fold
    /// to. Writes nothing. Names each ticket that differs, and exits 1 when
    /// one does.
    Check,
    /// Fold one ticket's kept state from its events again, or every
    /// ticket's. Also clears an unreadable mark once the events read. yardd
    /// only.
    Rebuild {
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        ticket: Option<TicketId>,
        /// Every ticket, closed ones too.
        #[arg(long)]
        all: bool,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupCommand {
    /// Make a backup at once and push it to every `[service] backup_push`
    /// destination, due or not; wait, and print each push's result. Exit 1
    /// when the backup or a push fails, or one is already running.
    Now,
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeployCommand {
    /// Deploy yardd and every worker from the commit `pick` prints: fetch on
    /// every host, which ends with a rehearsal of the new build on a copy of
    /// the newest backup, then drain, yardd, workers, caps restored. yardd
    /// runs it and posts the result to the chief; this returns at once. The
    /// new build is kept on every host or undone on every host.
    Start {
        /// A full commit hash to deploy. Default: the newest green commit.
        sha: Option<String>,
        /// Leave this host out: it takes no jobs until it has the new build,
        /// which it gets when it next connects. May be given again.
        /// `worker:review` can be named; where it runs on the machine left
        /// out, name both.
        #[arg(long, value_name = "HOST")]
        without: Vec<String>,
        /// The changed units, plists, update helper or its config are
        /// already installed by hand on every host.
        #[arg(long)]
        units_by_hand: bool,
    },
    /// The deploy's step, its rehearsal's result, each host's build, and what
    /// it waits on.
    Status,
    /// End the deploy before any host has changed, and restore the caps.
    Stop,
    /// Go back to the build before, on every host or none, by the steps of a
    /// deploy. Refused when a migration ran since the last deploy, with the
    /// store's copy and its age. After a rollback, the build before is the
    /// one it left.
    Rollback {
        /// Leave this host out: it takes no jobs until it has the older
        /// build, which it gets when it next connects. May be given again.
        /// `worker:review` can be named; where it runs on the machine left
        /// out, name both.
        #[arg(long, value_name = "HOST")]
        without: Vec<String>,
        /// The older build's units, plists, update helper or its config are
        /// already installed by hand on every host.
        #[arg(long)]
        units_by_hand: bool,
    },
    /// Print the newest commit of main whose full run passed, or check that
    /// `sha` is one. Exit 0 with the commit printed; exit 1 refused, with
    /// the reason and the last green commit. Never waits for a run.
    Pick {
        /// A full commit hash to check. Default: the newest green commit.
        sha: Option<String>,
        /// The repo, `owner/name`. Default: the one repo yardd serves.
        #[arg(long)]
        repo: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestartCommand {
    /// Cancel a role's running session; the next tag, note or commitment
    /// starts a fresh one. Nothing runs through yardd until roles.md R5, so
    /// it says the role has nothing running.
    Role { role: String },
    /// Send `restart` to the worker of every connected host: each re-execs
    /// itself and its jobs keep running.
    Workers,
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaneCommand {
    /// Park a ticket that holds a live claim with `stopped` for flywheel, or
    /// the role whose `parks` list holds `stopped`, then cancel its running job, if one runs. A ticket waiting on CI can
    /// be stopped; `yard job stop` needs a job.
    Stop {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// Who stops it. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
        /// Why: recorded on `job.stopped` and sent to the role that takes the park.
        #[arg(long)]
        why: String,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigCommand {
    /// Read yard.toml again and put it in force with no restart. A file
    /// that fails to load changes nothing and prints why; one that changes
    /// `database`, `[service] socket` or `worker_listen`, or `[console]
    /// listen` is refused, naming the key: those take a restart. Appends
    /// `config.reloaded`, naming the keys that changed. Admin only.
    Reload,
    /// Load the file `--config` names, with no yardd, token or store, and say
    /// where each park reason goes for each repo, against where it went
    /// before parks followed the repo's role (parks.md section 2): by the
    /// filer of a `spec_gap` and the kind of a `question`, with each repo's
    /// old import triage. Exits 1, naming each route that moved; the
    /// coordinator runs it with the new build against the live yard.toml
    /// before a deploy, and a difference blocks the deploy.
    Check {
        /// The live file: also show each key `--config` changes against it,
        /// with the old and the new value as yard reads them. Differences do
        /// not change the exit code.
        #[arg(long, value_name = "LIVE_FILE")]
        #[serde(default)]
        against: Option<PathBuf>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewCommand {
    /// From now on, count only the review worker's review and verify
    /// records, run those jobs on it, and post `yard/review` only from its
    /// records. Refused while `[identity] enforce` is not `on`, while yardd
    /// runs jobs as its own children, or while the store holds any
    /// `worker:review` token or record. It is never turned off. Admin only.
    TrustOn,
    /// Read, for each configured repo, whether it allows GitHub's
    /// auto-merge: what `yard doctor` reports, asked of `yardd` because the
    /// agents App's key is its to read. Admin only.
    AutoMerge,
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertCommand {
    /// Hand yardd's alert to the owner: their card opens with your words,
    /// and you join its thread, so their reply reaches you. Only for the
    /// host, GitHub, queued-check, token-cap and failed-activation alerts,
    /// while the cause is open and the owner does not have it yet.
    Hand {
        /// The alert yardd posted to a role, `P-<n>` or `<n>`.
        #[arg(value_parser = super::lessons::parse_post)]
        post: i64,
        /// Why the owner should have it, one line: what you need of them.
        #[arg(long)]
        why: String,
        /// The role handing it on. Checked against the caller's token: it must be the caller's own
        /// name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostCommand {
    /// Ask to rent a configured host.
    Rent { host: String },
    /// Request that a rented host sleep after its jobs finish.
    Sleep {
        host: String,
        /// End running jobs rather than waiting for them.
        #[arg(long)]
        now: bool,
    },
    /// Ask to delete a rented host and its disk.
    Delete { host: String },
    /// List rented hosts.
    List,
    /// Park every open ticket placed on the host with `host_lost`, and run
    /// their later git calls on this box's clone. Refused while the host's
    /// worker is connected, and until its lease has ended: `worker_lease_secs`
    /// plus 60 s after the last heartbeat yardd answered, or after yardd
    /// started.
    Forget {
        host: String,
        /// Who forgets it. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// End a dispatch stop: yardd dispatches the step on the host again.
    /// A step whose jobs failed there `dispatch_stop_after` times in a row
    /// before any model turn, with the same error, was stopped
    /// (models.md, amendment 2026-12-11); `yard status` lists the stops.
    Resume {
        host: String,
        /// `<node>:<model>` as `yard status` names it, such as
        /// `code_review:gpt-5:high`; `<node>` alone resumes every model of it.
        step: String,
        /// Who resumes it. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PushCommand {
    /// Make a new key pair for notifications and remove every subscribed
    /// device: the answer to a leaked key. Each device turns notifications
    /// on again.
    Rotate,
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnerCommand {
    /// Print a one-time code, good for 10 minutes, that enrols one passkey:
    /// in the Yard app's "Enrol with a code" sheet, or on the console's
    /// /enrol page.
    Enroll {
        /// What to call the passkey: phone, mac.
        #[arg(long)]
        label: String,
    },
    /// Print the live passkeys.
    List,
    /// Revoke a passkey by its id.
    Revoke { id: i64 },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitmentCommand {
    /// Add an open commitment. Prints its id, `C-<n>`.
    Add {
        /// The role that owns it.
        #[arg(long)]
        role: String,
        /// ticket:<id>:closed, ticket:<id>:merged, ticket:<id>:parked,
        /// ticket:<id>:parked:<reason>, post:<kind>, post:<kind>:<ticket>,
        /// topic:<id>:closed, live:<ticket> (its merge is in the running
        /// yardd), job:<id>:ended, ticket:<id>:job_ended,
        /// ticket:<id>:ci_ended, main:<owner>/<name>:green:<sha> (main has
        /// passed at that commit or a later one),
        /// run:<owner>/<name>:<run id>:ended (a workflow run),
        /// release:<ticket> (a published release holds its merge; with a
        /// final :prerelease pre-releases count too, with :nightly nightlies),
        /// host:<name>:free, deploy:done, or, for a deadline only and with --no-event,
        /// at:<YYYY-MM-DDTHH:MM> (the owner's time zone; with a final Z,
        /// UTC), in:<n>m, in:<n>h, in:<n>d (stored as at:...Z). With --repeat:
        /// ticket:*:new, ticket:*:closed, ticket:*:merged,
        /// ticket:*:parked[:<reason>], post:<kind> (not post:due),
        /// every:<n>h or every:<n>d. count:<n>, with --query, once or with
        /// --repeat: waits for a number to reach n, checked at each
        /// sweep boundary.
        #[arg(long)]
        when: String,
        /// For count:<n> only: one SELECT of one whole number (NULL is 0),
        /// reading what `yard query` lets the role read, in at most 1
        /// second. At most 10 open count: ones per role.
        #[arg(long)]
        #[serde(default)]
        query: Option<String>,
        /// What to do when it fires, at most 400 bytes.
        #[arg(long)]
        then: String,
        /// Fire on every match and stay open until dropped. Needs the
        /// role's max_tokens_per_day; every: is at least 1 hour; at most
        /// 10 per role.
        #[arg(long)]
        repeat: bool,
        /// Fire when its ticket closes first. Without it, the close ends
        /// one waiting for anything but closed, merged or live as met, and
        /// starts no run.
        #[arg(long, conflicts_with = "repeat")]
        even_if_closed: bool,
        /// Start a run as soon as it fires, for one real deadline: at: or
        /// in: only. Without it, at:, in: and every: wait for the role's
        /// next 10-minute sweep and share one run.
        #[arg(long)]
        #[serde(default)]
        on_time: bool,
        /// The ticket a timed reminder is about, whose state, step and last
        /// event its run is given: at:, in: or every: only. Without it, the
        /// adding run's ticket. Its close neither fires nor closes it.
        #[arg(long, value_parser = parse_ticket)]
        #[serde(default)]
        ticket: Option<TicketId>,
        /// What you are waiting for that no event tells: needed with a
        /// one-time at: or in:, and taken with nothing else. At most 400
        /// bytes.
        #[arg(long)]
        #[serde(default)]
        no_event: Option<String>,
        /// The run it wakes is on the role's `model`, not its
        /// `wake_models` entry. A sweep holding it is too.
        #[arg(long)]
        #[serde(default)]
        normal_model: bool,
    },
    /// Mark an open or fired commitment as needing the role's `model`, or
    /// clear that.
    Mark {
        /// `C-<n>` or `<n>`.
        #[arg(value_parser = parse_commitment)]
        id: i64,
        /// Its run is on the role's `model`.
        #[arg(long, required_unless_present = "clear")]
        #[serde(default)]
        normal_model: bool,
        /// Take the mark off.
        #[arg(long)]
        #[serde(default)]
        clear: bool,
    },
    /// Print commitments, oldest first. Default: open and fired.
    List {
        /// Only this role's.
        #[arg(long)]
        role: Option<String>,
        /// open, fired or all.
        #[arg(long, value_parser = ["open", "fired", "all"])]
        state: Option<String>,
    },
    /// Mark an open or fired commitment done.
    Done {
        /// `C-<n>` or `<n>`.
        #[arg(value_parser = parse_commitment)]
        id: i64,
        /// What was done.
        #[arg(long)]
        text: Option<String>,
    },
    /// Drop an open or fired commitment.
    Drop {
        /// `C-<n>` or `<n>`.
        #[arg(value_parser = parse_commitment)]
        id: i64,
        /// Why it is dropped.
        #[arg(long)]
        why: String,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenCommand {
    /// Issue a token and print it. It is shown this once; yardd keeps only
    /// its hash. Admin only.
    Issue {
        /// Who holds the token: role:<name>, worker:<host> or worker:review,
        /// or owner (the owner's own sessions; no --bind-uid).
        /// A bare role name is refused. A role token also needs --bind-uid,
        /// for example `yard token issue --identity role:surveyor --bind-uid 501`.
        #[arg(long)]
        identity: String,
        /// The only Unix uid the token is accepted from.
        #[arg(long)]
        bind_uid: Option<u32>,
        /// Days until it expires. Default from [identity] in the config.
        #[arg(long)]
        expires_days: Option<u32>,
    },
    /// Print the live tokens, never their hashes. Admin only.
    List,
    /// Revoke a token by id, every live token of an identity, or all. Admin only.
    Revoke {
        #[arg(required_unless_present_any = ["identity", "all"], conflicts_with_all = ["identity", "all"])]
        id: Option<i64>,
        #[arg(long, conflicts_with = "all")]
        identity: Option<String>,
        #[arg(long)]
        all: bool,
    },
    /// Replace the token this request carries with a new one and print it.
    Rotate,
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkCommand {
    /// Open a channel. Any role or the owner opens one.
    Open {
        /// Its name, in one line of at most 140 bytes.
        #[arg(long)]
        name: String,
        /// `[a-z][a-z0-9-]*`, unique.
        #[arg(long)]
        slug: String,
        /// What belongs in it, in one line of at most 140 bytes.
        #[arg(long)]
        scope: String,
        /// The role that answers new untagged threads.
        #[arg(long, conflicts_with = "no_answers")]
        #[serde(default)]
        answers: Option<String>,
        /// Leave the answering role unset.
        #[arg(long)]
        #[serde(default)]
        no_answers: bool,
        /// The role opening it. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Change a channel's name or purpose; its slug never changes.
    /// The owner changes any channel. A role changes one it opened.
    Edit {
        /// The channel's slug.
        slug: String,
        /// Its new name, in one line of at most 140 bytes.
        #[arg(long)]
        name: Option<String>,
        /// What belongs in it, in one line of at most 140 bytes.
        #[arg(long)]
        scope: Option<String>,
        /// The role that answers new untagged threads.
        #[arg(long, conflicts_with = "no_answers")]
        #[serde(default)]
        answers: Option<String>,
        /// Clear the answering role.
        #[arg(long)]
        #[serde(default)]
        no_answers: bool,
        /// The caller, which yardd reads from its token: no option.
        #[arg(skip)]
        #[serde(default)]
        by: Option<String>,
    },
    /// List every channel: slug, current, open threads and name.
    List,
    /// Hide a channel: it leaves the console's Channels list and every
    /// count, and stays readable. By the owner (console-api.md, Amendment
    /// 2026-12-06 (10)); General cannot be hidden.
    Hide {
        /// The channel's slug.
        slug: String,
        /// Who hides it: the owner. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Show a hidden channel in the console's Channels list again. By the
    /// owner.
    Show {
        /// The channel's slug.
        slug: String,
        /// Who shows it: the owner. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
}

/// `yard file` (console-api.md, Amendment 2026-12-06 (12)). `begin`,
/// `chunk`, `end` and `read` are the messages a file travels in on the
/// socket (contracts.md, Board): the client sends them for `yard post
/// --file` and `yard file get`.
#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileCommand {
    /// Write a file's bytes to `--out`: a file of any post, or the caller's
    /// own upload.
    Get {
        id: i64,
        /// Where to write it.
        #[arg(long)]
        out: PathBuf,
        /// Who reads it: the caller. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Remove a file from its post: the owner any, a role one on its own
    /// post. It is no longer served; the bytes stay until `purge`.
    Rm {
        id: i64,
        /// Who removes it: the caller. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// List the stored hashes no file uses, with their sizes; delete them
    /// with `--yes`. An upload waiting for its post keeps its bytes. The
    /// owner's.
    Purge {
        #[arg(long)]
        yes: bool,
    },
    /// Begin an upload of `--size` bytes named `--name`: its id.
    #[command(hide = true)]
    Begin {
        #[arg(long)]
        name: String,
        #[arg(long)]
        size: u64,
        #[arg(long)]
        by: Option<String>,
    },
    /// Add the bytes on stdin, base64, at `--offset` of an upload: at most
    /// 512 KiB of bytes, in order.
    #[command(hide = true)]
    Chunk {
        upload: i64,
        #[arg(long)]
        offset: u64,
        #[arg(long)]
        by: Option<String>,
    },
    /// End an upload whose bytes hash to `--hash` (SHA-256, hex): checked
    /// as the console's upload is, it waits an hour for its post.
    #[command(hide = true)]
    End {
        upload: i64,
        #[arg(long)]
        hash: String,
        #[arg(long)]
        by: Option<String>,
    },
    /// Read `--length` bytes of a file from `--offset`, as base64.
    #[command(hide = true)]
    Read {
        id: i64,
        #[arg(long)]
        offset: u64,
        #[arg(long)]
        length: u64,
        #[arg(long)]
        by: Option<String>,
    },
}

/// `yard skill` (`docs/design/skills.md`).
#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillCommand {
    /// List the skills whose name or description holds every word, or all
    /// of them.
    List { words: Vec<String> },
    /// Print a skill's `SKILL.md` and the names of its other files.
    Show {
        name: String,
        /// Print this one of its files instead.
        #[arg(long, conflicts_with = "out")]
        file: Option<String>,
        /// Write the whole folder to this new directory instead.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Read one file of version `--at`, as base64: `show --out` sends it.
    #[command(hide = true)]
    Read {
        name: String,
        path: String,
        #[arg(long)]
        at: String,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleCommand {
    /// List roles with selected placements and actual session machines.
    List,
    /// Show one role's placements, actual routes and pending deliveries.
    Show {
        role: String,
        /// Also everything that ties the role to this machine, idle threads
        /// included: what `deploy/role-machine.py remove` refuses on.
        #[arg(long)]
        host: Option<String>,
    },
    /// Print a role's mark, or set it with `--glyph`, `--colour` or both:
    /// the part not given stays as the mark has it now, and the whole pair
    /// is stored as picked. A pair another role holds is refused with its
    /// name. `--list` prints the glyphs and colours to pick from.
    Mark {
        /// The role. Default: the caller. A role sets only its own; admin
        /// any role's.
        #[arg(long)]
        role: Option<String>,
        /// A glyph name from `--list`.
        #[arg(long, conflicts_with = "list")]
        glyph: Option<String>,
        /// A colour name from `--list`.
        #[arg(long, conflicts_with = "list")]
        colour: Option<String>,
        /// Print the glyphs and colours of the set.
        #[arg(long)]
        list: bool,
        /// Who sets it. Checked against the caller's token: it must be the
        /// caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Set the caller's own picture from a PNG, JPEG or WebP file, or clear
    /// it with `--clear`. The file is told by its leading bytes, not its
    /// name; at most 512 KB, 64 to 1024 pixels a side. The console draws it
    /// in place of the mark. With `--small` it is the close-up of that
    /// picture, drawn at small sizes; a new picture clears the close-up,
    /// and `--clear` alone clears both.
    #[command(group(clap::ArgGroup::new("picture").required(true).args(["file", "clear"])))]
    Picture {
        /// The picture file; `-` reads it from stdin.
        file: Option<PathBuf>,
        /// Clear the picture: the console draws the mark again.
        #[arg(long)]
        clear: bool,
        /// Set or clear the close-up, not the full picture.
        #[arg(long)]
        small: bool,
        /// Whose picture: the caller's own name, checked against its token.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Set the caller's own display name, what the owner sees in place of
    /// its id, or clear it with `--clear`. 1 to 24 ASCII letters, digits,
    /// spaces and hyphens, no space at either end; not another role's id or
    /// name, nor owner, admin, yard, yardd, you or all, in any case.
    #[command(group(clap::ArgGroup::new("name").required(true).args(["text", "clear"])))]
    Name {
        /// The name.
        text: Option<String>,
        /// Clear the name: the owner sees the id again.
        #[arg(long)]
        clear: bool,
        /// Whose name: the caller's own, checked against its token.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Add a role with no restart: write `roles.d/<name>.toml` and
    /// `roles.d/<name>.md` beside yard.toml, check the whole config and
    /// reload it. A failed check leaves no file. Issues no token. Appends
    /// `role.added`. Admin only.
    Add {
        /// 1 to 32 bytes of a-z, 0-9 and -, starting with a letter: not a
        /// configured role, nor owner, admin, yardd, all, lane, worker or
        /// review.
        name: String,
        /// The charter file, with a `## May decide` section; copied to
        /// `roles.d/<name>.md`. `-` reads it from stdin.
        #[arg(long)]
        charter: PathBuf,
        /// A model name `[models]` lists or `[[models.pool]]` holds: its
        /// entry becomes the role's `model`.
        #[arg(long)]
        model: String,
        /// The role's `max_tokens_per_day`. Required.
        #[arg(long)]
        max_tokens_per_day: u64,
    },
    /// Remove a role whose table is in `roles.d`, with no restart: move its
    /// two files to `roles.d/removed/`, reload, revoke its tokens and close
    /// the open topics addressed to it. Refused while it has a running
    /// activation, takes an open park or holds an open commitment. Appends
    /// `role.removed`. Admin only.
    Remove {
        /// The role.
        name: String,
    },
    /// Choose the machine a role's new threads run on, or one thread's with
    /// `--subject` before its first session (docs/design/role-machines.md).
    /// A thread that has a machine moves with `yard role move`. Another
    /// machine is taken only with the role's account mapping for it, identity
    /// enforcement on and a tool that passes on its job's environment. Owner
    /// or admin only.
    Host {
        /// The role.
        role: String,
        /// The machine's key in the config.
        host: String,
        /// topic:<root>: only this thread.
        #[arg(long)]
        subject: Option<String>,
    },
    /// Move a thread's role session to another machine: its old session and
    /// plain helpers stop, and once every stop is confirmed it goes on in a
    /// fresh conversation there. Until then it is `stop pending`; run it
    /// again to see where it is. Prints what it does and changes nothing
    /// without `--confirm`. Owner or admin only.
    Move {
        /// The role.
        role: String,
        /// topic:<root>: the thread.
        #[arg(long)]
        subject: String,
        /// The machine to move it to.
        #[arg(long)]
        host: String,
        /// The old machine is lost: do not wait for its confirmed stop. Its
        /// old code might still run there.
        #[arg(long)]
        abandon_lost: bool,
        /// Make the move.
        #[arg(long)]
        confirm: bool,
    },
    /// A role's charter (docs/design/roles.md, section 1).
    Charter {
        #[command(subcommand)]
        command: CharterCommand,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CharterCommand {
    /// Apply a ratified decision's unified diff to the role's charter and
    /// append `charter.changed` with the old text. Only the decision's
    /// ratifier runs it. Refused, writing nothing, when the decision is not
    /// ratified, its ratifier is its proposer or the charter's own role,
    /// the diff does not apply cleanly, the result is over
    /// `charter_max_bytes`, or the diff changes the `## May decide` section,
    /// which only the owner changes.
    Apply {
        /// The role whose charter changes.
        role: String,
        /// The decision post's id, `P-<n>` or `<n>`.
        #[arg(long, value_parser = super::lessons::parse_post)]
        decision: i64,
        /// Who applies it: the decision's ratifier. Checked against the
        /// caller's token: it must be the caller's own name. Default: the
        /// caller.
        #[arg(long)]
        by: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopicCommand {
    /// List the threads between roles: those the owner is not subscribed to
    /// that hold a post by a role, by latest post, newest first, 50 to a page
    /// (console-api.md, `GET /api/topics`, `between=roles`). One line per
    /// thread: root id, latest post id, the roles who wrote in it, the title;
    /// then `next_before: <id>`, or `next_before: -` at the end.
    List {
        /// Which threads: `roles`, the only value for now.
        #[arg(long, value_parser = ["roles"])]
        between: String,
        /// The page below this post id, `P-<n>` or `<n>`: a page's `next_before`.
        #[arg(long, value_parser = super::lessons::parse_post_cursor)]
        before: Option<i64>,
    },
    /// Set the channel of the topic a post is in, and write an event in it
    /// naming who placed it. The triage role and the owner place threads.
    Place {
        /// The topic's root, or any post in it.
        #[arg(value_parser = super::lessons::parse_post)]
        topic: i64,
        /// The channel, by slug.
        #[arg(long, required_unless_present = "general", conflicts_with = "general")]
        work: Option<String>,
        /// Put it in General: out of any piece of work, or a thread not
        /// yet placed.
        #[arg(long)]
        general: bool,
        /// The role placing it. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Rename the thread a post is in: store the title on its root and
    /// write an event naming who renamed it. A role renames a thread it is
    /// subscribed to.
    Rename {
        /// The topic's root, or any post in it.
        #[arg(value_parser = super::lessons::parse_post)]
        topic: i64,
        /// The new title: one line, 1 to 120 bytes after trimming.
        #[arg(long)]
        title: String,
        /// The role renaming it. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Attach a live session to a topic: no activation starts for it while
    /// the session's heartbeat is fresh. Run it again as the heartbeat.
    /// With `--new`, open the topic first.
    Attach {
        /// The topic's root, or any post in it.
        #[arg(
            required_unless_present = "new",
            conflicts_with = "new",
            value_parser = super::lessons::parse_post
        )]
        topic: Option<i64>,
        /// Open a topic with `--to`, `--kind` and `--text`, and attach to it.
        #[arg(long, requires_all = ["to", "text"])]
        new: bool,
        /// The new topic's addressee.
        #[arg(long)]
        to: Option<String>,
        /// The new topic's kind: question or post.
        #[arg(long, value_parser = parse_post_kind, default_value = "post")]
        kind: PostKind,
        /// The new topic's text.
        #[arg(long)]
        text: Option<String>,
        /// The role whose session attaches. Checked against the caller's token: it must be the
        /// caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Detach a live session from a topic: a later reply starts an
    /// activation again.
    Detach {
        /// The topic's root, or any post in it.
        #[arg(value_parser = super::lessons::parse_post)]
        topic: i64,
        /// The role whose session detaches. Checked against the caller's token: it must be the
        /// caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Record that you read a post you were woken on and have nothing to
    /// add: your activation then ends settled with no post. Runs from an
    /// activation's token. Refused on a post the owner addressed to you by
    /// name, or wrote in a Direct thread with you: those need a reply. Writes no
    /// post; `yard activation list` shows the pass and its reason. In a shared
    /// sweep, pass an open role-post member with no answer to add; this handles
    /// only that member and does not end the run.
    Pass {
        /// The subject post, a post in its topic, or an open role post in its sweep, `P-<n>` or `<n>`.
        #[arg(value_parser = super::lessons::parse_post)]
        post: i64,
        /// Why you have nothing to add, in one line.
        #[arg(long)]
        why: String,
    },
    /// Subscribe to the thread a post is in: every later post there reaches
    /// you through `yard wait` and starts your activation. Writes no post.
    Subscribe {
        /// The topic's root, or any post in it.
        #[arg(value_parser = super::lessons::parse_post)]
        topic: i64,
        /// The role or owner subscribing. Checked against the caller's token: it must be the
        /// caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Unsubscribe from the thread a post is in: its later posts no longer
    /// reach you, until you post or are tagged there again. Writes no post.
    Unsubscribe {
        /// The topic's root, or any post in it.
        #[arg(value_parser = super::lessons::parse_post)]
        topic: i64,
        /// The role or owner unsubscribing. Checked against the caller's token: it must be the
        /// caller's own name. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParkCommand {
    /// Correct an open denied park from its job's recorded harness call.
    /// The service finds the job and transcript; no command is supplied.
    CorrectDenial {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
    },
    /// Hand a parked ticket to another role: appends `park.moved`, closes
    /// the park's topic and opens one to the new taker.
    Move {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// The new taker: a role, or `owner`.
        #[arg(long)]
        to: String,
        /// Why it moves, in one line: stored as `ruling` on `park.moved`
        /// and drawn on its Activity line. A role must give it; the owner
        /// and admin need not. `--why` is its older name.
        #[arg(long, visible_alias = "why")]
        #[serde(default, alias = "why")]
        ruling: Option<String>,
        /// The role moving it. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Get the commit a `workflow_edit` park holds, for its taker to push
    /// (parks.md section 3b): the held head, or what a close saves. The
    /// runner on the ticket's host writes a git bundle holding one ref at
    /// that commit; it lands at `--out`. Prints the commit and the ref to
    /// push it to, and records `park.bundled`. Only the park's taker may,
    /// and `admin` while roles share `yardd`'s user (identities.md section 5).
    Bundle {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// Where to write the bundle.
        #[arg(long)]
        out: PathBuf,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnoseCommand {
    /// Release a `cause_not_found` park by running the diagnosis once more,
    /// on the `deep` list of `[models.diagnose]`: appends `diagnose.again`
    /// and `unparked`. Once per ticket; refused when no deep list other than
    /// the one the first diagnosis used is configured.
    Again {
        #[arg(value_parser = parse_ticket)]
        ticket: TicketId,
        /// The role asking. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
}

/// A note's text: refused when blank.
/// The longest CI job name `yard unpark --ci-job` takes, in bytes.
pub(super) const CI_JOB_MAX: usize = 100;

/// A `yard unpark --ci-job` name: letters, digits, `.`, `_`, ` ` and `-`,
/// at most [`CI_JOB_MAX`] bytes (review-rounds.md, section 2c).
pub(super) fn parse_ci_job(name: &str) -> Result<String, String> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ' ' | '-');
    if name.is_empty() || !name.chars().all(allowed) {
        return Err(format!(
            "the CI job name {name:?} may hold only letters, digits, `.`, `_`, ` ` and `-`"
        ));
    }
    if name.len() > CI_JOB_MAX {
        return Err(format!("the CI job name is over {CI_JOB_MAX} bytes"));
    }
    Ok(name.to_string())
}

pub(super) fn parse_text(text: &str) -> Result<String, String> {
    match text.trim().is_empty() {
        true => Err("the text is blank".to_string()),
        false => Ok(text.to_string()),
    }
}

/// A resolution note: refused when blank.
pub(super) fn parse_note(text: &str) -> Result<String, String> {
    match text.trim().is_empty() {
        true => Err("the resolution note is blank".to_string()),
        false => Ok(text.to_string()),
    }
}

pub(super) fn parse_why(text: &str) -> Result<String, String> {
    match text.trim().is_empty() {
        true => Err("--why is blank".to_string()),
        false => Ok(text.to_string()),
    }
}

pub(super) fn parse_kind(text: &str) -> Result<TicketKind, serde_json::Error> {
    serde_json::from_value(Value::String(text.to_string()))
}

pub(super) fn parse_post_kind(text: &str) -> Result<PostKind, serde_json::Error> {
    serde_json::from_value(Value::String(text.to_string()))
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImproveCommand {
    /// Print one input of the role's self-improvement run for the current
    /// period, whole, with no budget: what a "left out" line leaves out.
    Inputs {
        #[arg(long)]
        role: String,
        /// owner, misses, parks, retries, refusals, cost, activations,
        /// repeating, commitments, cross, reach, lessons or report.
        #[arg(long)]
        input: String,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivationCommand {
    /// Clear the startup-failure hold and streak of every machine, or of
    /// `--host` alone. Nothing moves.
    Resume {
        /// Only this machine.
        #[arg(long)]
        host: Option<String>,
    },
    /// Print the brief an activation of the role would get for the subject,
    /// starting nothing and recording nothing.
    Brief {
        #[arg(long)]
        role: String,
        /// topic:<root>, post:<id>, park:<event seq>, due:<commitment> or improve.
        #[arg(long)]
        subject: String,
    },
    /// List activations, newest first.
    List {
        #[arg(long)]
        role: Option<String>,
        /// Only those queued in the last this many days.
        #[arg(long)]
        days: Option<u32>,
    },
    /// One activation, with its log path.
    Show {
        #[arg(value_parser = parse_activation)]
        id: i64,
    },
    /// Queue an activation by hand. Not held by `max_tokens_per_day`.
    Start {
        #[arg(long)]
        role: String,
        /// topic:<root>, post:<id>, park:<event seq> or due:<commitment>.
        #[arg(long)]
        subject: String,
        /// Who starts it. Checked against the caller's token: it must be the caller's own name.
        /// Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// End an activation: a queued one now, a running one once yardd stops
    /// its job. End reason `stopped`; nothing starts again for it.
    Stop {
        #[arg(value_parser = parse_activation)]
        id: i64,
    },
    /// Leave this run's subject to the normal model, from a run on a
    /// cheaper one.
    HandUp {
        /// What is left open, in one line.
        #[arg(long)]
        why: String,
        /// In a run of the shared sweep: only this listed reminder (`C-<n>`),
        /// alert (`P-<n>`) or stopped ticket (`t-<n>`) goes to the normal
        /// model, and the run goes on with the others. Repeat it for more.
        #[arg(long, conflicts_with = "corrected")]
        only: Vec<String>,
        /// The owner said an earlier answer in this thread was wrong.
        #[arg(long)]
        corrected: bool,
    },
    /// Declare how the caller's activation ends (roles.md section 3): run
    /// from the activation's token. The last declaration stands; with none,
    /// the end rules decide. `--settled` is refused while the subject is a
    /// park still parked, an alert still open or a commitment still open.
    #[command(group(clap::ArgGroup::new("end").required(true).args(["settled", "waiting_on"])))]
    End {
        /// Nothing more is owed on the subject.
        #[arg(long)]
        settled: bool,
        /// The subject waits on this role or the owner; or, from a park
        /// activation, `t-<n>`: the park stays parked until that ticket
        /// merges or closes, which wakes you on it again.
        #[arg(long)]
        waiting_on: Option<String>,
        /// One line: why.
        #[arg(long)]
        why: String,
    },
    /// Print the instruction the harness's summary follows at a compaction
    /// (roles.md, section 10). Run by the `PreCompact` hook yardd writes.
    CompactNote,
    /// After a compaction: print the brief as built now, with the subject
    /// header in place of part 6 and its newest posts, and record the
    /// compaction. Run by the `SessionStart` hook yardd writes, from the
    /// activation, with the hook's input on stdin.
    Restore,
    /// Record the compaction `restore` printed the brief for. Run by
    /// `yard activation restore` itself once its text is out, so a restore
    /// that never reached the harness is not recorded as one that did.
    #[command(hide = true)]
    Restored {
        #[arg(long)]
        before: Option<u64>,
        #[arg(long)]
        after: Option<u64>,
        #[arg(long)]
        mark: Option<String>,
        /// The store sequence number the printed brief was built at.
        #[arg(long)]
        shown_seq: i64,
        /// The record of the fixed part the printed brief carried
        /// (`Brief::fixed_record`).
        #[arg(long)]
        fixed_hash: Option<String>,
    },
    /// Per role and day in the owner's time zone: the activations' tokens, wall time and cost,
    /// the count of unprompted notes, and the long session's recorded day
    /// beside them.
    Cost {
        #[arg(long)]
        role: Option<String>,
        /// How many days back, today included. Default: 7.
        #[arg(long, default_value_t = 7)]
        days: u32,
        /// Window in hours for the fresh-activation first-call average.
        #[arg(long, default_value_t = 24)]
        call1_hours: u32,
        /// Print the ruling-quality figures instead (roles.md section 9):
        /// review rounds after the role's answers and unparks, its decisions
        /// replaced or corrected within 7 days, and those the owner replaced.
        #[arg(long)]
        quality: bool,
        /// With --quality, only this day (`YYYY-MM-DD`), in place of
        /// --days. With --threads, the last day of the --days span.
        /// Default with --threads: today.
        #[arg(long)]
        day: Option<String>,
        /// Print the role's owner threads first posted in the span: what
        /// they cost, their moves up and the owner's picks (roles.md
        /// section 6).
        #[arg(long, requires = "role", conflicts_with = "quality")]
        threads: bool,
    },
}

/// An activation id: `A-<n>` or `<n>`.
pub(super) fn parse_activation(text: &str) -> Result<i64, String> {
    text.strip_prefix("A-")
        .unwrap_or(text)
        .parse::<i64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| format!("`{text}` is not an activation: write A-<n>"))
}

pub(super) fn parse_reach(text: &str) -> Result<ReachKind, String> {
    serde_json::from_value(Value::String(text.to_string()))
        .map_err(|_| format!("`{text}` is not a reach: ticket or repo"))
}

pub(super) fn parse_tier(text: &str) -> Result<Tier, serde_json::Error> {
    serde_json::from_value(Value::String(text.to_string()))
}

pub(super) fn parse_priority(text: &str) -> Result<Priority, serde_json::Error> {
    serde_json::from_value(Value::String(text.to_string()))
}

/// A commitment id, written `C-<n>` or `<n>`.
pub(super) fn parse_commitment(text: &str) -> Result<i64, String> {
    text.strip_prefix("C-")
        .unwrap_or(text)
        .parse()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| format!("`{text}` is not a commitment id (expected C-<n>)"))
}
