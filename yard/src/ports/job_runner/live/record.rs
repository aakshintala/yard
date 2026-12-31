//! Briefs and records: the brief files a prompt is filled from, and what a
//! model job's record says about its text, usage and state.

use super::*;
use crate::values::pipeline::SkillUse;

pub(super) fn check_state(ended: &str) -> JobState {
    match ended.trim() {
        "0" => JobState::Succeeded,
        _ => JobState::Failed,
    }
}

/// The section a repair job's prompt gets, in the briefs dir: the failed
/// tests, the end of the check's output, the path of its log and the
/// repair's end form. A repair resumes the session that wrote the code, so
/// its rules are a section and not a brief of their own
/// (`docs/design/pipeline.md`, section 5).
pub(crate) const REPAIR_BRIEF: &str = "repair.md";

/// The head of the skills part of a brief (`docs/design/skills.md`).
pub(crate) const SKILLS_BRIEF: &str = "job-skills.md";

/// What goes ahead of the list of the `useful` ones.
pub(crate) const USEFUL_SKILLS_BRIEF: &str = "job-skills-useful.md";

/// The part of a brief that gives a job its skills: empty with none. It is
/// put into a brief already split at `{{docs}}`, so a skill's own text is
/// never searched for placeholders.
pub(super) fn skills_section(
    briefs: &crate::briefs::Briefs,
    skills: &SkillText,
) -> Result<String, PortError> {
    if skills.skills.is_empty() {
        return Ok(String::new());
    }
    let head = briefs.read(SKILLS_BRIEF).map_err(failed)?;
    let mut section = format!("{}\n\n", head.trim_end());
    let mut skills = skills.skills.iter().peekable();
    while let Some((name, how, said)) = skills.next() {
        match how {
            SkillUse::Always => {
                section.push_str(&format!("### Skill: {name}\n\n{}\n\n", said.trim_end()));
            }
            SkillUse::Useful => {
                // Each run of them gets the line ahead of it, so none reads
                // as a part of the skill's text before.
                let ahead = briefs.read(USEFUL_SKILLS_BRIEF).map_err(failed)?;
                section.push_str(&format!("{}\n", ahead.trim_end()));
                section.push_str(&useful_line(name, said));
                while let Some((name, _, said)) =
                    skills.next_if(|(_, how, _)| *how == SkillUse::Useful)
                {
                    section.push_str(&useful_line(name, said));
                }
                section.push_str("\n\n");
            }
        }
    }
    Ok(section)
}

/// A `useful` skill's line. A folder's name may hold what a shell would
/// split or expand, so such a name is quoted in the command.
fn useful_line(name: &str, said: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    let word = match name.chars().all(plain) {
        true => name.to_string(),
        false => format!("'{}'", name.replace('\'', r"'\''")),
    };
    format!("\n- `yard skill show {word}`: {said}")
}

/// The heading a brief's ending lines start under.
pub(super) const HOW_TO_END: &str = "## How to end";

/// A brief's ending lines alone: from [`HOW_TO_END`] to the next heading or
/// placeholder line. A brief puts its static text first and the job's own
/// part, `{{docs}}` on, after its ending lines (t-1079), so a resumed
/// session is not sent the ticket again. Empty when the brief has none.
pub(super) fn how_to_end(template: &str) -> &str {
    let Some(at) = template.find(HOW_TO_END) else {
        return "";
    };
    let section = &template[at..];
    let body = HOW_TO_END.len();
    let stop = ["\n## ", "\n{{"]
        .iter()
        .filter_map(|mark| section[body..].find(mark))
        .min()
        .map_or(section.len(), |end| body + end + 1);
    &section[..stop]
}

/// The heading where a repair brief's failure starts: the text before it is
/// the same for every repair.
pub(super) const REPAIR_FAILURE: &str = "## The local check failed";
/// The heading where the merge-generated brief's list starts.
pub(super) const GENERATED_LIST: &str = "## The generated files";

/// A brief section split at `heading`: its static rules before it, its
/// job's own text from it on. A section with no such heading, such as a
/// repo's own, is all job text.
pub(super) fn split_static<'a>(template: &'a str, heading: &str) -> (&'a str, &'a str) {
    template
        .find(heading)
        .map_or(("", template), |at| template.split_at(at))
}

/// Put `rules` before the brief's job text, at its `{{docs}}`, where the
/// static text ends (t-1079); at its end when it has none.
pub(super) fn put_rules(template: &mut String, rules: &str) {
    if !rules.is_empty() {
        let at = template.find("{{docs}}").unwrap_or(template.len());
        template.insert_str(at, &format!("{}\n\n", rules.trim_end()));
    }
}

/// What a resumed session is told in place of the ticket, in the briefs
/// dir: `{{news}}` is what is new on it since the session's last prompt,
/// empty when nothing is.
pub(crate) const RESUMED_BRIEF: &str = "resumed.md";

pub(super) fn resumed_brief(
    briefs: &crate::briefs::Briefs,
    news: &str,
) -> Result<String, PortError> {
    let text = briefs
        .fill(RESUMED_BRIEF, &[("news", news.trim())])
        .map_err(failed)?;
    Ok(format!("{}\n", text.trim_end()))
}

/// What a session that does not get the job's environment is told so it
/// can end its job, in the briefs dir: `{{about}}`, `{{facts}}`, `{{command}}`
/// and `{{build}}` are filled in by the supervisor (`builtin.rs`).
pub(crate) const ENDING_BRIEF: &str = "ending.md";

/// What every model session's prompt ends with, in the briefs dir, on every
/// harness: run each command in the foreground and never end a turn waiting
/// on a background task, which a non-interactive session stops.
pub(crate) const EVERY_JOB_BRIEF: &str = "every-job.md";
/// The rule against loading the host's CPU on purpose (t-979): read from
/// `[jobs] briefs` alone, so a repo's own `every-job.md` cannot drop it.
pub(crate) const HOST_CPU_BRIEF: &str = "host-cpu.md";
/// The worktree and scratch permission for ticket authors, including resumes.
/// Shared rather than repo-overridable, like the CPU rule.
pub(crate) const JOB_WORKTREE_BRIEF: &str = "job-worktree.md";

/// Shared test guidance at the start of build and fix briefs, read from
/// `[jobs] briefs` alone (t-1832).
pub(crate) const TESTS_BRIEF: &str = "tests.md";

/// The code-review method (t-1210): the one copy of the `code-review`
/// skill's text, which leads a first review's brief (a `review` job with no
/// merge review). Read from `[jobs] briefs` alone and put ahead of the
/// review brief, so a repo's own `review.md` cannot drop it and, coming
/// after it, wins where the two speak to the same thing.
pub(crate) const CODE_REVIEW_BRIEF: &str = "code-review.md";

/// What a fix job sent a finding an earlier fix did not close is told ahead
/// of its findings (t-1816). Read from `[jobs] briefs` alone, so a repo's
/// own `fix.md` cannot drop it.
pub(crate) const FIX_AGAIN_BRIEF: &str = "fix-again.md";

/// The most bytes a first review's static text may hold, filled: the
/// code-review method and `review.md` up to `{{docs}}`. Raised from the
/// review brief's own 4,500 by 11,500 for the method (t-1210).
#[cfg(test)]
pub(crate) const REVIEW_STATIC_BUDGET: usize = 16_000;

/// The section a `task` ticket's question brief gets, in the briefs dir.
pub(crate) const TASK_QUESTIONS_BRIEF: &str = "questions-task.md";

/// The brief of a fix job sent a merge of main that conflicts, in the briefs
/// dir, in place of the fix brief.
pub(crate) const MERGE_BRIEF: &str = "merge.md";

/// The section of the merge brief, in the briefs dir, that names the
/// generated files a merge took from main's copy and the commands that
/// write them again; its `{{regenerate}}` lists them. A merge with none
/// leaves the merge brief's `{{generated}}` empty.
pub(crate) const MERGE_GENERATED_BRIEF: &str = "merge-generated.md";

/// The brief of the review of a merge of main's resolution, in the briefs
/// dir, in place of the review brief.
pub(crate) const MERGE_REVIEW_BRIEF: &str = "review-merge.md";

/// How many lines from the end of the check's output a repair brief quotes.
pub(super) const REPAIR_LINES: usize = 200;

/// The repair section: the failed tests, `output` (the end of the check's
/// output) and the path of the full log.
/// A check killed at `check_timeout_secs` lists its failed tests, then the
/// ones still running at the kill.
pub(super) fn repair_section(template: &str, failure: &CheckFailure, output: &str) -> String {
    let failed = failure.tests.iter().map(|test| format!("- `{test}`\n"));
    let tests: String = match &failure.running {
        None if failure.tests.is_empty() => "- (none named: the check failed before any test, such as a compile, format or lint error)\n".to_string(),
        None => failed.collect(),
        Some(running) if failure.tests.is_empty() && running.is_empty() => "- (none named: the check was killed at check_timeout_secs, and its log names no test as failed or still running; read the end of its output below)\n".to_string(),
        Some(running) => {
            let note = running.is_empty().then(|| "- the check was killed at check_timeout_secs, and its log names no test as still running\n".to_string());
            failed
                .chain(running.iter().map(|test| {
                    format!("- `{test}`: still running when the check was killed at check_timeout_secs\n")
                }))
                .chain(note)
                .collect()
        }
    };
    let template = match failure.log.is_empty() {
        true => template.replace(&check_log_line("{{log}}"), NO_CHECK_LOG),
        false => template.to_string(),
    };
    let log = match failure.log.is_empty() {
        true => "(not available)",
        false => &failure.log,
    };
    template
        .replace("{{tests}}", &tests)
        .replace("{{log}}", log)
        .replace("{{output}}", output)
}

/// The merge brief's section on the generated files taken from main:
/// `template`'s `{{regenerate}}` lists each entry's files and its command.
/// Empty when the merge took none.
pub(super) fn generated_section(template: &str, generated: &[Regenerate]) -> String {
    let list: String = generated
        .iter()
        .map(|entry| {
            let paths: String = entry
                .paths
                .iter()
                .map(|path| format!("  - `{path}`\n"))
                .collect();
            format!(
                "- `{}`, written by `{}`:\n{paths}",
                entry.glob, entry.command
            )
        })
        .collect();
    format!(
        "{}\n\n",
        template.trim_end().replace("{{regenerate}}", &list)
    )
}

/// `log` with symlinks followed, when it is a file inside `state` that can be
/// opened to read.
pub(crate) fn job_log(state: &Path, log: &str) -> io::Result<PathBuf> {
    let state = fs::canonicalize(state)?;
    let log = fs::canonicalize(log)?;
    if !log.starts_with(&state) {
        return Err(io::Error::other("it is outside yard's job dirs"));
    }
    if !log.is_file() {
        return Err(io::Error::other("it is not a file"));
    }
    fs::File::open(&log)?;
    Ok(log)
}

/// The last [`REPAIR_LINES`] lines of the check's log at `log`, read only
/// when the log resolves, symlinks followed, to a file inside `state`, the
/// job dirs. `yardd` never opens a path a worker could have named: a log
/// anywhere else, such as a key or the store, is not read. Before them, each
/// failed scan's own lines, which other checks' output may follow (t-1531).
pub(super) fn check_output(
    state: &Path,
    log: &str,
    redactor: &super::super::output::Redactor,
) -> String {
    job_log(state, log)
        .and_then(|log| fs::read(&log))
        .map(|bytes| {
            let text = redactor.text(&String::from_utf8_lossy(&bytes));
            let lines: Vec<&str> = text.lines().collect();
            let tail = lines[lines.len().saturating_sub(REPAIR_LINES)..].join("\n");
            let scans: String = failed_scans(&text)
                .iter()
                .map(|scan| {
                    let own = scan_output(&text, scan).join("\n");
                    format!("What {scan} printed:\n{own}\n\n")
                })
                .collect();
            match scans.is_empty() {
                true => tail,
                false => format!("{scans}The end of the output:\n{tail}"),
            }
        })
        .unwrap_or_else(|error| format!("(the log cannot be read: {error})"))
}

/// The prompt for a model job: the kind's template with its placeholders
/// filled. The brief goes in last, so text in it is never taken for a
/// placeholder.
/// `base` is the repo's base branch, the value of `{{base}}`.
/// `generated` is the value of `{{generated}}`, the filled
/// [`MERGE_GENERATED_BRIEF`] section or empty.
pub(super) fn fill(template: &str, spec: &JobSpec, base: &str, generated: &str) -> String {
    let findings: String = spec
        .findings
        .iter()
        .map(|finding| {
            let Finding {
                id, cause, body, ..
            } = finding;
            format!("- [{}] ({cause}) {body}\n", id.0)
        })
        .collect();
    let (main, files) = match &spec.conflict {
        Some(conflict) => (
            conflict.main.0.clone(),
            conflict
                .files
                .iter()
                .map(|file| format!("- `{file}`\n"))
                .collect(),
        ),
        None => (String::new(), String::new()),
    };
    let ticket = spec.ticket.to_string();
    let resolution = spec.merge_review.as_deref().unwrap_or_default();
    // One pass over the template: a value is never searched for placeholders,
    // so a finding, a diff or a brief that quotes `{{docs}}` reaches the job as
    // written.
    let mut filled = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        filled.push_str(&rest[..start]);
        rest = &rest[start..];
        let value = [
            ("{{ticket}}", ticket.as_str()),
            ("{{main}}", main.as_str()),
            ("{{base}}", base),
            ("{{files}}", files.as_str()),
            ("{{generated}}", generated),
            ("{{findings}}", findings.as_str()),
            ("{{docs}}", spec.docs.as_str()),
            ("{{brief}}", spec.brief.as_str()),
            ("{{resolution}}", resolution),
        ]
        .into_iter()
        .find(|(name, _)| rest.starts_with(name));
        match value {
            Some((name, value)) => {
                filled.push_str(value);
                rest = &rest[name.len()..];
            }
            None => {
                filled.push_str("{{");
                rest = &rest[2..];
            }
        }
    }
    filled.push_str(rest);
    filled
}

/// Whether the record says `DONE` or `DONE_WITH_CONCERNS`.
pub(super) fn done(record: &Value) -> bool {
    matches!(
        record.pointer(STATUS).and_then(Value::as_str),
        Some("DONE" | "DONE_WITH_CONCERNS")
    )
}

/// The record's final text, when it has one that is a string.
pub(super) fn text(record: &Value) -> Option<&str> {
    record.pointer(TEXT).and_then(Value::as_str)
}

/// The token count: input plus output. `Ok(None)` when the record does not
/// give one, `Err` when it gives one that is not a whole number.
pub(super) fn tokens(record: &Value) -> Result<Option<u64>, ()> {
    let count = |field| match record.pointer(field) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_u64().map(Some).ok_or(()),
    };
    match (count(INPUT_TOKENS)?, count(OUTPUT_TOKENS)?) {
        (Some(input), Some(output)) => input.checked_add(output).map(Some).ok_or(()),
        _ => Ok(None),
    }
}

/// Every count and the cost the record gives; what it lacks, or gives in a
/// form that is not a whole count, a finite non-negative cost or a bool, is
/// unknown.
pub(super) fn usage(record: &Value) -> Usage {
    let count = |field| record.pointer(field).and_then(Value::as_u64);
    let string = |field| {
        record
            .pointer(field)
            .and_then(Value::as_str)
            .map(String::from)
    };
    Usage {
        input_tokens: count(INPUT_TOKENS),
        output_tokens: count(OUTPUT_TOKENS),
        cache_read_tokens: count(CACHE_READ_TOKENS),
        cache_write_tokens: count(CACHE_WRITE_TOKENS),
        cost_usd: record
            .pointer(COST_USD)
            .and_then(Value::as_f64)
            .filter(|cost| cost.is_finite() && *cost >= 0.0),
        cost_estimated: record.pointer(COST_ESTIMATED).and_then(Value::as_bool),
        session_id: string("/yard/sessionId"),
        harness: string("/yard/harness"),
        harness_version: string("/yard/harnessVersion"),
        model_reported: string("/yard/modelReported"),
        retries: record
            .pointer("/yard/retries")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok()),
        sends_refused: record
            .pointer("/yard/sendsRefused")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok()),
        // The harness layer keeps a run's own cost apart from a resumed
        // session's earlier runs, and times no run: these were `delegate`'s.
        cost_per_session: None,
        duration_ms: None,
        // How the run ended is the runner's to say, not the record's.
        failure: None,
        compactions: record
            .pointer("/yard/compactions")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok()),
        last_context: count("/yard/lastContext"),
        owner_unread: count("/yard/ownerUnread").and_then(|n| u32::try_from(n).ok()),
        repeated_error_at: record
            .pointer("/yard/repeatedErrorAt")
            .and_then(Value::as_i64),
        // The runner measures it beside the record, not in it.
        worktree_build_mb: None,
        build: super::super::BuildMeasure::default(),
    }
}

/// The harness entry the order in job dir `dir` picked, when it has one.
pub(super) fn ordered_harness(dir: &Path) -> Option<HarnessOrder> {
    let text = fs::read_to_string(dir.join(ORDER)).ok()?;
    serde_json::from_str::<Order>(&text).ok()?.harness
}

/// The usage of a job that left no record, from the turns its session log
/// kept: the cost estimated from them at its model's price, as the harness
/// does for a run that reports none, and unknown when the model has none.
pub(super) fn logged_usage(used: &harness::Usage, picked: Option<&HarnessOrder>) -> Usage {
    let cost_usd = picked.and_then(|picked| harness::pricing::cost(&picked.model, used));
    Usage {
        input_tokens: Some(used.input),
        output_tokens: Some(used.output),
        cache_read_tokens: Some(used.cache_read),
        cache_write_tokens: Some(used.cache_write),
        cost_estimated: cost_usd.map(|_| true),
        cost_usd,
        ..Usage::default()
    }
}

/// A job succeeded only when its record says `DONE` or
/// `DONE_WITH_CONCERNS` (what a reviewer with findings ends on: the job did
/// its work, and the check and the reviews judge the result), its text is a string holding the output its kind must end with, and its
/// token count, if it has one, is well formed. Anything else failed: never a
/// guess. An author's job ends through `yard job end`: for it the record
/// says only whether its turn ended well, and what it recorded decides the
/// rest. A questions job or a diagnosis that ends `NEEDS_CONTEXT` ended its
/// turn well, as one that asked a question through the tool does.
///
/// A role activation reports no status (its harness adds no instruction
/// and reads no line), so its record says `DONE` on a clean exit with no
/// error and `ERROR` else: a failure is its exit, and the store reads the
/// rest of its end reason from what it wrote (roles.md section 3).
pub(super) fn record_state(kind: JobKind, record: Option<&Value>) -> JobState {
    let Some(record) = record else {
        return JobState::Failed;
    };
    let asked = matches!(kind, JobKind::Questions | JobKind::Diagnose)
        && record.pointer(STATUS).and_then(Value::as_str) == Some("NEEDS_CONTEXT");
    match (done(record) || asked) && text(record).is_some() && tokens(record).is_ok() {
        true => JobState::Succeeded,
        false => JobState::Failed,
    }
}
