//! Pipeline schema, built-in order, labels and round limits below storage.
//! Edit for: nodes, edges and their passive defaults. Pure history walking lives
//! alongside this schema in `pipeline_history.rs`, with facts and placement.

use super::rounds::Limit;
use super::step::{ParkReason, Step};
use super::ticket::ReviewKind;
use std::fmt::Write as _;
use std::sync::LazyLock;

/// The pipeline node of the second review for named paths.
pub const SECOND_REVIEW: &str = "second_review";

/// The pipeline node of the job a CI failure starts (ci-throughput.md,
/// section 3). A `fix-ci` job node goes by this name: its `fix.done` is
/// told from a review fix's by it.
pub const FIX_CI_NODE: &str = "fix_ci";

/// The brief a `job` node runs. Each has its own rule for being done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Brief {
    Questions,
    Diagnose,
    Build,
    /// The repair of a failed local check. The check step runs it today.
    Repair,
    Fix,
    /// The fix of a CI failure that stood after wait_ci's own rerun: the
    /// fix step runs it, on the failure alone.
    FixCi,
    /// The plan of the change, posted on the ticket before the build.
    Plan,
    /// The read of the plan against the ticket and the docs, on a family
    /// other than the planner's: `done`, or `findings` back to the plan.
    PlanVerify,
}

impl Brief {
    /// The step that runs a job of this brief on demand, as `yard answer
    /// --then` asks. A repair runs only on a failed check: none.
    pub fn step(self) -> Option<Step> {
        match self {
            Brief::Questions => Some(Step::Questions),
            Brief::Diagnose => Some(Step::Diagnose),
            Brief::Build => Some(Step::Build),
            Brief::Fix => Some(Step::Fix),
            Brief::Plan => Some(Step::Plan),
            Brief::PlanVerify => Some(Step::PlanVerify),
            Brief::Repair | Brief::FixCi => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Brief::Questions => "questions",
            Brief::Diagnose => "diagnose",
            Brief::Build => "build",
            Brief::Repair => "check-repair",
            Brief::Fix => "fix",
            Brief::FixCi => "fix-ci",
            Brief::Plan => "plan",
            Brief::PlanVerify => "plan-verify",
        }
    }
}

/// What the engine does at a node, and so which outcomes it can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeType {
    Job(Brief),
    Review(ReviewKind),
    Check,
    /// Runs the node's configured command in the worktree, as the check
    /// runs: through the build slot, with the check's environment.
    Command,
    /// Parks the ticket with the node's `reason`; an unpark leaves by its
    /// `released` edge.
    Park,
    /// The check and reviews its `members` name, run on one head: it ends
    /// when every one has, with one outcome.
    Group,
    Publish,
    WaitCi,
    Merge,
}

impl NodeType {
    pub fn name(self) -> &'static str {
        match self {
            NodeType::Job(_) => "job",
            NodeType::Review(_) => "review",
            NodeType::Check => "check",
            NodeType::Command => "command",
            NodeType::Park => "park",
            NodeType::Group => "group",
            NodeType::Publish => "publish",
            NodeType::WaitCi => "wait_ci",
            NodeType::Merge => "merge",
        }
    }

    /// The outcomes a node of this type can end with.
    pub fn outcomes(self) -> &'static [&'static str] {
        match self {
            NodeType::Job(Brief::PlanVerify) => &["done", "findings", "question", "blocked"],
            NodeType::Job(_) => &["done", "question", "blocked"],
            NodeType::Review(_) => &["approved", "findings"],
            NodeType::Check | NodeType::Command | NodeType::Group | NodeType::WaitCi => {
                &["pass", "fail"]
            }
            NodeType::Park => &["released"],
            NodeType::Publish => &["done"],
            NodeType::Merge => &["merged"],
        }
    }

    /// The outcomes a node of this type leads on by an edge, each of which
    /// must name one. The others are the type's own: a job's `question` and
    /// `blocked` park, `wait_ci` `fail` parks `ci_failed` when no edge
    /// names it, and `merged` goes to the after-merge work, which is not a
    /// node.
    pub fn routed(self) -> &'static [&'static str] {
        match self {
            // A plan verify's findings go back to the plan, which revises
            // it (D-1198-1).
            NodeType::Job(Brief::PlanVerify) => &["done", "findings"],
            NodeType::Job(_) | NodeType::Publish => &["done"],
            NodeType::Review(_) => &["approved", "findings"],
            NodeType::Check | NodeType::Command | NodeType::Group => &["pass", "fail"],
            NodeType::Park => &["released"],
            NodeType::WaitCi => &["pass"],
            NodeType::Merge => &[],
        }
    }

    /// The outcomes a node of this type may lead on by an edge: the routed
    /// ones, and `wait_ci` `fail`, which leads to a `fix-ci` job when an
    /// edge names one and parks `ci_failed` when none does.
    pub fn may_route(self, outcome: &str) -> bool {
        self.routed().contains(&outcome) || (self == NodeType::WaitCi && outcome == "fail")
    }
}

/// A node runs only for some tickets; the rest pass through on `done`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// `when = "diagnose_first"`: a ticket diagnosed before its build, a bug
    /// or one marked `diagnose_first`. The default's `diagnose`.
    Diagnoses,
    /// `when = "bug"`: a bug only.
    Bug,
    /// `when = { label = "<label>" }`: a ticket carrying the label only.
    /// The label is one [`gate_label`] kept.
    Label(&'static str),
    /// A head the merge found touching the repo's `second_review` paths,
    /// with no approval of it (move.md, "A second review for named paths").
    SecondReview,
}

/// Every label a `when` names, kept for the life of the process, one copy
/// each, in the order first loaded. Nothing caps it: a config refused after
/// its labels were read keeps only their text, and a later config loads as
/// if it had not been tried.
static GATES: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());

/// Each distinct set of gate labels a ticket carried, kept so a [`Labels`]
/// is a `Copy` reference to one.
static CARRIED: std::sync::Mutex<Vec<&'static [&'static str]>> = std::sync::Mutex::new(Vec::new());

fn locked<T>(mutex: &'static std::sync::Mutex<T>) -> std::sync::MutexGuard<'static, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// `label` as a gate of `when`, kept for the life of the process: the copy
/// kept before when there is one.
pub fn gate_label(label: &str) -> &'static str {
    let mut gates = locked(&GATES);
    if let Some(known) = gates.iter().find(|known| **known == label) {
        return known;
    }
    let leaked: &'static str = Box::leak(label.to_string().into_boxed_str());
    gates.push(leaked);
    leaked
}

/// Which of the labels a `when` gates on a ticket carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Labels(&'static [&'static str]);

impl Labels {
    /// The gate labels among `labels`, a ticket's.
    pub fn of(labels: &[String]) -> Labels {
        let carried: Vec<&'static str> = locked(&GATES)
            .iter()
            .copied()
            .filter(|gate| labels.iter().any(|label| label == gate))
            .collect();
        if carried.is_empty() {
            return Labels::default();
        }
        let mut kept = locked(&CARRIED);
        if let Some(known) = kept.iter().find(|known| **known == carried.as_slice()) {
            return Labels(known);
        }
        let leaked: &'static [&'static str] = Box::leak(carried.into_boxed_slice());
        kept.push(leaked);
        Labels(leaked)
    }

    /// Whether the ticket carries `label`, a gate label.
    pub fn carries(self, label: &str) -> bool {
        self.0.contains(&label)
    }
}

/// A `command` node's settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    /// The command line, run as the check's is.
    pub run: String,
    /// In place of the repo's `check_timeout_secs`.
    pub timeout_secs: Option<u64>,
    /// A pass leaves a receipt, and a receipt answers a later run on the
    /// same tree (pipeline.md section 5). Only for a command whose one
    /// result is its exit status for the tree.
    pub receipt: bool,
}

/// Which session a `job` node's job runs in (`docs/design/pipeline.md`,
/// section 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    /// The lane's author session, resumed: the default for `job` nodes.
    Continue,
    /// A new session that ends with the job and is never resumed.
    Fresh,
}

/// The window a lane's session compacts at, when a node sets none.
pub const COMPACT_WINDOW_TOKENS: u64 = 150_000;

/// The smallest `compact_window_tokens` Claude Code accepts.
pub const MIN_COMPACT_WINDOW_TOKENS: u64 = 100_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub name: String,
    pub kind: NodeType,
    /// Each routed outcome and the node it leads to. An outcome with no
    /// edge is the type's to handle (a park), as `wait_ci` `fail` is when
    /// no edge names it.
    pub edges: Vec<(String, String)>,
    pub limit: Option<Limit>,
    pub when: Option<When>,
    /// A `command` node's command; `None` on every other type.
    pub command: Option<Command>,
    /// A `job` node's session; `None` is `continue`. Reviews are always fresh.
    pub session: Option<Session>,
    /// A `job` node's `form`, when config names one: a shipped form or a
    /// `[forms.<name>]`. `None`: its brief's shipped form.
    pub form: Option<String>,
    /// A `job` node's `models` list, when config names one.
    pub models: Option<String>,
    /// A `park` node's reason; `None` on every other type.
    pub reason: Option<ParkReason>,
    /// A `group` node's members, in the order they are shown: `check` and `review`
    /// nodes of the pipeline, by name. Empty on every other type.
    pub members: Vec<String>,
    /// The context size at which the harness compacts the session of this
    /// node's job.
    pub compact_window_tokens: u64,
    /// The skills a `job` or `review` node names, by name (skills.md). One
    /// not named is off. `None` with no `skills` key.
    pub skills: Option<std::collections::BTreeMap<String, SkillUse>>,
}

/// How a node's job is given a skill it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SkillUse {
    /// Its full text is in the brief.
    Always,
    /// The brief names it and says how to open it.
    Useful,
}

impl Node {
    pub fn new(name: &str, kind: NodeType, edges: &[(&str, &str)]) -> Node {
        Node {
            name: name.to_string(),
            kind,
            edges: edges
                .iter()
                .map(|(outcome, to)| (outcome.to_string(), to.to_string()))
                .collect(),
            limit: None,
            when: None,
            command: None,
            session: None,
            form: None,
            models: None,
            reason: None,
            members: Vec::new(),
            compact_window_tokens: COMPACT_WINDOW_TOKENS,
            skills: Default::default(),
        }
    }

    pub fn edge(&self, outcome: &str) -> Option<&str> {
        self.edges
            .iter()
            .find(|(known, _)| known == outcome)
            .map(|(_, to)| to.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pipeline {
    pub name: String,
    /// The walk starts at the first.
    pub nodes: Vec<Node>,
    /// The node whose `limit` a ticket's `rounds_before` counts toward.
    pub rounds_node: Option<String>,
    /// `unreviewed = true`: the owner let this pipeline merge on passed CI
    /// with no review. Never set by a role or a lane (pipeline.md section 1).
    pub unreviewed: bool,
}

static DEFAULT: LazyLock<Pipeline> = LazyLock::new(Pipeline::built_in);

impl Pipeline {
    /// The pipeline a ticket runs with no `[pipeline]` in config.
    pub fn default_pipeline() -> &'static Pipeline {
        &DEFAULT
    }

    /// Review before the first push (ci-throughput.md, section 2):
    ///
    /// ```text
    /// questions → diagnose (bugs) → build → check → code_review → behaviour_review → second_review (named paths) → publish → wait_ci → merge
    ///                                        ↑                          │ findings         │ findings          │ fail
    ///                                        ├────────── fix ←──────────┴──────────────────┘                   │
    ///                                        └───────────────────────── fix_ci ←───────────────────────────────┘
    /// ```
    fn built_in() -> Pipeline {
        let mut diagnose = Node::new(
            "diagnose",
            NodeType::Job(Brief::Diagnose),
            &[("done", "build")],
        );
        diagnose.when = Some(When::Diagnoses);
        let mut repair = Node::new("repair", NodeType::Job(Brief::Repair), &[("done", "check")]);
        repair.limit = Some(Limit {
            alert: None,
            park: 2,
            reason: ParkReason::JobFailed,
            per_unpark: None,
            max_round: None,
        });
        let mut fix = Node::new("fix", NodeType::Job(Brief::Fix), &[("done", "check")]);
        fix.limit = Some(Limit::ROUNDS);
        let mut fix_ci = Node::new(
            FIX_CI_NODE,
            NodeType::Job(Brief::FixCi),
            &[("done", "check")],
        );
        fix_ci.limit = Some(Limit::FIX_CI);
        // The question pass is `continue`, the default: it starts the lane's
        // author session, and diagnose or build resumes it instead of reading
        // the ticket, docs and code again (t-1083).
        let questions = Node::new(
            "questions",
            NodeType::Job(Brief::Questions),
            &[("done", "diagnose")],
        );
        // The second review (move.md section 10), for a head that touches the
        // repo's `second_review` paths: the merge step finds the head does.
        let mut second_review = Node::new(
            "second_review",
            NodeType::Review(ReviewKind::Code),
            &[("approved", "publish"), ("findings", "fix")],
        );
        second_review.when = Some(When::SecondReview);
        Pipeline {
            name: "default".to_string(),
            nodes: vec![
                questions,
                diagnose,
                Node::new("build", NodeType::Job(Brief::Build), &[("done", "check")]),
                Node::new(
                    "check",
                    NodeType::Check,
                    &[("pass", "code_review"), ("fail", "repair")],
                ),
                repair,
                Node::new(
                    "code_review",
                    NodeType::Review(ReviewKind::Code),
                    &[
                        ("approved", "behaviour_review"),
                        ("findings", "behaviour_review"),
                    ],
                ),
                Node::new(
                    "behaviour_review",
                    NodeType::Review(ReviewKind::Behaviour),
                    &[("approved", "second_review"), ("findings", "fix")],
                ),
                second_review,
                fix,
                fix_ci,
                Node::new("publish", NodeType::Publish, &[("done", "wait_ci")]),
                Node::new(
                    "wait_ci",
                    NodeType::WaitCi,
                    &[("pass", "merge"), ("fail", FIX_CI_NODE)],
                ),
                Node::new("merge", NodeType::Merge, &[]),
            ],
            rounds_node: Some("fix".to_string()),
            unreviewed: false,
        }
    }

    /// The configured pipeline `pipeline`, kept for the life of the process:
    /// a ticket's shape carries a `&'static` one. One equal to a pipeline kept
    /// before is that one, so loading the same config again keeps nothing
    /// more.
    pub fn keep(pipeline: Pipeline) -> &'static Pipeline {
        static KEPT: std::sync::Mutex<Vec<&'static Pipeline>> = std::sync::Mutex::new(Vec::new());
        if pipeline == *Pipeline::default_pipeline() {
            return Pipeline::default_pipeline();
        }
        let mut kept = KEPT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(known) = kept.iter().find(|known| ***known == pipeline) {
            return known;
        }
        let leaked: &'static Pipeline = Box::leak(Box::new(pipeline));
        kept.push(leaked);
        leaked
    }

    pub fn node(&self, name: &str) -> Option<&Node> {
        self.nodes.iter().find(|node| node.name == name)
    }

    /// The `group` node `name` is a member of.
    pub fn group_of(&self, name: &str) -> Option<&Node> {
        self.nodes
            .iter()
            .find(|node| node.members.iter().any(|member| member == name))
    }

    /// The nodes `group` lists, in its order.
    pub fn members<'a>(&'a self, group: &'a Node) -> impl Iterator<Item = &'a Node> {
        group.members.iter().filter_map(|name| self.node(name))
    }

    /// The `job` node an author's job of node `name` runs as: a merge
    /// repair (`merge`), which runs inside `wait_ci` and is no node, runs as
    /// the `fix` node does, on the author's session. `None` for a name that
    /// is no `job` node.
    pub fn author_node(&self, name: &str) -> Option<&Node> {
        let name = match name {
            "merge" => "fix",
            name => name,
        };
        self.node(name)
            .filter(|node| matches!(node.kind, NodeType::Job(_)))
    }

    /// Why `then` cannot be the node a `question` asked at `asked` is sent
    /// back to by `yard answer --then`, or `None` when it can: it must be
    /// a `job` node of this pipeline that can run on demand, and come no
    /// later than the node that asked. `asked` is the asking job's node; a
    /// merge repair (`merge`) or one this pipeline does not name asked at
    /// its end.
    pub fn refuse_then(&self, then: &str, asked: &str) -> Option<String> {
        let name = &self.name;
        let Some(at) = self.nodes.iter().position(|node| node.name == then) else {
            return Some(format!(
                "`--then {then}`: pipeline {name} has no node {then}"
            ));
        };
        let NodeType::Job(brief) = self.nodes[at].kind else {
            return Some(format!(
                "`--then {then}`: {then} is a {} node, not a job node",
                self.nodes[at].kind.name()
            ));
        };
        if brief.step().is_none() {
            return Some(format!(
                "`--then {then}`: {then} runs only on a failed check, not on an answer"
            ));
        }
        let asking = self
            .nodes
            .iter()
            .position(|node| node.name == asked)
            .unwrap_or(self.nodes.len());
        if at > asking {
            return Some(format!(
                "`--then {then}`: {then} comes after {asked}, the node that asked: an answer \
                 sends a ticket back, never ahead"
            ));
        }
        None
    }

    /// Whether a CI failure that stands after wait_ci's own rerun leads to
    /// a `fix_ci` job: a `wait_ci` node's `fail` has an edge.
    pub fn fixes_ci(&self) -> bool {
        self.nodes
            .iter()
            .any(|node| node.kind == NodeType::WaitCi && node.edge("fail").is_some())
    }

    /// The limit `rounds_before` counts toward: the round rule. The
    /// `rounds_node`'s, else the first `fix` job node's that has one.
    pub fn rounds_limit(&self) -> Limit {
        self.rounds_node
            .as_deref()
            .and_then(|name| self.node(name))
            .or_else(|| {
                self.nodes
                    .iter()
                    .find(|node| node.kind == NodeType::Job(Brief::Fix) && node.limit.is_some())
            })
            .and_then(|node| node.limit)
            .unwrap_or(Limit::ROUNDS)
    }
}

impl Pipeline {
    /// `yard pipeline show`: one line per node, its type and its edges.
    pub fn table(&self) -> String {
        let width = self
            .nodes
            .iter()
            .map(|node| node.name.len())
            .max()
            .unwrap_or(0)
            .max("node".len());
        let mut text = format!("pipeline {}\n", self.name);
        let _ = writeln!(text, "{:width$}  {:18}  edges", "node", "type");
        for node in &self.nodes {
            let kind = match node.kind {
                NodeType::Job(brief) => format!("job ({})", brief.name()),
                NodeType::Review(kind) => format!("review ({})", review_name(kind)),
                NodeType::Command => match &node.command {
                    Some(command) => format!("command ({})", command.run),
                    None => "command".to_string(),
                },
                other => other.name().to_string(),
            };
            let mut edges: Vec<String> = node
                .edges
                .iter()
                .map(|(outcome, to)| format!("{outcome} → {to}"))
                .collect();
            if node.kind == NodeType::Merge {
                edges.push("merged → after-merge".to_string());
            }
            let mut line = format!("{:width$}  {kind:18}  {}", node.name, edges.join(", "));
            match node.when {
                Some(When::Diagnoses) => line.push_str("  [bugs and diagnose_first only]"),
                Some(When::Bug) => line.push_str("  [bugs only]"),
                Some(When::Label(label)) => line.push_str(&format!("  [label {label} only]")),
                Some(When::SecondReview) => line.push_str("  [second_review paths only]"),
                None => {}
            }
            if !node.members.is_empty() {
                let _ = write!(line, "  [members: {}]", node.members.join(", "));
            }
            if let Some(group) = self.group_of(&node.name) {
                let _ = write!(line, "  [in {}]", group.name);
            }
            if node.command.as_ref().is_some_and(|command| command.receipt) {
                line.push_str("  [receipt]");
            }
            if let Some(limit) = node.limit {
                line.push_str("  [limit:");
                if let Some(alert) = limit.alert {
                    let _ = write!(line, " alert {alert},");
                }
                let reason = serde_json::to_value(limit.reason)
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_string))
                    .unwrap_or_default();
                let _ = write!(line, " park {} {reason}", limit.park);
                if let Some(n) = limit.per_unpark {
                    let _ = write!(line, ", {n} per unpark");
                }
                if let Some(max) = limit.max_round {
                    let _ = write!(line, ", max round {max}");
                }
                line.push(']');
            }
            let _ = writeln!(text, "{}", line.trim_end());
        }
        if let Some(node) = &self.rounds_node {
            let _ = writeln!(text, "rounds_before counts toward: {node}");
        }
        if self.unreviewed {
            let _ = writeln!(text, "unreviewed: merges on passed CI with no review");
        }
        text
    }
}

fn review_name(kind: ReviewKind) -> &'static str {
    match kind {
        ReviewKind::Code => "code",
        ReviewKind::Behaviour => "behaviour",
        ReviewKind::Verify => "verify",
        ReviewKind::Merge => "merge",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_reviews_before_the_first_push_with_its_edges_and_limits() {
        let pipeline = Pipeline::default_pipeline();
        let names: Vec<&str> = pipeline.nodes.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "questions",
                "diagnose",
                "build",
                "check",
                "repair",
                "code_review",
                "behaviour_review",
                "second_review",
                "fix",
                "fix_ci",
                "publish",
                "wait_ci",
                "merge"
            ]
        );
        // Review before the first push: the check leads to the review, the
        // last review to the push, and CI's pass to the merge.
        assert_eq!(
            pipeline.node("check").unwrap().edge("pass"),
            Some("code_review")
        );
        assert_eq!(
            pipeline.node("second_review").unwrap().edge("approved"),
            Some("publish")
        );
        assert_eq!(
            pipeline.node("wait_ci").unwrap().edge("pass"),
            Some("merge")
        );
        // Every edge leads to a node, and every outcome is the type's own.
        for node in &pipeline.nodes {
            for (outcome, to) in &node.edges {
                assert!(
                    node.kind.outcomes().contains(&outcome.as_str()),
                    "{outcome}"
                );
                assert!(pipeline.node(to).is_some(), "{to}");
            }
        }
        assert_eq!(pipeline.node("fix").unwrap().limit, Some(Limit::ROUNDS));
        assert_eq!(pipeline.rounds_limit(), Limit::ROUNDS);
        assert_eq!(
            pipeline.node("behaviour_review").unwrap().edge("findings"),
            Some("fix")
        );
        assert_eq!(pipeline.node("fix").unwrap().edge("done"), Some("check"));
        // A CI failure leads to fix_ci, which carries its own limit.
        assert_eq!(
            pipeline.node("wait_ci").unwrap().edge("fail"),
            Some("fix_ci")
        );
        assert!(pipeline.fixes_ci());
        let fix_ci = pipeline.node("fix_ci").unwrap();
        assert_eq!(fix_ci.kind, NodeType::Job(Brief::FixCi));
        assert_eq!(fix_ci.limit, Some(Limit::FIX_CI));
        assert_eq!(fix_ci.edge("done"), Some("check"));
    }

    #[test]
    fn the_fix_ci_limit_alerts_from_round_3_and_parks_ci_failed_from_round_5() {
        let limit = Limit::FIX_CI;
        let alerts: Vec<bool> = (1..=6).map(|n| limit.starting(n, false).alert).collect();
        assert_eq!(alerts, [false, false, true, true, true, true]);
        let stops: Vec<bool> = (1..=6).map(|n| limit.starting(n, false).stop).collect();
        assert_eq!(stops, [false, false, false, false, true, true]);
        assert_eq!(limit.reason, ParkReason::CiFailed);
    }

    #[test]
    fn the_limit_alerts_from_its_alert_round_and_parks_from_its_park_round() {
        let limit = Pipeline::default_pipeline().rounds_limit();
        let alerts: Vec<bool> = (1..=7).map(|n| limit.starting(n, false).alert).collect();
        assert_eq!(alerts, [false, false, false, true, true, true, true]);
        let stops: Vec<bool> = (1..=7).map(|n| limit.starting(n, false).stop).collect();
        assert_eq!(stops, [false, false, false, false, false, true, true]);
        assert_eq!(limit.reason, ParkReason::RoundLimit);
    }

    #[test]
    fn the_table_names_every_node_type_and_edge() {
        let table = Pipeline::default_pipeline().table();
        assert!(table.starts_with("pipeline default\n"), "{table}");
        for line in [
            "questions         job (questions)     done → diagnose",
            "check             check               pass → code_review, fail → repair",
            "behaviour_review  review (behaviour)  approved → second_review, findings → fix",
            "second_review     review (code)       approved → publish, findings → fix  [second_review paths only]",
            "fix               job (fix)           done → check  [limit: alert 4, park 6 round_limit]",
            "fix_ci            job (fix-ci)        done → check  [limit: alert 3, park 5 ci_failed]",
            "merge             merge               merged → after-merge",
        ] {
            assert!(table.contains(line), "{line}\n{table}");
        }
    }
}
