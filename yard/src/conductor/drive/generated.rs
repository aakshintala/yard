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
        let config = self.config();
        let mut groups: Vec<Regenerate> = Vec::new();
        for entry in &config.generated {
            let paths: Vec<String> = files
                .iter()
                .filter(|file| {
                    crate::config::Generated::matching(&config.generated, file)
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
    /// copy, is committed, then each entry's command runs on this host as a
    /// check job and what it writes is committed as "regenerate <glob> after
    /// merging main". The job, state and log returned are the last command's,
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
            self.git.commit(worktree, "merge main into the branch")?;
        }
        let mut last = None;
        for entry in regenerates {
            let spec = JobSpec {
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
                builder: None,
                tier: self.tier(ticket.id, Step::MergeMain)?,
                repair: None,
                conflict: None,
                merge_review: None,
                activation: None,
                docs: String::new(),
                builds: None,
                slot: None,
                command: Some(crate::ports::job_runner::CheckCommand::new(&entry.command)),
                lane: Default::default(),
                token_limit: None,
            };
            let (job, state, result, _) =
                match self.run_job(Step::MergeMain, run, &spec, Some(main), false) {
                    // As a stopped repair job: the worktree goes back to the
                    // head before, and the unpark merges main again.
                    Err(Halt::Park(report))
                        if matches!(
                            report.reason,
                            ParkReason::Environment | ParkReason::Denied
                        ) =>
                    {
                        self.reset_when_saved(worktree, head)?;
                        return Err(Halt::Park(report));
                    }
                    ran => ran?,
                };
            if state == JobState::Failed {
                let why = format!("the regenerate command `{}` failed", entry.command);
                return Ok((job, state, result.log, Some(why)));
            }
            if self.git.changed(worktree)? {
                let message = format!("regenerate {} after merging main", entry.glob);
                self.git.commit(worktree, &message)?;
            }
            last = Some((job, state, result.log, None));
        }
        need(&last, "a generated entry").cloned()
    }
}
