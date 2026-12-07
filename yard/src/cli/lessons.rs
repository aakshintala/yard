//! `yard lesson`, `yard miss` and `yard session`: a role's lessons, the
//! misses marked against posts, and a long session's usage per day
//! (`docs/design/roles.md`, sections 2c, 9 and 6).

use clap::Subcommand;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{CliError, Output, escape, word};
use crate::config::Config;
use crate::store::{Lesson, LessonKind, NewLesson, SessionDay, Store, Subject};
use crate::types::Timestamp;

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
    text.strip_prefix("P-")
        .unwrap_or(text)
        .parse()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| format!("`{text}` is not a post id (expected P-<n>)"))
}

pub(super) fn lesson_command(
    command: &LessonCommand,
    store: &Store,
    config: &Config,
) -> Result<Output, CliError> {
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
    let SessionCommand::Record {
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
    } = command;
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
