//! `yard stats pipeline` (`docs/design/pipeline.md`, section 6, D-233-1):
//! the trial's measures beside the baseline's, then section 6's rule.

use super::*;
use crate::store::pipeline_stats::{Figures, PipelineStats, Window};

/// The measures of the store.
#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatsCommand {
    /// The measures of a pipeline trial (`docs/design/pipeline.md`, section
    /// 6): the tickets merged since `--since` beside the same repo's tickets
    /// of the four weeks before it, then whether the design is kept.
    Pipeline {
        /// Only this repo's tickets.
        #[arg(long)]
        repo: Option<String>,
        /// The trial's start: `YYYY-MM-DD`, that day's midnight in the
        /// owner's time zone, or `YYYY-MM-DDTHH:MMZ`, UTC; four weeks before
        /// now when not given.
        #[arg(long, value_parser = parse_start)]
        since: Option<String>,
    },
}

/// Refuse text that is neither `YYYY-MM-DD` nor `YYYY-MM-DDTHH:MMZ`. It
/// stays text: a bare date is a day in the owner's time zone, which is known
/// where the command runs, not where it is typed.
pub(crate) fn parse_start(text: &str) -> Result<String, String> {
    let read = match text.len() {
        10 => crate::store::parse_day(text),
        _ => crate::store::parse_at(text),
    };
    read.map(|_| text.to_string())
        .ok_or_else(|| not_a_date(text))
}

fn not_a_date(text: &str) -> String {
    format!("\"{text}\" is not a date: write YYYY-MM-DD or YYYY-MM-DDTHH:MMZ")
}

/// The instant `--since` names.
fn start(store: &Store, text: &str) -> Result<Timestamp, CliError> {
    let at = match text.len() {
        10 => store.day_named(text).map(|day| day.start),
        _ => crate::store::parse_at(text),
    };
    at.ok_or_else(|| CliError::Usage(not_a_date(text)))
}

fn hours(secs: Option<i64>) -> String {
    secs.map_or("-".to_string(), |secs| {
        format!("{:.1}h", secs as f64 / 3600.0)
    })
}

/// One measure's line: the trial's figure, by split when `split`, beside the
/// baseline's.
fn line(
    text: &mut String,
    name: &str,
    stats: &PipelineStats,
    split: bool,
    figure: impl Fn(&Figures) -> String,
) {
    let trial = &stats.trial;
    *text += &format!("\n{name}: {}", figure(&trial.all));
    if split {
        *text += &format!(
            " (resumed {}, new {})",
            figure(&trial.resumed),
            figure(&trial.new)
        );
    }
    *text += &format!("; baseline {}", figure(&stats.baseline.all));
}

fn ci_weeks(window: &Window) -> String {
    match window.ci_failures.is_empty() {
        true => "none".to_string(),
        false => window
            .ci_failures
            .iter()
            .map(|week| format!("{} week of {} {}", week.repo, week.week, week.failures))
            .collect::<Vec<_>>()
            .join(", "),
    }
}

/// `yard stats pipeline`: the windows as dates, each measure beside its
/// baseline, one line per test of the rule, then the verdict.
pub(super) fn stats_command(
    command: &StatsCommand,
    store: &Store,
    config: &Config,
) -> Result<Output, CliError> {
    let StatsCommand::Pipeline { repo, since } = command;
    if let Some(repo) = repo
        && !config.repos.contains_key(repo)
    {
        return Err(CliError::Usage(format!(
            "{repo} is not a repo of the config"
        )));
    }
    let now = store.now();
    let since = match since {
        Some(text) => start(store, text)?,
        None => Timestamp(now.0 - 28 * 24 * 60 * 60 * 1000),
    };
    if since > now {
        return Err(CliError::Usage(format!(
            "--since {} is after now",
            crate::store::format_at(since)
        )));
    }
    let stats = store.pipeline_stats(repo.as_deref(), since)?;
    let (trial, baseline) = (&stats.trial, &stats.baseline);
    let date = |at| store.date_of(at);
    let mut text = format!(
        "trial {} to {}, baseline {} to {}, {}",
        date(trial.from),
        date(trial.to),
        date(baseline.from),
        date(baseline.to),
        repo.as_deref().unwrap_or("every repo"),
    );
    text += &format!(
        "\nmerged tickets: {} (resumed {}, new {}, before sessions {}); baseline {}",
        trial.all.tickets,
        trial.resumed.tickets,
        trial.new.tickets,
        trial.unrecorded.tickets,
        baseline.all.tickets,
    );
    line(&mut text, "fix rounds per ticket", &stats, true, |f| {
        format!("{:.2}", f.fix_rounds)
    });
    line(&mut text, "tokens per ticket", &stats, true, |f| {
        format!("{:.0}", f.tokens)
    });
    line(
        &mut text,
        "repeated findings per ticket",
        &stats,
        true,
        |f| format!("{:.2}", f.repeated_findings),
    );
    line(&mut text, "session resets", &stats, false, |f| {
        f.session_resets.to_string()
    });
    line(&mut text, "job ends", &stats, false, |f| {
        format!(
            "{} model jobs, {} retried for no result, {} retried for no verdict, \
             {} parked with no result",
            f.model_jobs, f.no_result_retries, f.no_verdict_retries, f.no_result_parks
        )
    });
    line(&mut text, "form refusals", &stats, false, |f| {
        f.form_refusals.to_string()
    });
    line(&mut text, "question parks per ticket", &stats, false, |f| {
        format!(
            "{:.2}, median {} parked",
            f.questions,
            hours(f.question_median_secs)
        )
    });
    line(&mut text, "claim to merge, median", &stats, false, |f| {
        hours(f.claim_to_merge_median_secs)
    });
    line(
        &mut text,
        "checks answered by a receipt",
        &stats,
        false,
        |f| {
            format!(
                "{}, {} of check saved",
                f.receipts,
                hours(Some(f.receipt_saved_secs))
            )
        },
    );
    text += &format!(
        "\nCI failures on a head whose local check passed: {}; baseline {}",
        ci_weeks(trial),
        ci_weeks(baseline)
    );
    for test in &stats.tests {
        let number: fn(f64) -> String = match test.name {
            "tokens" => |n| format!("{n:.0}"),
            _ => |n| format!("{n:.2}"),
        };
        text += &format!(
            "\n{}: {}, resumed {} against baseline {}",
            test.name,
            if test.held { "held" } else { "not held" },
            number(test.resumed),
            number(test.baseline),
        );
        if test.limit != test.baseline {
            text += &format!(" (at most {})", number(test.limit));
        }
    }
    text += &format!("\n{}", stats.verdict);
    let mut value = serde_json::to_value(&stats)?;
    value["windows"] = json!({
        "trial": [date(trial.from), date(trial.to)],
        "baseline": [date(baseline.from), date(baseline.to)],
    });
    Output::new(value, text)
}
