//! Whether a fix's verify resumes the session of the reviewer that raised
//! the findings it judges, and what that session is sent
//! (`docs/design/pipeline.md`, section 4, "Reviewers"). Edited for those
//! rules only: the pick that applies them is in `pick.rs`.

use super::*;
use crate::conductor::event::default_review_node;
use crate::conductor::pipeline::SECOND_REVIEW;
use crate::ports::git::FileLines;
use crate::session_age::TranscriptSize;

/// The most lines, added and deleted together, a fix may change for its
/// verify to resume the reviewer: past it the fix is a new change to read
/// whole, and a fresh verify re-reviews it.
pub(super) const RESUME_MAX_FIX_LINES: u32 = 200;

/// Why the verify of a fix that changed `lines` re-reviews fresh instead of
/// resuming the reviewer whose open findings are `findings` (their text),
/// as `job.model_picked` records it: `fix_size` past
/// [`RESUME_MAX_FIX_LINES`], `fix_files` when the fix changed a file none of
/// them names. A finding that names no file counts as naming every file
/// (D-1086-1), so while one is open only the size can send it fresh.
/// `None`: the fix fits, and the reviewer may be resumed.
pub(super) fn fix_outgrows(lines: &[FileLines], findings: &[&str]) -> Option<&'static str> {
    let changed: u32 = lines.iter().map(|file| file.added + file.deleted).sum();
    if changed > RESUME_MAX_FIX_LINES {
        return Some("fix_size");
    }
    let named: Vec<Vec<String>> = findings.iter().map(|text| named_files(text)).collect();
    if named.iter().any(Vec::is_empty) {
        return None;
    }
    let all: Vec<&String> = named.iter().flatten().collect();
    let known = |path: &str| all.iter().any(|named| same_file(path, named));
    match lines.iter().all(|file| known(&file.path)) {
        true => None,
        false => Some("fix_files"),
    }
}

/// The files a finding's text names: each word that cites `<path>:<line>`,
/// or reads as a path or a file name, as the conductor reads a citation
/// (`filing::citation`), every one of them rather than the first.
fn named_files(text: &str) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();
    // A backtick ends a word too: "`src/a.rs`'s" names `src/a.rs`.
    for word in text.split(|c: char| c.is_whitespace() || c == '`') {
        let word = word
            .trim_matches(|c: char| "`'\"()[]{},;".contains(c))
            .trim_end_matches(['.', ':']);
        let path = match path_line(word) {
            Some((path, _)) => path.trim_matches('`'),
            None if looks_like_file(word) => word,
            None => continue,
        };
        if !paths.iter().any(|known| known == path) {
            paths.push(path.to_string());
        }
    }
    paths
}

/// Whether `path`, as git names it from the repo's root, is the file a
/// finding `named`: the same path, or one ends the other at a `/`, since a
/// finding may name it from a crate's root or by its file name alone.
fn same_file(path: &str, named: &str) -> bool {
    let named = named.trim_start_matches("./");
    let ends = |long: &str, short: &str| {
        long.strip_suffix(short)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('/'))
    };
    ends(path, named) || ends(named, path)
}

/// What a resumed verify is sent in place of the ticket: the ask, then the
/// verify brief from the author's claims on, which holds the fix's diff,
/// the fix's claim per finding and the notes on them. The reviewer read the
/// ticket, the docs and the change already.
pub(super) fn verify_news(brief: &str) -> String {
    let from = ["## The author's claims\n", "## Fix diff\n"]
        .iter()
        .find_map(|heading| brief.find(heading))
        .unwrap_or(0);
    format!(
        "A fix ran since you read this change. Check each finding below, and review this \
         diff itself for new problems.\n\n{}",
        brief[from..].trim()
    )
}

impl Conductor<'_> {
    /// Which session the verify `job` of `spec` runs in on `model`: the
    /// session of the reviewer that raised the findings it judges, resumed,
    /// when the session-age rule allows it and the fix fits
    /// ([`fix_outgrows`]); otherwise a fresh one, and why. The reviewer is
    /// the newest review or verify job of the `review` node the verify is
    /// the job of, so a verify that resumed it is resumed in turn. A
    /// second review, by another family, always re-reviews fresh; so does
    /// the retry of a verify whose resume the harness refused.
    pub(super) fn verify_plan(
        &self,
        spec: &JobSpec,
        job: JobId,
        pipeline: &Pipeline,
        model: Option<&str>,
    ) -> Result<LanePlan, Halt> {
        let events = self.events(spec.ticket)?;
        let facts = Facts::fold(&events);
        let node = pipeline.verify_node(&facts);
        if node == SECOND_REVIEW {
            return Ok(LanePlan::Fresh(Some("second_review")));
        }
        if self.last_retried_for(spec, SESSION_REFUSED, Some(job))? {
            return Ok(LanePlan::Fresh(Some("refused")));
        }
        let reviewer = events.iter().rev().find_map(|event| match event {
            Event::Reviewed {
                job,
                kind,
                node: raised,
                ..
            } if raised.as_deref().unwrap_or(default_review_node(*kind)) == node => Some(*job),
            Event::Verified {
                job, node: raised, ..
            } if raised.as_deref().unwrap_or("code_review") == node => Some(*job),
            _ => None,
        });
        let Some(reviewer) = reviewer else {
            return Ok(LanePlan::Fresh(Some("no_reviewer")));
        };
        let (Some(worktree), Some(base), Some(head)) =
            (&facts.worktree, &facts.fix_base, &facts.head)
        else {
            return Ok(LanePlan::Fresh(Some("no_fix")));
        };
        // Only the findings of the reviewer resumed count: a file another
        // reviewer raised is new to it (D-1086-1). A finding raised before
        // nodes were recorded counts as any reviewer's.
        let raised = |id: &FindingId| {
            facts
                .raised_under
                .iter()
                .find(|(_, known)| known == id)
                .is_none_or(|(by, _)| by == node)
        };
        let findings: Vec<String> = self
            .store
            .open_findings(spec.ticket)?
            .into_iter()
            .filter(|finding| raised(&finding.id))
            .map(|finding| finding.body)
            .collect();
        let lines = match self.git.lines_between(worktree, base, head) {
            Ok(lines) => lines,
            Err(error) => {
                eprintln!(
                    "yardd: {}: the fix's lines since {base} could not be read, its verify \
                     re-reviews fresh: {error}",
                    spec.ticket
                );
                return Ok(LanePlan::Fresh(Some("fix_unread")));
            }
        };
        let texts: Vec<&str> = findings.iter().map(String::as_str).collect();
        if let Some(why) = fix_outgrows(&lines, &texts) {
            return Ok(LanePlan::Fresh(Some(why)));
        }
        let Some(from) = self
            .store
            .jobs(spec.ticket)?
            .into_iter()
            .find(|job| job.id == reviewer)
        else {
            return Ok(LanePlan::Fresh(Some("no_reviewer")));
        };
        let Some(handle) = from.handle.clone() else {
            return Ok(LanePlan::Fresh(Some("refused")));
        };
        // The session-age rule, as for the lane's session: the reviewer's
        // transcript size is estimated from its run's output.
        let size = from
            .log
            .as_deref()
            .and_then(crate::session_age::transcript_bytes)
            .and_then(|bytes| TranscriptSize::of_run(None, Some(bytes)));
        let verdict = self.turn_age(from.model.as_deref(), from.ended_at, size, model);
        if let crate::session_age::Verdict::Fresh(_) = verdict {
            return Ok(LanePlan::Fresh(verdict.why()));
        }
        let from_job = JobHandle(handle.clone());
        if model.is_some_and(|model| !self.jobs.same_harness(&from_job, model)) {
            return Ok(LanePlan::Fresh(Some("harness")));
        }
        if !self.jobs.can_resume(&from_job) {
            return Ok(LanePlan::Fresh(Some("refused")));
        }
        if verdict == crate::session_age::Verdict::Handoff {
            return Ok(LanePlan::Fresh(Some("size")));
        }
        Ok(LanePlan::Resume(handle))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(files: &[(&str, u32, u32)]) -> Vec<FileLines> {
        files
            .iter()
            .map(|(path, added, deleted)| FileLines {
                path: path.to_string(),
                added: *added,
                deleted: *deleted,
            })
            .collect()
    }

    #[test]
    fn a_fix_of_fifty_lines_in_the_findings_files_fits() {
        let fix = lines(&[
            ("yard/src/widget.rs", 30, 10),
            ("yard/tests/widget.rs", 10, 0),
        ]);
        let findings = [
            "src/widget.rs:40: a full widget drops its last item",
            "No test covers `tests/widget.rs`'s empty case.",
        ];
        assert_eq!(fix_outgrows(&fix, &findings), None);
    }

    #[test]
    fn a_fix_of_more_than_two_hundred_lines_outgrows_it() {
        let fix = lines(&[("src/widget.rs", 200, 50)]);
        let findings = ["src/widget.rs:40: a full widget drops its last item"];
        assert_eq!(fix_outgrows(&fix, &findings), Some("fix_size"));
        // Two hundred exactly still fits.
        let fix = lines(&[("src/widget.rs", 150, 50)]);
        assert_eq!(fix_outgrows(&fix, &findings), None);
    }

    #[test]
    fn a_fix_that_touches_a_file_no_finding_names_outgrows_it() {
        let fix = lines(&[("src/widget.rs", 5, 1), ("src/list.rs", 2, 0)]);
        let findings = ["src/widget.rs:40: a full widget drops its last item"];
        assert_eq!(fix_outgrows(&fix, &findings), Some("fix_files"));
    }

    #[test]
    fn a_finding_that_names_no_file_names_every_file_but_not_past_the_size() {
        let fix = lines(&[("src/widget.rs", 5, 1), ("tests/list.rs", 40, 0)]);
        let findings = [
            "src/widget.rs:40: a full widget drops its last item",
            "Nothing tests what a full widget does.",
        ];
        assert_eq!(fix_outgrows(&fix, &findings), None);
        let fix = lines(&[("tests/list.rs", 201, 0)]);
        assert_eq!(fix_outgrows(&fix, &findings), Some("fix_size"));
    }

    #[test]
    fn a_fix_with_no_finding_of_the_reviewer_touching_a_file_outgrows_it() {
        let fix = lines(&[("src/widget.rs", 1, 1)]);
        assert_eq!(fix_outgrows(&fix, &[]), Some("fix_files"));
        assert_eq!(fix_outgrows(&[], &[]), None);
    }

    #[test]
    fn a_file_is_named_by_its_path_from_any_root_or_its_name() {
        assert!(same_file("yard/src/widget.rs", "src/widget.rs"));
        assert!(same_file("yard/src/widget.rs", "widget.rs"));
        assert!(same_file("src/widget.rs", "./src/widget.rs"));
        assert!(!same_file("yard/src/big_widget.rs", "widget.rs"));
        assert!(!same_file("src/list.rs", "src/widget.rs"));
    }

    #[test]
    fn the_news_holds_the_ask_and_the_brief_from_the_claims_on() {
        let brief = "The ticket.\n\n## The author's claims\n\nIt works.\n\n## Fix diff\n\n\
                     `git diff a..b`\n\n## Fix report\n\n- F-1: fixed";
        let news = verify_news(brief);
        assert!(
            news.starts_with("A fix ran since you read this change."),
            "{news}"
        );
        assert!(
            news.contains("review this diff itself for new problems"),
            "{news}"
        );
        assert!(news.contains("## The author's claims"), "{news}");
        assert!(news.contains("- F-1: fixed"), "{news}");
        assert!(!news.contains("The ticket."), "{news}");
    }
}
