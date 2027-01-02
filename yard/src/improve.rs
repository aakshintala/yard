//! The self-improvement run's brief (`docs/design/roles.md`, section 4;
//! ticket R8): `briefs/improve.md`, the charter, then each input of the
//! period, rendered whole in its order until its budget is reached and the
//! rest replaced by "<n> left out", naming the command that prints them
//! all. Also what an `improve` activation's token may run.

use crate::brief::{Brief, Part, fit, hold, whole};
use crate::cli::{
    ActivationCommand, Command, CommitmentCommand, ExportArgs, JournalCommand, LessonCommand,
    MissArgs, PostArgs, TicketCommand,
};
use crate::config::Role;
use crate::store::{ImprovePeriod, OWNER, PostKind, Store, StoreError};

/// The run's preamble, in the briefs dir, and its budget.
pub(crate) const PREAMBLE_FILE: &str = "improve.md";
pub(crate) const PREAMBLE_MAX_BYTES: usize = 6000;

/// One input of the brief: its name for `yard improve inputs --input`, the
/// heading it renders under, and its budget (`None`: the role's
/// `charter_max_bytes`, or for the authority file `[roles]
/// authority_max_bytes`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Input {
    pub(crate) name: &'static str,
    pub(crate) title: &'static str,
    pub(crate) budget: Option<usize>,
}

const fn input(name: &'static str, title: &'static str, budget: usize) -> Input {
    Input {
        name,
        title,
        budget: Some(budget),
    }
}

/// The brief's inputs in brief order.
pub(crate) const INPUTS: &[Input] = &[
    input(
        "preamble",
        "How a self-improvement run works",
        PREAMBLE_MAX_BYTES,
    ),
    Input {
        name: "authority",
        title: crate::config::authority::AUTHORITY_TITLE,
        budget: None,
    },
    Input {
        name: "charter",
        title: "Charter",
        budget: None,
    },
    input("owner", "The owner's words", 16_000),
    input("misses", "Misses", 8_000),
    input("parks", "Parks", 8_000),
    input("retries", "Retries", 12_000),
    input("refusals", "Refused commands", 8_000),
    input("cost", "Cost", 6_000),
    input("activations", "Other activations", 8_000),
    input("repeating", "Repeating commitments", 2_000),
    input("commitments", "Commitments", 6_000),
    input("cross", "Cross-subject", 14_000),
    input("reach", "Reach", 4_000),
    input("lessons", "Live lessons", 16_000),
    input("journal", "Journal", 8_000),
    input("report", "The last run's report", 4_000),
];

/// What the report input says when no earlier run reported.
pub(crate) const NO_REPORT: &str = "No earlier report.";

/// What one input holds for the period.
enum Rendered {
    /// Items, each rendered whole; cut by count.
    Items(Vec<String>),
    /// A fixed text, cut at its budget.
    Fixed(String),
}

/// The budget of `input` in `role`'s brief.
pub(crate) fn budget(input: &Input, role: &Role) -> usize {
    match (input.budget, input.name) {
        (Some(budget), _) => budget,
        (None, "authority") => role.authority_max_bytes,
        (None, _) => role.charter_max_bytes,
    }
}

/// The inputs that are fixed texts the caller gives, not the period's.
const FIXED: [&str; 3] = ["preamble", "authority", "charter"];

/// The last report as one item, so it is kept whole or left out with the
/// line that names the command that prints it.
fn report_item(period: &ImprovePeriod) -> String {
    match &period.report {
        Some(post) => format!(
            "P-{}, {}:\n{}\n",
            post.id,
            crate::brief::when(post.at),
            post.body.trim_end()
        ),
        None => format!("{NO_REPORT}\n"),
    }
}

fn rendered(
    store: &Store,
    role: &str,
    name: &str,
    period: &ImprovePeriod,
) -> Result<Rendered, StoreError> {
    Ok(match name {
        "owner" => Rendered::Items(store.improve_owner(role, period)?),
        "misses" => Rendered::Items(store.improve_misses(role, period)?),
        "parks" => Rendered::Items(store.improve_parks(role, period)?),
        "retries" => Rendered::Items(store.improve_retries(role, period)?),
        "refusals" => Rendered::Items(store.improve_refusals(role, period)?),
        "activations" => Rendered::Items(store.improve_activations(role, period)?),
        "repeating" => Rendered::Items(store.improve_repeating(role, period)?),
        "commitments" => Rendered::Items(store.improve_commitments(role, period)?),
        "cross" => Rendered::Items(store.improve_cross(role, period)?),
        "reach" => Rendered::Items(store.improve_reach(role, period)?),
        "lessons" => Rendered::Items(store.improve_lessons(role, period)?),
        "journal" => Rendered::Items(store.improve_journal(role, period)?),
        "cost" => Rendered::Fixed(store.improve_cost(role, period)?),
        "report" => Rendered::Items(vec![report_item(period)]),
        // The preamble, the authority file and the charter are fixed texts.
        _ => Rendered::Fixed(String::new()),
    })
}

/// The line that replaces `n` items left out of `name`.
pub(crate) fn left_out(n: usize, role: &str, name: &str) -> String {
    format!("{n} left out; `yard improve inputs --role {role} --input {name}`\n")
}

/// The `improve` brief of `role`: `preamble` is `briefs/improve.md`,
/// `authority` the authority file and `charter` the role's charter. Reads
/// only.
pub(crate) fn build(
    store: &Store,
    name: &str,
    role: &Role,
    preamble: &str,
    authority: &str,
    charter: &str,
) -> Result<Brief, String> {
    let period = store
        .improve_period(name)
        .map_err(|error| error.to_string())?;
    let mut parts = Vec::with_capacity(INPUTS.len());
    for input in INPUTS {
        let budget = budget(input, role);
        let part = match input.name {
            fixed if FIXED.contains(&fixed) => {
                let (text, file) = match input.name {
                    "preamble" => (preamble, "briefs/improve.md"),
                    "authority" => (authority, "the authority file"),
                    _ => (charter, "the charter"),
                };
                let part = whole(input.title, text, budget);
                if part.text.len() > budget {
                    return Err(format!(
                        "{file} is {} bytes with its heading, more than {budget}",
                        part.text.len()
                    ));
                }
                part
            }
            _ => match rendered(store, name, input.name, &period).map_err(|e| e.to_string())? {
                Rendered::Items(items) => {
                    fit(input.title, &items, budget, "None.\n", |n| {
                        left_out(n, name, input.name)
                    })
                    .0
                }
                Rendered::Fixed(text) => hold(whole(input.title, &text, budget)),
            },
        };
        parts.push(part);
    }
    let stable_bytes = parts[..FIXED.len()]
        .iter()
        .map(|part: &Part| part.text.len())
        .sum();
    Ok(Brief {
        skills_given: Default::default(),
        parts,
        stable_bytes,
        cache_bytes: None,
        lessons_applied: Vec::new(),
        lessons_left_out: Vec::new(),
        lessons_always: Vec::new(),
        always_lines: Vec::new(),
        always_footer: String::new(),
        always_cut: Vec::new(),
        posts: Vec::new(),
        shown_event: None,
        owners: Default::default(),
    })
}

/// `yard improve inputs`: input `input` of `role`'s current period whole,
/// with no budget.
pub(crate) fn input_text(store: &Store, role: &str, input: &str) -> Result<String, String> {
    let listed: Vec<&str> = INPUTS
        .iter()
        .map(|input| input.name)
        .filter(|name| !FIXED.contains(name))
        .collect();
    if !listed.contains(&input) {
        return Err(format!(
            "`{input}` is not an input; one of: {}",
            listed.join(", ")
        ));
    }
    let period = store
        .improve_period(role)
        .map_err(|error| error.to_string())?;
    Ok(
        match rendered(store, role, input, &period).map_err(|e| e.to_string())? {
            Rendered::Items(items) if items.is_empty() => "None.\n".to_string(),
            Rendered::Items(items) => items.concat(),
            Rendered::Fixed(text) => format!("{}\n", text.trim_end()),
        },
    )
}

/// Why an `improve` activation of `role` may not run `command`, if it may
/// not (section 4): it reads, writes its own lessons (a retire only with
/// evidence) and journal lines, files tickets, keeps its commitments, marks misses on its own
/// posts, opens a topic to `owner`, proposes a charter edit as a decision to
/// another role and posts its report to itself, and nothing else. `stdin`
/// is a post's body when it is not given with `--text`.
pub(crate) fn refusal(store: &Store, role: &str, command: &Command, stdin: &str) -> Option<String> {
    let allowed = match command {
        Command::Events(_)
        | Command::Read(_)
        // A thread as Markdown is a read, as `read --topic` is.
        | Command::Export(ExportArgs { topic: Some(_), .. })
        | Command::Status(_)
        | Command::Wait(_)
        // The figures the report checks against: reads, as `yard query` and
        // `yard search` are for a stand-up.
        | Command::Query(_)
        | Command::Search(_)
        // A finder question: its may check before the finder runs, and the
        // record of the use the client sends after its answer.
        | Command::Find(_)
        | Command::Improve { .. }
        | Command::Ticket {
            command: TicketCommand::Show(_)
                | TicketCommand::Template(_)
                | TicketCommand::List(_)
                | TicketCommand::New(_),
        }
        | Command::Lesson {
            command:
                LessonCommand::List { .. }
                | LessonCommand::Add { .. }
                | LessonCommand::Rescope { .. }
                | LessonCommand::Retire {
                    evidence: Some(_), ..
                },
        }
        // Its own journal: lines of this run's own, for the next (section 10).
        | Command::Journal {
            command: JournalCommand::Add { .. } | JournalCommand::List { .. } | JournalCommand::Show { .. },
        }
        | Command::Commitment {
            command:
                CommitmentCommand::List { .. }
                | CommitmentCommand::Add { .. }
                | CommitmentCommand::Done { .. }
                | CommitmentCommand::Drop { .. }
                | CommitmentCommand::Mark { .. },
        }
        | Command::Activation {
            command:
                ActivationCommand::List { .. }
                | ActivationCommand::Show { .. }
                | ActivationCommand::Brief { .. }
                | ActivationCommand::Cost { .. }
                // The hooks yardd writes run these at a compaction of the
                // run's own session (section 10).
                | ActivationCommand::CompactNote
                | ActivationCommand::Restore
                | ActivationCommand::Restored { .. },
        } => true,
        Command::Miss(MissArgs { post, .. }) => {
            return match store.post(*post) {
                Ok(post) if post.sender == role => None,
                _ => Some(format!(
                    "an improve activation marks a miss only on {role}'s own posts"
                )),
            };
        }
        Command::Post(post) if post.reply_to.is_none() && post.reach.is_none() => {
            let PostArgs {
                to,
                ask,
                kind,
                tags,
                text,
                ..
            } = &**post;
            // `--ask` names a recipient as `--to` does, and a second name is
            // a tag (cli/board.rs, `recipients`).
            let names: Vec<String> = to.iter().chain(ask).cloned().collect();
            let (to, more) = match names.split_first() {
                Some((first, more)) => (first.as_str(), more),
                None => ("", &[][..]),
            };
            let only_owner = |names: &[String]| names.iter().all(|name| name == OWNER);
            let report = *kind == PostKind::Post && to == role;
            // A topic opened to `owner` is a question or a note; any other
            // kind to owner is a standalone post.
            let to_owner = to == OWNER && matches!(kind, PostKind::Question | PostKind::Post);
            // A proposed charter edit: a decision whose body is a diff that
            // applies to a charter, to the role that ratifies it or, for an
            // edit giving more power in `## May decide`, to owner, never to
            // itself.
            let charter_edit = *kind == PostKind::Decision
                && to != role
                && store
                    .charter_edit_of(text.as_deref().unwrap_or(stdin))
                    .is_some();
            if (report || to_owner || charter_edit) && only_owner(tags) && only_owner(more) {
                return None;
            }
            return Some(
                "an improve activation posts only its report to itself, a topic opened to \
                 owner, or a charter edit as a decision to another role or to owner \
                 (roles.md section 4)"
                    .to_string(),
            );
        }
        _ => false,
    };
    (!allowed).then(|| {
        "an improve activation may not run this: it reads, changes its own lessons, files \
         tickets, keeps its commitments, marks misses on its own posts, opens a topic to owner \
         and posts its report (roles.md section 4)"
            .to_string()
    })
}

#[cfg(test)]
mod tests {
    use rusqlite::params;

    use super::*;
    use crate::brief::heading;
    use crate::store::testing::execute;
    use crate::types::Timestamp;

    const ROLE: &str = "flywheel";
    const DAY_MS: i64 = 24 * 60 * 60 * 1000;

    fn preamble() -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("briefs")
            .join(PREAMBLE_FILE);
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn the_preamble_fits_its_budget_and_says_what_the_run_may_do() {
        let text = preamble();
        let part = whole(INPUTS[0].title, &text, PREAMBLE_MAX_BYTES);
        assert!(part.text.len() <= PREAMBLE_MAX_BYTES, "{}", part.text.len());
        for needed in [
            "## Inputs",
            "## Evidence",
            "## What you may write",
            "A defect is not a lesson",
            "A charter change is only proposed",
        ] {
            assert!(text.contains(needed), "{needed}");
        }
    }

    fn refused(args: &[&str]) -> Option<String> {
        let (store, _) = crate::store::testing::store();
        let args = ["yard", "--config", "unused.toml"]
            .into_iter()
            .chain(args.iter().copied());
        let cli = crate::cli::Cli::try_parse_from(args).unwrap();
        refusal(&store, ROLE, &cli.command, "")
    }

    /// `yard find` runs as the wire commands its client sends, so the tests
    /// deserialize them as yardd receives them.
    fn refused_command(command: serde_json::Value) -> Option<String> {
        let (store, _) = crate::store::testing::store();
        let command: Command = serde_json::from_value(command).unwrap();
        refusal(&store, ROLE, &command, "")
    }

    #[test]
    fn improve_allows_find() {
        assert_eq!(refused(&["find", "where is the code?"]), None);
    }

    #[test]
    fn improve_allows_the_finds_may_check_and_its_record() {
        // The check before the finder runs, with each option the finder takes.
        let may = serde_json::json!({"find": {
            "question": "where is the code?", "ticket": "t-1",
            "repo": "example/widgets", "uses": false, "may": true,
        }});
        // The record the client sends once it has its answer.
        let record = serde_json::json!({"find": {
            "question": "where is the code?", "ticket": null, "repo": null,
            "uses": false, "may": false,
            "record": {
                "session": null, "activation": null, "ticket": null, "repo": null,
                "question": "where is the code?", "answer": "in src/lib.rs",
                "cost_micro_usd": null, "ms": 12, "sources": [],
            },
        }});
        assert_eq!(refused_command(may), None);
        assert_eq!(refused_command(record), None);
    }

    #[test]
    fn improve_allows_query_and_search_reads() {
        let results = [
            refused(&["query", "SELECT 1"]),
            refused(&["search", "figures"]),
        ];
        assert_eq!(results, [None, None]);
    }

    #[test]
    fn improve_still_refuses_notes_unparks_and_ticket_edits() {
        assert!(refused(&["note", "t-1", "--text", "x"]).is_some());
        assert!(refused(&["unpark", "t-1", "--by", ROLE]).is_some());
        assert!(refused(&["ticket", "edit", "t-1", "--title", "x"]).is_some());
    }

    #[test]
    fn a_thread_export_is_a_read_an_improve_run_may_make() {
        assert_eq!(refused(&["read", "--topic", "1"]), None);
        assert_eq!(refused(&["export", "--topic", "1"]), None);
        // The GitHub export writes issues: not a read.
        assert!(refused(&["export", "github", "example/widgets", "--by", ROLE]).is_some());
    }

    #[test]
    fn a_standalone_post_to_owner_and_a_retire_without_evidence_are_refused() {
        let to_owner = |kind: &str| {
            refused(&[
                "post", "--from", ROLE, "--to", "owner", "--kind", kind, "--text", "x",
            ])
        };
        // A topic opened to owner is a question or a post.
        assert_eq!(to_owner("post"), None);
        assert_eq!(to_owner("question"), None);
        for kind in ["alert", "decision", "answer"] {
            assert!(to_owner(kind).is_some(), "{kind} to owner is standalone");
        }
        // The report to itself is allowed.
        assert_eq!(
            refused(&[
                "post", "--from", ROLE, "--ask", ROLE, "--kind", "post", "--text", "x"
            ]),
            None
        );
        let retire = |extra: &[&str]| {
            let mut args = vec!["lesson", "retire", "1", "--why", "stale"];
            args.extend(extra);
            refused(&args)
        };
        assert!(retire(&[]).is_some());
        assert_eq!(retire(&["--evidence", "A-1"]), None);
    }

    /// A proposed charter edit is a decision to another role; any other
    /// post to another role is refused (roles.md section 4, R10).
    #[test]
    fn a_charter_edit_to_another_role_is_allowed_and_any_other_post_to_one_is_not() {
        let (store, _) = crate::store::testing::store();
        let mut routing = crate::store::testing::team();
        let dir = crate::testing::TempDir::new("improve", "charter");
        std::fs::create_dir(dir.path().join("roles.d")).unwrap();
        let charter = dir.path().join("roles.d/switchyard.md");
        std::fs::write(&charter, "# Switchyard\n").unwrap();
        routing.charters.insert("switchyard".to_string(), charter);
        let store = store.with_routing(routing);
        let diff = "--text=--- a/roles.d/switchyard.md\n+++ b/roles.d/switchyard.md\n\
                    @@ -1,1 +1,2 @@\n # Switchyard\n+Run the gate once.\n";
        let post = |to: &str, kind: &str, text: &str| {
            // A role's plain post names a role with `--ask`.
            let flag = if kind == "post" { "--ask" } else { "--to" };
            let args = [
                "yard", "--config", "c", "post", "--from", ROLE, flag, to, "--kind", kind, text,
            ];
            let cli = crate::cli::Cli::try_parse_from(args).unwrap();
            refusal(&store, ROLE, &cli.command, "")
        };
        assert_eq!(post("switchyard", "decision", diff), None);
        // The diff from a file, which the client sends as stdin.
        let args = [
            "yard",
            "--config",
            "c",
            "post",
            "--from",
            ROLE,
            "--to",
            "surveyor",
            "--kind",
            "decision",
            "--text-file",
            "diff.md",
        ];
        let cli = crate::cli::Cli::try_parse_from(args).unwrap();
        let stdin = &diff["--text=".len()..];
        assert_eq!(refusal(&store, ROLE, &cli.command, stdin), None);
        // A decision that is no charter's diff, another kind, or the diff to
        // itself: refused.
        assert!(post("switchyard", "decision", "--text=Raise the cap.").is_some());
        // A general decision that only carries a diff's markers is no charter
        // edit, though `charter_of` once took the markers for one.
        let markers = "--text=Raise the budget.\n+++ roles.d/switchyard.md\n@@ not a diff\n";
        assert!(post("switchyard", "decision", markers).is_some());
        // Nor does a headed body with no closing `@@` or no hunk line, or a
        // diff of lines the charter does not have.
        let head = "--text=Raise the budget.\n--- a/roles.d/switchyard.md\n\
                    +++ b/roles.d/switchyard.md\n";
        for body in [
            "@@\n",
            "@@ -1,0 +1,0\n",
            "@@ -1,0 +1,0 @@\n",
            "@@ -1,1 +1,2 @@\n # Other\n+Run it.\n",
        ] {
            assert!(post("switchyard", "decision", &format!("{head}{body}")).is_some());
        }
        // Nor does a hunk that applies, under a `---` header naming another file.
        let other = "--text=Raise the budget.\n--- a/unrelated.md\n\
                     +++ b/roles.d/switchyard.md\n@@ -1,1 +1,2 @@\n # Switchyard\n+Run it.\n";
        assert!(post("switchyard", "decision", other).is_some());
        let bare = "--text=+++ roles.d/switchyard.md\n@@\n";
        assert!(post("switchyard", "decision", bare).is_some());
        assert!(post("switchyard", "post", diff).is_some());
        assert!(post("switchyard", "question", diff).is_some());
        assert!(post(ROLE, "decision", diff).is_some());
        // An edit giving more power in `## May decide` goes to owner; any other post there is
        // as before.
        assert_eq!(post("owner", "decision", diff), None);
        assert!(post("owner", "decision", "--text=Raise the cap.").is_some());
    }

    #[test]
    fn a_report_longer_than_its_budget_is_left_out_with_the_recovery_line() {
        let (store, clock) = crate::store::testing::store();
        let now = 10 * DAY_MS;
        clock.step(Timestamp(now));
        execute(
            &store,
            "INSERT INTO activations (role, subject_kind, state, end_reason, queued_at,
                 started_at, ended_at, tokens)
             VALUES (?1, 'improve', 'ended', 'settled', ?2, ?2, ?2, 0)",
            params![ROLE, now - 1000],
        );
        let body = "r".repeat(4000);
        execute(
            &store,
            "INSERT INTO posts (at, sender, addressee, kind, body, activation)
             VALUES (?1, ?2, ?2, 'post', ?3, ?4)",
            params![now - 900, ROLE, body, 1],
        );
        let brief = build(
            &store,
            ROLE,
            &Role::default(),
            &preamble(),
            "",
            "# Flywheel\n",
        )
        .unwrap();
        let part = brief.parts.last().unwrap();
        assert!(part.text.len() <= 4000, "{}", part.text.len());
        assert!(
            part.text.contains(&left_out(1, ROLE, "report")),
            "{}",
            part.text
        );
        assert!(!part.text.contains("rrrr"), "{}", part.text);
        // The recovery command prints the report whole.
        let whole = input_text(&store, ROLE, "report").unwrap();
        assert!(whole.contains(&body), "{}", whole.len());
    }

    /// Roles ticket R14: the improve brief carries the role's journal lines
    /// of the period, open and closed, newest first, within 8,000 bytes,
    /// with the left-out line; a line before the period or of another role
    /// is not in it, and `yard improve inputs --input journal` prints all.
    #[test]
    fn the_journal_input_holds_the_periods_lines_within_its_budget() {
        let (store, clock) = crate::store::testing::store();
        let now = 10 * DAY_MS;
        clock.step(Timestamp(now));
        execute(
            &store,
            "INSERT INTO activations (role, subject_kind, state, end_reason, queued_at,
                 started_at, ended_at, tokens)
             VALUES (?1, 'improve', 'ended', 'settled', ?2, ?2, ?2, 0)",
            params![ROLE, now - DAY_MS],
        );
        let line = |role: &str, at: i64, text: String, closed_by: Option<i64>| {
            execute(
                &store,
                "INSERT INTO journal (role, activation, session_id, text, at, closed_by)
                 VALUES (?1, 1, 'activation:1', ?2, ?3, ?4)",
                params![role, text, at, closed_by],
            );
        };
        line(
            ROLE,
            now - 2 * DAY_MS,
            "before the period".to_string(),
            None,
        );
        line("surveyor", now - 1000, "another role's".to_string(), None);
        for i in 0..100_i64 {
            let closed = (i == 1).then_some(3);
            line(
                ROLE,
                now - 10_000 + i,
                format!("note {i} {}", "j".repeat(380)),
                closed,
            );
        }
        let brief = build(
            &store,
            ROLE,
            &Role::default(),
            &preamble(),
            "",
            "# Flywheel\n",
        )
        .unwrap();
        let part = brief
            .parts
            .iter()
            .find(|part| part.name == "Journal")
            .unwrap();
        assert!(part.text.len() <= 8000, "{}", part.text.len());
        assert!(part.text.contains("note 99"), "{}", part.text);
        assert!(!part.text.contains("before the period"), "{}", part.text);
        assert!(!part.text.contains("another role"), "{}", part.text);
        let kept = part.text.matches("- J-").count();
        assert!(
            part.text.contains(&left_out(100 - kept, ROLE, "journal")),
            "{}",
            part.text
        );
        let all = input_text(&store, ROLE, "journal").unwrap();
        assert_eq!(all.matches("- J-").count(), 100);
        assert!(all.contains("(closed by J-3)"), "{all}");
    }

    #[test]
    fn an_improve_activation_may_run_the_journal_commands() {
        for args in [
            &["journal", "add", "--text", "x"][..],
            &["journal", "list"],
            &["journal", "show", "J-1"],
        ] {
            assert_eq!(refused(args), None, "{args:?}");
        }
    }

    #[test]
    fn the_default_budgets_sum_within_the_cap() {
        let role = Role::default();
        let sum: usize = role.improve_budgets().iter().map(|(_, bytes)| bytes).sum();
        assert_eq!(
            sum,
            126_000 + role.authority_max_bytes + role.charter_max_bytes
        );
        assert!(sum <= role.improve_brief_max_bytes);
    }

    /// Roles ticket R8: 300 activations, 100 refusals, 60 owner notes and
    /// 200 lessons give a brief within `improve_brief_max_bytes`, each
    /// input within its budget, and each cut input's "left out" count is
    /// the items it did not render, the next of which would not have fit.
    #[test]
    fn a_full_period_fits_every_budget_with_the_right_left_out_counts() {
        let (store, clock) = crate::store::testing::store();
        let now = 10 * DAY_MS;
        clock.step(Timestamp(now));
        for i in 0..300_i64 {
            let at = now - DAY_MS + i * 1000;
            execute(
                &store,
                "INSERT INTO activations (role, subject_kind, subject_id, state, end_reason,
                     queued_at, started_at, ended_at, tokens, brief_bytes, lessons_left_out)
                 VALUES (?1, 'post', ?2, 'ended', 'settled', ?3, ?3, ?3, ?4, 30000, ?5)",
                params![ROLE, i + 1, at, 1000 + i, format!("[{}]", i % 200 + 1)],
            );
        }
        for i in 0..100_i64 {
            execute(
                &store,
                "INSERT INTO refusals (activation, command, error, at) VALUES (?1, 'unpark', ?2, ?3)",
                params![
                    i + 1,
                    format!("refusal number {i}: {}", "x".repeat(60)),
                    now - 1000
                ],
            );
        }
        for i in 0..60_i64 {
            execute(
                &store,
                "INSERT INTO posts (at, sender, addressee, kind, body)
                 VALUES (?1, 'owner', ?2, 'post', ?3)",
                params![
                    now - i * 60_000,
                    ROLE,
                    format!("note {i} {}", "y".repeat(1500))
                ],
            );
        }
        for i in 0..200_i64 {
            execute(
                &store,
                "INSERT INTO lessons (role, kind, text, evidence, created_at, created_by)
                 VALUES (?1, 'fact', ?2, 'P-1', ?3, ?1)",
                params![ROLE, format!("lesson {i} {}", "z".repeat(150)), i],
            );
        }
        let role = Role::default();
        let brief = build(
            &store,
            ROLE,
            &role,
            &preamble(),
            "",
            "# Flywheel\n\nLand tickets.\n",
        )
        .unwrap();
        assert!(brief.text().len() <= role.improve_brief_max_bytes);
        let period = store.improve_period(ROLE).unwrap();
        let mut cut = Vec::new();
        for (input, part) in INPUTS.iter().zip(&brief.parts) {
            let budget = input.budget.unwrap_or(role.charter_max_bytes);
            assert!(
                part.text.len() <= budget,
                "{} {}",
                input.name,
                part.text.len()
            );
            let Ok(Rendered::Items(items)) = rendered(&store, ROLE, input.name, &period) else {
                continue;
            };
            let Some(line) = part.text.lines().rev().find(|l| l.contains(" left out; ")) else {
                let body = match items.is_empty() {
                    true => "None.\n".to_string(),
                    false => items.concat(),
                };
                assert_eq!(part.text, format!("{}{body}\n", heading(input.title)));
                continue;
            };
            let n: usize = line.split(' ').next().unwrap().parse().unwrap();
            let kept = items.len() - n;
            let expected = format!(
                "{}{}{}\n",
                heading(input.title),
                items[..kept].concat(),
                left_out(n, ROLE, input.name)
            );
            assert_eq!(part.text, expected, "{}", input.name);
            let next = expected.len() + items[kept].len() - left_out(n, ROLE, input.name).len()
                + left_out(n - 1, ROLE, input.name).len();
            assert!(next > budget, "{}: one more would fit", input.name);
            cut.push((input.name, items.len()));
        }
        assert_eq!(
            cut,
            vec![
                ("owner", 60),
                ("refusals", 100),
                ("activations", 300),
                ("lessons", 200)
            ]
        );
        // The report input of a first run.
        let report = brief.parts.last().unwrap();
        assert!(report.text.contains(NO_REPORT), "{}", report.text);
    }
}
