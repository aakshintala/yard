//! `[pipeline.<name>]` and `[forms.<name>]` from config, with every refusal
//! of `docs/design/pipeline.md`, section 1: the load refuses a pipeline
//! unless, on every path into a merge, each review's `approved` and a
//! wait_ci's `pass` come after the last job node.
//!
//! Edit it for: `[pipeline.<name>]` and `[forms.<name>]` from config, with
//! every load refusal of pipeline.md section 1; `[repos.<name>] pipeline`.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use super::pipeline::{Brief, Command, FIX_CI_NODE, Node, NodeType, Pipeline, Session, When};
use super::rounds::Limit;
use super::step::ParkReason;
use crate::store::{ReviewKind, TicketKind};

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

/// One field of a `[forms.<name>]`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormField {
    #[serde(default)]
    pub(crate) required: bool,
    #[serde(default)]
    pub(crate) max_lines: Option<usize>,
    #[serde(default)]
    pub(crate) max_bytes: Option<usize>,
    /// Who reads it: `pr`, `reviewer`, `author`, `role`.
    #[serde(default)]
    pub(crate) readers: Vec<String>,
}

/// A `[forms.<name>]`: its fields by name.
pub(crate) type FormSpec = BTreeMap<String, FormField>;

/// The shipped forms' names: a `[forms]` table may not take one.
const SHIPPED_FORMS: &[&str] = &[
    "build",
    "fix",
    "repair",
    "diagnose",
    "plan",
    "plan-verify",
    "questions",
    "merge",
    "review",
    "verify",
];

const READERS: &[&str] = &["pr", "reviewer", "author", "role"];

/// The pipelines and forms a config gives, checked.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Loaded {
    /// By name. `default` here replaces the built-in.
    pub pipelines: BTreeMap<String, &'static Pipeline>,
    pub forms: BTreeMap<String, FormSpec>,
}

impl Loaded {
    /// Each pipeline's `plan_verify` whose list, at some tier, holds no
    /// entry of another family than one the `plan` node's list can pick: a
    /// plan of that family could be checked by its own family alone
    /// (models.md section 1, D-1431-1). The pick passes the planner's
    /// family over (section 3), so such an entry may sit anywhere. A node's
    /// list is the `[models]` step its `models` names, else the build list
    /// for a plan and the verify list for a plan verify.
    pub(crate) fn plan_family_refusals(&self, models: &crate::config::Models) -> Vec<String> {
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

    /// The pipeline named `name`: a configured one, else the built-in
    /// `default`; `None` for a name config does not give.
    pub fn get(&self, name: &str) -> Option<&'static Pipeline> {
        match self.pipelines.get(name) {
            Some(pipeline) => Some(*pipeline),
            None if name == "default" => Some(Pipeline::default_pipeline()),
            None => None,
        }
    }

    /// The pipeline a ticket of `kind` runs in a repo whose `[repos.<name>]
    /// pipeline` is `setting`.
    pub(crate) fn for_kind(
        &self,
        setting: Option<&PipelineSetting>,
        kind: TicketKind,
    ) -> &'static Pipeline {
        let name = setting.map_or("default", |setting| setting.name(kind));
        self.get(name).unwrap_or_else(Pipeline::default_pipeline)
    }

    /// Each repo's choice refused: a name that is no pipeline, a kind that
    /// is none.
    pub(crate) fn refuse_choice(&self, repo: &str, setting: &PipelineSetting) -> Vec<String> {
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

/// The tables of a config text this module reads; every other key is left
/// to the config's own load.
#[derive(Deserialize)]
struct Tables {
    #[serde(default)]
    pipeline: BTreeMap<String, BTreeMap<toml::Spanned<String>, toml::Value>>,
    #[serde(default)]
    forms: BTreeMap<String, toml::Value>,
}

/// Read and check every `[pipeline.<name>]` and `[forms.<name>]` of `text`,
/// a config file or a file holding only those tables: the loaded ones, or
/// one line per refusal.
pub fn load(text: &str) -> Result<Loaded, Vec<String>> {
    let tables: Tables = toml::from_str(text).map_err(|error| vec![error.to_string()])?;
    let mut faults = Vec::new();
    let mut forms = BTreeMap::new();
    for (name, value) in tables.forms {
        match form(&name, value) {
            Ok(spec) => {
                forms.insert(name, spec);
            }
            Err(mut refused) => faults.append(&mut refused),
        }
    }
    let mut pipelines = BTreeMap::new();
    for (name, table) in tables.pipeline {
        let mut keys: Vec<_> = table.into_iter().collect();
        keys.sort_by_key(|(key, _)| key.span().start);
        let keys = keys
            .into_iter()
            .map(|(key, value)| (key.into_inner(), value))
            .collect();
        match pipeline(&name, keys, &forms) {
            Ok(pipeline) => {
                pipelines.insert(name, Pipeline::keep(pipeline));
            }
            Err(mut refused) => faults.append(&mut refused),
        }
    }
    match faults.is_empty() {
        true => Ok(Loaded { pipelines, forms }),
        false => Err(faults),
    }
}

fn form(name: &str, value: toml::Value) -> Result<FormSpec, Vec<String>> {
    let at = format!("[forms.{name}]");
    if SHIPPED_FORMS.contains(&name) {
        return Err(vec![format!(
            "{at}: {name} is a shipped form; name a new form"
        )]);
    }
    let spec: FormSpec = value
        .try_into()
        .map_err(|error: toml::de::Error| vec![format!("{at}: {}", error.message())])?;
    let mut faults = Vec::new();
    if spec.is_empty() {
        faults.push(format!("{at}: a form has at least one field"));
    }
    for (field, settings) in &spec {
        if settings.max_lines == Some(0) || settings.max_bytes == Some(0) {
            faults.push(format!("{at} {field}: a limit of 0 takes nothing"));
        }
        if settings.readers.is_empty() {
            faults.push(format!(
                "{at} {field}: name its readers, of {}",
                READERS.join(", ")
            ));
        }
        for reader in &settings.readers {
            if !READERS.contains(&reader.as_str()) {
                faults.push(format!(
                    "{at} {field}: reader {reader:?} is not one of {}",
                    READERS.join(", ")
                ));
            }
        }
    }
    match faults.is_empty() {
        true => Ok(spec),
        false => Err(faults),
    }
}

/// The settings of a pipeline beside its nodes.
const SETTINGS: &[&str] = &["unreviewed", "rounds_node"];

/// `[pipeline.<name>]`, its keys in file order: built, then checked.
fn pipeline(
    name: &str,
    keys: Vec<(String, toml::Value)>,
    forms: &BTreeMap<String, FormSpec>,
) -> Result<Pipeline, Vec<String>> {
    let mut faults = Vec::new();
    let mut built = Pipeline {
        name: name.to_string(),
        nodes: Vec::new(),
        rounds_node: None,
        unreviewed: false,
    };
    for (key, value) in keys {
        let at = format!("[pipeline.{name}]");
        match (key.as_str(), value) {
            ("unreviewed", toml::Value::Boolean(set)) => built.unreviewed = set,
            ("rounds_node", toml::Value::String(node)) => built.rounds_node = Some(node),
            (setting, _) if SETTINGS.contains(&setting) => {
                faults.push(format!(
                    "{at} {setting}: not a {}",
                    match setting {
                        "unreviewed" => "true or false",
                        _ => "node's name",
                    }
                ));
            }
            (_, toml::Value::Table(table)) => {
                if let Some(node) = node(name, &key, table, &mut faults) {
                    built.nodes.push(node);
                }
            }
            (other, _) => faults.push(format!(
                "{at} {other}: not a setting ({}) and not a node's table",
                SETTINGS.join(", ")
            )),
        }
    }
    if faults.is_empty() {
        faults = refusals(&built, forms);
    }
    match faults.is_empty() {
        true => Ok(built),
        false => Err(faults),
    }
}

/// The keys each type of node takes beside its edges.
fn keys_of(kind: &str) -> &'static [&'static str] {
    match kind {
        "job" => &[
            "type",
            "brief",
            "models",
            "form",
            "session",
            "limit",
            "when",
            "compact_window_tokens",
        ],
        "review" => &["type", "kind", "brief", "limit", "when"],
        "command" => &["type", "run", "timeout_secs", "receipt", "session", "limit"],
        "park" => &["type", "reason", "when"],
        "group" => &["type", "members"],
        _ => &["type", "session", "limit"],
    }
}

/// The step of `[models]` a `models` setting names.
pub(crate) fn models_step(name: &str) -> Option<crate::ports::job_runner::JobKind> {
    use crate::ports::job_runner::JobKind;
    Some(match name {
        "diagnose" => JobKind::Diagnose,
        "build" => JobKind::Build,
        "review" => JobKind::Review,
        "behaviour" => JobKind::Behaviour,
        "questions" => JobKind::Questions,
        "fix" => JobKind::Fix,
        "verify" => JobKind::Verify,
        _ => return None,
    })
}

fn node(
    pipeline: &str,
    name: &str,
    mut table: toml::Table,
    faults: &mut Vec<String>,
) -> Option<Node> {
    let at = format!("[pipeline.{pipeline}.{name}]");
    let before = faults.len();
    let text =
        |table: &mut toml::Table, key: &str, faults: &mut Vec<String>| match table.remove(key) {
            None => None,
            Some(toml::Value::String(value)) => Some(value),
            Some(_) => {
                faults.push(format!("{at} {key}: not a string"));
                None
            }
        };
    let Some(type_name) = text(&mut table, "type", faults) else {
        if faults.len() == before {
            faults.push(format!(
                "{at}: no type (job, review, check, command, park, group, publish, wait_ci, \
                 merge)"
            ));
        }
        return None;
    };
    // Every key left is the type's own or an outcome's edge.
    let mut edges = Vec::new();
    let kind = match type_name.as_str() {
        "job" => {
            let brief = text(&mut table, "brief", faults);
            match brief.as_deref() {
                Some("questions") => NodeType::Job(Brief::Questions),
                Some("diagnose") => NodeType::Job(Brief::Diagnose),
                Some("build") => NodeType::Job(Brief::Build),
                Some("repair" | "check-repair") => NodeType::Job(Brief::Repair),
                Some("fix") => NodeType::Job(Brief::Fix),
                Some("fix-ci") => NodeType::Job(Brief::FixCi),
                Some("plan") => NodeType::Job(Brief::Plan),
                Some("plan-verify") => NodeType::Job(Brief::PlanVerify),
                Some(other) => {
                    faults.push(format!(
                        "{at} brief {other:?}: not a brief yard has (questions, diagnose, \
                         plan, plan-verify, build, repair, fix, fix-ci)"
                    ));
                    return None;
                }
                None => {
                    faults.push(format!("{at}: a job node names its brief"));
                    return None;
                }
            }
        }
        "review" => {
            let kind = match text(&mut table, "kind", faults).as_deref() {
                Some("code") => ReviewKind::Code,
                Some("behaviour") => ReviewKind::Behaviour,
                other => {
                    faults.push(format!(
                        "{at} kind {}: a review node's kind is code or behaviour",
                        other.map_or("absent".to_string(), |other| format!("{other:?}"))
                    ));
                    return None;
                }
            };
            // A review runs the shipped briefs: one named must be theirs.
            let shipped = match kind {
                ReviewKind::Behaviour => "behaviour",
                _ => "review",
            };
            if let Some(brief) = text(&mut table, "brief", faults)
                && brief != shipped
            {
                faults.push(format!(
                    "{at} brief {brief:?}: a {} review runs the shipped {shipped:?}",
                    review_word(kind)
                ));
            }
            NodeType::Review(kind)
        }
        "check" => NodeType::Check,
        "command" => NodeType::Command,
        "park" => NodeType::Park,
        "group" => NodeType::Group,
        "publish" => NodeType::Publish,
        "wait_ci" => NodeType::WaitCi,
        "merge" => NodeType::Merge,
        other => {
            faults.push(format!(
                "{at} type {other:?}: not a node type (job, review, check, command, park, \
                 group, publish, wait_ci, merge)"
            ));
            return None;
        }
    };
    let mut node = Node::new(name, kind, &[]);
    if let Some(value) = table.remove("compact_window_tokens") {
        match value {
            toml::Value::Integer(window)
                if matches!(kind, NodeType::Job(_))
                    && window >= crate::config::MIN_COMPACT_WINDOW_TOKENS as i64 =>
            {
                node.compact_window_tokens = window as u64;
            }
            _ => faults.push(format!(
                "{at} compact_window_tokens: a job node needs a whole number of at least {}",
                crate::config::MIN_COMPACT_WINDOW_TOKENS
            )),
        }
    }
    node.models = text(&mut table, "models", faults);
    if let Some(list) = &node.models
        && models_step(list).is_none()
    {
        faults.push(format!(
            "{at} models {list:?}: not a [models] step (diagnose, build, review, behaviour, \
             questions, fix, verify)"
        ));
    }
    node.form = text(&mut table, "form", faults);
    match text(&mut table, "session", faults).as_deref() {
        None => {}
        Some("continue") => node.session = Some(Session::Continue),
        Some("fresh") => node.session = Some(Session::Fresh),
        Some(other) => faults.push(format!("{at} session {other:?}: continue or fresh")),
    }
    match table.remove("when") {
        None => {}
        Some(toml::Value::String(word)) => match word.as_str() {
            "bug" => node.when = Some(When::Bug),
            "diagnose_first" => node.when = Some(When::Diagnoses),
            "second_review"
                if name == "second_review" && kind == NodeType::Review(ReviewKind::Code) =>
            {
                node.when = Some(When::SecondReview);
            }
            "second_review" => faults.push(format!(
                "{at} when \"second_review\": only a code review named second_review may use it"
            )),
            other => faults.push(format!(
                "{at} when {other:?}: bug, diagnose_first or {{ label = \"<label>\" }}"
            )),
        },
        Some(value) => match when_label(value) {
            Ok(label) => node.when = Some(When::Label(label)),
            Err(why) => faults.push(format!("{at} when: {why}")),
        },
    }
    if matches!(kind, NodeType::Review(_))
        && node.when.is_some()
        && node.when != Some(When::SecondReview)
    {
        faults.push(format!("{at} when: a review only takes second_review"));
    }
    if let Some(value) = table.remove("limit") {
        match limit(value) {
            Ok(limit) => {
                // A limit is taken only where the engine enforces it, so a
                // cycle it bounds is bounded in fact.
                match enforced(kind, limit) {
                    Ok(()) => node.limit = Some(limit),
                    Err(why) => faults.push(format!("{at} limit: {why}")),
                }
            }
            Err(why) => faults.push(format!("{at} limit: {why}")),
        }
    }
    let reason = text(&mut table, "reason", faults);
    if kind == NodeType::Park {
        match reason.as_deref() {
            None => faults.push(format!("{at}: a park node names its reason")),
            Some(word) => {
                match serde_json::from_value::<ParkReason>(serde_json::Value::String(
                    word.to_string(),
                )) {
                    Ok(reason) => node.reason = Some(reason),
                    Err(_) => faults.push(format!(
                        "{at} reason {word:?}: not a park reason yard has (as `yard park` \
                         names them, e.g. job_failed, environment, question)"
                    )),
                }
            }
        }
    } else if reason.is_some() {
        faults.push(format!("{at} reason: a {type_name} node takes no reason"));
    }
    match table.remove("members") {
        None => {}
        Some(_) if kind != NodeType::Group => {
            faults.push(format!("{at} members: a {type_name} node takes no members"));
        }
        Some(value) => match value.try_into::<Vec<String>>() {
            Ok(members) => node.members = members,
            Err(_) => faults.push(format!("{at} members: a list of nodes' names")),
        },
    }
    let run = text(&mut table, "run", faults);
    let run_for_command = run.clone();
    let timeout_secs = match table.remove("timeout_secs") {
        None => None,
        Some(toml::Value::Integer(secs)) if secs > 0 => Some(secs as u64),
        Some(_) => {
            faults.push(format!(
                "{at} timeout_secs: a whole number of seconds, above 0"
            ));
            None
        }
    };
    let receipt = match table.remove("receipt") {
        None => false,
        Some(toml::Value::Boolean(set)) => set,
        Some(_) => {
            faults.push(format!("{at} receipt: true or false"));
            false
        }
    };
    if kind == NodeType::Command {
        node.command = Some(Command {
            run: run_for_command.unwrap_or_default(),
            timeout_secs,
            receipt,
        });
    }
    let own = keys_of(&type_name);
    for (key, value) in table {
        if kind.outcomes().contains(&key.as_str()) {
            match value {
                toml::Value::String(to) => edges.push((key, to)),
                _ => faults.push(format!("{at} {key}: an edge names a node, a string")),
            }
        } else {
            faults.push(format!(
                "{at} {key}: not a setting or an outcome of a {type_name} node (its outcomes: {})",
                kind.outcomes().join(", ")
            ));
        }
    }
    // A setting given to a type that does not take it.
    for (key, given) in [
        ("models", node.models.is_some()),
        ("form", node.form.is_some()),
        ("when", node.when.is_some()),
        ("run", run.is_some() && kind != NodeType::Command),
        ("timeout_secs", timeout_secs.is_some()),
        ("receipt", receipt),
        ("session", node.session.is_some() && kind == NodeType::Group),
    ] {
        if given && !own.contains(&key) {
            faults.push(format!("{at} {key}: a {type_name} node takes no {key}"));
        }
    }
    // In the type's order of outcomes, as the built-in gives them.
    edges.sort_by_key(|(outcome, _)| {
        kind.outcomes()
            .iter()
            .position(|known| known == outcome)
            .unwrap_or(usize::MAX)
    });
    node.edges = edges;
    (faults.len() == before).then_some(node)
}

fn review_word(kind: ReviewKind) -> &'static str {
    match kind {
        ReviewKind::Behaviour => "behaviour",
        _ => "code",
    }
}

/// Whether the engine enforces `limit` on a node of `kind`: a `fix` job's
/// is its rounds' (alert and park), a `fix-ci` job's its CI rounds' (alert
/// and park), a `command` or another job's parks when
/// its runs reach it, and a `repair`'s is the one repair per head. Any other
/// node's would be accepted and never applied.
fn enforced(kind: NodeType, limit: Limit) -> Result<(), String> {
    if kind != NodeType::Job(Brief::Fix)
        && (limit.per_unpark.is_some() || limit.max_round.is_some())
    {
        return Err(
            "per_unpark and max_round govern the fix job's rounds only; this node's limit has one"
                .to_string(),
        );
    }
    match kind {
        NodeType::Job(Brief::Fix | Brief::FixCi) => Ok(()),
        NodeType::Job(Brief::Repair) => match limit {
            Limit {
                alert: None,
                park: 2,
                reason: ParkReason::JobFailed,
                ..
            } => Ok(()),
            _ => Err("a repair job's limit is one repair per head: \
                      { park = 2, reason = \"job_failed\" }"
                .to_string()),
        },
        NodeType::Job(_) | NodeType::Command if limit.alert.is_some() => Err(
            "an alert is raised by the fix job's rounds only; this node's limit has park"
                .to_string(),
        ),
        NodeType::Job(_) | NodeType::Command => Ok(()),
        other => Err(format!(
            "a {} node's limit is never applied: only a job or command node takes one",
            other.name()
        )),
    }
}

/// `when = { label = "<label>" }`: the label, kept as a gate.
fn when_label(value: toml::Value) -> Result<&'static str, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Given {
        label: String,
    }
    let given: Given = value.try_into().map_err(|error: toml::de::Error| {
        format!(
            "bug, diagnose_first or {{ label = \"<label>\" }}: {}",
            error.message()
        )
    })?;
    if given.label.trim().is_empty() {
        return Err("label is empty".to_string());
    }
    Ok(super::pipeline::gate_label(&given.label))
}

fn limit(value: toml::Value) -> Result<Limit, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Given {
        #[serde(default)]
        alert: Option<u32>,
        park: u32,
        reason: ParkReason,
        #[serde(default)]
        per_unpark: Option<u32>,
        #[serde(default)]
        max_round: Option<u32>,
    }
    let given: Given = value
        .try_into()
        .map_err(|error: toml::de::Error| error.message().to_string())?;
    if given.park == 0 {
        return Err("park is a round, 1 or more".to_string());
    }
    if let Some(alert) = given.alert
        && given.park <= alert
    {
        return Err(format!("park {} is not above alert {alert}", given.park));
    }
    if given.per_unpark == Some(0) {
        return Err("per_unpark is a count of rounds, 1 or more".to_string());
    }
    if let Some(max) = given.max_round
        && max < given.park
    {
        return Err(format!("max_round {max} is below park {}", given.park));
    }
    Ok(Limit {
        alert: given.alert,
        park: given.park,
        reason: given.reason,
        per_unpark: given.per_unpark,
        max_round: given.max_round,
    })
}

/// Every refusal of pipeline.md section 1 that `pipeline` meets, and those
/// the engine's own rules add: one line each. Empty: it loads.
pub(crate) fn refusals(pipeline: &Pipeline, forms: &BTreeMap<String, FormSpec>) -> Vec<String> {
    let at = format!("[pipeline.{}]", pipeline.name);
    let mut faults = Vec::new();
    let Some(start) = pipeline.nodes.first() else {
        return vec![format!("{at}: no node")];
    };
    // Each node: its edges, and the settings only some types take.
    for node in &pipeline.nodes {
        let name = &node.name;
        // A group's member leads on by the group's edges, not its own.
        let member = pipeline.group_of(name).is_some();
        for outcome in node.kind.routed() {
            if !member && node.edge(outcome).is_none() {
                faults.push(format!("{at} {name}: outcome `{outcome}` has no edge"));
            }
        }
        for (outcome, to) in &node.edges {
            if !node.kind.may_route(outcome) {
                faults.push(format!(
                    "{at} {name}: `{outcome}` is the {} type's own and takes no edge",
                    node.kind.name()
                ));
            }
            if pipeline.node(to).is_none() {
                faults.push(format!(
                    "{at} {name}: `{outcome}` leads to {to}, which is no node"
                ));
            }
            if node.kind == NodeType::WaitCi
                && outcome == "fail"
                && pipeline
                    .node(to)
                    .is_some_and(|to| to.kind != NodeType::Job(Brief::FixCi))
            {
                faults.push(format!(
                    "{at} {name}: `fail` leads to {to}, which is no fix-ci job"
                ));
            }
        }
        // A plan verify's findings send the plan back to the planner, who
        // revises it; verify runs again (D-1198-1).
        if node.kind == NodeType::Job(Brief::PlanVerify)
            && let Some(to) = node.edge("findings")
            && pipeline
                .node(to)
                .is_some_and(|to| to.kind != NodeType::Job(Brief::Plan))
        {
            faults.push(format!(
                "{at} {name}: `findings` leads to {to}, which is no plan job"
            ));
        }
        if node.kind == NodeType::Job(Brief::FixCi) && name != FIX_CI_NODE {
            faults.push(format!(
                "{at} {name}: a fix-ci job node is named {FIX_CI_NODE}"
            ));
        }
        if node.session == Some(Session::Continue) && !matches!(node.kind, NodeType::Job(_)) {
            faults.push(format!(
                "{at} {name}: session = \"continue\" is for a job node only"
            ));
        }
        if node
            .command
            .as_ref()
            .is_some_and(|command| command.run.trim().is_empty())
        {
            faults.push(format!("{at} {name}: a command node's run is empty"));
        }
        if let Some(form) = &node.form
            && !SHIPPED_FORMS.contains(&form.as_str())
            && !forms.contains_key(form)
        {
            faults.push(format!(
                "{at} {name}: form {form:?} is neither shipped nor a [forms.{form}]"
            ));
        }
    }
    group_refusals(pipeline, &mut faults);
    // The fold keeps one record per brief and per type: a second such node
    // could not be told from the first.
    let mut seen: Vec<NodeType> = Vec::new();
    for node in &pipeline.nodes {
        let single = matches!(
            node.kind,
            NodeType::Job(_)
                | NodeType::Check
                | NodeType::Publish
                | NodeType::WaitCi
                | NodeType::Merge
        );
        if single && seen.contains(&node.kind) {
            faults.push(format!(
                "{at} {}: a second {} node; a pipeline has one of each{}",
                node.name,
                type_word(node.kind),
                match node.kind {
                    NodeType::Job(_) => " brief",
                    _ => "",
                }
            ));
        }
        seen.push(node.kind);
    }
    if !pipeline
        .nodes
        .iter()
        .any(|node| node.kind == NodeType::Merge)
    {
        faults.push(format!("{at}: no merge node"));
    }
    if let Some(rounds) = &pipeline.rounds_node
        && !pipeline
            .node(rounds)
            .is_some_and(|node| node.kind == NodeType::Job(Brief::Fix) && node.limit.is_some())
    {
        faults.push(format!(
            "{at} rounds_node {rounds:?}: names no fix job node with a limit"
        ));
    }
    if !faults.is_empty() {
        return faults;
    }
    // Every node is reached from the start.
    let index = |name: &str| pipeline.nodes.iter().position(|node| node.name == name);
    let mut reached = vec![false; pipeline.nodes.len()];
    let mut stack = vec![0];
    while let Some(at) = stack.pop() {
        if std::mem::replace(&mut reached[at], true) {
            continue;
        }
        for member in &pipeline.nodes[at].members {
            stack.extend(index(member));
        }
        for (_, to) in &pipeline.nodes[at].edges {
            stack.extend(index(to));
        }
    }
    for (node, reached) in pipeline.nodes.iter().zip(&reached) {
        if !reached {
            faults.push(format!(
                "{at} {}: no path from {} reaches it",
                node.name, start.name
            ));
        }
    }
    // A plan review reviews a plan: every path from the start to it passes
    // a plan node. With the plan nodes taken out, none reaches it.
    let mut free = vec![false; pipeline.nodes.len()];
    let mut stack = vec![0];
    while let Some(at) = stack.pop() {
        let node = &pipeline.nodes[at];
        if node.kind == NodeType::Job(Brief::Plan) || std::mem::replace(&mut free[at], true) {
            continue;
        }
        for (_, to) in &node.edges {
            stack.extend(index(to));
        }
    }
    for (node, free) in pipeline.nodes.iter().zip(&free) {
        if *free && node.kind == NodeType::Park && node.reason == Some(ParkReason::PlanReview) {
            faults.push(format!(
                "{at} {}: a plan_review park comes after a plan node on every path; {} reaches \
                 it with no plan",
                node.name, start.name
            ));
        }
    }
    // Every cycle passes a node with a `limit`: with those taken out, no
    // cycle is left.
    if let Some(cycle) = unbounded_cycle(pipeline) {
        faults.push(format!(
            "{at}: the cycle {} has no node with a limit",
            cycle.join(" → ")
        ));
    }
    // A repair runs only on a failed check or command: the engine sends it
    // what failed.
    for node in &pipeline.nodes {
        for (outcome, to) in &node.edges {
            let into_repair = pipeline
                .node(to)
                .is_some_and(|to| to.kind == NodeType::Job(Brief::Repair));
            let failed =
                outcome == "fail" && matches!(node.kind, NodeType::Check | NodeType::Command);
            if into_repair != failed {
                faults.push(match failed {
                    true => format!(
                        "{at} {}: `fail` leads to {to}, not a repair job node: a failed {} goes \
                         to the repair",
                        node.name,
                        node.kind.name()
                    ),
                    false => format!(
                        "{at} {} `{outcome}` → {to}: a repair runs only on a failed check or \
                         command",
                        node.name
                    ),
                });
            }
        }
    }
    // The order (`docs/design/pipeline.md`, section 1): an edge into a
    // merge comes from a wait_ci's `pass`, a review's `approved` or a
    // group's `pass`, which is its reviews' approvals, and on every path
    // into a merge, after the last job node, each review node's `approved`
    // and a wait_ci's `pass` come, in either order.
    let reviews = (pipeline.nodes.iter())
        .filter(|node| matches!(node.kind, NodeType::Review(_)))
        .count();
    if reviews == 0 && !pipeline.unreviewed {
        faults.push(format!(
            "{at}: no review node; a pipeline merges only after a review, unless the owner \
             sets unreviewed = true"
        ));
    } else if !pipeline.unreviewed
        && !pipeline.nodes.iter().any(|node| {
            matches!(node.kind, NodeType::Review(_)) && node.when != Some(When::SecondReview)
        })
    {
        faults.push(format!(
            "{at}: no review node that always runs; a pipeline merges only after a review, unless the owner \
             sets unreviewed = true"
        ));
    }
    // The first node is entered with nothing passed.
    if let Some(first) = pipeline.nodes.first()
        && first.kind == NodeType::Merge
    {
        faults.push(format!(
            "{at}: starts at the merge node {}, with no review or passed CI before it",
            first.name
        ));
    }
    if reviews > Gates::MAX_REVIEWS {
        faults.push(format!(
            "{at}: {reviews} review nodes; a pipeline may have at most {}",
            Gates::MAX_REVIEWS
        ));
    }
    let gates = Gates::of(pipeline);
    let held = gates.held(pipeline);
    for (from, node) in pipeline.nodes.iter().enumerate() {
        for (outcome, to) in &node.edges {
            let Some(target) = pipeline.node(to) else {
                continue;
            };
            if target.kind != NodeType::Merge {
                continue;
            }
            let edge = format!("{at} {} `{outcome}` → {to}", node.name);
            let approved = matches!(
                (node.kind, outcome.as_str()),
                (NodeType::Review(_), "approved") | (NodeType::Group, "pass")
            );
            let ci = node.kind == NodeType::WaitCi && outcome == "pass";
            if !approved && !ci {
                faults.push(format!(
                    "{edge}: only a review's `approved` or a wait_ci's `pass` leads to a merge"
                ));
                continue;
            }
            let short = held[from]
                .iter()
                .filter_map(|bits| gates.out(node, outcome, *bits))
                .map(|bits| gates.missing(bits))
                .find(|missing| !missing.is_empty());
            if let Some(missing) = short {
                faults.push(format!(
                    "{edge}: a path reaches the merge without {} after the last job node",
                    missing.join(" and ")
                ));
            }
        }
    }
    faults
}

/// The refusals of the `group` nodes and their members (pipeline.md section
/// 1, "Groups").
fn group_refusals(pipeline: &Pipeline, faults: &mut Vec<String>) {
    let at = format!("[pipeline.{}]", pipeline.name);
    let mut seen: Vec<(&str, &str)> = Vec::new();
    for group in &pipeline.nodes {
        if group.kind != NodeType::Group {
            continue;
        }
        let name = group.name.as_str();
        if group.members.len() < 2 {
            faults.push(format!(
                "{at} {name}: a group has two members or more, not {}",
                group.members.len()
            ));
        }
        for member in &group.members {
            if let Some((_, first)) = seen.iter().find(|(known, _)| known == member) {
                faults.push(match *first == name {
                    true => format!("{at} {name}: lists {member} twice"),
                    false => format!("{at} {member}: in two groups, {first} and {name}"),
                });
                continue;
            }
            seen.push((member, name));
            let Some(node) = pipeline.node(member) else {
                faults.push(format!("{at} {name}: member {member} is no node"));
                continue;
            };
            if !matches!(node.kind, NodeType::Check | NodeType::Review(_)) {
                faults.push(format!(
                    "{at} {name}: member {member} is a {} node; a group's members are check \
                     and review nodes",
                    node.kind.name()
                ));
                continue;
            }
            if node.when == Some(When::SecondReview) {
                faults.push(format!(
                    "{at} {name}: path-gated second_review cannot be a group member"
                ));
            }
            for (outcome, to) in &node.edges {
                faults.push(format!(
                    "{at} {member}: `{outcome}` → {to}: a member of group {name} has no edge of \
                     its own"
                ));
            }
        }
    }
    for node in &pipeline.nodes {
        for (outcome, to) in &node.edges {
            if let Some(group) = pipeline.group_of(to) {
                faults.push(format!(
                    "{at} {} `{outcome}` → {to}: {to} is a member of group {}; an edge leads to \
                     the group",
                    node.name, group.name
                ));
            }
        }
    }
    if let Some(first) = pipeline.nodes.first()
        && let Some(group) = pipeline.group_of(&first.name)
    {
        faults.push(format!(
            "{at}: starts at {}, a member of group {}; a pipeline starts at a node of its own",
            first.name, group.name
        ));
    }
}

fn type_word(kind: NodeType) -> String {
    match kind {
        NodeType::Job(Brief::Repair) => "repair job".to_string(),
        NodeType::Job(brief) => format!("{} job", brief.name()),
        other => other.name().to_string(),
    }
}

/// The outcomes a path into a merge must pass after the last job node, one
/// bit each: a review node's `approved` (bit `i` for the `i`th review
/// node; a group's `pass` is each of its reviews'), and a wait_ci's `pass`.
/// A pipeline that sets `unreviewed = true` needs the wait_ci's alone. One
/// more bit is a review's `findings` passed on: the walk takes no review's
/// `approved` edge while it holds them (the merge guard sends the ticket to
/// their fix), so a path that would is one it never takes.
struct Gates<'a> {
    /// The review nodes' names, by their bit.
    reviews: Vec<&'a str>,
    unreviewed: bool,
}

impl<'a> Gates<'a> {
    const CI: u64 = 1 << 63;
    const FINDINGS: u64 = 1 << 62;
    /// One bit each, below the two above.
    const MAX_REVIEWS: usize = 62;

    fn of(pipeline: &'a Pipeline) -> Gates<'a> {
        let reviews = (pipeline.nodes.iter())
            .filter(|node| matches!(node.kind, NodeType::Review(_)))
            .map(|node| node.name.as_str())
            .take(Self::MAX_REVIEWS)
            .collect();
        Gates {
            reviews,
            unreviewed: pipeline.unreviewed,
        }
    }

    fn wanted(&self) -> u64 {
        match self.unreviewed {
            true => Self::CI,
            false => (0..self.reviews.len()).fold(Self::CI, |bits, bit| bits | 1 << bit),
        }
    }

    /// The bit of the review node `name`; none for any other node.
    fn bit(&self, name: &str) -> u64 {
        (self.reviews.iter().position(|known| *known == name)).map_or(0, |bit| 1 << bit)
    }

    /// What a path holds on leaving `node` by `outcome`, entering it with
    /// `held`; `None` when the walk never leaves it so. A job may change
    /// the tree, so nothing is held after it.
    fn out(&self, node: &Node, outcome: &str, held: u64) -> Option<u64> {
        Some(match node.kind {
            NodeType::Job(_) => 0,
            NodeType::WaitCi if outcome == "pass" => held | Self::CI,
            NodeType::Review(_) if outcome == "findings" => held | Self::FINDINGS,
            NodeType::Review(_) if outcome == "approved" => {
                if held & Self::FINDINGS != 0 {
                    return None;
                }
                held | self.bit(&node.name)
            }
            NodeType::Group if outcome == "fail" => held | Self::FINDINGS,
            NodeType::Group if outcome == "pass" => {
                if held & Self::FINDINGS != 0 {
                    return None;
                }
                (node.members.iter()).fold(held, |held, member| held | self.bit(member))
            }
            _ => held,
        })
    }

    /// For each node, every set of outcomes a path from the start can hold
    /// on reaching it. The start is entered holding nothing.
    fn held(&self, pipeline: &Pipeline) -> Vec<Vec<u64>> {
        let index = |name: &str| pipeline.nodes.iter().position(|node| node.name == name);
        let mut held: Vec<Vec<u64>> = vec![Vec::new(); pipeline.nodes.len()];
        let mut queue: Vec<(usize, u64)> = Vec::new();
        if !pipeline.nodes.is_empty() {
            held[0].push(0);
            queue.push((0, 0));
        }
        while let Some((from, bits)) = queue.pop() {
            let node = &pipeline.nodes[from];
            for (outcome, to) in &node.edges {
                let (Some(to), Some(out)) = (index(to), self.out(node, outcome, bits)) else {
                    continue;
                };
                if !held[to].contains(&out) {
                    held[to].push(out);
                    queue.push((to, out));
                }
            }
        }
        held
    }

    /// The outcomes `held` lacks of those a merge wants, named.
    fn missing(&self, held: u64) -> Vec<String> {
        let lacks = self.wanted() & !held;
        let mut names: Vec<String> = (self.reviews.iter().enumerate())
            .filter(|(bit, _)| lacks & 1 << bit != 0)
            .map(|(_, name)| format!("{name} `approved`"))
            .collect();
        if lacks & Self::CI != 0 {
            names.push("wait_ci `pass`".to_string());
        }
        names
    }
}

/// A cycle of nodes none of which carries a `limit`, when there is one.
fn unbounded_cycle(pipeline: &Pipeline) -> Option<Vec<String>> {
    let index = |name: &str| pipeline.nodes.iter().position(|node| node.name == name);
    let free: Vec<bool> = pipeline
        .nodes
        .iter()
        .map(|node| node.limit.is_none())
        .collect();
    // 0 unseen, 1 on the path, 2 done.
    let mut mark = vec![0u8; pipeline.nodes.len()];
    let mut path: Vec<usize> = Vec::new();
    fn visit(
        at: usize,
        pipeline: &Pipeline,
        free: &[bool],
        mark: &mut [u8],
        path: &mut Vec<usize>,
        index: &dyn Fn(&str) -> Option<usize>,
    ) -> Option<Vec<usize>> {
        mark[at] = 1;
        path.push(at);
        for (_, to) in &pipeline.nodes[at].edges {
            let Some(to) = index(to) else { continue };
            if !free[to] {
                continue;
            }
            match mark[to] {
                1 => {
                    let from = path.iter().position(|node| *node == to).unwrap_or(0);
                    let mut cycle = path[from..].to_vec();
                    cycle.push(to);
                    return Some(cycle);
                }
                0 => {
                    if let Some(cycle) = visit(to, pipeline, free, mark, path, index) {
                        return Some(cycle);
                    }
                }
                _ => {}
            }
        }
        path.pop();
        mark[at] = 2;
        None
    }
    for at in 0..pipeline.nodes.len() {
        if free[at]
            && mark[at] == 0
            && let Some(cycle) = visit(at, pipeline, &free, &mut mark, &mut path, &index)
        {
            return Some(
                cycle
                    .into_iter()
                    .map(|at| pipeline.nodes[at].name.clone())
                    .collect(),
            );
        }
    }
    None
}

#[cfg(test)]
mod group;
#[cfg(test)]
mod limits;
#[cfg(test)]
pub(crate) mod plan;
#[cfg(test)]
mod yard;

#[cfg(test)]
pub(crate) mod tests {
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

    /// The built-in default written as config: the base each test changes.
    pub(crate) const DEFAULT: &str = r#"
[pipeline.p]
rounds_node = "fix"

[pipeline.p.questions]
type = "job"
brief = "questions"
session = "fresh"
done = "diagnose"

[pipeline.p.diagnose]
type = "job"
brief = "diagnose"
when = "diagnose_first"
done = "build"

[pipeline.p.build]
type = "job"
brief = "build"
done = "check"

[pipeline.p.check]
type = "check"
pass = "code_review"
fail = "repair"

[pipeline.p.repair]
type = "job"
brief = "repair"
session = "continue"
limit = { park = 2, reason = "job_failed" }
done = "check"

[pipeline.p.code_review]
type = "review"
kind = "code"
approved = "behaviour_review"
findings = "behaviour_review"

[pipeline.p.behaviour_review]
type = "review"
kind = "behaviour"
approved = "publish"
findings = "fix"

[pipeline.p.fix]
type = "job"
brief = "fix"
session = "continue"
limit = { alert = 4, park = 6, reason = "round_limit" }
done = "check"

[pipeline.p.fix_ci]
type = "job"
brief = "fix-ci"
limit = { alert = 3, park = 5, reason = "ci_failed" }
done = "check"

[pipeline.p.publish]
type = "publish"
done = "wait_ci"

[pipeline.p.wait_ci]
type = "wait_ci"
pass = "merge"
fail = "fix_ci"

[pipeline.p.merge]
type = "merge"
"#;

    /// The order before review moved ahead of the first push: CI, then the
    /// reviews, then the merge. It still loads.
    fn publish_first() -> String {
        DEFAULT
            .replace("pass = \"code_review\"", "pass = \"publish\"")
            .replace("approved = \"publish\"", "approved = \"merge\"")
            .replace("pass = \"merge\"", "pass = \"code_review\"")
    }

    fn refused(text: &str) -> Vec<String> {
        match load(text) {
            Ok(loaded) => panic!("loaded: {loaded:?}"),
            Err(faults) => faults,
        }
    }

    fn has(faults: &[String], part: &str) {
        assert!(
            faults.iter().any(|fault| fault.contains(part)),
            "no refusal holds {part:?}: {faults:#?}"
        );
    }

    #[test]
    fn compaction_window_rejects_bad_values_with_the_key() {
        for value in ["99999", "-1", "\"large\""] {
            let text = DEFAULT.replacen(
                "[pipeline.p.fix]\ntype = \"job\"",
                &format!("[pipeline.p.fix]\ntype = \"job\"\ncompact_window_tokens = {value}"),
                1,
            );
            has(&refused(&text), "compact_window_tokens");
        }
    }

    #[test]
    fn a_removed_verify_brief_is_an_unknown_review_key() {
        let text = DEFAULT.replacen(
            "[pipeline.p.code_review]\ntype = \"review\"",
            "[pipeline.p.code_review]\ntype = \"review\"\nverify_brief = \"verify\"",
            1,
        );
        has(&refused(&text), "verify_brief");
    }

    #[test]
    fn the_default_written_as_config_loads_as_the_built_in_order() {
        let default = Pipeline::default_pipeline();
        // The built-in's path-gated second review can also be written in config.
        let text = DEFAULT.replace(
            "[pipeline.p.behaviour_review]\ntype = \"review\"\nkind = \"behaviour\"\napproved = \"publish\"",
            "[pipeline.p.behaviour_review]\ntype = \"review\"\nkind = \"behaviour\"\napproved = \"second_review\"",
        ).replace(
            "[pipeline.p.fix]",
            "[pipeline.p.second_review]\ntype = \"review\"\nkind = \"code\"\nwhen = \"second_review\"\napproved = \"publish\"\nfindings = \"fix\"\n\n[pipeline.p.fix]",
        );
        let loaded = load(&text).unwrap();
        let pipeline = loaded.get("p").unwrap();
        let built: Vec<&Node> = default.nodes.iter().collect();
        let names: Vec<&str> = built.iter().map(|n| n.name.as_str()).collect();
        let ours_names: Vec<&str> = pipeline.nodes.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(ours_names, names);
        for (ours, built) in pipeline.nodes.iter().zip(built) {
            assert_eq!(ours.kind, built.kind, "{}", ours.name);
            assert_eq!(ours.edges, built.edges, "{}", ours.name);
            assert_eq!(ours.limit, built.limit, "{}", ours.name);
            assert_eq!(ours.when, built.when, "{}", ours.name);
        }
        assert!(!pipeline.unreviewed);
        assert_eq!(pipeline.rounds_limit(), Limit::ROUNDS);
        assert!(pipeline.fixes_ci());
    }

    #[test]
    fn wait_ci_fail_leads_only_to_a_fix_ci_job_named_fix_ci() {
        let text = DEFAULT.replace("fail = \"fix_ci\"", "fail = \"fix\"");
        has(
            &refused(&text),
            "wait_ci: `fail` leads to fix, which is no fix-ci job",
        );
        let text = DEFAULT
            .replace("fail = \"fix_ci\"", "fail = \"mend\"")
            .replace("[pipeline.p.fix_ci]", "[pipeline.p.mend]");
        has(&refused(&text), "mend: a fix-ci job node is named fix_ci");
        // With no `fail` edge, a CI failure parks `ci_failed` as before.
        let without_node = DEFAULT.replace(
            "[pipeline.p.fix_ci]\ntype = \"job\"\nbrief = \"fix-ci\"\nlimit = { alert = 3, park = 5, reason = \"ci_failed\" }\ndone = \"check\"\n\n",
            "",
        );
        let loaded = load(&without_node.replace("fail = \"fix_ci\"\n", "")).unwrap();
        assert!(!loaded.get("p").unwrap().fixes_ci());
    }

    /// `when = { label = ... }` loads as a label gate; an empty label, an
    /// unknown key or another word is refused (t-1150).
    #[test]
    fn when_takes_a_label_and_refuses_an_empty_one() {
        let gated = DEFAULT.replace(
            "when = \"diagnose_first\"",
            "when = { label = \"needs-plan\" }",
        );
        let pipeline = load(&gated).unwrap().get("p").unwrap();
        assert_eq!(
            pipeline.node("diagnose").unwrap().when,
            Some(When::Label("needs-plan"))
        );
        let empty = gated.replace("\"needs-plan\"", "\"\"");
        has(&refused(&empty), "diagnose] when: label is empty");
        let blank = gated.replace("\"needs-plan\"", "\"  \"");
        has(&refused(&blank), "label is empty");
        let odd = gated.replace("label =", "tag =");
        has(&refused(&odd), "diagnose] when: bug, diagnose_first or");
        let word = DEFAULT.replace("when = \"diagnose_first\"", "when = \"plan\"");
        has(&refused(&word), "when \"plan\": bug, diagnose_first or");
    }

    /// A refused config, however many labels it names, keeps none of the
    /// room a later config needs: a label read before a refusal is only
    /// text (t-1150).
    #[test]
    fn a_refused_load_leaves_a_later_valid_load_its_labels() {
        let gated = |label: &str| {
            DEFAULT.replace(
                "when = \"diagnose_first\"",
                &format!("when = {{ label = \"{label}\" }}"),
            )
        };
        for n in 0..200 {
            // The pipeline is whole; the file is refused for another table.
            let text =
                gated(&format!("t-1150-refused-{n}")) + "\n[pipeline.bad]\nunreviewed = \"x\"\n";
            has(&refused(&text), "[pipeline.bad] unreviewed");
        }
        let loaded = load(&gated("t-1150-after")).unwrap();
        assert_eq!(
            loaded.get("p").unwrap().node("diagnose").unwrap().when,
            Some(When::Label("t-1150-after"))
        );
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

    /// A formatter's check, as a `command` node before the check, whose
    /// `fail` goes to the repair.
    const FORMAT: &str = r#"
[pipeline.p.format]
type = "command"
run = "cargo fmt --check"
pass = "check"
fail = "repair"
"#;

    #[test]
    fn a_command_node_before_the_check_loads() {
        let text = DEFAULT.replace(
            "brief = \"build\"\ndone = \"check\"",
            "brief = \"build\"\ndone = \"format\"",
        ) + FORMAT;
        let pipeline = load(&text).unwrap().get("p").unwrap();
        let format = pipeline.node("format").unwrap();
        assert_eq!(format.kind, NodeType::Command);
        assert_eq!(format.command.as_ref().unwrap().run, "cargo fmt --check");
        assert!(!format.command.as_ref().unwrap().receipt);
        assert_eq!(pipeline.node("build").unwrap().edge("done"), Some("format"));
    }

    /// A `park` node loads with its reason and its `released` edge; a
    /// reason yard has not, or none, is refused.
    #[test]
    fn a_park_node_loads_with_its_reason_and_released_edge() {
        let park = "\n[pipeline.p.hold]\ntype = \"park\"\nreason = \"environment\"\nreleased = \"check\"\n";
        let text = DEFAULT.replace(
            "brief = \"build\"\ndone = \"check\"",
            "brief = \"build\"\ndone = \"hold\"",
        ) + park;
        let pipeline = load(&text).unwrap().get("p").unwrap();
        let hold = pipeline.node("hold").unwrap();
        assert_eq!(hold.kind, NodeType::Park);
        assert_eq!(hold.reason, Some(ParkReason::Environment));
        assert_eq!(hold.edge("released"), Some("check"));
        let odd = text.replace("environment", "no_such_reason");
        has(&refused(&odd), "not a park reason yard has");
        let bare = text.replace("reason = \"environment\"\n", "");
        has(&refused(&bare), "a park node names its reason");
    }

    /// Fiber's fix limit (D-1199-1): a park before round 3, one round per
    /// unpark, none past round 4. A zero `per_unpark`, a `max_round` below
    /// `park`, and either key on another node are refused.
    #[test]
    fn a_fix_limit_takes_per_unpark_and_max_round() {
        let today = "limit = { alert = 4, park = 6, reason = \"round_limit\" }";
        let fiber = "limit = { park = 3, per_unpark = 1, max_round = 4, reason = \"round_limit\" }";
        assert!(DEFAULT.contains(today));
        let text = DEFAULT.replace(today, fiber);
        let pipeline = load(&text).unwrap().get("p").unwrap();
        let limit = pipeline.rounds_limit();
        assert_eq!(
            (limit.park, limit.per_unpark, limit.max_round),
            (3, Some(1), Some(4))
        );
        let unset = load(DEFAULT).unwrap().get("p").unwrap().rounds_limit();
        assert_eq!((unset.per_unpark, unset.max_round), (None, None));
        has(
            &refused(&text.replace("per_unpark = 1", "per_unpark = 0")),
            "1 or more",
        );
        has(
            &refused(&text.replace("max_round = 4", "max_round = 2")),
            "below park 3",
        );
        let on_ci = text.replace(
            "reason = \"ci_failed\" }",
            "reason = \"ci_failed\", max_round = 9 }",
        );
        has(&refused(&on_ci), "the fix job's rounds only");
    }

    /// A job node's `models` names a `[models]` step.
    #[test]
    fn a_job_nodes_models_names_a_models_step() {
        let text = DEFAULT.replace(
            "brief = \"build\"\ndone = \"check\"",
            "brief = \"build\"\nmodels = \"fix\"\ndone = \"check\"",
        );
        let pipeline = load(&text).unwrap().get("p").unwrap();
        assert_eq!(
            pipeline.node("build").unwrap().models.as_deref(),
            Some("fix")
        );
        let odd = text.replace("models = \"fix\"", "models = \"nope\"");
        has(&refused(&odd), "not a [models] step");
    }

    #[test]
    fn an_unbounded_cycle_is_refused() {
        let text = DEFAULT.replace(
            "limit = { alert = 4, park = 6, reason = \"round_limit\" }\n",
            "",
        );
        let faults = refused(&text.replace("rounds_node = \"fix\"\n", ""));
        has(&faults, "has no node with a limit");
        has(&faults, "fix");
    }

    #[test]
    fn a_pipeline_with_no_review_is_refused_without_unreviewed() {
        // The check passes straight to the push; the reviews and fix are
        // gone, and wait_ci's `pass` leads to the merge.
        let cut = DEFAULT
            .split("[pipeline.p.code_review]")
            .next()
            .unwrap()
            .to_string()
            + "[pipeline.p.publish]\ntype = \"publish\"\ndone = \"wait_ci\"\n\n\
               [pipeline.p.wait_ci]\ntype = \"wait_ci\"\npass = \"merge\"\n\n\
               [pipeline.p.merge]\ntype = \"merge\"\n";
        let text = cut
            .replace("rounds_node = \"fix\"\n", "")
            .replace("pass = \"code_review\"", "pass = \"publish\"");
        assert_eq!(
            refused(&text),
            [
                "[pipeline.p]: no review node; a pipeline merges only after a review, unless the \
              owner sets unreviewed = true"
            ]
        );
        // The owner's setting, and only it, lets it load. This is the one
        // test that sets it.
        let owners = text.replace("[pipeline.p]\n", "[pipeline.p]\nunreviewed = true\n");
        assert!(load(&owners).unwrap().get("p").unwrap().unreviewed);
    }

    #[test]
    fn a_review_s_findings_edge_into_the_merge_is_refused() {
        let text = DEFAULT.replace(
            "approved = \"publish\"\nfindings = \"fix\"",
            "approved = \"publish\"\nfindings = \"merge\"",
        );
        has(
            &refused(&text),
            "behaviour_review `findings` → merge: only a review's `approved` or a wait_ci's \
             `pass` leads to a merge",
        );
    }

    /// A pipeline that starts at a review reaches the merge with no CI
    /// passed after the fix; one that starts at the merge has nothing.
    #[test]
    fn a_pipeline_starting_at_a_review_or_a_merge_is_refused() {
        let review = r#"
[pipeline.p]
rounds_node = "fix"

[pipeline.p.review]
type = "review"
kind = "code"
approved = "merge"
findings = "fix"

[pipeline.p.fix]
type = "job"
brief = "fix"
session = "continue"
limit = { alert = 4, park = 6, reason = "round_limit" }
done = "wait_ci"

[pipeline.p.wait_ci]
type = "wait_ci"
pass = "review"

[pipeline.p.merge]
type = "merge"
"#;
        has(
            &refused(review),
            "review `approved` → merge: a path reaches the merge without wait_ci `pass` after \
             the last job node",
        );
        let merge = "[pipeline.p.merge]\ntype = \"merge\"\n";
        has(&refused(merge), "starts at the merge node merge");
    }

    /// `build → wait_ci → review → fix → merge` is refused at its last edge.
    #[test]
    fn a_fix_that_leads_to_the_merge_is_refused() {
        let text = DEFAULT.replace(
            "session = \"continue\"\nlimit = { alert = 4, park = 6, reason = \"round_limit\" }\ndone = \"check\"",
            "session = \"continue\"\nlimit = { alert = 4, park = 6, reason = \"round_limit\" }\ndone = \"merge\"",
        );
        has(
            &refused(&text),
            "fix `done` → merge: only a review's `approved` or a wait_ci's `pass`",
        );
    }

    /// The old order, CI before the reviews, still loads under the new
    /// rule; the old rule's refusal of an edge into a review with no CI
    /// after a change is gone, and the default, which the old rule refused
    /// at `check` `pass` → code_review, loads.
    #[test]
    fn the_old_order_loads_and_the_edge_into_a_review_is_no_longer_refused() {
        let old = load(&publish_first()).unwrap();
        let old = old.get("p").unwrap();
        assert_eq!(
            old.node("wait_ci").unwrap().edge("pass"),
            Some("code_review")
        );
        assert_eq!(
            old.node("behaviour_review").unwrap().edge("approved"),
            Some("merge")
        );
        let ours = load(DEFAULT).unwrap();
        assert_eq!(
            ours.get("p").unwrap().node("check").unwrap().edge("pass"),
            Some("code_review")
        );
    }

    /// A fix that goes straight back to the reviews, in the old order,
    /// reaches the merge with no CI after its change.
    #[test]
    fn a_path_with_no_wait_ci_pass_after_the_last_job_is_refused() {
        let text = publish_first().replace(
            "session = \"continue\"\nlimit = { alert = 4, park = 6, reason = \"round_limit\" }\ndone = \"check\"",
            "session = \"continue\"\nlimit = { alert = 4, park = 6, reason = \"round_limit\" }\ndone = \"code_review\"",
        );
        has(
            &refused(&text),
            "behaviour_review `approved` → merge: a path reaches the merge without wait_ci \
             `pass` after the last job node",
        );
        // The same in the new order: the check skips the push.
        let skipped = DEFAULT.replace("approved = \"publish\"", "approved = \"merge\"");
        has(
            &refused(&skipped),
            "behaviour_review `approved` → merge: a path reaches the merge without wait_ci \
             `pass`",
        );
    }

    /// A review a path into the merge skips after the last job node, its
    /// `approved` going straight to the push, is refused. One reached by
    /// another review's `findings` is not skipped: it passes them on.
    #[test]
    fn a_path_that_skips_a_review_after_the_last_job_is_refused() {
        let text = DEFAULT.replace(
            "approved = \"behaviour_review\"\nfindings = \"behaviour_review\"",
            "approved = \"publish\"\nfindings = \"behaviour_review\"",
        );
        has(
            &refused(&text),
            "wait_ci `pass` → merge: a path reaches the merge without behaviour_review \
             `approved` after the last job node",
        );
    }

    #[test]
    fn each_load_rule_names_what_it_refuses() {
        // An outcome with no edge.
        has(
            &refused(&DEFAULT.replace(
                "pass = \"code_review\"\nfail = \"repair\"",
                "pass = \"code_review\"",
            )),
            "check: outcome `fail` has no edge",
        );
        // An edge to no node.
        has(
            &refused(&DEFAULT.replace("done = \"wait_ci\"", "done = \"wait\"")),
            "leads to wait, which is no node",
        );
        // A node no path reaches.
        let lone = format!("{DEFAULT}\n{FORMAT}");
        has(&refused(&lone), "format: no path from questions reaches it");
        // A limit whose park is not above its alert.
        has(
            &refused(&DEFAULT.replace("alert = 4, park = 6", "alert = 6, park = 6")),
            "park 6 is not above alert 6",
        );
        // `session = "continue"` off a job node.
        has(
            &refused(&DEFAULT.replace(
                "type = \"publish\"\n",
                "type = \"publish\"\nsession = \"continue\"\n",
            )),
            "publish: session = \"continue\" is for a job node only",
        );
        // A command whose run is empty.
        let empty = DEFAULT.replace(
            "done = \"check\"\n\n[pipeline.p.check]",
            "done = \"format\"\n\n[pipeline.p.check]",
        ) + &FORMAT.replace("cargo fmt --check", " ");
        has(&refused(&empty), "format: a command node's run is empty");
        // A type yard does not have, and a key no type takes.
        has(
            &refused(&DEFAULT.replace("type = \"publish\"", "type = \"deploy\"")),
            "type \"deploy\": not a node type",
        );
        has(
            &refused(&DEFAULT.replace("type = \"publish\"\n", "type = \"publish\"\nrun = \"x\"\n")),
            "publish] run: a publish node takes no run",
        );
        // A form neither shipped nor configured.
        has(
            &refused(&DEFAULT.replace(
                "brief = \"build\"\n",
                "brief = \"build\"\nform = \"mine\"\n",
            )),
            "form \"mine\" is neither shipped nor a [forms.mine]",
        );
    }

    /// A `limit` is taken only on a node whose limit the engine applies.
    #[test]
    fn a_limit_is_refused_on_a_node_that_does_not_apply_it() {
        let limit = "limit = { alert = 4, park = 6, reason = \"round_limit\" }";
        let faults = refused(&DEFAULT.replace(
            "[pipeline.p.merge]\ntype = \"merge\"",
            &format!("[pipeline.p.merge]\ntype = \"merge\"\n{limit}"),
        ));
        has(&faults, "a merge node's limit is never applied");
        let faults = refused(&DEFAULT.replace(
            "limit = { park = 2, reason = \"job_failed\" }",
            "limit = { park = 3, reason = \"job_failed\" }",
        ));
        has(&faults, "a repair job's limit is one repair per head");
        let faults = refused(&DEFAULT.replace("rounds_node = \"fix\"", "rounds_node = \"repair\""));
        has(&faults, "names no fix job node with a limit");
    }

    #[test]
    fn forms_load_with_their_fields_and_refuse_a_shipped_name_or_an_unknown_reader() {
        let text = format!(
            "{}\n[forms.mine.summary]\nrequired = true\nmax_lines = 3\nreaders = [\"pr\", \"reviewer\"]\n",
            DEFAULT.replace(
                "brief = \"build\"\n",
                "brief = \"build\"\nform = \"mine\"\n"
            )
        );
        let loaded = load(&text).unwrap();
        let field = &loaded.forms["mine"]["summary"];
        assert!(field.required);
        assert_eq!(field.max_lines, Some(3));
        has(
            &refused("[forms.build.summary]\nreaders = [\"pr\"]\n"),
            "[forms.build]: build is a shipped form",
        );
        has(
            &refused("[forms.mine.summary]\nreaders = [\"everyone\"]\n"),
            "reader \"everyone\" is not one of pr, reviewer, author, role",
        );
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
