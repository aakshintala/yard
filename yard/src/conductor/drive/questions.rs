//! The questions step: record the job's questions and park atomically, or
//! file its proposed slices and close the parent ticket.

use super::*;

impl Conductor<'_> {
    /// Keep the questions job and its result out of the dispatcher's stack frame.
    pub(super) fn questions_step(&self, at: StepRun<'_>, brief: String) -> Result<(), Halt> {
        let StepRun {
            step,
            ticket,
            facts,
            ..
        } = at;
        let worktree = need(&facts.worktree, "a worktree")?;
        if build_start_head(self.store, ticket.id, "questions.start_head")?.is_none() {
            let head = self.git.current_head(worktree)?;
            self.append(
                ticket.id,
                &Event::Other {
                    name: "questions.start_head".to_string(),
                    payload: json!({"head": head}),
                },
            )?;
        }
        let (job, result) =
            self.step_job(at, JobKind::Questions, worktree, brief, Vec::new(), None)?;
        let JobOutput::Questions {
            questions,
            description,
            warning,
            estimate,
            split,
        } = result.output
        else {
            return Err(unusable(step, JobKind::Questions, result));
        };
        let note = missing_parts_note(ticket, description, self.settings().title_max());
        let asked = Event::QuestionsAsked {
            job,
            questions,
            description,
            warning,
            node: self.job_node(ticket, facts, step, Brief::Questions),
        };
        // Prepare the park, but write it only if the result is still current.
        // The store also fences split filing and the missing-description note.
        let mut rows = vec![asked.to_record().map_err(StoreError::Json)?];
        let parked = if split.is_empty() {
            match self.placed_park(ticket, &asked)? {
                Some(mut report) => {
                    rows.push(self.parked_row(&mut report)?);
                    Some(report)
                }
                None => None,
            }
        } else {
            None
        };
        let accepted = self.store.finish_questions(
            self.held(ticket.id),
            job,
            &rows,
            note.as_deref(),
            (&split, estimate.unwrap_or_default()),
            |slices| {
                let named: Vec<String> = slices.iter().map(ToString::to_string).collect();
                let close = Event::CloseRequested {
                    reason: format!("split into {}", named.join(", ")),
                    by: crate::store::YARDD.to_string(),
                };
                close.to_record().into_iter().collect()
            },
        )?;
        if !accepted {
            return Err(Halt::Superseded);
        }
        match parked {
            Some(report) => Err(Halt::Parked(report)),
            None => Ok(()),
        }
    }
}
