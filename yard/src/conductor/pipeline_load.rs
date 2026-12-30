//! Configured pipeline selection, model-family checks and open-ticket checks.
//! Pure schema/loading/validation live below storage in values; old paths remain.

use super::pipeline::{Brief, Node, NodeType, Pipeline};
pub use crate::values::pipeline_load::*;
use crate::values::ticket::TicketKind;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

/// `[repos.<name>] pipeline`: one pipeline for every kind, or one per kind
/// (`{ task = "default", bug = "default", sweep = "sweep" }`). A kind not
/// named runs `default`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum PipelineSetting {
    One(String),
    ByKind(BTreeMap<String, String>),
}

impl PipelineSetting {
    /// The pipeline's name for a ticket of `kind`.
    pub(crate) fn name(&self, kind: TicketKind) -> &str {
        match self {
            PipelineSetting::One(name) => name,
            PipelineSetting::ByKind(names) => {
                names.get(kind_word(kind)).map_or("default", String::as_str)
            }
        }
    }

    /// Each name it gives, with the key that gives it.
    fn names(&self) -> Vec<(String, &str)> {
        match self {
            PipelineSetting::One(name) => vec![("pipeline".to_string(), name.as_str())],
            PipelineSetting::ByKind(names) => names
                .iter()
                .map(|(kind, name)| (format!("pipeline.{kind}"), name.as_str()))
                .collect(),
        }
    }
}

fn kind_word(kind: TicketKind) -> &'static str {
    match kind {
        TicketKind::Task => "task",
        TicketKind::Bug => "bug",
        TicketKind::Sweep => "sweep",
    }
}

/// Config-dependent pipeline operations stay in the assembled application.
pub trait LoadedConfig {
    fn plan_family_refusals(&self, models: &crate::config::Models) -> Vec<String>;
    fn for_kind(&self, setting: Option<&PipelineSetting>, kind: TicketKind) -> &'static Pipeline;
    fn refuse_choice(&self, repo: &str, setting: &PipelineSetting) -> Vec<String>;
}

impl LoadedConfig for Loaded {
    /// Each pipeline's `plan_verify` whose list, at some tier, holds no
    /// entry of another family than one the `plan` node's list can pick: a
    /// plan of that family could be checked by its own family alone
    /// (models.md section 1, D-1431-1). The pick passes the planner's
    /// family over (section 3), so such an entry may sit anywhere. A node's
    /// list is the `[models]` step its `models` names, else the build list
    /// for a plan and the verify list for a plan verify.
    fn plan_family_refusals(&self, models: &crate::config::Models) -> Vec<String> {
        if models.review_family == crate::config::ReviewFamily::PreferDifferent {
            return Vec::new();
        }
        use crate::ports::job_runner::JobKind;
        use crate::types::Tier;
        let list = |node: &Node, kind: JobKind| {
            let kind = node.models.as_deref().and_then(models_step).unwrap_or(kind);
            models.of(kind)
        };
        let mut faults = Vec::new();
        for (name, pipeline) in &self.pipelines {
            let find = |brief| {
                pipeline
                    .nodes
                    .iter()
                    .find(|node| node.kind == NodeType::Job(brief))
            };
            let (Some(plan), Some(verify)) = (find(Brief::Plan), find(Brief::PlanVerify)) else {
                continue;
            };
            let (Some(planners), Some(verifiers)) =
                (list(plan, JobKind::Plan), list(verify, JobKind::PlanVerify))
            else {
                continue;
            };
            let families: BTreeSet<&str> = Tier::ALL
                .iter()
                .flat_map(|tier| planners.get(*tier))
                .map(|entry| entry.family.as_str())
                .collect();
            for tier in Tier::ALL {
                let entries = verifiers.get(tier);
                for family in &families {
                    if entries.iter().all(|entry| entry.family == *family) {
                        faults.push(format!(
                            "[pipeline.{name}.{}] at tier {tier}: the list has no entry of a \
                             family other than {family}, which the {} node's list can pick",
                            verify.name, plan.name
                        ));
                    }
                }
            }
        }
        faults
    }

    /// The pipeline a ticket of `kind` runs in a repo whose `[repos.<name>]
    /// pipeline` is `setting`.
    fn for_kind(&self, setting: Option<&PipelineSetting>, kind: TicketKind) -> &'static Pipeline {
        let name = setting.map_or("default", |setting| setting.name(kind));
        self.get(name).unwrap_or_else(Pipeline::default_pipeline)
    }

    /// Each repo's choice refused: a name that is no pipeline, a kind that
    /// is none.
    fn refuse_choice(&self, repo: &str, setting: &PipelineSetting) -> Vec<String> {
        let mut faults = Vec::new();
        if let PipelineSetting::ByKind(names) = setting {
            for kind in names.keys() {
                if !["task", "bug", "sweep"].contains(&kind.as_str()) {
                    faults.push(format!(
                        "[repos.{repo:?}] pipeline: {kind:?} is not a ticket kind (task, bug, sweep)"
                    ));
                }
            }
        }
        for (key, name) in setting.names() {
            if self.get(name).is_none() {
                faults.push(format!(
                    "[repos.{repo:?}] {key} = {name:?}: no [pipeline.{name}] is configured"
                ));
            }
        }
        faults
    }
}

/// One repo's pipelines: what config loaded and the repo's choice.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RepoPipelines {
    pub loaded: Loaded,
    pub setting: Option<PipelineSetting>,
}

impl RepoPipelines {
    /// The pipeline a ticket of `kind` runs.
    pub(crate) fn for_kind(&self, kind: TicketKind) -> &'static Pipeline {
        self.loaded.for_kind(self.setting.as_ref(), kind)
    }
}

/// Each repo's `pipeline` in `text`, a config file: what `yard pipeline
/// check --against-open` judges the open tickets by where the file gives it.
pub(crate) fn repo_settings(text: &str) -> Result<BTreeMap<String, PipelineSetting>, Vec<String>> {
    #[derive(Deserialize)]
    struct Repo {
        #[serde(default)]
        pipeline: Option<PipelineSetting>,
    }
    #[derive(Deserialize)]
    struct Repos {
        #[serde(default)]
        repos: BTreeMap<String, Repo>,
    }
    let repos: Repos = toml::from_str(text).map_err(|error| vec![error.to_string()])?;
    Ok(repos
        .repos
        .into_iter()
        .filter_map(|(name, repo)| Some((name, repo.pipeline?)))
        .collect())
}

/// An open ticket a pipeline change would park `pipeline_changed`: its last
/// node done is not in the pipeline it would run.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct WouldPark {
    pub(crate) ticket: crate::types::TicketId,
    pub(crate) repo: String,
    pub(crate) pipeline: String,
    pub(crate) node: String,
}

/// Every open ticket of `store` that would park `pipeline_changed` on the
/// pipeline `pipeline_of` gives it, by id.
pub(crate) fn would_park(
    store: &crate::store::Store,
    pipeline_of: &dyn Fn(&crate::store::Ticket) -> &'static Pipeline,
) -> Result<Vec<WouldPark>, crate::store::StoreError> {
    let mut parks = Vec::new();
    for ticket in store.list_tickets()? {
        if ticket.state == crate::store::TicketState::Closed {
            continue;
        }
        // A row that does not parse is that ticket's error, not the store's:
        // it is logged and the scan goes on, so one bad ticket does not stop
        // `yardd` starting. The ticket's own pass reads its record strictly,
        // fails, and parks by the error streak (t-1090).
        let events = match super::event_read::strict(&store.events(ticket.id)?) {
            Ok(events) => events,
            Err(error) => {
                eprintln!(
                    "yardd: {} not checked for a pipeline park: {error}",
                    ticket.id
                );
                continue;
            }
        };
        let facts = super::Facts::fold(&events);
        if facts.finished || facts.merged {
            continue;
        }
        let pipeline = pipeline_of(&ticket);
        if let Some(node) = pipeline.gone(&facts) {
            parks.push(WouldPark {
                ticket: ticket.id,
                repo: ticket.repo.clone(),
                pipeline: pipeline.name.clone(),
                node,
            });
        }
    }
    Ok(parks)
}

impl WouldPark {
    /// One line: the ticket, the node gone and the pipeline.
    pub(crate) fn line(&self) -> String {
        format!(
            "{} ({}): its last node {} is not in pipeline {}",
            self.ticket, self.repo, self.node, self.pipeline
        )
    }
}

#[cfg(test)]
pub(crate) mod plan;
#[cfg(test)]
mod yard;
#[cfg(test)]
pub(crate) use crate::values::pipeline_load::fixtures as tests;
#[cfg(test)]
mod configured_tests {
    use super::tests::DEFAULT;
    use super::tests::has;
    use super::*;
    /// An unparseable event on one ticket does not stop the scan of the
    /// others (t-1090).
    #[test]
    fn would_park_goes_on_past_an_unparseable_event() {
        let (store, _clock) = crate::store::testing::store();
        let ticket = crate::store::testing::ticket(&store, "bad row", &[]);
        store
            .append_event(ticket.id, "claim.done", &serde_json::json!({"bogus": 1}))
            .unwrap();
        let rows = store.events(ticket.id).unwrap();
        assert!(crate::conductor::Event::from_row(rows.last().unwrap()).is_err());
        let result = would_park(&store, &|_| Pipeline::default_pipeline());
        assert_eq!(result.unwrap(), Vec::new());
    }

    /// A loaded pipeline with a label gate, on tickets from the store as
    /// the dispatcher reads them: the labelled one stops at the gated node,
    /// the unlabelled one passes it (t-1150).
    #[test]
    fn a_loaded_label_gate_sends_a_labelled_ticket_to_its_node_and_not_another() {
        use crate::conductor::event::Event;
        use crate::conductor::{Facts, Position, Shape, Step, place};
        use crate::store::{Moved, testing};
        let text = DEFAULT.replace(
            "when = \"diagnose_first\"",
            "when = { label = \"t-1150-needs-plan\" }",
        );
        let pipeline = load(&text).unwrap().get("p").unwrap();
        let (store, _clock) = testing::store();
        let new = testing::new_ticket("planned", &[]);
        let labelled = store
            .new_ticket_moved(
                &new,
                &Moved {
                    labels: vec!["other".to_string(), "t-1150-needs-plan".to_string()],
                    ..Moved::default()
                },
            )
            .unwrap();
        let plain = testing::ticket(&store, "plain", &[]);
        let events = vec![
            Event::Claimed {
                holder: "lane-a".to_string(),
                worktree: crate::ports::git::Worktree {
                    path: "worktrees/t-1".into(),
                    branch: "yard/t-1".to_string(),
                },
            },
            Event::QuestionsAsked {
                job: crate::types::JobId(9),
                questions: Vec::new(),
                description: Default::default(),
                warning: None,
                node: None,
            },
        ];
        let facts = Facts::fold(&events);
        let at = |ticket| place(Shape::from(&ticket).on(pipeline), &facts, None).position;
        assert_eq!(at(labelled), Position::Run(Step::Diagnose));
        assert_eq!(at(plain), Position::Run(Step::Build));
    }

    #[test]
    fn a_repo_s_pipeline_is_one_name_or_one_per_kind() {
        let loaded = load(DEFAULT).unwrap();
        let one = PipelineSetting::One("p".to_string());
        assert_eq!(loaded.for_kind(Some(&one), TicketKind::Bug).name, "p");
        let by_kind =
            PipelineSetting::ByKind(BTreeMap::from([("bug".to_string(), "p".to_string())]));
        assert_eq!(loaded.for_kind(Some(&by_kind), TicketKind::Bug).name, "p");
        assert_eq!(
            loaded.for_kind(Some(&by_kind), TicketKind::Task).name,
            "default"
        );
        assert_eq!(loaded.for_kind(None, TicketKind::Task).name, "default");
        let unknown = PipelineSetting::One("q".to_string());
        has(
            &loaded.refuse_choice("o/r", &unknown),
            "no [pipeline.q] is configured",
        );
    }
}
