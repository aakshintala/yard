//! Pure pipeline/form loading, ticket-kind selection and validation (pipeline.md section 1).
//! Config conversion and store-backed checks stay in conductor::pipeline_load.

use super::pipeline::{
    Brief, Command, FIX_CI_NODE, Node, NodeType, Pipeline, Session, SkillUse, When,
};
use super::rounds::Limit;
use super::step::ParkReason;
use super::ticket::{ReviewKind, TicketKind};
use serde::Deserialize;
use std::collections::BTreeMap;
mod graph;
pub use graph::refusals;

/// One field of a `[forms.<name>]`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormField {
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub max_lines: Option<usize>,
    #[serde(default)]
    pub max_bytes: Option<usize>,
    /// Who reads it: `pr`, `reviewer`, `author`, `role`.
    #[serde(default)]
    pub readers: Vec<String>,
}

/// A `[forms.<name>]`: its fields by name.
pub type FormSpec = BTreeMap<String, FormField>;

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
    /// The pipeline named `name`: a configured one, else the built-in
    /// `default`; `None` for a name config does not give.
    pub fn get(&self, name: &str) -> Option<&'static Pipeline> {
        match self.pipelines.get(name) {
            Some(pipeline) => Some(*pipeline),
            None if name == "default" => Some(Pipeline::default_pipeline()),
            None => None,
        }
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
    if name == "default" && keys.iter().all(|(_, value)| only_skills(value)) {
        return built_in_skills(keys);
    }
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

fn only_skills(value: &toml::Value) -> bool {
    matches!(value, toml::Value::Table(table) if table.len() == 1 && table.contains_key("skills"))
}

/// `[pipeline.default]` tables that hold only `skills`: the built-in
/// pipeline with those added to its nodes and nothing else changed.
fn built_in_skills(keys: Vec<(String, toml::Value)>) -> Result<Pipeline, Vec<String>> {
    let mut faults = Vec::new();
    let mut built = Pipeline::default_pipeline().clone();
    for (name, value) in keys {
        let at = format!("[pipeline.default.{name}]");
        let node = built.nodes.iter_mut().find(|node| {
            node.name == name && matches!(node.kind, NodeType::Job(_) | NodeType::Review(_))
        });
        match (node, value) {
            (Some(node), toml::Value::Table(mut table)) => {
                node.skills = skills(&at, table.remove("skills"), &mut faults);
            }
            _ => faults.push(format!(
                "{at} skills: the built-in pipeline has no job or review node of that name"
            )),
        }
    }
    match faults.is_empty() {
        true => Ok(built),
        false => Err(faults),
    }
}

/// `skills = { <name> = "always" | "useful" }`.
fn skills(
    at: &str,
    value: Option<toml::Value>,
    faults: &mut Vec<String>,
) -> Option<BTreeMap<String, SkillUse>> {
    let given = value.is_some();
    let mut named = BTreeMap::new();
    match value {
        None => {}
        Some(toml::Value::Table(table)) => {
            for (name, value) in table {
                match value.as_str() {
                    Some("always") => {
                        named.insert(name, SkillUse::Always);
                    }
                    Some("useful") => {
                        named.insert(name, SkillUse::Useful);
                    }
                    _ => faults.push(format!("{at} skills.{name}: \"always\" or \"useful\"")),
                }
            }
        }
        Some(_) => faults.push(format!(
            "{at} skills: a table of skill names, each \"always\" or \"useful\""
        )),
    }
    given.then_some(named)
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
            "skills",
        ],
        "review" => &["type", "kind", "brief", "limit", "when", "skills"],
        "command" => &["type", "run", "timeout_secs", "receipt", "session", "limit"],
        "park" => &["type", "reason", "when"],
        "group" => &["type", "members"],
        _ => &["type", "session", "limit"],
    }
}

/// The step of `[models]` a `models` setting names.
pub fn models_step(name: &str) -> Option<crate::values::runner::JobKind> {
    use crate::values::runner::JobKind;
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
                    && window >= super::pipeline::MIN_COMPACT_WINDOW_TOKENS as i64 =>
            {
                node.compact_window_tokens = window as u64;
            }
            _ => faults.push(format!(
                "{at} compact_window_tokens: a job node needs a whole number of at least {}",
                super::pipeline::MIN_COMPACT_WINDOW_TOKENS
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
    if own.contains(&"skills") {
        node.skills = skills(&at, table.remove("skills"), faults);
    }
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

pub mod fixtures;
#[cfg(test)]
mod group;
#[cfg(test)]
mod limits;
#[cfg(test)]
pub mod plan;
#[cfg(test)]
pub mod tests;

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
    pub fn name(&self, kind: TicketKind) -> &str {
        match self {
            PipelineSetting::One(name) => name,
            PipelineSetting::ByKind(names) => {
                names.get(kind_word(kind)).map_or("default", String::as_str)
            }
        }
    }

    /// Each name it gives, with the key that gives it.
    pub fn names(&self) -> Vec<(String, &str)> {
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

impl Loaded {
    /// The pipeline selected for this ticket kind, with the built-in fallback.
    pub fn for_kind(
        &self,
        setting: Option<&PipelineSetting>,
        kind: crate::values::ticket::TicketKind,
    ) -> &'static crate::values::pipeline::Pipeline {
        let name = setting.map_or("default", |setting| setting.name(kind));
        self.get(name)
            .unwrap_or_else(crate::values::pipeline::Pipeline::default_pipeline)
    }
}
