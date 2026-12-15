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
    /// copy, is committed, then the entries' commands run on this host in
    /// order, joined by `&&`, as one check job and what they write is
    /// committed as "regenerate <globs> after merging main". The job, state and log returned are that job's,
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
            command: Some(crate::ports::job_runner::CheckCommand::new(&command)),
            lane: Default::default(),
            token_limit: None,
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
            let message = format!("regenerate {globs} after merging main");
            self.git.commit(worktree, &message)?;
        }
        Ok((job, state, result.log, None))
    }
}
