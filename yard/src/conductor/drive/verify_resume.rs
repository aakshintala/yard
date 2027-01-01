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
            None if names_a_file(word) => word,
            None => continue,
        };
        if !paths.iter().any(|known| known == path) {
            paths.push(path.to_string());
        }
    }
    paths
}

/// Whether an uncited `word` names a file: it reads as one, and its last
/// segment does too, so prose like "and/or" is no file.
fn names_a_file(word: &str) -> bool {
    looks_like_file(word) && looks_like_file(word.rsplit('/').next().unwrap_or(word))
}

/// Whether `path`, as git names it from the repo's root, is the file a
/// finding `named`: the same path, or `path` ends with it at a `/`, since a
/// finding may name it from a crate's root or by its file name alone. A
/// finding's longer path never names a shorter changed one.
fn same_file(path: &str, named: &str) -> bool {
    let named = named.trim_start_matches("./");
    path.strip_suffix(named)
        .is_some_and(|rest| rest.is_empty() || rest.ends_with('/'))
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

/// The transcript size of the session the newest of `runs` ended, oldest
/// first, each a run's size and whether it resumed the session before it: a
/// resumed run adds to it ([`TranscriptSize::after_resume`]), another starts
/// a session of its own.
fn session_size(runs: &[(Option<TranscriptSize>, bool)]) -> Option<TranscriptSize> {
    runs.iter()
        .fold(None, |size, (run, resumed)| match resumed {
            true => TranscriptSize::after_resume(size, *run),
            false => *run,
        })
}

/// Whether the newest start of `job` resumed a session.
fn resumed_pick(events: &[Event], job: JobId) -> bool {
    events
        .iter()
        .rev()
        .find_map(|event| match event {
            Event::JobModelPicked {
                job: id, session, ..
            } if *id == job => Some(session.as_deref() == Some("resumed")),
            _ => None,
        })
        .unwrap_or(false)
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
        let facts = self.recorded_facts(spec.ticket)?;
        let names = ["review.done", "verify.done", "job.model_picked"];
        let events = self.events_named(spec.ticket, &names)?;
        let node = pipeline.verify_node(&facts);
        if node == SECOND_REVIEW {
            return Ok(LanePlan::Fresh(Some("second_review")));
        }
        if self.last_retried_for(spec, SESSION_REFUSED, Some(job))? {
            return Ok(LanePlan::Fresh(Some("refused")));
        }
        let of_node = |event: &Event| match event {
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
        };
        // Every review and verify job of the node, oldest first: the newest
        // is the reviewer, and the ones before it that it resumed in turn
        // make up its session's transcript.
        let chain: Vec<JobId> = events.iter().filter_map(of_node).collect();
        let reviewer = chain.last().copied();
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
        // The session-age rule, as for the lane's session: the transcript
        // size of the reviewer's session, grown by each verify that resumed it.
        let jobs = self.store.jobs(spec.ticket)?;
        let runs: Vec<(Option<TranscriptSize>, bool)> = chain
            .iter()
            .filter_map(|id| jobs.iter().find(|job| job.id == *id))
            .map(|job| {
                let run = TranscriptSize::of_run(
                    job.usage.last_context,
                    job.log
                        .as_deref()
                        .and_then(crate::session_age::transcript_bytes),
                );
                (run, resumed_pick(&events, job.id))
            })
            .collect();
        let size = session_size(&runs);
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
        // A finding that names `other/src/widget.rs` does not name `src/widget.rs`.
        assert!(!same_file("src/widget.rs", "other/src/widget.rs"));
    }

    #[test]
    fn a_resumed_verify_adds_to_the_session_it_resumed() {
        let est = |tokens: u64| TranscriptSize::of_run(None, Some(tokens * 4));
        let size = session_size(&[(est(90_000), false), (est(20_000), true)]).unwrap();
        assert_eq!(size.tokens, 110_000);
        // A third round counts both, and a fresh verify starts over.
        let runs = [
            (est(90_000), false),
            (est(20_000), true),
            (est(5_000), true),
        ];
        assert_eq!(session_size(&runs).unwrap().tokens, 115_000);
        let runs = [(est(90_000), false), (est(20_000), false)];
        assert_eq!(session_size(&runs).unwrap().tokens, 20_000);
        // A reported context is the whole transcript.
        let reported = TranscriptSize::of_run(Some(130_000), Some(4));
        let runs = [(est(90_000), false), (reported, true)];
        assert_eq!(session_size(&runs).unwrap().tokens, 130_000);
    }

    #[test]
    fn prose_with_a_slash_names_no_file() {
        let fix = lines(&[("src/widget.rs", 5, 1)]);
        let findings = ["A widget that is full and/or empty drops items."];
        assert!(named_files(findings[0]).is_empty());
        assert_eq!(fix_outgrows(&fix, &findings), None);
        // With another finding that names a file, the fix must stay in it.
        let findings = ["src/list.rs:3: and/or is mishandled"];
        assert_eq!(named_files(findings[0]), vec!["src/list.rs"]);
        assert_eq!(fix_outgrows(&fix, &findings), Some("fix_files"));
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
