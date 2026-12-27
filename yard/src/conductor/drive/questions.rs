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
        let events = self.store.events(ticket.id)?;
        if build_start_head(&events, "questions.start_head").is_none() {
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
        // A split files its slices and closes the ticket, all in
        // one write: the close request moves the position to the
        // close (pipeline.md, "Splitting a big ticket").
        if !split.is_empty() {
            let rows = vec![asked.to_record().map_err(StoreError::Json)?];
            self.store.file_split(
                self.held(ticket.id),
                &rows,
                &split,
                estimate.unwrap_or_default(),
                |slices| {
                    let named: Vec<String> = slices.iter().map(ToString::to_string).collect();
                    let close = Event::CloseRequested {
                        reason: format!("split into {}", named.join(", ")),
                        by: crate::store::YARDD.to_string(),
                    };
                    close.to_record().into_iter().collect()
                },
            )?;
            return Ok(());
        }
        // Questions park the ticket. `questions.done` and the park go
        // in together, so an answer cannot land between them and be
        // parked over. A missing part of the body parks nothing: the
        // filer's note goes in with them.
        let mut events = self.events(ticket.id)?;
        events.push(asked.clone());
        let mut rows = vec![asked.to_record().map_err(StoreError::Json)?];
        let parked = match self.placed_park(ticket, &events) {
            Some(mut report) => {
                rows.push(self.parked_row(&mut report)?);
                Some(report)
            }
            None => None,
        };
        self.store
            .append_held_noting(self.held(ticket.id), &rows, note.as_deref())?;
        match parked {
            Some(report) => Err(Halt::Parked(report)),
            None => Ok(()),
        }
    }
}
