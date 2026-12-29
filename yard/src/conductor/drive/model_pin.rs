//! A role's pin of a step to one entry of its list (`yard unpark --model`,
//! `docs/design/models.md` section 3).

use super::{Conductor, Event, Facts, Halt, JobKind, JobSpec, ParkReport, RunId, Step};
use crate::conductor::Shape;
use crate::config::Config;
use crate::config::ReviewFamily;
use crate::ports::job_runner::{JobState, QuotaView};
use crate::store::Store;
use crate::types::TicketId;

impl Conductor<'_> {
    /// Fill in what `spec`'s pick reads: the build's family a fix prefers,
    /// the docs, the quota view and the retry chain, the node's model list
    /// and a role's pin on it. A `critical` reading is kept for tickets in
    /// flight: one with no job started yet is launching (models.md
    /// section 3). Out of line to keep `run_job`'s frame under
    /// the stack lint.
    #[inline(never)]
    pub(super) fn fill_pick(
        &self,
        spec: &mut JobSpec,
        step: Step,
        run: RunId,
        node: Option<&str>,
    ) -> Result<(), Halt> {
        let kind = spec.kind;
        // A fix prefers the family of the ticket's build.
        if kind == JobKind::Fix {
            spec.builder = self.store.build_family(spec.ticket)?;
        }
        if kind != JobKind::Check {
            spec.docs = self.docs(spec.ticket, kind)?;
            let view = self.store.quota_view(&self.started().quota())?;
            spec.quota = if !self
                .store
                .jobs(spec.ticket)?
                .iter()
                .any(crate::store::Job::started)
            {
                view.launching()
            } else {
                view
            };
            (spec.quota.tried, spec.quota.same) = self.retry_chain(spec.ticket, run, kind, node)?;
        }
        // Under `prefer_different` the authors' families rank an entry and
        // bar none; a second review arrives with its own ranks set.
        if spec.family_preference.is_none()
            && self.settings().models().review_family == ReviewFamily::PreferDifferent
        {
            spec.family_preference = Some(Box::default());
        }
        // The model list a job node of the pipeline names.
        spec.models = self.node_models(spec, step)?;
        // The pin a role set on that list. The runner takes the pinned
        // entry alone while one of the list's tiers holds it; a pin config
        // no longer lists is no pin there, and the job walks the list.
        let list = spec.models.unwrap_or(kind);
        spec.quota.pin = self.store.model_pin(spec.ticket, list)?.map(Box::new);
        // The entry that gave up on this ticket's build.
        spec.quota.gave_up = self.gave_up_entry(step, spec)?;
        Ok(())
    }
}

/// The role that pinned the step to `model`, when the job picked it on
/// that pin: what `job.model_picked` records as `chosen_by`.
pub(super) fn chosen_by(quota: &QuotaView, model: &str) -> Option<String> {
    let pin = quota.pin.as_ref()?;
    (pin.model == model).then(|| pin.by.clone())
}

/// A quota wait's reasons, naming the pinned entry when a role pinned the
/// step: the job waits for that entry and takes no other (D-185-1).
pub(super) fn pinned_why(quota: &QuotaView, mut out: Vec<String>) -> Vec<String> {
    if let Some(pin) = &quota.pin {
        out.push(format!("{} pinned the step to {}", pin.by, pin.model));
    }
    out
}

/// The step whose list the node `author` names with `models`, for the job
/// the walk stops at when it runs `step`: a `repair` node is looked up by
/// its brief, a `merge` repair has none.
pub(crate) fn node_list(shape: Shape, facts: &Facts, author: &str, step: Step) -> Option<JobKind> {
    use crate::conductor::pipeline::{Brief, NodeType};
    let node = match author {
        "merge" => None,
        "repair" => shape
            .pipeline
            .nodes
            .iter()
            .find(|node| node.kind == NodeType::Job(Brief::Repair)),
        _ => shape.pipeline.job_due(shape, facts, step),
    };
    node.and_then(|node| node.models.as_deref())
        .and_then(crate::conductor::pipeline_load::models_step)
}

/// The job a park stopped, as `yard unpark --model` reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ParkedJob {
    /// The kind of the job: its family rules are its kind's.
    pub(crate) job: JobKind,
    /// The step whose list the job walked, which a node's `models` may
    /// set to another than its kind's. The pin is kept on it.
    pub(crate) list: JobKind,
}

/// The job `report`'s park stopped, and the list it walked. A review parks
/// at the review step whichever of its two jobs failed, and a check repair
/// or a merge repair at the check or merge step, so a park of `job_failed`
/// there is read from the ticket's latest job; any other park, and a park
/// at a step that runs one job, from the step. An error says why the park
/// has no model to move.
pub(crate) fn parked_job(
    store: &Store,
    config: &Config,
    ticket: TicketId,
    report: &ParkReport,
) -> Result<ParkedJob, String> {
    let failed = report.reason == super::ParkReason::JobFailed;
    let latest = || {
        let jobs = store.jobs(ticket).map_err(|error| error.to_string())?;
        Ok::<_, String>(jobs.into_iter().next_back())
    };
    let repairs = matches!(report.step, Step::Check | Step::Command | Step::MergeMain);
    let job = match report.step {
        Step::Diagnose => JobKind::Diagnose,
        Step::Questions => JobKind::Questions,
        Step::Build => JobKind::Build,
        Step::Fix => JobKind::Fix,
        Step::Verify => JobKind::Verify,
        Step::Plan => JobKind::Plan,
        Step::PlanVerify => JobKind::PlanVerify,
        Step::Review => {
            let reviews = [JobKind::Review, JobKind::Behaviour];
            let jobs = store.jobs(ticket).map_err(|error| error.to_string())?;
            let last = jobs.iter().rev().find(|job| reviews.contains(&job.kind));
            match (failed, last) {
                (true, Some(job)) => job.kind,
                _ => JobKind::Review,
            }
        }
        // A repair that failed is the latest job; a check or a merge that
        // failed on its own runs no model.
        _ if failed && repairs => match latest()? {
            Some(job)
                if matches!(job.kind, JobKind::Build | JobKind::Fix)
                    && job.state != Some(JobState::Succeeded) =>
            {
                job.kind
            }
            _ => {
                return Err(format!(
                    "the ticket parked at the {} step, which runs no model",
                    report.step
                ));
            }
        },
        _ => {
            return Err(format!(
                "the ticket parked at the {} step, which runs no model",
                report.step
            ));
        }
    };
    let row = store.ticket(ticket).map_err(|error| error.to_string())?;
    let events = store
        .events(ticket)
        .map_err(|error| error.to_string())?
        .iter()
        .map(Event::from_row)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    let conflict = report.step == Step::MergeMain;
    let repair = repairs && !conflict;
    let author = super::author_name(job, repair, conflict);
    let list = author
        .and_then(|author| {
            node_list(
                config.shape(&row),
                &Facts::fold(&events),
                author,
                report.step,
            )
        })
        .unwrap_or(job);
    Ok(ParkedJob { job, list })
}

/// Why no model may run, `why` as the pick gave it. With a pin and no entry
/// passed over, config no longer lists the pinned entry: the wait names it
/// and what ends it, since nothing else takes its place (D-185-1).
pub(super) fn pin_gone_why(quota: &QuotaView, none_passed: bool, why: String) -> String {
    match (&quota.pin, none_passed) {
        (Some(pin), true) => format!(
            "{} pinned the step to {}, which no tier's list holds now; run yard unpark --model \
             with an entry on the list, or put it back in config",
            pin.by, pin.model
        ),
        _ => why,
    }
}
