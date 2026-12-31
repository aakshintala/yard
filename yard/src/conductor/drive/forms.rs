//! Briefs and forms: lane news, diagnoses, claims and reports.

use super::*;
use crate::conductor::position::CiFix;
use crate::store::Handoff;

/// What a lane's session is given again after the harness compacts it: the
/// ticket's id, title and body with its done-when list, every decision on
/// it, and its open findings. Not a handoff: the summary covers what one
/// would say (`docs/design/pipeline.md`, section 4).
pub(super) fn restore_brief(store: &Store, ticket: &Ticket) -> Result<String, StoreError> {
    let findings: String = store
        .open_findings(ticket.id)?
        .iter()
        .map(|finding| {
            format!(
                "- [{}] ({}) {}\n",
                finding.id.0, finding.cause, finding.body
            )
        })
        .collect();
    let findings = match findings.is_empty() {
        true => "None.\n".to_string(),
        false => findings,
    };
    Ok(format!(
        "## Ticket {}\n\n{}\n\n## Decisions on it\n\n{}\n## Open findings\n\n{findings}",
        ticket.id,
        ticket_text(&ticket.title, ticket.body.trim_end()),
        amendments(store, ticket.id)?,
    ))
}

/// What a resumed session is sent of `brief`, its node's full brief, as new
/// since `session`'s last prompt: the notes the brief opens with; the
/// ticket's text only when it was edited since; the decisions in force since;
/// and everything the brief adds after the ticket's text, such as a CI
/// failure, a diagnosis or what an earlier turn left.
pub(super) fn lane_news(
    store: &Store,
    ticket: &Ticket,
    brief: &str,
    session: &LaneSession,
) -> Result<String, StoreError> {
    let text = ticket_text(&ticket.title, &ticket.body);
    let (notes, rest) = match brief.find(&text) {
        Some(at) => (&brief[..at], &brief[at + text.len()..]),
        None => ("", brief),
    };
    let mut news = notes.to_string();
    if session.revision != Some(ticket.revision) {
        news.push_str(&format!(
            "## The ticket was edited\n\nThe ticket was edited since your last prompt. It \
             now reads:\n\n{text}\n\n"
        ));
    }
    let since = session.prompted_at.unwrap_or(Timestamp(0));
    let mut new: String = amendment_items(store, ticket.id)?
        .iter()
        .filter(|item| item.in_force_at > since)
        .map(|item| format!("{}\n", item.line))
        .collect();
    if new.is_empty() {
        new.push_str("None since your last prompt.\n");
    }
    let rest = rest.replacen(
        &format!("## Amendments\n\n{}", amendments(store, ticket.id)?),
        &format!("## Amendments since your last prompt\n\n{new}"),
        1,
    );
    news.push_str(rest.trim_start());
    Ok(news)
}

/// The ticket's text a brief begins with: its title, then its body.
pub(super) fn ticket_text(title: &str, body: &str) -> String {
    format!("{title}\n\n{body}")
}

/// The brief section of a fix sent for CI: what failed on `commit`, with
/// the last [`CI_LOG_LINES`] lines of each failed job's log.
pub(super) fn ci_failure(commit: &CommitSha, logs: &[FailedLog]) -> String {
    let mut text = format!(
        "## CI failed\n\nCI failed on {commit} and a role ruled on it: the amendments hold \
         the ruling. Make the change it names so CI passes, without weakening or deleting a \
         test the ticket asked for. Leave your changes uncommitted: yard commits them. There are \
         no findings for this fix: give no `claims`.\n"
    );
    if logs.is_empty() {
        text.push_str("\nGitHub gave no failed job's log.\n");
    }
    for FailedLog { job, log, .. } in logs {
        let tail = match log.is_empty() {
            true => "(GitHub no longer has this log)".to_string(),
            false => last_lines(log, CI_LOG_LINES),
        };
        text.push_str(&format!("\n### {job}\n\n```text\n{tail}\n```\n"));
    }
    text
}

/// The line yardd's own CI fix round is sent with (repos.md,
/// `rerun_failed_checks`).
pub(super) const CI_FIX_LINE: &str = "Merge main first if it moved. Find the cause and fix the \
     change or the test. If the failure is not this change's, say so and change nothing.";

/// The brief section of yardd's own CI fix round on `fix`: the failed
/// checks, the failed tests the logs named, each check with no log, and the
/// last [`CI_LOG_LINES`] lines of each failed Actions job's log.
pub(super) fn ci_fix_round(fix: &CiFix, logs: &[FailedLog]) -> String {
    let mut text = format!(
        "## CI failed\n\nCI failed on {} after its rerun, or with none, and the failure is not \
         main's. Failed checks: {}.\n",
        fix.commit,
        fix.checks
            .iter()
            .chain(&fix.no_log)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ")
    );
    match fix.tests.is_empty() {
        true => text.push_str("Failed tests: no test names could be read; read the log.\n"),
        false => text.push_str(&format!("Failed tests: {}.\n", fix.tests.join(", "))),
    }
    for check in &fix.no_log {
        text.push_str(&format!("{check}: failed, no log available.\n"));
    }
    text.push_str(&format!(
        "\n{CI_FIX_LINE} To say so, give `not_this_change` in your form with the reason, and \
         change no file. Leave your changes uncommitted: yard commits them. There are no \
         findings for this fix: give no `claims`.\n"
    ));
    for FailedLog { job, log, .. } in logs {
        let tail = match log.is_empty() {
            true => "(GitHub no longer has this log)".to_string(),
            false => last_lines(log, CI_LOG_LINES),
        };
        text.push_str(&format!("\n### {job}\n\n```text\n{tail}\n```\n"));
    }
    text
}

/// How much of the fix job's `not_this_change` reason the `seen` of its
/// park carries, in chars.
pub(super) const NOT_THIS_CHANGE_CHARS: usize = 300;

/// How many lines of each failed CI job's log a CI fix's brief carries.
pub(super) const CI_LOG_LINES: usize = 200;

/// How many lines of a failed merge check's log `merge_check.failed`
/// carries: as many as a failed check's repair is given.
pub(super) const MERGE_CHECK_LINES: usize = 200;

/// How many lines of a failed merge check's log the `seen` of its park
/// carries.
pub(super) const MERGE_CHECK_SEEN_LINES: usize = 20;

pub(super) fn last_lines(text: &str, count: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(count)..].join("\n")
}

/// The first line of `text` that is not blank.
pub(super) fn first_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
}

/// The note a ticket's filer gets when the question pass finds its body
/// missing a part it opens with (`docs/design/descriptions.md`, section 3),
/// or when its title is longer than `title_max` (section 7), as an imported
/// one may be: what is wrong, and that the build goes on. `None` when
/// nothing is.
pub(super) fn missing_parts_note(
    ticket: &Ticket,
    description: Description,
    title_max: usize,
) -> Option<String> {
    let mut lines = Vec::new();
    let missing = description.missing();
    if !missing.is_empty() {
        let parts = missing
            .iter()
            .map(|part| format!("`## {part}`"))
            .collect::<Vec<_>>()
            .join(" and ");
        lines.push(format!(
            "the question pass finds no {parts} part: what goes wrong today and what is \
             different after, in words a reader who has not seen the code follows."
        ));
    }
    let length = chars(&ticket.title);
    if length > title_max {
        lines.push(format!(
            "its title is too long: {length} characters, over the limit of {title_max}. \
             Retitle it with `yard ticket edit --title`."
        ));
    }
    if lines.is_empty() {
        return None;
    }
    Some(format!(
        "{} {}: {} The build goes on; nothing parks.",
        ticket.id,
        ticket.title,
        lines.join(" And ")
    ))
}

/// A build's brief, including the diagnosis when present and the request
/// for a separate failing-test commit when needed (review-rounds.md, 2e).
pub(super) fn with_diagnosis(
    brief: String,
    facts: &Facts,
    handoff: Option<String>,
    ask_test: bool,
) -> String {
    let Some(path) = &facts.diagnosis else {
        return match ask_test {
            true => format!(
                "{brief}\n\n## Failing test first\n\n{}",
                ASK_TEST.replace("{seen}", "")
            ),
            false => brief,
        };
    };
    let cause = match &facts.verdict {
        Some(Diagnosis::Confirmed {
            file,
            line,
            test,
            command,
            test_patch,
            ..
        }) => {
            let mut lines = vec![format!("Cause: `{file}:{line}`")];
            if let Some(test) = test {
                lines.push(format!("Reproduction, a test: `{test}`"));
            }
            if let Some(command) = command {
                lines.push(format!("Reproduction, a command: `{command}`"));
            }
            // A command shows the bug and is no test yet; whether one can
            // be written is the build's to say.
            let no_test = ask_test && test.is_none() && test_patch.is_none();
            lines.push(match no_test {
                true => "The reproduction above must pass when you are done.".to_string(),
                false => "The reproduction above must pass when you are done; keep it as a test."
                    .to_string(),
            });
            if let Some(patch) = test_patch {
                lines.push(format!(
                    "\nThe diagnosis wrote this test and saw it fail. Keep it and make it \
                     pass; do not weaken it. It is committed already, by itself: your fix \
                     goes on top.\n\n```diff\n{}\n```",
                    patch.trim_end()
                ));
            } else if no_test {
                let seen = command
                    .as_deref()
                    .map(|command| format!(" `{command}` shows the bug."))
                    .unwrap_or_default();
                lines.push(format!("\n{}", ASK_TEST.replace("{seen}", &seen)));
            } else if ask_test {
                lines.push(
                    "\nThe diagnosis says this test already fails, so make no commit for a \
                     test alone."
                        .to_string(),
                );
            }
            format!("\n\n## Diagnosis\n\n{}", lines.join("\n"))
        }
        Some(Diagnosis::Unreproduced {
            cause,
            file,
            line,
            explains,
            tried,
        }) => format!(
            "\n\n## Diagnosis\n\nThis bug was never reproduced: its cause was found by reading \
             the code.\n\nCause: `{file}:{line}`: {cause}\n\nWhy that line gives the reported \
             behaviour: {explains}\n\nTried, to reproduce it:\n{}\n\n{}",
            tried
                .iter()
                .map(|entry| format!("- {entry}"))
                .collect::<Vec<_>>()
                .join("\n"),
            match ask_test {
                true => ASK_UNREPRODUCED_TEST,
                false => UNREPRODUCED_KEEP,
            }
        ),
        _ if ask_test => format!("\n\n## Diagnosis\n\n{}", ASK_TEST.replace("{seen}", "")),
        _ => String::new(),
    };
    // The diagnosis's handoff; a diagnosis recorded before forms gave its
    // report as text.
    let report = handoff.unwrap_or_else(|| read_report(path));
    format!("{brief}{cause}\n\n## Diagnosis report\n\n{report}")
}

/// Whether the ticket is a bug, by kind or repo label. A test-only task
/// without either is not asked for a red commit.
pub(super) fn bug_ticket(ticket: &Ticket) -> bool {
    ticket.kind == TicketKind::Bug || ticket.labels.iter().any(|label| label == "bug")
}

/// What either author job is told when no diagnosis test shows the bug
/// (review-rounds.md, section 2e); `{seen}` is how to see the bug.
const ASK_TEST: &str = "The diagnosis wrote no test.{seen} Before any fix, write a test that \
    fails because of the bug, run it and see it fail, then commit it alone with `git commit`: \
    this one commit is yours to make, and the rest of your change stays uncommitted. This \
    overrides the build or fix brief's instruction to leave changes uncommitted for that one \
    commit only. Include only the failing test and any seam it needs, never the fix. If an \
    existing test already reproduces the bug, make no test-only commit and make that test pass. \
    If no test can show the bug, make no test commit and say why, in one or two sentences, on \
    one line of your form's `left_out` that starts `Why no test:`. Never make an empty commit, \
    or one of a test that does not fail without the fix, to fill the place.";

/// What an author with no failing test yet is told on a bug that was never
/// reproduced (review-rounds.md, section 2e).
const ASK_UNREPRODUCED_TEST: &str = "Before any fix, write a test that fails because of that \
    cause, run it and see it fail, then commit it alone with `git commit`: this one commit is \
    yours to make, and the rest of your change stays uncommitted. This overrides the build or \
    fix brief's instruction to leave changes uncommitted for that one commit only. Include only \
    the failing test and any seam it needs, never the fix. If the branch already holds that \
    commit, or an existing test already fails because of the cause, make no test-only commit \
    and make that test pass. A build's `done` form names the test in `failing_test` and the \
    line it failed with before the fix in `failure_line`, one line each, and is refused without \
    them; a fix job names both in `check`. A test that passes before the fix is no failing \
    test. If no test can be made to fail, or it can fail only on another host, make no fix and \
    end `blocked` with kind `other`, saying in `details` what you tried. A `Why no test:` line \
    in `left_out` is refused on this ticket.";

/// What an author whose branch has its failing test is told on such a bug.
pub(super) const UNREPRODUCED_KEEP: &str = "This bug was never reproduced before its build: \
    keep the test that failed before the fix, and do not weaken it. A `Why no test:` line in \
    `left_out` is refused on this ticket.";

/// The node of the author's job `spec` starts, whose form it ends with
/// through `yard job end`: `repair` for a check repair and `merge` for a
/// merge repair (each a build or fix job), else its kind's. `None` for a
/// job that is not an author's.
pub(super) fn author_node(spec: &JobSpec) -> Option<&'static str> {
    author_name(spec.kind, spec.repair.is_some(), spec.conflict.is_some())
}

/// [`author_node`] for a job of `kind`, a check repair or a merge repair
/// when `repair` or `conflict`.
pub(super) fn author_name(kind: JobKind, repair: bool, conflict: bool) -> Option<&'static str> {
    match kind {
        JobKind::Build | JobKind::Fix if repair => Some("repair"),
        JobKind::Build | JobKind::Fix if conflict => Some("merge"),
        JobKind::Build => Some("build"),
        JobKind::Fix => Some("fix"),
        JobKind::Diagnose => Some("diagnose"),
        JobKind::Questions => Some("questions"),
        JobKind::Plan => Some("plan"),
        JobKind::PlanVerify => Some("plan-verify"),
        _ => None,
    }
}

/// The strings of a JSON list; anything else gives none.
pub(super) fn strings(value: &serde_json::Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .map(str::to_string)
        .collect()
}

/// The verdict a diagnosis's form gives, as `yard job end` checked it: a
/// confirmed cause with its place and reproduction, or what was ruled out.
pub(super) fn diagnosis_of(form: &serde_json::Value) -> Option<Diagnosis> {
    let text = |value: &serde_json::Value| {
        value
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    };
    match form["verdict"].as_str()? {
        "confirmed" => {
            let reproduce = &form["reproduce"];
            Some(Diagnosis::Confirmed {
                file: text(&form["file"])?,
                line: form["line"].as_u64()?,
                test: text(&reproduce["test"]),
                command: text(&reproduce["command"]),
                local: reproduce["local"].as_bool()?,
                ci_job: text(&reproduce["ci_job"]),
                host: text(&reproduce["host"]),
                written: reproduce["written"].as_bool().unwrap_or(false),
                test_patch: None,
            })
        }
        "unreproduced" => Some(Diagnosis::Unreproduced {
            cause: text(&form["cause"])?,
            file: text(&form["file"])?,
            line: form["line"].as_u64()?,
            explains: text(&form["explains"])?,
            tried: strings(&form["tried"]),
        }),
        "not_found" => {
            let ruled_out = strings(&form["ruled_out"]);
            (!ruled_out.is_empty()).then_some(Diagnosis::NotFound { ruled_out })
        }
        _ => None,
    }
}

/// A diagnosis's handoff as the build and the reviewers read it: what goes
/// wrong, the cause, and what was ruled out.
pub(super) fn diagnosis_report(form: &serde_json::Value) -> String {
    let mut lines = Vec::new();
    let text = |name: &str| form[name].as_str().unwrap_or_default().trim().to_string();
    for (label, name) in [("Symptoms", "symptoms"), ("Cause", "cause")] {
        let value = text(name);
        if !value.is_empty() {
            lines.push(format!("{label}: {value}"));
        }
    }
    let ruled_out = strings(&form["ruled_out"]);
    if !ruled_out.is_empty() {
        lines.push("Ruled out:".to_string());
        lines.extend(ruled_out.iter().map(|entry| format!("- {entry}")));
    }
    let rejected = text("rejected");
    if !rejected.is_empty() {
        lines.push(format!("Tried and dropped: {rejected}"));
    }
    lines.join("\n")
}

/// A fix form's `claims`, in the form's order: each finding it names, with
/// its claim word and line.
pub(super) fn form_claims(form: &serde_json::Value) -> Vec<(FindingId, String, String)> {
    form["claims"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, claim)| {
            let id = crate::store::finding_key(key)?;
            let word = claim["claim"].as_str()?.to_string();
            let line = claim["line"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_string();
            Some((FindingId(id), word, line))
        })
        .collect()
}

/// A fix form's `evidence`, in the form's order.
pub(super) fn form_evidence(form: &serde_json::Value) -> Vec<(FindingId, String)> {
    form["evidence"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, text)| {
            let id = crate::store::finding_key(key)?;
            Some((FindingId(id), text.as_str()?.trim_end().to_string()))
        })
        .collect()
}

/// A fix form's free `evidence`: one text, keyed by no finding (t-1237).
pub(super) fn form_free_evidence(form: &serde_json::Value) -> Option<String> {
    let text = form["evidence"].as_str()?.trim_end();
    (!text.trim().is_empty()).then(|| text.to_string())
}

/// The verify brief's lines on a fix's free evidence, keyed by no finding,
/// after its claims; nothing when no fix gave any (t-1237).
pub(super) fn free_evidence_note(free: Option<&(JobId, String)>) -> String {
    match free {
        Some((job, text)) => format!(
            "\n\nEvidence from fix job {job}, keyed by no finding, a claim to check:\n\n{}",
            describe::quoted(text, "")
        ),
        None => String::new(),
    }
}

/// The verify brief's section for the CI fixes it reads (t-1774): their
/// lines, what it may raise on them, the failed checks they answer and each
/// job's claims. `range` is `<head before the first>..<head>`, and `fixes`
/// gives each job's failed checks and handoff.
pub(super) fn ci_verify_note(range: &str, fixes: &[(JobId, &[String], Option<Handoff>)]) -> String {
    let mut note = format!(
        "A local check or CI failed and a fix or repair job changed the branch. No reviewer has read that change. Its \
         lines are those of `git diff {range}`: the check repair or CI fix and any repair of it. On a line \
         that diff added, changed or deleted, and on no other line, give in `new`:\n\n\
         1. a new P1 (wrong results, a crash, lost data or a security hole);\n\
         2. a change that gets the check or CI to pass by weakening, skipping or deleting a test or \
         check, or by hiding the failure instead of fixing its cause, unless the ticket or \
         a recorded decision asks for it.\n\n\
         A defect on any other line goes in `elsewhere`. Do not judge the whole ticket \
         again: the reviews approved it."
    );
    for (job, checks, handoff) in fixes {
        note.push_str(&format!(
            "\n\n### Check repair or CI fix job {job}\n\nThe failed checks it answers:\n"
        ));
        if checks.is_empty() {
            note.push_str("\n(the record names none)");
        }
        for check in *checks {
            note.push_str(&format!("\n- `{check}`"));
        }
        let Some(handoff) = handoff else {
            note.push_str("\n\nIt recorded no handoff.");
            continue;
        };
        note.push_str("\n\nIts handoff, claims to check and not facts:");
        for name in crate::store::REVIEWER_CLAIMS {
            let text = match handoff.text(name).trim() {
                "" => "(empty)",
                text => text,
            };
            note.push_str(&format!("\n\n`{name}`:\n\n{text}"));
        }
    }
    note
}

/// The verify brief's closing sections. A verify sent no finding has no id
/// to name: a role placed the ticket at fix under `decision` (its name and
/// text) with none open, so the verify judges the fix against that decision
/// (t-1237), or it reads a CI fix alone (`alone`), against `ci`'s rule.
/// `ci` is [`ci_verify_note`]'s text, a section of its own beside any other.
/// Nothing when a finding was sent and no CI fix is read.
pub(super) fn no_findings_note(
    sent_any: bool,
    decision: Option<(&str, &str)>,
    ci: Option<&str>,
    alone: bool,
) -> String {
    let ci_section = ci
        .map(|ci| format!("\n\n## The CI fix\n\n{ci}"))
        .unwrap_or_default();
    if sent_any {
        return ci_section;
    }
    let (judged, ends) = match (decision, ci) {
        (None, Some(ci)) if alone => (
            format!("This verify reads a CI fix.\n\n{ci}"),
            (
                "neither item holds on a line of the CI fix",
                "one does, give each case",
                "",
            ),
        ),
        _ => (
            match decision {
                Some((name, text)) => format!(
                    "A role placed the ticket at fix under decision {name}, with no finding \
                     open: {text}\n\nJudge the fix against that decision."
                ),
                None => "Judge the fix against the ticket and its decisions.".to_string(),
            },
            (
                "the fix does what was asked",
                "it does not, give each way it falls short",
                &*ci_section,
            ),
        ),
    };
    let (done, short, after) = ends;
    format!(
        "\n\n## No finding was sent\n\nNo open finding was sent to this verify. {judged}\n\n\
         There is no finding id to name: give `findings` as `{{}}`. When {done}, end with \
         `approved`: `{{\"findings\": {{}}}}`. When {short} in `new`, one string each, citing \
         its `<path>:<line>` where there is one, and end with `findings`: \
         `{{\"findings\": {{}}, \"new\": [\"...\"]}}`.{after}"
    )
}

/// The open findings for a verify, each with the last fix's claim beside it,
/// its latest evidence and the last fix's notes on its evidence:
/// those it was sent and claimed no fix for first, then the rest in order.
pub(super) fn claimed(findings: Vec<Finding>, facts: &Facts) -> Vec<Finding> {
    let (mut first, mut rest) = (Vec::new(), Vec::new());
    for mut finding in findings {
        let line = facts
            .fix_claims
            .iter()
            .find(|(id, _)| *id == finding.id)
            .map(|(_, line)| line.clone());
        let unclaimed = facts.fix_unclaimed.contains(&finding.id);
        let sent = facts.fix_findings.is_empty() || facts.fix_findings.contains(&finding.id);
        let claim = match line {
            Some(line) if unclaimed => format!("unclaimed: {line}"),
            Some(line) => line,
            None if unclaimed => "unclaimed: the fix gave no claim for it".to_string(),
            None if sent => "none: the fix gave no claim for it".to_string(),
            None => "none: the fix was not sent it".to_string(),
        };
        finding.body = format!("{}\n  - The fix's claim: {claim}", finding.body);
        if let Some((_, job, text)) = facts.evidence.iter().find(|(of, ..)| *of == finding.id) {
            finding.body = format!(
                "{}\n  - Evidence from fix job {job}, a claim to check:\n{}",
                finding.body,
                describe::quoted(text, "    ")
            );
        }
        for note in facts
            .fix_evidence_notes
            .iter()
            .filter(|note| note.finding == finding.id)
        {
            finding.body = format!("{}\n  - Evidence note: {}", finding.body, note.case.says());
        }
        match unclaimed {
            true => first.push(finding),
            false => rest.push(finding),
        }
    }
    first.extend(rest);
    first
}

/// The last fix's notes on evidence for a finding that is not an
/// open one, so no finding in the verify carries them: a section for the
/// brief, or nothing. The ids are not findings to judge.
pub(super) fn unmatched_notes(findings: &[Finding], facts: &Facts) -> String {
    let lines: Vec<String> = facts
        .fix_evidence_notes
        .iter()
        .filter(|note| findings.iter().all(|finding| finding.id != note.finding))
        .map(|note| format!("- id {}: {}", note.finding.0, note.case.says()))
        .collect();
    match lines.is_empty() {
        true => String::new(),
        false => format!(
            "\n\n## Evidence notes\n\nThe fix's evidence for ids that are not findings \
             open in this verify. They are not findings to judge:\n\n{}",
            lines.join("\n")
        ),
    }
}

/// The findings the last verify of this fix kept open with no line quoted
/// from the commit it verified: a section for the retry's brief, or nothing
/// (D-203-1).
pub(super) fn unquoted_note(
    unquoted: &[FindingId],
    open: &[FindingId],
    commit: &CommitSha,
) -> String {
    let ids: Vec<String> = unquoted
        .iter()
        .filter(|id| open.contains(id))
        .map(|id| id.0.to_string())
        .collect();
    if ids.is_empty() {
        return String::new();
    }
    format!(
        "\n\n## Kept open with no quote\n\nThe last verify of this fix kept {} open without \
         quoting a line of {commit} that still shows the defect, or without saying why the \
         fix's named test does not cover it. Judge them again against the fix report above. \
         Keep one open only with its quote; one left open again without a quote counts toward \
         `finding_stuck`.",
        ids.join(", ")
    )
}

/// `record` with `by`, the actor of the review or verify it records, in its
/// payload: the review worker's identity once trust is on, and nothing before.
pub(super) fn recorded_by(
    (name, mut payload): (String, serde_json::Value),
    by: Option<&str>,
) -> (String, serde_json::Value) {
    if let (Some(by), serde_json::Value::Object(fields)) = (by, &mut payload) {
        fields.insert("by".to_string(), serde_json::json!(by));
    }
    (name, payload)
}

/// Whether a `kind` job ends through `yard job end`, where its runner's jobs
/// can run it: an author's job (build, fix, diagnose, questions, plan, plan
/// verify, and the check and merge repairs that run as a build or fix) or a
/// reviewer's. Its
/// form is its result; its text is never read for a `STATUS:` line.
pub fn ends_by_form(kind: JobKind) -> bool {
    is_reviewer(kind)
        || matches!(
            kind,
            JobKind::Build
                | JobKind::Fix
                | JobKind::Diagnose
                | JobKind::Questions
                | JobKind::Plan
                | JobKind::PlanVerify
        )
}

/// Whether a `kind` job gives its result only through `yard job end`, so a
/// runner whose jobs cannot run it cannot give one.
pub fn ends_only_through_tool(kind: JobKind) -> bool {
    is_reviewer(kind)
        || matches!(
            kind,
            JobKind::Diagnose | JobKind::Plan | JobKind::PlanVerify
        )
}

pub use crate::values::runner::is_reviewer;

/// Whether a `kind` job's dirty worktree is discarded, not saved as WIP: a
/// reviewer's, and a plan verify's, which leaves findings and no work for the
/// build (t-1198).
pub fn leaves_no_work(kind: JobKind) -> bool {
    is_reviewer(kind) || kind == JobKind::PlanVerify
}

/// A job's report, for a brief. Decoded lossily: a copy cut to its last
/// 64 MiB can start inside a UTF-8 character.
pub(super) fn read_report(path: &str) -> String {
    match std::fs::read(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) => format!("(the report at {path} cannot be read: {error})"),
    }
}

/// An event as the name and payload the store appends.
/// `resolved`, a `merge.resolved` measured on a merge of main, as the
/// resolution of `head`, that merge amended by a renumber of the branch's
/// migrations or a renumber commit on top of the job's own (t-802).
pub(super) fn resolved_at(resolved: Event, head: &CommitSha) -> Event {
    match resolved {
        Event::MergeResolved {
            conflicted,
            differs,
            added,
            dropped,
            full,
            skipped,
            merge_commit,
            follow_ups,
            ..
        } => Event::MergeResolved {
            commit: head.clone(),
            conflicted,
            differs,
            added,
            dropped,
            full,
            skipped,
            merge_commit,
            follow_ups,
        },
        other => other,
    }
}

pub(super) fn row(event: &Event) -> Result<(String, serde_json::Value), StoreError> {
    Ok(event.to_record()?)
}
