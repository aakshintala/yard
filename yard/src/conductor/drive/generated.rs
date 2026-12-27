//! Generated files in a merge of main (repos.md section 2, `generated`): a
//! conflicted file a repo's `generated` glob matches takes main's copy, and
//! the entry's command writes it again from the merged code.

use super::*;
use crate::ports::job_runner::Regenerate;

impl Conductor<'_> {
    /// The files of `files` a `generated` glob of the repo matches.
    pub(super) fn generated_files(&self, files: &[String]) -> Vec<String> {
        self.regenerates(files)
            .into_iter()
            .flat_map(|entry| entry.paths)
            .collect()
    }

    /// The files of `files` a `generated` glob matches, grouped by the first
    /// entry that matches each, in the entries' order.
    pub(super) fn regenerates(&self, files: &[String]) -> Vec<Regenerate> {
        let generated = self.settings().generated();
        let mut groups: Vec<Regenerate> = Vec::new();
        for entry in &generated {
            let paths: Vec<String> = files
                .iter()
                .filter(|file| {
                    crate::config::Generated::matching(&generated, file)
                        .is_some_and(|first| first == entry)
                })
                .cloned()
                .collect();
            if !paths.is_empty() {
                groups.push(Regenerate {
                    glob: entry.paths.to_string(),
                    paths,
                    command: entry.regenerate.clone(),
                });
            }
        }
        groups
    }

    /// Finish a merge of main whose every conflict was in a generated file,
    /// with no repair job: the merge, its generated files already main's
    /// copy, is committed, then the entries' commands run on this host in
    /// order, joined by `&&`, as one check job and what they write is
    /// committed as "regenerate <globs> after merging main", its body naming
    /// each file it changes that is not main's copy ([`regenerate_message`]).
    /// The job, state and log returned are that job's,
    /// with why it failed; the caller judges the head as it judges a repair
    /// job's. A pass that died after the merge commit runs the commands again
    /// on it. `regenerates` is not empty.
    pub(super) fn regenerate_merge(
        &self,
        ticket: &Ticket,
        run: RunId,
        worktree: &Worktree,
        head: &CommitSha,
        main: &CommitSha,
        regenerates: &[Regenerate],
    ) -> Result<(JobId, JobState, String, Option<String>), Halt> {
        if self.git.current_head(worktree)? == *head {
            // A pass that stopped between recording the conflict and taking
            // main's copy left the files as conflicts: take them again.
            let paths: Vec<String> = regenerates
                .iter()
                .flat_map(|entry| entry.paths.clone())
                .collect();
            self.git.take_main(worktree, &paths)?;
            self.git.commit(worktree, "merge main into the branch")?;
        }
        // One job runs every entry's command in the entries' order, so a
        // restart adopts the job that ran them all, never one command's job
        // for another's.
        let command = regenerates
            .iter()
            .map(|entry| entry.command.as_str())
            .collect::<Vec<_>>()
            .join(" && ");
        let globs = regenerates
            .iter()
            .map(|entry| entry.glob.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let spec = JobSpec {
            edit: false,
            models: None,
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
            token: None,
            ticket: ticket.id,
            ticket_kind: ticket.kind,
            kind: JobKind::Check,
            worktree: worktree.path.clone(),
            brief: String::new(),
            revision: ticket.revision,
            findings: Vec::new(),
            authors: Vec::new(),
            family_preference: None,
            builder: None,
            tier: self.tier(ticket.id, Step::MergeMain, JobKind::Check)?,
            repair: None,
            check_log: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            builds: None,
            slot: None,
            command: Some(crate::ports::job_runner::CheckCommand::new(&command)),
            lane: Default::default(),
            token_limit: None,
            build_only: false,
            failed_first: Vec::new(),
            compare_base: false,
        };
        let (job, state, result, _) =
            match self.run_job(Step::MergeMain, run, &spec, Some(main), false) {
                // As a stopped repair job: the worktree goes back to the
                // head before, and the unpark merges main again.
                Err(Halt::Park(report))
                    if matches!(report.reason, ParkReason::Environment | ParkReason::Denied) =>
                {
                    self.reset_when_saved(worktree, head)?;
                    return Err(Halt::Park(report));
                }
                ran => ran?,
            };
        if state == JobState::Failed {
            let why = format!("the regenerate command `{command}` failed");
            return Ok((job, state, result.log, Some(why)));
        }
        if self.git.changed(worktree)? {
            // Compared with main's copy, not the branch's from before the
            // merge, which was drawn on an older base (D-910-1).
            let differ = self.git.differ_from(worktree, main)?;
            self.git
                .commit(worktree, &regenerate_message(&globs, &differ))?;
        }
        Ok((job, state, result.log, None))
    }
}

/// The regenerate commit's message: "regenerate <globs> after merging main",
/// then the files it changes that differ from main's copy, drawings the
/// branch's code changed, which review must look at (D-910-1).
pub(super) fn regenerate_message(globs: &str, differ: &[String]) -> String {
    let title = format!("regenerate {globs} after merging main");
    if differ.is_empty() {
        return format!("{title}\n\nEvery file it changes is main's copy.");
    }
    let files: Vec<String> = differ.iter().map(|path| format!("- {path}")).collect();
    format!(
        "{title}\n\nThese differ from main's copy: the branch's code draws them.\n{}",
        files.join("\n")
    )
}

#[cfg(test)]
mod tests {
    use super::regenerate_message;

    #[test]
    fn the_message_lists_the_files_that_differ_from_main_after_merging_main() {
        let differ = vec![
            "app/screens/home.txt".to_string(),
            "app/screens/thread.txt".to_string(),
        ];
        assert_eq!(
            regenerate_message("app/screens/*.txt", &differ),
            "regenerate app/screens/*.txt after merging main\n\n\
             These differ from main's copy: the branch's code draws them.\n\
             - app/screens/home.txt\n\
             - app/screens/thread.txt"
        );
        assert_eq!(
            regenerate_message("app/screens/*.txt", &[]),
            "regenerate app/screens/*.txt after merging main\n\n\
             Every file it changes is main's copy."
        );
    }
}
