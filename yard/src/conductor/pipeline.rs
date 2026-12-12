//! A ticket's step order as data: named nodes, each of a type, and the node
//! each outcome leads to (`docs/design/pipeline.md`, section 1). The
//! position is found by walking it from the start.
//!
//! Only the built-in default exists yet, and it is today's order. What a
//! node does stays its type's: whether a node is done is read from the
//! folded record, keyed on the head where the type says so.

use std::fmt::Write as _;
use std::sync::LazyLock;

use super::event::default_review_node;
use super::position::{Facts, Shape};
use super::rounds::Limit;
use super::step::{ParkReason, Step};
use crate::store::ReviewKind;

/// The brief a `job` node runs. Each has its own rule for being done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Brief {
    Questions,
    Diagnose,
    Build,
    /// The repair of a failed local check. The check step runs it today.
    Repair,
    Fix,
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
            Brief::Repair => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Brief::Questions => "questions",
            Brief::Diagnose => "diagnose",
            Brief::Build => "build",
            Brief::Repair => "check-repair",
            Brief::Fix => "fix",
        }
    }
}

/// What the engine does at a node, and so which outcomes it can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeType {
    Job(Brief),
    Review(ReviewKind),
    Check,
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
            NodeType::Publish => "publish",
            NodeType::WaitCi => "wait_ci",
            NodeType::Merge => "merge",
        }
    }

    /// The outcomes a node of this type can end with.
    pub fn outcomes(self) -> &'static [&'static str] {
        match self {
            NodeType::Job(_) => &["done", "question", "blocked"],
            NodeType::Review(_) => &["approved", "findings"],
            NodeType::Check | NodeType::WaitCi => &["pass", "fail"],
            NodeType::Publish => &["done"],
            NodeType::Merge => &["merged"],
        }
    }
}

/// A node runs only for some tickets; the rest pass through on `done`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// A bug, or a ticket marked `diagnose_first`.
    Diagnoses,
    /// A head the merge found touching the repo's `second_review` paths,
    /// with no approval of it (move.md, "A second review for named paths").
    SecondReview,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub name: String,
    pub kind: NodeType,
    /// Each routed outcome and the node it leads to. An outcome with no
    /// edge is the type's to handle (a park), as `wait_ci` `fail` is.
    pub edges: Vec<(String, String)>,
    pub limit: Option<Limit>,
    pub when: Option<When>,
    /// A `job` node's session. Reviews are always fresh and take none.
    pub session: Session,
    /// The context size at which the harness compacts the session of this
    /// node's job.
    pub compact_window_tokens: u64,
    /// A smaller window for the resume that enters the node: a session over
    /// it is compacted at the start of the node's job. `None`: the node's
    /// `compact_window_tokens`.
    pub enter_window_tokens: Option<u64>,
}

impl Node {
    fn new(name: &str, kind: NodeType, edges: &[(&str, &str)]) -> Node {
        Node {
            name: name.to_string(),
            kind,
            edges: edges
                .iter()
                .map(|(outcome, to)| (outcome.to_string(), to.to_string()))
                .collect(),
            limit: None,
            when: None,
            session: Session::Continue,
            compact_window_tokens: COMPACT_WINDOW_TOKENS,
            enter_window_tokens: None,
        }
    }

    fn edge(&self, outcome: &str) -> Option<&str> {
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
}

/// Whether a node is done, read from the record.
enum State {
    /// Done, with this outcome: the walk follows its edge.
    Done(&'static str),
    /// Not done: the position is this step.
    Run(Step),
}

static DEFAULT: LazyLock<Pipeline> = LazyLock::new(Pipeline::built_in);

impl Pipeline {
    /// The pipeline a ticket runs with no `[pipeline]` in config.
    pub fn default_pipeline() -> &'static Pipeline {
        &DEFAULT
    }

    /// Today's order:
    ///
    /// ```text
    /// questions → diagnose (bugs) → build → check → publish → wait_ci → code_review → behaviour_review → second_review (named paths) → merge
    ///                                        ↑                                                  │ findings         │ findings
    ///                                        └──────────────────── fix ←────────────────────────┴──────────────────┘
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
        });
        let mut fix = Node::new("fix", NodeType::Job(Brief::Fix), &[("done", "check")]);
        fix.limit = Some(Limit::ROUNDS);
        // The question pass runs before the work has a shape: its session
        // is its own.
        let mut questions = Node::new(
            "questions",
            NodeType::Job(Brief::Questions),
            &[("done", "diagnose")],
        );
        questions.session = Session::Fresh;
        // A review by a third model family, for a head that touches the
        // repo's `second_review` paths: the merge step finds the head does.
        let mut second_review = Node::new(
            "second_review",
            NodeType::Review(ReviewKind::Code),
            &[("approved", "merge"), ("findings", "fix")],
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
                    &[("pass", "publish"), ("fail", "repair")],
                ),
                repair,
                Node::new("publish", NodeType::Publish, &[("done", "wait_ci")]),
                Node::new("wait_ci", NodeType::WaitCi, &[("pass", "code_review")]),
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
                Node::new("merge", NodeType::Merge, &[]),
            ],
            rounds_node: Some("fix".to_string()),
        }
    }

    pub fn node(&self, name: &str) -> Option<&Node> {
        self.nodes.iter().find(|node| node.name == name)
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

    /// The limit `rounds_before` counts toward: the round rule.
    pub fn rounds_limit(&self) -> Limit {
        self.rounds_node
            .as_deref()
            .and_then(|name| self.node(name))
            .and_then(|node| node.limit)
            .unwrap_or(Limit::ROUNDS)
    }

    /// The first step the record does not show as done, walking from the
    /// start: a done node is passed along the edge of its outcome. A node
    /// reached a second time is on a fix round: a `review` node runs its
    /// verify then, so one set of edges gives the first pass and every
    /// round.
    pub fn walk(&self, shape: Shape, facts: &Facts) -> Step {
        // The claim comes before the first node; it is not one.
        if facts.worktree.is_none() {
            return Step::Claim;
        }
        // An answer named a node: it runs next, whether or not the walk's
        // edges would come to it.
        if let Some(node) = facts.sent_back.as_deref().and_then(|name| self.node(name))
            && let NodeType::Job(brief) = node.kind
            && let Some(step) = brief.step()
        {
            return step;
        }
        let mut visits: Vec<(&str, u32)> = Vec::new();
        let Some(mut at) = self.nodes.first() else {
            return self.guard(facts);
        };
        loop {
            let count = match visits.iter_mut().find(|(name, _)| *name == at.name) {
                Some((_, count)) => {
                    *count += 1;
                    *count
                }
                None => {
                    visits.push((&at.name, 1));
                    1
                }
            };
            // A lap that comes round a third time is not a round any rule
            // knows: the merge guard names what is not done.
            if count > 2 {
                return self.guard(facts);
            }
            let outcome = match self.state(at, shape, facts, count > 1) {
                State::Run(step) => return step,
                State::Done(outcome) => outcome,
            };
            match at.edge(outcome).and_then(|to| self.node(to)) {
                Some(next) => at = next,
                None => return self.guard(facts),
            }
        }
    }

    /// Whether `node` is done, by its type's rule.
    fn state(&self, node: &Node, shape: Shape, facts: &Facts, again: bool) -> State {
        let head = facts.head.as_ref();
        match node.kind {
            // An answer sent the ticket back here: it runs again, whatever
            // its rule says (its `when` too), until a job of it ends done.
            NodeType::Job(brief) if facts.rerunning(&node.name) => match brief.step() {
                Some(step) => State::Run(step),
                None => State::Done("done"),
            },
            NodeType::Job(_) if node.when == Some(When::Diagnoses) && !shape.diagnoses() => {
                State::Done("done")
            }
            NodeType::Job(Brief::Questions) => {
                if facts.questions_asked && (facts.questions.is_empty() || facts.questions_answered)
                {
                    State::Done("done")
                } else {
                    State::Run(Step::Questions)
                }
            }
            NodeType::Job(Brief::Diagnose) => {
                let diagnosed = facts.diagnosis.is_some()
                    && facts.cause_not_found().is_none()
                    && !facts.no_ci_job();
                if head.is_some() || diagnosed {
                    State::Done("done")
                } else {
                    State::Run(Step::Diagnose)
                }
            }
            NodeType::Job(Brief::Build) => match head {
                Some(_) => State::Done("done"),
                None => State::Run(Step::Build),
            },
            // Reached only on a check failed on the head: the check step
            // runs the repair.
            NodeType::Job(Brief::Repair) => State::Run(Step::Check),
            NodeType::Job(Brief::Fix) if facts.fix_unverified => State::Done("done"),
            NodeType::Job(Brief::Fix) => State::Run(Step::Fix),
            NodeType::Check if facts.checked.as_ref() == head => State::Done("pass"),
            NodeType::Check
                if facts
                    .check_failed
                    .as_ref()
                    .is_some_and(|failed| Some(&failed.commit) == head) =>
            {
                State::Done("fail")
            }
            NodeType::Check => State::Run(Step::Check),
            NodeType::Publish if facts.pushed.as_ref() != head => State::Run(Step::Push),
            NodeType::Publish if facts.pr.is_none() => State::Run(Step::OpenPr),
            NodeType::Publish => State::Done("done"),
            NodeType::WaitCi if facts.ci_passed.as_ref() == head => State::Done("pass"),
            NodeType::WaitCi => State::Run(Step::WaitCi),
            // Not run yet: it runs only for a head the merge found due one,
            // and after the findings already open are fixed. Once run, its
            // findings and their verifies follow the rule of every review.
            NodeType::Review(_)
                if node.when == Some(When::SecondReview)
                    && !facts.reviewed_nodes.contains(&node.name) =>
            {
                if !facts.second_review_runs() {
                    State::Done("approved")
                } else if !facts.open_findings.is_empty() {
                    State::Done("findings")
                } else {
                    State::Run(Step::Review)
                }
            }
            NodeType::Review(_)
                if !facts.reviewed_nodes.contains(&node.name) || !facts.resolution.is_empty() =>
            {
                State::Run(Step::Review)
            }
            // Its findings went to a fix and the walk came round: the fix's
            // scoped verify is this node's job.
            NodeType::Review(_)
                if again && facts.fix_unverified && self.owns_findings(node, facts) =>
            {
                State::Run(Step::Verify)
            }
            NodeType::Review(_) if self.owns_findings(node, facts) => State::Done("findings"),
            NodeType::Review(_) => State::Done("approved"),
            NodeType::Merge => State::Run(self.guard(facts)),
        }
    }

    /// The first `review` node: it takes the findings no node is known to
    /// have raised, and a fix's verify when no finding is open.
    fn first_review(&self) -> Option<&Node> {
        self.nodes
            .iter()
            .find(|node| matches!(node.kind, NodeType::Review(_)))
    }

    /// Whether `node` has a finding of its own open. A fix with no finding
    /// open (a CI fix) is still unverified: the first `review` node has it.
    fn owns_findings(&self, node: &Node, facts: &Facts) -> bool {
        let first = self
            .first_review()
            .is_some_and(|first| first.name == node.name);
        if facts.open_findings.is_empty() {
            return first && facts.fix_unverified;
        }
        facts.open_findings.iter().any(|id| {
            match facts.raised_under.iter().find(|(_, known)| known == id) {
                Some((raised, _)) => *raised == node.name,
                None => first,
            }
        })
    }

    /// The `review` node the next review of `kind` is the job of.
    pub fn review_node(&self, kind: ReviewKind) -> &str {
        self.nodes
            .iter()
            .find(|node| node.kind == NodeType::Review(kind))
            .map_or_else(|| default_review_node(kind), |node| node.name.as_str())
    }

    /// The `review` node the verify of the fix awaiting it is the job of:
    /// the first with a finding of its own open.
    pub fn verify_node(&self, facts: &Facts) -> &str {
        self.nodes
            .iter()
            .filter(|node| matches!(node.kind, NodeType::Review(_)))
            .find(|node| self.owns_findings(node, facts))
            .or_else(|| self.first_review())
            .map_or("code_review", |node| node.name.as_str())
    }

    /// The merge guard: the merge runs only on a head checked, pushed with a
    /// PR, green in CI, read by every `review` node of the pipeline, with
    /// any fix verified and no finding open. Otherwise the ticket goes back
    /// to the first of these not done, whatever the edges say.
    fn guard(&self, facts: &Facts) -> Step {
        let head = facts.head.as_ref();
        let mut reviews = self
            .nodes
            .iter()
            .filter(|node| matches!(node.kind, NodeType::Review(_)))
            .filter(|node| node.when != Some(When::SecondReview) || facts.second_review_runs())
            .map(|node| &node.name);
        if head.is_none() {
            Step::Build
        } else if facts.checked.as_ref() != head {
            Step::Check
        } else if facts.pushed.as_ref() != head {
            Step::Push
        } else if facts.pr.is_none() {
            Step::OpenPr
        } else if facts.ci_passed.as_ref() != head {
            Step::WaitCi
        } else if !reviews.all(|name| facts.reviewed_nodes.contains(name))
            || !facts.resolution.is_empty()
        {
            Step::Review
        } else if facts.fix_unverified {
            Step::Verify
        } else if !facts.open_findings.is_empty() {
            Step::Fix
        } else {
            Step::Merge
        }
    }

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
                Some(When::SecondReview) => line.push_str("  [second_review paths only]"),
                None => {}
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
                let _ = write!(line, " park {} {reason}]", limit.park);
            }
            let _ = writeln!(text, "{}", line.trim_end());
        }
        if let Some(node) = &self.rounds_node {
            let _ = writeln!(text, "rounds_before counts toward: {node}");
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
    fn the_default_is_today_s_order_with_its_edges_and_limits() {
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
                "publish",
                "wait_ci",
                "code_review",
                "behaviour_review",
                "second_review",
                "fix",
                "merge"
            ]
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
            "check             check               pass → publish, fail → repair",
            "behaviour_review  review (behaviour)  approved → second_review, findings → fix",
            "second_review     review (code)       approved → merge, findings → fix  [second_review paths only]",
            "fix               job (fix)           done → check  [limit: alert 4, park 6 round_limit]",
            "merge             merge               merged → after-merge",
        ] {
            assert!(table.contains(line), "{line}\n{table}");
        }
    }

    fn sha(text: &str) -> crate::types::CommitSha {
        crate::types::CommitSha(text.to_string())
    }

    /// The outcome `node` is done with, `None` when it still runs.
    fn done_with(
        pipeline: &Pipeline,
        node: &str,
        facts: &Facts,
        again: bool,
    ) -> Option<&'static str> {
        let node = pipeline.node(node).unwrap();
        match pipeline.state(
            node,
            Shape::from(crate::store::TicketKind::Task),
            facts,
            again,
        ) {
            State::Done(outcome) => Some(outcome),
            State::Run(_) => None,
        }
    }

    /// A head checked, pushed, in a PR and green, both reviews recorded,
    /// and finding 3 open that the behaviour review raised.
    fn facts_with_a_behaviour_finding() -> Facts {
        Facts {
            head: Some(sha("c1")),
            checked: Some(sha("c1")),
            pushed: Some(sha("c1")),
            pr: Some(crate::types::PrNumber(5)),
            ci_passed: Some(sha("c1")),
            reviewed: vec![ReviewKind::Code, ReviewKind::Behaviour],
            reviewed_nodes: vec!["code_review".to_string(), "behaviour_review".to_string()],
            raised_under: vec![("behaviour_review".to_string(), crate::types::FindingId(3))],
            open_findings: vec![crate::types::FindingId(3)],
            ..Facts::default()
        }
    }

    #[test]
    fn a_review_node_s_outcome_is_read_from_its_own_findings() {
        let pipeline = Pipeline::default_pipeline();
        let mut facts = facts_with_a_behaviour_finding();
        assert_eq!(
            done_with(pipeline, "code_review", &facts, false),
            Some("approved")
        );
        assert_eq!(
            done_with(pipeline, "behaviour_review", &facts, false),
            Some("findings")
        );
        // The same after a fix: the verify is the job of the node whose
        // findings it judges, and no other node runs it.
        facts.fix_unverified = true;
        assert_eq!(
            done_with(pipeline, "code_review", &facts, true),
            Some("approved")
        );
        assert_eq!(done_with(pipeline, "behaviour_review", &facts, true), None);
        assert_eq!(pipeline.verify_node(&facts), "behaviour_review");
        // A fix with no finding open (a CI fix) is the first node's.
        facts.open_findings.clear();
        assert_eq!(done_with(pipeline, "code_review", &facts, true), None);
        assert_eq!(pipeline.verify_node(&facts), "code_review");
    }

    #[test]
    fn the_merge_guard_wants_every_review_node_not_every_kind() {
        let mut pipeline = Pipeline::default_pipeline().clone();
        let at = pipeline
            .nodes
            .iter()
            .position(|node| node.name == "behaviour_review")
            .unwrap();
        let second = Node::new(
            "second_code_review",
            NodeType::Review(ReviewKind::Code),
            &[("approved", "merge"), ("findings", "fix")],
        );
        pipeline.nodes.insert(at + 1, second);
        let mut facts = facts_with_a_behaviour_finding();
        facts.open_findings.clear();
        facts.raised_under.clear();
        // The first code review is recorded; the second is not.
        assert_eq!(pipeline.guard(&facts), Step::Review);
        facts.reviewed_nodes.push("second_code_review".to_string());
        assert_eq!(pipeline.guard(&facts), Step::Merge);
    }

    /// An answer's `--then` runs that node whatever its `when` says and
    /// whether or not the walk's edges would come to it.
    #[test]
    fn an_answer_s_node_runs_even_when_its_condition_or_the_edges_skip_it() {
        let pipeline = Pipeline::default_pipeline();
        let task = Shape::from(crate::store::TicketKind::Task);
        let mut facts = facts_with_a_behaviour_finding();
        facts.worktree = Some(crate::ports::git::Worktree {
            path: "w".into(),
            branch: "b".to_string(),
        });
        facts.open_findings.clear();
        facts.raised_under.clear();
        facts.sent_back = Some("diagnose".to_string());
        assert_eq!(pipeline.walk(task, &facts), Step::Diagnose);
        // Every review approved: the edges go straight to merge, never fix.
        facts.sent_back = Some("fix".to_string());
        assert_eq!(pipeline.walk(task, &facts), Step::Fix);
        facts.sent_back = None;
        assert_ne!(pipeline.walk(task, &facts), Step::Fix);
    }

    /// `yard answer --then`: an earlier job node, or the one that asked, is
    /// taken; a later node, a node of no type that runs on an answer, and a
    /// node this pipeline does not have (another pipeline's) are refused.
    #[test]
    fn then_names_an_earlier_job_node_of_this_pipeline() {
        let pipeline = Pipeline::default_pipeline();
        assert_eq!(pipeline.refuse_then("diagnose", "build"), None);
        assert_eq!(pipeline.refuse_then("build", "fix"), None);
        assert_eq!(pipeline.refuse_then("build", "build"), None);
        assert_eq!(pipeline.refuse_then("questions", "merge"), None);
        let refused = |then, asked| pipeline.refuse_then(then, asked).unwrap();
        assert!(
            refused("fix", "build").contains("comes after build"),
            "{}",
            refused("fix", "build")
        );
        assert!(refused("build", "diagnose").contains("never ahead"));
        assert!(
            refused("format", "build").contains("pipeline default has no node format"),
            "{}",
            refused("format", "build")
        );
        assert!(refused("check", "fix").contains("not a job node"));
        assert!(refused("repair", "fix").contains("only on a failed check"));
    }
}
