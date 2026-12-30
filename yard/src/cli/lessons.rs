//! `yard lesson`, `yard miss` and `yard session`: a role's lessons, the
//! misses marked against posts, and a long session's usage per day
//! (`docs/design/roles.md`, sections 2c, 9 and 6).
//!
//! Holds: The commands over the session log.
//!
//! Edit it for: `yard session list`, `show`, `search`
//! (`docs/design/harness.md`, section 3).

use clap::Subcommand;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{CliError, Output, escape, word};
use crate::config::Config;
use crate::store::{
    Lesson, LessonKind, NewLesson, ProposedLesson, RunFilter, SessionDay, SessionEvent, SessionRun,
    Store, StoreError, Subject,
};
use crate::types::{TicketId, Timestamp};

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LessonCommand {
    /// Add a lesson. Prints its id, `L-<n>`.
    Add {
        /// The role that owns it.
        #[arg(long)]
        role: String,
        /// command, quirk or fact. A command lesson holds a code span.
        #[arg(long, value_parser = parse_lesson_kind)]
        kind: LessonKind,
        /// always, repo:<owner/name>, tool:<name>, kind:<subject kind>,
        /// park:<reason> or ticket:<id>; repeat for each. always stands
        /// alone.
        #[arg(long, required = true)]
        scope: Vec<String>,
        /// What it was learned from: P-<post>, E-<event seq>, M-<miss>,
        /// A-<activation>, J-<journal line> or R-<refusal>.
        #[arg(long)]
        evidence: String,
        /// The lesson: one line, at most 400 bytes.
        #[arg(long)]
        text: String,
        /// The live lesson of the same role this one replaces, `L-<n>`.
        #[arg(long, value_parser = parse_lesson)]
        replaces: Option<i64>,
    },
    /// Replace a live lesson with the same text under new scopes.
    Rescope {
        /// `L-<n>` or `<n>`.
        #[arg(value_parser = parse_lesson)]
        id: i64,
        /// The new scopes; repeat for each.
        #[arg(long, required = true)]
        scope: Vec<String>,
        /// What shows the need: P-<post>, E-<event seq>, M-<miss>,
        /// A-<activation>, J-<journal line> or R-<refusal>.
        #[arg(long)]
        evidence: String,
    },
    /// Retire a live lesson with no replacement.
    Retire {
        /// `L-<n>` or `<n>`.
        #[arg(value_parser = parse_lesson)]
        id: i64,
        /// Why it is retired.
        #[arg(long)]
        why: String,
        /// What shows it: P-<post>, E-<event seq>, M-<miss>,
        /// A-<activation>, J-<journal line> or R-<refusal>.
        #[arg(long)]
        evidence: Option<String>,
    },
    /// Print live lessons by id. With --subject, the role's lessons that
    /// match the subject, in brief order, and where the budget cuts.
    List {
        /// Only this role's.
        #[arg(long)]
        role: Option<String>,
        /// topic:<id>, post:<id>, park:<event seq>, due:<commitment> or
        /// improve.
        #[arg(long, requires = "role", conflicts_with = "history")]
        subject: Option<String>,
        /// Retired lessons too.
        #[arg(long)]
        history: bool,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionCommand {
    /// Record a long session's usage for one day, measured from its
    /// transcript. Recording a day again replaces it.
    Record {
        #[arg(long)]
        role: String,
        /// YYYY-MM-DD.
        #[arg(long)]
        day: String,
        /// Input tokens not read from the cache.
        #[arg(long = "in")]
        tokens_in: i64,
        #[arg(long)]
        cache_read: i64,
        #[arg(long)]
        cache_write: i64,
        #[arg(long = "out")]
        tokens_out: i64,
        #[arg(long)]
        wall_ms: i64,
        #[arg(long)]
        turns: i64,
        /// The day's cost in USD as the transcript reports it.
        #[arg(long = "cost", alias = "cost-usd")]
        cost_usd: Option<f64>,
        /// Who records it. Default: the caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// The session log's runs, newest first, one line each: its id,
    /// session_id, ticket, role, kind, side, harness, model, started and
    /// ended (harness.md section 3). A job lists only its own ticket's
    /// author-side runs; a review, verify or helper job lists nothing.
    List {
        #[arg(long, value_parser = super::parse_ticket)]
        ticket: Option<TicketId>,
        /// The run's role.
        #[arg(long)]
        role: Option<String>,
        /// Only runs started within `<n>h` or `<n>d`.
        #[arg(long, value_parser = super::parse_since)]
        since: Option<i64>,
    },
    /// One run of the session log and its events, in order. A job sees a
    /// tool's name and input and never its result. Takes a run's id, or a
    /// job's key (`t-<n>-...`) for the run of that job.
    Show {
        /// The run's id, as `session list` prints it, or a job's key.
        #[arg(value_parser = parse_run_or_key)]
        run: String,
        /// The first event's number.
        #[arg(long, default_value_t = 0)]
        from: i64,
        #[arg(long, value_parser = ["told", "said", "tool", "permission", "reviewer_usage"])]
        kind: Option<String>,
    },
    /// Full-text search over the session log, newest first: the run, the
    /// event's number and a snippet of each event that holds every word.
    /// A job's search does not read a tool's result.
    Search {
        #[arg(required = true)]
        words: Vec<String>,
        #[arg(long, value_parser = super::parse_ticket)]
        ticket: Option<TicketId>,
        /// The run's role.
        #[arg(long)]
        role: Option<String>,
        /// Only events written within `<n>h` or `<n>d`.
        #[arg(long, value_parser = super::parse_since)]
        since: Option<i64>,
        /// At most this many. Default 50.
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Start the session's next activation in a new conversation from a
    /// full brief. A ticket id, `t-<n>`, names its lane's author session:
    /// the ticket's next job starts a new session.
    Reset {
        #[arg(value_parser = parse_reset_target)]
        id: ResetTarget,
        /// The session's role or the owner. Default: the caller.
        #[arg(long)]
        by: Option<String>,
        /// Why it starts over.
        #[arg(long)]
        why: String,
    },
}

/// What `yard session reset` names: a session, or a ticket's lane session.
/// Untagged, so a session id stays the bare number it was on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ResetTarget {
    Session(i64),
    Ticket(TicketId),
}

/// `t-<n>` is a ticket; `S-<n>` or `<n>` a session.
fn parse_reset_target(text: &str) -> Result<ResetTarget, String> {
    if text.starts_with(['t', 'T']) {
        return super::parse_ticket(text)
            .map(ResetTarget::Ticket)
            .map_err(|error| error.to_string());
    }
    parse_session(text).map(ResetTarget::Session)
}

/// A session id: `S-<n>` or `<n>`.
fn parse_session(text: &str) -> Result<i64, String> {
    text.strip_prefix("S-")
        .unwrap_or(text)
        .parse::<i64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| format!("`{text}` is not a session: write S-<n>"))
}

/// The lane session `yard session reset t-<n>` resets (D-703-1): a closed
/// ticket, or one whose first job has not started a session, has none.
fn lane_session_to_reset(store: &Store, ticket: TicketId) -> Result<i64, CliError> {
    if store.ticket(ticket)?.state == crate::store::TicketState::Closed {
        return Err(StoreError::Activation(format!("{ticket} is closed")).into());
    }
    match store.lane_session(ticket)? {
        Some(lane) => Ok(lane.id),
        None => Err(StoreError::Activation(format!(
            "{ticket} has no session to reset; its first job starts a new one"
        ))
        .into()),
    }
}

/// A run id `<n>`, or a job key `t-<n>-...`.
fn parse_run_or_key(text: &str) -> Result<String, String> {
    let run = text.parse::<i64>().is_ok_and(|id| id > 0);
    match run || crate::worker::key_ticket(text).is_some() {
        true => Ok(text.to_string()),
        false => Err(format!(
            "`{text}` is not a run or a job: write a run's number, as `session list` prints \
             it, or a job's key (`t-<n>-...`)"
        )),
    }
}

/// The run a `show` names: a run's number as it is, or the run of the job
/// keyed so (`session_runs.job` is unique, so a job has at most one).
fn run_id(run: &str, store: &Store) -> Result<i64, CliError> {
    if let Ok(id) = run.parse::<i64>() {
        return Ok(id);
    }
    match store.session_run(run)? {
        Some(row) => Ok(row.id),
        None => Err(CliError::Usage(format!("job {run} has no session log"))),
    }
}

/// One line of `yard session list`: id, session_id, ticket, role, kind,
/// side, harness, model, started, ended.
fn run_line(run: &SessionRun) -> String {
    let or = |value: Option<&str>| value.unwrap_or("-").to_string();
    [
        run.id.to_string(),
        or(run.session_id.as_deref()),
        run.ticket.map_or("-".to_string(), |t| t.to_string()),
        or(run.role.as_deref()),
        run.kind.clone(),
        or(run.side.as_deref()),
        or(run.harness.as_deref()),
        or(run.model.as_deref()),
        crate::store::shown_at(run.started_at),
        run.ended_at.map_or("-".to_string(), crate::store::shown_at),
    ]
    .join("\t")
}

/// One line of `yard session show`: number, time, kind, a tool's name,
/// the text; then what the reader may see of a tool's result.
fn event_line(event: &SessionEvent) -> String {
    let name = event
        .meta
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("-");
    let mut line = format!(
        "#{}\t{}\t{}\t{name}\t{}",
        event.n,
        crate::store::shown_at(event.at),
        event.kind,
        escape(&event.text)
    );
    if event.meta.get("failed").and_then(|v| v.as_bool()) == Some(true) {
        line += "\tfailed";
    }
    if let Some(result) = event.meta.get("result").and_then(|v| v.as_str()) {
        line += &format!("\tresult: {}", escape(result));
    }
    if event.kind == "tool"
        && let Some(action) = event.meta.get("action").and_then(|v| v.as_str())
    {
        line += &format!("\taction: {action}");
    }
    if let Some(left) = event.meta.get("left_out").and_then(|v| v.as_i64())
        && left > 0
    {
        line += &format!("\t{left} bytes left out");
    }
    if matches!(
        event.kind.as_str(),
        "usage" | "compacted" | "end" | "permission" | "reviewer_usage"
    ) {
        line += &format!("\t{}", event.meta);
    }
    line
}

fn session_log_command(command: &SessionCommand, store: &Store) -> Result<Output, CliError> {
    let since = |span: &Option<i64>| span.map(|span| Timestamp(store.now().0.saturating_sub(span)));
    match command {
        SessionCommand::List {
            ticket,
            role,
            since: span,
        } => {
            let runs = store.list_session_runs(&RunFilter {
                ticket: *ticket,
                role: role.clone(),
                since: since(span),
                limit: None,
            })?;
            let words = |run: &SessionRun| -> Result<String, StoreError> {
                Ok(format!(
                    "{}; machines {}",
                    run_line(run),
                    store.session_machines(&run.job)?
                ))
            };
            let text = match runs.is_empty() {
                true => "no runs".to_string(),
                false => runs
                    .iter()
                    .map(words)
                    .collect::<Result<Vec<_>, _>>()?
                    .join("\n"),
            };
            let values = runs
                .iter()
                .map(|run| store.session_read(run))
                .collect::<Result<Vec<_>, _>>()?;
            Output::new(values, text)
        }
        SessionCommand::Show { run, from, kind } => {
            let mut id = run_id(run, store)?;
            let mut shown = store.show_session_run(id, *from, kind.as_deref())?;
            // A number that is no session run may be a job's: its run is shown.
            // A number that is a session run stays the run, even when a job has
            // it too. Pipeline run ids are a separate sequence and do not count.
            if let Ok(number) = run.parse::<i64>()
                && shown.is_none()
                && !store.session_run_exists(number)?
                && let Some((key, job_kind)) = store.job_key_kind(number)?
            {
                let Some(row) = store.session_run(&key)? else {
                    let log = match job_kind.as_str() {
                        "build" | "check" => format!(": `yard job log {number}` prints its log"),
                        _ => String::new(),
                    };
                    return Err(CliError::Usage(format!(
                        "job {number} has no session log{log}"
                    )));
                };
                id = row.id;
                shown = store.show_session_run(id, *from, kind.as_deref())?;
            }
            let Some((row, events)) = shown else {
                return Err(CliError::Usage(format!("run {run} does not exist")));
            };
            let mut lines = vec![format!(
                "{}; machines {}",
                run_line(&row),
                store.session_machines(&row.job)?
            )];
            if let Some(at) = row.pruned_at {
                lines.push(format!(
                    "its events were deleted by age at {}",
                    crate::store::shown_at(at)
                ));
            }
            lines.extend(events.iter().map(event_line));
            Output::new(
                json!({"run": store.session_read(&row)?, "events": events}),
                lines.join("\n"),
            )
        }
        SessionCommand::Search {
            words,
            ticket,
            role,
            since: span,
            limit,
        } => {
            let now = store.now();
            let hits = store.search_session_log(
                &words.join(" "),
                &RunFilter {
                    ticket: *ticket,
                    role: role.clone(),
                    since: since(span),
                    limit: *limit,
                },
            )?;
            let text = match hits.is_empty() {
                true => "nothing found".to_string(),
                false => hits
                    .iter()
                    .map(|hit| {
                        format!(
                            "run {} #{} {} {} {} {} ago: {}",
                            hit.run,
                            hit.n,
                            hit.kind,
                            hit.ticket.map_or("-".to_string(), |t| t.to_string()),
                            hit.role.as_deref().unwrap_or("-"),
                            crate::store::age_words(now.0 - hit.at.0),
                            escape(&hit.snippet)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            };
            Output::new(hits, text)
        }
        _ => unreachable!("only the session log's reads come here"),
    }
}

fn parse_lesson_kind(text: &str) -> Result<LessonKind, String> {
    serde_json::from_value(serde_json::Value::String(text.to_string()))
        .map_err(|_| format!("`{text}` is not a kind of lesson: command, quirk or fact"))
}

/// A lesson id, written `L-<n>` or `<n>`.
fn parse_lesson(text: &str) -> Result<i64, String> {
    text.strip_prefix("L-")
        .unwrap_or(text)
        .parse()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| format!("`{text}` is not a lesson id (expected L-<n>)"))
}

/// A post id, written `P-<n>` or `<n>`.
pub(super) fn parse_post(text: &str) -> Result<i64, String> {
    parse_post_cursor(text)
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| format!("`{text}` is not a post id (expected P-<n>)"))
}

/// A post id or a position in the posts, `P-<n>` or `<n>`: `--after 0` is
/// the start of a thread, so 0 is taken here.
pub(super) fn parse_post_cursor(text: &str) -> Result<i64, String> {
    text.strip_prefix("P-")
        .unwrap_or(text)
        .parse()
        .ok()
        .filter(|id| *id >= 0)
        .ok_or_else(|| format!("`{text}` is not a post id (expected P-<n>)"))
}

pub(super) fn lesson_command(
    command: &LessonCommand,
    store: &Store,
    config: &Config,
) -> Result<Output, CliError> {
    // From an `improve` run a lesson command is a proposal: it changes no
    // lesson until the stand-up closes, or the run ends when no stand-up
    // runs (roles.md section 4).
    if let Some(activation) = store.improve_proposer()? {
        let proposed = match command {
            LessonCommand::Add {
                role,
                kind,
                scope,
                evidence,
                text,
                replaces,
            } => Some(ProposedLesson::Add(NewLesson {
                role: role.clone(),
                kind: *kind,
                scopes: scope.clone(),
                evidence: evidence.clone(),
                text: text.clone(),
                replaces: *replaces,
            })),
            LessonCommand::Rescope {
                id,
                scope,
                evidence,
            } => Some(ProposedLesson::Rescope {
                id: *id,
                scopes: scope.clone(),
                evidence: evidence.clone(),
            }),
            LessonCommand::Retire { id, why, evidence } => Some(ProposedLesson::Retire {
                id: *id,
                why: why.clone(),
                evidence: evidence.clone(),
            }),
            LessonCommand::List { .. } => None,
        };
        if let Some(proposed) = proposed {
            let change = store.propose_lesson_change(activation, &proposed)?;
            let when = match store.standups_on() {
                true => "applies at the stand-up's close unless an objection stands",
                false => "applies when this run ends",
            };
            let text = format!(
                "{} proposed: {}; it {when}",
                change.name(),
                change.describe()
            );
            return Output::new(change, text);
        }
    }
    let lesson = match command {
        LessonCommand::Add {
            role,
            kind,
            scope,
            evidence,
            text,
            replaces,
        } => {
            let new = NewLesson {
                role: role.clone(),
                kind: *kind,
                scopes: scope.clone(),
                evidence: evidence.clone(),
                text: text.clone(),
                replaces: *replaces,
            };
            store.add_lesson(&new, config.role(role).lessons_always_max_bytes)?
        }
        LessonCommand::Rescope {
            id,
            scope,
            evidence,
        } => {
            // A lesson's role never changes, so its budget can be read first.
            let role = store.lesson(*id)?.role;
            let budget = config.role(&role).lessons_always_max_bytes;
            store.rescope_lesson(*id, scope, evidence, budget)?
        }
        LessonCommand::Retire { id, why, evidence } => {
            store.retire_lesson(*id, why, evidence.as_deref())?
        }
        LessonCommand::List {
            role: Some(role),
            subject: Some(subject),
            ..
        } => return matched(store, config, role, subject),
        LessonCommand::List { role, history, .. } => {
            let list = store.lessons(role.as_deref(), *history)?;
            let text = lines(&list);
            return Output::new(list, text);
        }
    };
    let text = lesson_line(&lesson);
    Output::new(lesson, text)
}

/// `yard lesson list --role <r> --subject <s>`: the kept lessons, then,
/// when the budget cuts, the cut line and the lessons left out. The set and
/// the cut are those of the role's brief for the subject: the bytes are
/// those of part 5, heading and left-out line included.
fn matched(store: &Store, config: &Config, role: &str, subject: &str) -> Result<Output, CliError> {
    let subject = Subject::parse(subject)?;
    let settings = config.role(role);
    let budget = settings.lessons_matched_max_bytes;
    let matched = crate::brief::matched_lessons(store, role, &settings, subject).map_err(
        |error| match error {
            crate::brief::BriefError::Store(error) => CliError::from(error),
            other => CliError::Usage(other.to_string()),
        },
    )?;
    let mut text = lines(&matched.kept);
    if !matched.left_out.is_empty() {
        let cut = format!(
            "cut at {} of {budget} bytes: {} matched lessons left out",
            matched.bytes,
            matched.left_out.len()
        );
        text = [text, cut, lines(&matched.left_out)]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
    }
    Output::new(matched, text)
}

fn lines(lessons: &[Lesson]) -> String {
    lessons
        .iter()
        .map(lesson_line)
        .collect::<Vec<_>>()
        .join("\n")
}

/// One lesson: `L-<id>`, role, kind, scopes, evidence, last applied (ms or
/// `-`), `live` or `retired`, and the text escaped, tab-separated.
fn lesson_line(lesson: &Lesson) -> String {
    format!(
        "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
        lesson.name(),
        lesson.role,
        word(&lesson.kind).unwrap_or_default(),
        lesson.scopes.join(","),
        lesson.evidence,
        lesson
            .last_applied_at
            .map_or("-".to_string(), |Timestamp(at)| at.to_string()),
        match lesson.retired_at {
            None => "live",
            Some(_) => "retired",
        },
        escape(&lesson.text)
    )
}

pub(super) fn miss(
    store: &Store,
    post: i64,
    kind: &str,
    by: &str,
    why: &str,
) -> Result<Output, CliError> {
    let miss = store.add_miss(post, kind, by, why)?;
    let text = format!(
        "{}\tP-{}\t{}\t{}\t{}",
        miss.name(),
        miss.post_id,
        word(&miss.kind).unwrap_or_default(),
        miss.by,
        escape(&miss.why)
    );
    Output::new(miss, text)
}

pub(super) fn session_command(command: &SessionCommand, store: &Store) -> Result<Output, CliError> {
    let (role, day, tokens_in, cache_read, cache_write, tokens_out, wall_ms, turns, cost_usd, by) =
        match command {
            SessionCommand::List { .. }
            | SessionCommand::Show { .. }
            | SessionCommand::Search { .. } => return session_log_command(command, store),
            SessionCommand::Reset { id, by, why } => {
                let by = super::named(by)?;
                // One transaction: a close cannot land between the check
                // for a closed ticket and the reset.
                let session = store.atomically(|| {
                    let id = match *id {
                        ResetTarget::Session(id) => id,
                        ResetTarget::Ticket(ticket) => lane_session_to_reset(store, ticket)?,
                    };
                    Ok::<_, CliError>(store.reset_session(id, by, why)?)
                })?;
                let text = format!(
                    "S-{} starts its next activation from a full brief",
                    session.id
                );
                return Output::new(session, text);
            }
            SessionCommand::Record {
                role,
                day,
                tokens_in,
                cache_read,
                cache_write,
                tokens_out,
                wall_ms,
                turns,
                cost_usd,
                by,
            } => (
                role,
                day,
                tokens_in,
                cache_read,
                cache_write,
                tokens_out,
                wall_ms,
                turns,
                cost_usd,
                by,
            ),
        };

    let recorded = store.record_session_day(&SessionDay {
        role: role.clone(),
        day: day.clone(),
        tokens_in: *tokens_in,
        cache_read: *cache_read,
        cache_write: *cache_write,
        tokens_out: *tokens_out,
        wall_ms: *wall_ms,
        turns: *turns,
        cost_usd: *cost_usd,
        recorded_by: super::named(by)?.to_string(),
        recorded_at: Timestamp(0),
    })?;
    let cost = match recorded.cost_usd {
        Some(cost) => format!("\t${cost:.2}"),
        None => String::new(),
    };
    let text = format!(
        "{}\t{}\tin {}\tcache read {}\tcache write {}\tout {}\twall {} ms\t{} turns{cost}",
        recorded.role,
        recorded.day,
        recorded.tokens_in,
        recorded.cache_read,
        recorded.cache_write,
        recorded.tokens_out,
        recorded.wall_ms,
        recorded.turns
    );
    Output::new(json!(recorded), text)
}
