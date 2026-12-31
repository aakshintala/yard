//! A red main files its fix (pipeline.md section 5, "A red main files its
//! fix"; t-552, D-552-1): when the push run of main's head leaves main red by
//! its `main_checks`, yardd files one urgent `fixes_main` ticket naming the
//! run, the commits since the last green run and the failing tests with
//! their output, or notes the run on the oldest open fix that already lists
//! one of those tests.

use super::*;
use crate::ports::PortError;
use crate::ports::github::{Check, FailedLog, GitHub, log_failed_tests};
use crate::store::{MainFix, NewTicket, StoreError, TicketState};
use crate::types::{CommitSha, Tier};

/// How many of main's newest commits are read back for the last green run.
pub(crate) const GREEN_LOOKBACK: usize = 30;

/// The lines of a failed job's log a fix ticket quotes before cleanup.
const OUTPUT_LINES: usize = 40;

/// The bytes of one failed job's log a fix ticket quotes, at most.
const OUTPUT_BYTES: usize = 4_000;

/// Whether a red run of main, named by its key, was filed or noted already.
pub(crate) type Filed<'a> = dyn Fn(&str) -> bool + 'a;

/// What a red run of main's head shows, read once for each run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MainRun {
    pub(crate) head: CommitSha,
    /// The run's identity: the head and the Actions run and attempt of each
    /// failed check, so a rerun of the head is a new run.
    pub(crate) key: String,
    /// The failed checks on the head.
    pub(crate) failed: Vec<Check>,
    /// The failed jobs' logs on the head.
    pub(crate) logs: Vec<FailedLog>,
    /// The commits since the last green run, newest first, the head first,
    /// and that green commit; `None` when no green commit was found in
    /// [`GREEN_LOOKBACK`] commits or they could not be read.
    pub(crate) range: Option<(Vec<CommitSha>, CommitSha)>,
}

/// The key of a red run: `head#run.attempt,...` over its failed checks'
/// runs, sorted; the bare head when none names a run.
fn run_key(head: &CommitSha, failed: &[Check]) -> String {
    let mut runs: Vec<String> = failed
        .iter()
        .filter_map(|check| check.run)
        .map(|run| format!("{}.{}", run.run, run.attempt))
        .collect();
    runs.sort();
    runs.dedup();
    match runs.is_empty() {
        true => head.0.clone(),
        false => format!("{}#{}", head.0, runs.join(",")),
    }
}

/// Read main's red run from `github` as one snapshot: the head, CI red on
/// it, its failed checks and the head again must agree, else main moved
/// during the read and `None` leaves it to the next tick. `None` too when
/// the head cannot be named or `filed` says this run was filed already, so a
/// tick while main stays red at one run costs a few calls. `counted` are the
/// checks that decide main's colour, which also decide the last green run.
pub(crate) fn read_main_run(
    github: &dyn GitHub,
    repo: &str,
    counted: &[String],
    filed: &Filed<'_>,
) -> Result<Option<MainRun>, PortError> {
    let Some(head) = github.base_head(repo)? else {
        return Ok(None);
    };
    if github.base_ci(repo)? != crate::ports::github::BaseCi::Red {
        return Ok(None);
    }
    let failed = github.base_failed(repo)?;
    if github.base_head(repo)? != Some(head.clone()) {
        return Ok(None);
    }
    read_main_run_at(github, repo, counted, filed, head, failed)
}

/// Finish the fix-ticket reading from the dispatcher's pinned head and
/// failed checks. Those checks and the colour were read on this exact SHA,
/// so resolving main again would add requests and could mix two heads.
/// Logs and the range are fetched only for a run not already filed.
pub(crate) fn read_main_run_at(
    github: &dyn GitHub,
    repo: &str,
    counted: &[String],
    filed: &Filed<'_>,
    head: CommitSha,
    failed: Vec<Check>,
) -> Result<Option<MainRun>, PortError> {
    let key = run_key(&head, &failed);
    if filed(&key) {
        return Ok(None);
    }
    let logs = github.ended_failed_logs(repo, &head)?;
    // The range is the ticket's help, not its trigger: a read that fails
    // leaves it unknown.
    let range = match last_green(github, repo, &head, counted) {
        Ok(range) => range,
        Err(error) => {
            eprintln!("yardd: reading main's last green commit of {repo}: {error}");
            None
        }
    };
    Ok(Some(MainRun {
        head,
        key,
        failed,
        logs,
        range,
    }))
}

/// The commits of main from `head` back to, not including, its newest
/// commit that was green by `counted`, and that commit.
fn last_green(
    github: &dyn GitHub,
    repo: &str,
    head: &CommitSha,
    counted: &[String],
) -> Result<Option<(Vec<CommitSha>, CommitSha)>, PortError> {
    let commits = github.base_commits(repo, GREEN_LOOKBACK)?;
    // A list read after main moved on starts from the head read before.
    let Some(start) = commits.iter().position(|commit| commit == head) else {
        return Ok(None);
    };
    let mut since = Vec::new();
    for commit in &commits[start..] {
        if commit != head
            && github.commit_main_state(repo, &commit.0, counted)?
                == crate::ports::github::BaseCi::Green
        {
            return Ok(Some((since, commit.clone())));
        }
        since.push(commit.clone());
    }
    Ok(None)
}

impl Dispatcher {
    /// Main of `repo` is red by its `main_checks` and its push run has
    /// finished: file its fix, or note the run on the open fix that lists
    /// one of its failing names, once for each head.
    pub(super) fn file_main_fix(
        &self,
        repo: &str,
        reading: &crate::ports::github::MainReading,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let filed = |key: &str| {
            // A store that cannot say reads as filed: the next tick asks
            // again, and nothing is filed twice.
            self.store.main_run_filed(repo, key).unwrap_or(true)
        };
        let settings = self.config.repos.get(repo);
        let required = settings
            .map(|settings| settings.all_required_checks())
            .unwrap_or_default();
        let named: &[String] = settings.map_or(&[], |settings| {
            main_counted(&settings.main_checks, &required)
        });
        let Some(run) = self.lanes.main_run_from(repo, named, &filed, reading)? else {
            return Ok(());
        };
        let counted = |name: &str| named.is_empty() || named.iter().any(|check| check == name);
        let checks: Vec<&Check> = run
            .failed
            .iter()
            .filter(|check| counted(&check.name))
            .collect();
        // Include failed jobs in a counted check's Actions run: a required
        // aggregate can fail without carrying the shard's failure output.
        let mut logs: Vec<&FailedLog> = run
            .logs
            .iter()
            .filter(|log| {
                named.is_empty()
                    || checks.iter().any(|check| match check.run {
                        Some(run) if log.run != 0 => run.run == log.run,
                        _ => check.name == log.job,
                    })
            })
            .collect();
        if logs.is_empty() {
            logs = run.logs.iter().collect();
        }
        let pattern = settings
            .and_then(|settings| settings.failed_test_pattern.as_ref())
            .and_then(|patterns| patterns.compile().ok());
        let mut names: Vec<String> = Vec::new();
        for log in &logs {
            for test in log_failed_tests(pattern.as_ref(), &log.log) {
                if !names.contains(&test) {
                    names.push(test);
                }
            }
        }
        // A run whose logs name no test is matched by its failed checks.
        if names.is_empty() {
            for check in &checks {
                if !names.contains(&check.name) {
                    names.push(check.name.clone());
                }
            }
        }
        let fixes = self.store.main_fixes(repo)?;
        let overlaps = |fix: &&MainFix| fix.tests.iter().any(|test| names.contains(test));
        if let Some(fix) = fixes.iter().filter(|fix| fix.open).find(overlaps) {
            let added: Vec<String> = names
                .iter()
                .filter(|name| !fix.tests.contains(name))
                .cloned()
                .collect();
            let text = noted(&run, &checks, &names, &added);
            self.store
                .note_main_fix(fix.ticket, &run.head.0, &run.key, &added, &text)?;
            return Ok(());
        }
        let again = fixes
            .iter()
            .rev()
            .find(|fix| !fix.open && overlaps(fix))
            .map(|fix| fix.ticket);
        let head = short(&run.head);
        let first = names.first().map_or_else(
            || "no failed check listed".to_string(),
            |name| cut_name(name, 60),
        );
        let more = match names.len() {
            0 | 1 => String::new(),
            n => format!(" and {} more", n - 1),
        };
        let mut new = NewTicket {
            github_issue: None,
            repo: repo.to_string(),
            title: format!("Main is red at {head}: {first}{more}"),
            body: body(repo, &run, &checks, &logs, &names, again)
                + &self.closed_flake_lines(repo, &names, again)?,
            kind: TicketKind::Bug,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        };
        let why = format!("main of {} is red at {head}", cut_name(repo, 60));
        self.store.joined::<_, StoreError>(|| {
            // Recheck inside the transaction before creating uploads.
            if self.store.main_run_filed(repo, &run.key)? {
                return Ok(());
            }
            let limits = crate::settings::file_limits(&self.config, &self.store);
            let mut files = Vec::new();
            for log in &logs {
                if excerpt(&log.log) == log.log.trim_end() {
                    continue;
                }
                let mut start = log.log.len().saturating_sub(limits.max_bytes as usize);
                while !log.log.is_char_boundary(start) {
                    start += 1;
                }
                match self.store.add_file(
                    &format!("{}.log", log.job),
                    &log.log.as_bytes()[start..],
                    crate::store::YARDD,
                    &limits,
                ) {
                    Ok(file) => {
                        new.body.push_str(&format!(
                            "\n\nFull log of `{}`: `yard file get {} --out \"$TMPDIR/{}.log\"`.",
                            log.job, file.id, log.job
                        ));
                        if start > 0 {
                            new.body.push_str(&format!(
                                " Only the last {} bytes were kept (file size limit).",
                                log.log.len() - start
                            ));
                        }
                        files.push(file.id);
                    }
                    Err(_) => new.body.push_str(&format!(
                        "\n\nFull log of `{}` was not kept: the file store refused it.",
                        log.job
                    )),
                }
            }
            if let Some(ticket) =
                self.store
                    .file_main_fix(&new, &run.head.0, &run.key, &names, &why)?
                && !files.is_empty()
            {
                for files in files.chunks(10) {
                    // A self-addressed evidence post has no role recipient or tags.
                    let post = self.store.new_post(&crate::store::NewPost {
                        sender: crate::store::YARDD.to_string(),
                        addressee: Some(crate::store::YARDD.to_string()),
                        kind: crate::store::PostKind::Post,
                        ticket: Some(ticket),
                        reply_to: None,
                        body: "Failed main run logs".to_string(),
                    })?;
                    self.store
                        .attach_files(post.id, files, crate::store::YARDD)?;
                }
            }
            Ok(())
        })?;
        Ok(())
    }

    /// A line for each closed flake ticket of a failing test: a red main
    /// files its own fix and leaves that one closed (D-1520-1), so the fix
    /// names it. `again` is named already.
    fn closed_flake_lines(
        &self,
        repo: &str,
        names: &[String],
        again: Option<TicketId>,
    ) -> Result<String, StoreError> {
        let mut text = String::new();
        for name in names {
            let test = crate::conductor::test_identity(name);
            let Some(ticket) = self.store.flake_ticket_in(repo, test)? else {
                continue;
            };
            if Some(ticket) != again && self.store.ticket(ticket)?.state == TicketState::Closed {
                text.push_str(&format!("\n\n{ticket}, now closed, tracked `{test}`."));
            }
        }
        Ok(text)
    }
}

/// A commit as a ticket names it: its first 12 characters.
fn short(commit: &CommitSha) -> &str {
    commit.0.get(..12).unwrap_or(&commit.0)
}

/// The line naming the run's failed checks.
fn run_line(run: &MainRun, checks: &[&Check]) -> String {
    let failed = match checks.is_empty() {
        true => "no failed check is listed".to_string(),
        false => checks
            .iter()
            .map(|check| check.named())
            .collect::<Vec<_>>()
            .join(", "),
    };
    format!("The push run of main at {} failed: {failed}.", run.head)
}

/// The paragraph naming the commits since the last green run.
fn range_line(run: &MainRun) -> String {
    match &run.range {
        Some((since, green)) => {
            let commits: Vec<&str> = since.iter().map(short).collect();
            format!(
                "Range: {}..{}, the {} commit(s) since main's last green run: {}.",
                short(green),
                short(&run.head),
                since.len(),
                commits.join(", ")
            )
        }
        None => format!(
            "Range: no green run of main was found in its newest {GREEN_LOOKBACK} commits \
             before {}.",
            short(&run.head)
        ),
    }
}

/// A list of names, each in backticks on its own line.
fn listed(names: &[String]) -> String {
    names.iter().map(|name| format!("- `{name}`\n")).collect()
}

/// The fix ticket's body.
fn body(
    repo: &str,
    run: &MainRun,
    checks: &[&Check],
    logs: &[&FailedLog],
    names: &[String],
    again: Option<TicketId>,
) -> String {
    let mut text = String::new();
    if let Some(fixed) = again {
        text.push_str(&format!("Red again after {fixed}.\n\n"));
    }
    text.push_str(&format!(
        "Main of {repo} is red by its main_checks. {}\n\n{}\n\n",
        run_line(run, checks),
        range_line(run)
    ));
    match names.is_empty() {
        true => text.push_str("The failed logs name no test.\n\n"),
        false => text.push_str(&format!("Failing:\n\n{}\n", listed(names))),
    }
    for log in logs {
        text.push_str(&format!(
            "Output of `{}`, before post-job cleanup:\n\n```\n{}\n```\n\n",
            log.job,
            excerpt(&log.log)
        ));
    }
    text.push_str(
        "Fix main forward: no revert. Filed by yardd for the red main; a later red run \
         that fails any name listed here is noted on this ticket while it is open.",
    );
    text
}

/// The note a later red run adds to an open fix.
fn noted(run: &MainRun, checks: &[&Check], names: &[String], added: &[String]) -> String {
    let mut text = format!(
        "Main is red again. {}\n\n{}\n\nFailing:\n\n{}",
        run_line(run, checks),
        range_line(run),
        listed(names)
    );
    if !added.is_empty() {
        text.push_str(&format!(
            "\nNew to this ticket's list:\n\n{}",
            listed(added)
        ));
    }
    text
}

/// Failure contexts share one per-job budget; never reach back beyond
/// the failed step's Run group. Logs without Actions errors use the tail.
fn excerpt(log: &str) -> String {
    let lines: Vec<&str> = log.lines().collect();
    let errors: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, line)| line.contains("##[error]").then_some(i))
        .collect();
    if errors.is_empty() {
        return tail(log).to_string();
    }
    let mut selected = std::collections::BTreeSet::new();
    let mut bytes = 0;
    // Work backwards in rounds so each failure gets its nearest context
    // before an earlier step can spend the entire budget.
    let starts: Vec<usize> = errors
        .iter()
        .map(|&end| {
            (0..=end)
                .rev()
                .find(|&i| lines[i].contains("##[group]Run "))
                .unwrap_or(0)
        })
        .collect();
    for distance in 0..OUTPUT_LINES {
        for (&end, &start) in errors.iter().zip(&starts) {
            let Some(i) = end.checked_sub(distance).filter(|&i| i >= start) else {
                continue;
            };
            if selected.contains(&i) || selected.len() == OUTPUT_LINES {
                continue;
            }
            if bytes + lines[i].len() < OUTPUT_BYTES {
                selected.insert(i);
                bytes += lines[i].len() + 1;
            }
        }
    }
    selected
        .into_iter()
        .map(|i| lines[i])
        .collect::<Vec<_>>()
        .join("\n")
}

/// The end of the log before GitHub Actions' post-job cleanup, bounded by
/// [`OUTPUT_LINES`] and [`OUTPUT_BYTES`].
fn tail(log: &str) -> &str {
    let log = log
        .split_inclusive('\n')
        .scan(0, |offset, line| {
            let start = *offset;
            *offset += line.len();
            Some((start, line))
        })
        .find(|(_, line)| line.contains("Post job cleanup:") || line.contains("Post job cleanup."))
        .map_or(log, |(start, _)| &log[..start]);
    let trimmed = log.trim_end();
    let line_count = trimmed.lines().count();
    let from = line_count.saturating_sub(OUTPUT_LINES);
    let skipped: usize = trimmed.split_inclusive('\n').take(from).map(str::len).sum();
    let mut text = &trimmed[skipped..];
    if text.len() > OUTPUT_BYTES {
        let mut start = text.len() - OUTPUT_BYTES;
        while !text.is_char_boundary(start) {
            start += 1;
        }
        text = &text[start..];
    }
    text
}
