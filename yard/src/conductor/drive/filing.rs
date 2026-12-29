//! Notes on merges and workflows, and the tickets the conductor files.

use super::*;

/// A ticket the conductor files about `from`: a bug in the same repo, open to
/// triage like any other.
/// Every this many repaired merges of main on a ticket, a `report` names it
/// to the role that takes `merge_conflict` parks.
pub(crate) const REPAIRS_REPORTED: usize = 3;

/// The sender of the posts the conductor writes.
pub(super) const REPORT_SENDER: &str = "yardd";

/// What the PR body says of the merges of main a fix job repaired: per
/// merge, the files that conflicted and which review read the resolution.
pub(super) fn merge_note(repairs: &[Repaired]) -> String {
    let mut note = "Merges of main whose conflicts a fix job repaired. A model wrote each, so \
                    its resolution is reviewed; a clean merge of main keeps earlier reviews."
        .to_string();
    for repair in repairs {
        let (main, commit) = (&repair.main, &repair.commit);
        // The job's commits after its merge, named so a reader finds them
        // (t-802).
        let repaired = match &repair.merge_commit {
            Some(merge) => {
                let named = repair
                    .follow_ups
                    .iter()
                    .map(|sha| sha.to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                // Yard's own renumber commit, when it is the head on top.
                let renumber = match repair.follow_ups.last() {
                    Some(last) if last != commit => format!(", then yard's renumber {commit}"),
                    _ => String::new(),
                };
                format!("{merge}, with the commits after it: {named}{renumber}")
            }
            None => commit.to_string(),
        };
        let review = match repair.full {
            None => format!(
                "one review of the resolution reads it on {commit}: each file where the merge \
                 differs from git's own merge of its parents. The code and behaviour reviews \
                 stand; their findings so far still count"
            ),
            Some(full) => format!(
                "the code and behaviour reviews ran again on {commit}, in place of a review of \
                 the resolution alone: {}",
                full.describe()
            ),
        };
        let skipped = repair.skipped.map_or_else(String::new, |measure| {
            format!(
                " The full repeat of the code and behaviour reviews was skipped after a clean \
                 repeat (`merge_skip_repeat`), though {}.",
                measure.describe()
            )
        });
        note.push_str(&format!(
            "\n\n- main {main}, conflicted in {}, repaired as {repaired}: {review}.{skipped}",
            repair.files.join(", ")
        ));
    }
    note
}

/// The merge review's section: the ticket's title for what this branch
/// meant, per file the subjects of the base branch's commits since the merge
/// base, and the diff of the resolution, which names only the files
/// `merge.resolved` names. `follow_up` is the diff of the commits after the
/// merge up to the head, when the job made any (t-802).
pub(super) fn resolution_section(
    ticket: &Ticket,
    resolved: &MergeResolved,
    resolution: &Resolution,
    follow_up: Option<&str>,
) -> String {
    let list = |files: &[String]| match files.is_empty() {
        true => "none".to_string(),
        false => files
            .iter()
            .map(|file| format!("`{file}`"))
            .collect::<Vec<_>>()
            .join(", "),
    };
    let mut text = format!(
        "This branch ({}); its title and text are in the brief above.\n\nThe merge commit: {}. \
         Conflicted: {}. Differs from git's own merge: {}.\n\nThe base branch, per file, its \
         commits since the merge base:\n\n",
        ticket.id,
        resolved.merge_commit.as_ref().unwrap_or(&resolved.commit),
        list(&resolved.conflicted),
        list(&resolved.differs)
    );
    for (file, subjects) in &resolution.subjects {
        let subjects = match subjects.is_empty() {
            true => "(none touched it)".to_string(),
            false => subjects.join("; "),
        };
        text.push_str(&format!("- `{file}`: {subjects}\n"));
    }
    text.push_str(&undone_section(ticket, resolution));
    let text = format!("{text}\n## The resolution\n\n{}", resolution.diff);
    match follow_up {
        Some(diff) => format!(
            "{text}\n\n## After the merge\n\nThe commits after the merge commit, up to the \
             head {}: review them as part of the resolution.\n\n{diff}",
            resolved.commit
        ),
        None => text,
    }
}

/// Per conflicted file, each change of either side the resolution undid: a
/// change from main under the subject of the main commit that made it, a
/// change from the branch as the ticket's. Ask the reviewer about each.
pub(super) fn undone_section(ticket: &Ticket, resolution: &Resolution) -> String {
    let mut text = "\nWhat the resolution undid, per conflicted file (a line a side added that \
                    the merge lacks is dropped; a line a side deleted that the merge holds is \
                    restored). Say for each whether undoing it was right:\n\n"
        .to_string();
    for file in &resolution.conflicted {
        if resolution.binary.contains(file) {
            text.push_str(&format!("- `{file}`: binary, not compared line by line\n"));
            continue;
        }
        let undone: Vec<_> = resolution
            .undone
            .iter()
            .filter(|undone| &undone.file == file)
            .collect();
        if undone.is_empty() {
            text.push_str(&format!("- `{file}`: nothing undone\n"));
            continue;
        }
        text.push_str(&format!("- `{file}`:\n"));
        for undone in undone {
            let what = match undone.restored {
                true => "restored, a line deleted by",
                false => "dropped, a line added by",
            };
            let by = match &undone.main {
                Some(subject) => format!("main's commit \"{subject}\""),
                None => format!("this ticket ({})", ticket.id),
            };
            let line = match undone.line.trim().is_empty() {
                true => format!("(a blank line, {:?})", undone.line),
                false => format!("`{}`", undone.line),
            };
            text.push_str(&format!("  - {what} {by}: {line}\n"));
        }
    }
    text
}

/// What a fix job a ruling on a `workflow_edit` park started is told, past
/// the park and the ruling `with_answered_park` gives it.
pub(super) fn workflow_sent_back(paths: &[String]) -> String {
    let paths = match paths.is_empty() {
        true => "a workflow file".to_string(),
        false => paths.join(", "),
    };
    format!(
        "## The workflow change was sent back\n\nThe push of this branch was held because it \
         changes {paths} under `.github/workflows/`, and the ruling above sends that change \
         back. Change those paths as the ruling says. A push that still changes a workflow \
         parks again for a holder of `workflows`.\n"
    )
}

/// The name a close's saved commit is kept under in yardd's clone, in place
/// of a lane branch: [`crate::ports::git::parked_ref`] of it.
pub(super) fn closed_parked(ticket: TicketId) -> String {
    format!("closed/{ticket}")
}

/// `text` single-quoted for a POSIX shell: a branch name or a path may hold
/// a space or `$(...)`, and a role copies these commands.
pub(super) fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The `seen` of the `workflow_edit` park a close's save opens: the ref, the
/// commit and the paths, and what the taker does. `kept` is where yardd's
/// clone keeps the commit as `parked`, or why it does not (D-816-1).
pub(super) fn close_workflow_seen(
    ticket: TicketId,
    reference: &str,
    commit: &CommitSha,
    paths: &[String],
    refusal: Option<&str>,
    kept: Result<(&Path, &str), &str>,
) -> String {
    let paths = match paths.is_empty() {
        true => "a workflow".to_string(),
        false => paths.join(", "),
    };
    let head = format!(
        "The close saves the worktree to {reference}, and commit {} edits {paths}, which no \
         token without `workflows` may push.",
        commit.0
    );
    let mut seen = match kept {
        Ok((clone, parked)) => format!(
            "{head} yardd's clone holds it as {parked}. On yardd's host, a role whose \
             credential has `workflows` (`yard gh-token --workflows`) runs `git -C {} push \
             origin {}`, then `yard unpark {ticket}`: yardd saves the worktree again and the \
             close goes on.",
            shell_quote(&clone.display().to_string()),
            shell_quote(&format!("{parked}:{reference}"))
        ),
        Err(error) => format!(
            "{head} yardd's clone could not keep it ({error}): get it with `yard park bundle \
             {ticket} --out <file>`, push it to {reference} with `yard gh-token --workflows`, \
             then `yard unpark {ticket}`: yardd saves the worktree again and the close goes on."
        ),
    };
    if let Some(refusal) = refusal {
        seen.push_str(&format!("\nGitHub refused the save: {refusal}"));
    }
    seen
}

/// The park of a push held because it edits a workflow: what the taker
/// pushes and how it releases it.
///
/// `kept` is where yardd's clone keeps the head (parks.md section 3b,
/// D-816-1), or why it does not. `behind` is a new branch GitHub refuses
/// for a workflow main changed after the branch forked, which the branch
/// does not edit (t-1170): the park says so in place of "edits".
pub(super) fn workflow_edit(
    step: Step,
    head: &CommitSha,
    edits: &super::super::WorkflowEdits,
    question: Option<i64>,
    branch: &str,
    kept: Result<PathBuf, String>,
    behind: bool,
) -> ParkReport {
    let paths = match edits.paths.is_empty() {
        true => "a workflow".to_string(),
        false => edits.paths.join(", "),
    };
    let sha = &head.0;
    let lead = match behind {
        true => format!(
            "GitHub refuses a new branch that is behind main on {paths}; the branch does not \
             edit it. The push of {sha} needs `workflows`."
        ),
        false => format!("The push of {sha} edits {paths}."),
    };
    let mut seen = match kept {
        Ok(clone) => {
            let parked = crate::ports::git::parked_ref(branch);
            format!(
                "{lead} yardd's clone holds it as {parked} at {sha}. \
                 On yardd's host, a role whose credential has `workflows` (`yard gh-token \
                 --workflows`) runs `git -C {} push origin {}`, then `yard unpark`; yardd \
                 checks the remote branch is at it.",
                shell_quote(&clone.display().to_string()),
                shell_quote(&format!("{parked}:refs/heads/{branch}"))
            )
        }
        Err(error) => format!(
            "{lead} yardd's clone could not keep it ({error}): get it \
             into your own clone with `yard park bundle <ticket> --out <file>`, which works for \
             a lane on any host. Push {sha} from there to {branch} with `yard gh-token \
             --workflows`, then `yard unpark`; yardd checks the remote branch is at it."
        ),
    };
    if let Some(question) = question {
        seen.push_str(&format!(
            "\nIt can give a job more than reading in {}: push only after the owner approves \
             question {question}; the unpark waits for that answer.",
            edits.permissions.join(", ")
        ));
    } else {
        seen.push_str(
            "\nNo owner answer is needed (reads only); after the push, `yard unpark` waits for no answer.",
        );
    }
    ParkReport {
        step,
        reason: ParkReason::WorkflowEdit,
        seen,
        logs: Vec::new(),
    }
}

/// The remote branch the ticket's PR is from: its `branch`, else the lane's.
pub(super) fn pr_branch(ticket: &Ticket, lane: &Worktree) -> String {
    ticket.branch.clone().unwrap_or_else(|| lane.branch.clone())
}

/// Where a flake was seen: in CI, or in the local check on this host.
#[derive(Debug, Clone, Copy)]
pub(super) enum Seen {
    Ci,
    /// In the local check job `JobId`.
    Local(JobId),
}

/// A failed check's suspects: its failed tests, then the ones still
/// running when it was killed at its timeout.
pub(super) fn suspects(output: &JobOutput) -> Vec<String> {
    match output {
        JobOutput::Check {
            failed, running, ..
        } => failed.iter().chain(running).cloned().collect(),
        _ => Vec::new(),
    }
}

/// A failed check as `check.failed` records it: its failed tests and, for a
/// check killed at its timeout, the tests still running then.
pub(super) fn failure_of(output: &JobOutput) -> (Vec<String>, Option<Vec<String>>) {
    match output {
        JobOutput::Check {
            failed,
            running,
            exit,
            ..
        } => {
            let timed_out = CheckEnd::of(exit) == CheckEnd::TimedOut;
            (failed.clone(), timed_out.then(|| running.clone()))
        }
        _ => (Vec::new(), None),
    }
}

pub(super) fn filed(from: &Ticket, title: String, body: String) -> NewTicket {
    NewTicket {
        github_issue: None,
        repo: from.repo.clone(),
        title,
        body: format!("{body}\n\nFiled by the conductor for {}.", from.id),
        kind: TicketKind::Bug,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    }
}

/// The ticket for a finding a verify found was there before this change,
/// under the verify's `title` when it gives one that fits in `max`.
pub(super) fn preexisting_ticket(
    from: &Ticket,
    finding: &Finding,
    title: Option<&str>,
    max: usize,
) -> NewTicket {
    let body = format!(
        "{}\n\nA review of {} found this, and the scoped verify judged it is about \
         behaviour that change did not introduce (finding {}).",
        finding.body, from.id, finding.id
    );
    filed(from, filed_title(title, &finding.body, max), body)
}

/// The follow-up ticket for a finding deferred while `from` fixes a red
/// main (order.md, Amendment 2026-12-12), linking the finding.
pub(super) fn follow_up_ticket(from: &Ticket, finding: &Finding, max: usize) -> NewTicket {
    let body = format!(
        "{}\n\nA review of {} found this (finding {}) while that ticket was the fix for \
         {}'s red main. The finding did not say the change leaves main red, so it was \
         deferred here instead of holding the fix for another round (DECISION-trial-1).",
        finding.body, from.id, finding.id, from.repo
    );
    filed(from, filed_title(None, &finding.body, max), body)
}

/// The ticket for a defect a verify saw in code the fix did not touch,
/// under the verify's `title` when it gives one that fits in `max`.
pub(super) fn sighting_ticket(
    from: &Ticket,
    text: &str,
    title: Option<&str>,
    max: usize,
) -> NewTicket {
    let body = format!(
        "{text}\n\nA scoped verify of {} saw this in code its fix did not touch.",
        from.id
    );
    filed(from, filed_title(title, text, max), body)
}

/// What a citation names in its file beside the file itself (D-506-1,
/// t-1024): the lines of its `<path>:<line>` (a range `12-40` is both ends
/// and every line between), or a span of code it quotes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Cited {
    Lines(u32, u32),
    Code(String),
}

/// The files `text` may cite and what it cites in them, for the on-main and
/// merge-base checks (D-506-1, t-1024). The file is the first
/// `<path>:<line>` (as titles read it, [`path_line`]): the text's opening
/// one, else the first word that is one, stripped of quotes and brackets;
/// its line (or range) is cited. With none, every word that reads as a file
/// name (a `/` in it, or a `.` and an extension) is a candidate, for
/// `` `test_threads` in worker.toml is refused ``. The code is every span
/// quoted in backticks, single quotes or double quotes that does not name a
/// candidate file: each must be on main, so one that is gone from main is
/// caught wherever it stands in the text. No candidate means the citation
/// cannot be checked.
pub(super) fn citation(text: &str) -> (Vec<String>, Vec<Cited>) {
    let strip = |word: &str| {
        word.trim_matches(|c: char| "`'\"()[]{},;".contains(c))
            .trim_end_matches(['.', ':'])
            .to_string()
    };
    let cited = |word: &str| path_line(&strip(word)).map(|(path, _)| path.to_string());
    let first = cited_lines(text.trim().trim_start_matches('`')).or_else(|| {
        text.split_whitespace()
            .find_map(|word| cited_lines(&strip(word)))
    });
    let mut paths: Vec<String> = Vec::new();
    let mut quotes: Vec<Cited> = Vec::new();
    if let Some((path, from, to)) = first {
        paths.push(path);
        quotes.push(Cited::Lines(from, to));
    } else {
        for word in text.split_whitespace().map(strip) {
            if looks_like_file(&word) && !paths.contains(&word) {
                paths.push(word);
            }
        }
    }
    for span in quoted_spans(text) {
        let span = span.trim();
        let names_file = paths.iter().any(|path| path == span)
            || cited(span).is_some_and(|path| paths.contains(&path));
        let code = Cited::Code(span.to_string());
        if !span.is_empty() && !names_file && !quotes.contains(&code) {
            quotes.push(code);
        }
    }
    (paths, quotes)
}

/// The widest cited range checked line by line against the merge-base; a
/// wider one is a whole region and is kept on the ticket, not filed.
pub(super) const CITED_LINES_MAX: u32 = 5000;

/// The spans of code among `cited`.
pub(super) fn code_of(cited: &[Cited]) -> Vec<String> {
    cited
        .iter()
        .filter_map(|item| match item {
            Cited::Code(code) => Some(code.clone()),
            Cited::Lines(..) => None,
        })
        .collect()
}

/// The file and lines of a `<path>:<line>` at the start of `text`, as
/// [`path_line`] reads it: `<line>` alone, or a range `<from>-<to>`; a
/// column after the line is not a line.
pub(super) fn cited_lines(text: &str) -> Option<(String, u32, u32)> {
    let (path, _) = path_line(text)?;
    let after = &text[path.len() + 1..];
    let number = |text: &str| -> Option<(u32, usize)> {
        let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        Some((text[..digits].parse().ok()?, digits))
    };
    let (from, used) = number(after)?;
    let to = after[used..]
        .strip_prefix('-')
        .and_then(number)
        .map_or(from, |(to, _)| to.max(from));
    Some((path.trim_matches('`').to_string(), from, to))
}

/// The spans of `text` between a pair of backticks, single quotes or double
/// quotes. A single or double quote opens a span only after a character that
/// is not a letter or digit and before one that is not a space, and closes
/// it at the next like quote that follows a non-space and precedes a
/// character that is not a letter or digit, so an apostrophe in a word
/// ("the user's list") quotes nothing.
pub(super) fn quoted_spans(text: &str) -> Vec<&str> {
    let mut spans: Vec<&str> = text.split('`').skip(1).step_by(2).collect();
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for quote in ['\'', '"'] {
        let mut at = 0;
        while at < chars.len() {
            let (start, c) = chars[at];
            let opens = c == quote
                && (at == 0 || !chars[at - 1].1.is_alphanumeric())
                && chars
                    .get(at + 1)
                    .is_some_and(|(_, next)| !next.is_whitespace());
            if !opens {
                at += 1;
                continue;
            }
            let close = (at + 2..chars.len()).find(|&to| {
                chars[to].1 == quote
                    && !chars[to - 1].1.is_whitespace()
                    && chars
                        .get(to + 1)
                        .is_none_or(|(_, next)| !next.is_alphanumeric())
            });
            match close {
                Some(to) => {
                    spans.push(&text[start + 1..chars[to].0]);
                    at = to + 1;
                }
                None => at += 1,
            }
        }
    }
    spans
}

/// Whether `word` reads as a file name: a `/` in it, or a `.` between a
/// name and an alphanumeric extension of two or more characters that starts
/// with a letter (so `e.g` is not one).
pub(super) fn looks_like_file(word: &str) -> bool {
    let extension = word.rsplit_once('.').is_some_and(|(name, extension)| {
        !name.is_empty()
            && extension.len() >= 2
            && extension.starts_with(|c: char| c.is_ascii_alphabetic())
            && extension.chars().all(|c| c.is_ascii_alphanumeric())
    });
    !word.contains(char::is_whitespace) && (word.contains('/') || extension)
}

/// What a `titles` key names, once its spelling is read: ` 14 ` is finding
/// 14 and `elsewhere:00` is the first `elsewhere` string.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TitleKey {
    Finding(FindingId),
    Elsewhere(usize),
}

pub(super) fn title_key(key: &str) -> Option<TitleKey> {
    match key.strip_prefix("elsewhere:") {
        Some(n) => n.parse().ok().map(TitleKey::Elsewhere),
        None => key
            .trim()
            .parse()
            .ok()
            .map(|id| TitleKey::Finding(FindingId(id))),
    }
}

/// The title the verify gave for `wanted`, under whichever spelling of its
/// key.
pub(super) fn given_title(
    titles: &std::collections::BTreeMap<String, String>,
    wanted: TitleKey,
) -> Option<&str> {
    titles
        .iter()
        .find(|(key, _)| title_key(key) == Some(wanted))
        .map(|(_, title)| title.as_str())
}

/// The title yardd files a finding's `text` under: the verify's `given`
/// title when it is one non-empty line of at most `max` characters, else
/// one made from the text (descriptions.md, section 7, D-444-1).
pub(super) fn filed_title(given: Option<&str>, text: &str, max: usize) -> String {
    match given.map(str::trim) {
        Some(title)
            if !title.is_empty() && !title.contains(char::is_control) && chars(title) <= max =>
        {
            title.to_string()
        }
        _ => fallback_title(text, max),
    }
}

pub(super) fn chars(text: &str) -> usize {
    text.chars().count()
}

/// A title made from a finding's `text`, at most `max` characters, never
/// empty and never only `…`. Text that opens with `<path>:<line>` is
/// `Review finding in <path>` when that fits; otherwise the prefix and its
/// separator are dropped and the rest's first words are kept, cut before
/// the word that would pass `max - 1` and ended with `…`. A first word
/// that alone passes `max - 1` is cut inside.
pub(super) fn fallback_title(text: &str, max: usize) -> String {
    let text = text.trim();
    let mut rest = text;
    if let Some((path, after)) = path_line(text) {
        let title = format!("Review finding in {path}");
        if chars(&title) <= max {
            return title;
        }
        rest = after;
    }
    let mut words: Vec<&str> = rest.split_whitespace().collect();
    if words.is_empty() {
        // A finding that is only a path: its own words.
        words = text.split_whitespace().collect();
    }
    if words.is_empty() {
        return "Review finding".chars().take(max.max(1)).collect();
    }
    crate::subjects::one_line(&words.join(" "), max)
}

/// The path of text that opens `<path>:<line>` (a run of non-space
/// characters without `:`, a colon, digits), and the text after that prefix
/// and its separator: a range or column (`-40`, `:7`) and the `:`, `-`,
/// `—` or `–` and spaces before the finding's words.
pub(super) fn path_line(text: &str) -> Option<(&str, &str)> {
    let (path, after) = text.split_once(':')?;
    if path.is_empty() || path.contains(char::is_whitespace) {
        return None;
    }
    let digits = after.len() - after.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 {
        return None;
    }
    let mut after = &after[digits..];
    // A range or a column: `-40`, `:7`, `,12`.
    loop {
        let mut it = after.chars();
        match (it.next(), it.next()) {
            (Some('-' | ':' | ','), Some(c)) if c.is_ascii_digit() => {
                after = after[1..].trim_start_matches(|c: char| c.is_ascii_digit());
            }
            _ => break,
        }
    }
    let rest = after.trim_start_matches(|c: char| c.is_whitespace() || ":-—–".contains(c));
    Some((path, rest))
}

/// The park for a ticket whose `branch` is gone from the remote: it never
/// falls back to a fresh branch.
pub(super) fn branch_missing(step: Step, branch: &str) -> Halt {
    Halt::Park(ParkReport {
        step,
        reason: ParkReason::BranchMissing,
        seen: format!("the ticket's branch `{branch}` is not on the remote"),
        logs: Vec::new(),
    })
}

/// The most lines a diagnosis's test patch may hold: one test is never
/// longer (review-rounds.md, section 2e).
pub(super) const TEST_PATCH_LINES: usize = 200;

pub(super) fn unusable(step: Step, kind: JobKind, result: JobResult) -> Halt {
    Halt::Park(ParkReport {
        step,
        reason: ParkReason::JobFailed,
        seen: format!("the {kind} job ended without {kind} output"),
        logs: vec![result.log],
    })
}

#[cfg(test)]
mod workflow_edit_text_tests {
    use super::*;

    #[test]
    fn a_held_push_park_names_the_bundle_route() {
        let edits = super::super::super::WorkflowEdits {
            paths: vec![".github/workflows/yard.yml".to_string()],
            permissions: Vec::new(),
            changes: Vec::new(),
        };
        let report = workflow_edit(
            Step::Push,
            &CommitSha("abc".to_string()),
            &edits,
            None,
            "yard/t-1",
            Err("no clone".to_string()),
            false,
        );
        let seen = &report.seen;
        assert!(
            seen.contains("`yard park bundle <ticket> --out <file>`"),
            "{seen}"
        );
        assert!(
            seen.contains("No owner answer is needed (reads only)"),
            "{seen}"
        );
        assert!(seen.contains("waits for no answer"), "{seen}");
        assert!(seen.contains("`yard gh-token --workflows`"), "{seen}");
        assert!(seen.contains("your own clone"), "{seen}");
        for banned in ["git -C", "in the lane", "lane's worktree", "cd "] {
            assert!(!seen.contains(banned), "{banned}: {seen}");
        }
    }

    #[test]
    fn a_kept_head_park_names_yardds_clone_and_the_push() {
        let edits = super::super::super::WorkflowEdits {
            paths: vec![".github/workflows/yard.yml".to_string()],
            permissions: Vec::new(),
            changes: Vec::new(),
        };
        let report = workflow_edit(
            Step::Push,
            &CommitSha("abc".to_string()),
            &edits,
            None,
            "yard/t-1",
            Ok(PathBuf::from("clones/repo")),
            false,
        );
        let seen = &report.seen;
        assert!(seen.contains("refs/yard/parked/yard/t-1"), "{seen}");
        assert!(
            seen.contains(
                "git -C 'clones/repo' push origin 'refs/yard/parked/yard/t-1:refs/heads/yard/t-1'"
            ),
            "{seen}"
        );
        assert!(!seen.contains("yard park bundle"), "{seen}");
    }

    /// A role copies the command: a clone path with a space stays one
    /// argument, and a branch such as `$(id)` is text, not a substitution.
    #[test]
    fn the_push_command_quotes_the_clone_path_and_the_branch() {
        let edits = super::super::super::WorkflowEdits {
            paths: vec![".github/workflows/yard.yml".to_string()],
            permissions: Vec::new(),
            changes: Vec::new(),
        };
        let report = workflow_edit(
            Step::Push,
            &CommitSha("abc".to_string()),
            &edits,
            None,
            "$(id)'x",
            Ok(PathBuf::from("my clones/repo")),
            false,
        );
        let seen = &report.seen;
        assert!(
            seen.contains(
                r"git -C 'my clones/repo' push origin 'refs/yard/parked/$(id)'\''x:refs/heads/$(id)'\''x'"
            ),
            "{seen}"
        );
    }

    /// A new branch GitHub refuses for a workflow only main changed says
    /// so, and does not say the branch edits it (t-1170).
    #[test]
    fn a_branch_behind_main_on_a_workflow_is_not_said_to_edit_it() {
        let edits = super::super::super::WorkflowEdits {
            paths: vec![".github/workflows/app.yml".to_string()],
            permissions: Vec::new(),
            changes: Vec::new(),
        };
        let report = workflow_edit(
            Step::Push,
            &CommitSha("abc".to_string()),
            &edits,
            None,
            "yard/t-1",
            Ok(PathBuf::from("clones/repo")),
            true,
        );
        let seen = &report.seen;
        assert_eq!(report.reason, ParkReason::WorkflowEdit);
        assert!(
            seen.starts_with(
                "GitHub refuses a new branch that is behind main on .github/workflows/app.yml; \
                 the branch does not edit it."
            ),
            "{seen}"
        );
        assert!(!seen.contains(" edits "), "{seen}");
        assert!(seen.contains("refs/yard/parked/yard/t-1"), "{seen}");
    }

    #[test]
    fn a_close_park_names_the_kept_ref_and_the_quoted_push_or_the_bundle_route() {
        let paths = vec![".github/workflows/ci.yml".to_string()];
        let commit = CommitSha("abc".to_string());
        let clone = Path::new("my clones/repo");
        let kept = close_workflow_seen(
            TicketId(7),
            "refs/yard/closed/t-7",
            &commit,
            &paths,
            None,
            Ok((clone, "refs/yard/parked/closed/t-7")),
        );
        assert!(
            kept.contains(
                "git -C 'my clones/repo' push origin \
                 'refs/yard/parked/closed/t-7:refs/yard/closed/t-7'"
            ),
            "{kept}"
        );
        assert!(!kept.contains("yard park bundle"), "{kept}");
        let lost = close_workflow_seen(
            TicketId(7),
            "refs/yard/closed/t-7",
            &commit,
            &paths,
            None,
            Err("never arrived"),
        );
        assert!(lost.contains("yard park bundle t-7"), "{lost}");
        assert!(lost.contains("never arrived"), "{lost}");
    }

    #[test]
    fn shell_quote_keeps_one_argument() {
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(shell_quote("$(id)"), "'$(id)'");
    }
}
