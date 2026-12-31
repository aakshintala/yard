//! Pure pipeline history walk, membership and merge guard over the shared schema.
//! Lives with Facts/fold and placement below storage and conductor execution.
//! Edit for: interpreting folded history, not schema, loading or configured selection.

use super::event::{Event, default_review_node};
use super::position::{CheckFailed, Facts, PlacedReview, ReviewAsk, Shape};
use super::step::{ParkReason, Step};
use crate::values::ids::TicketId;
use crate::values::pipeline::*;
use crate::values::pipeline::{Brief, FIX_CI_NODE, NodeType, SECOND_REVIEW, When};
use crate::values::ticket::ReviewKind;

impl When {
    /// Whether a ticket of `shape` runs the node.
    fn runs(self, shape: Shape) -> bool {
        match self {
            When::Diagnoses => shape.diagnoses(),
            When::Bug => shape.kind == crate::values::ticket::TicketKind::Bug,
            When::Label(label) => shape.labels.carries(label),
            // The walk decides it from the facts, which a shape lacks.
            When::SecondReview => true,
        }
    }
}

/// Whether a node is done, read from the record.
enum State {
    /// Done, with this outcome: the walk follows its edge.
    Done(&'static str),
    /// Not done: the position is this step.
    Run(Step),
}

impl Pipeline {
    /// Whether the node the walk stops at for `step` has run as often as
    /// its `limit` allows, and no role has acknowledged: the reason it
    /// parks with, and what to say. The fix rounds and the check repair
    /// have their own count and are not asked here.
    pub fn limit_hit(
        &self,
        shape: Shape,
        facts: &Facts,
        step: Step,
    ) -> Option<(ParkReason, String)> {
        let (found, node) = self.walk_to(shape, facts);
        let node = node.filter(|_| found == step)?;
        let limit = node.limit?;
        let key = match node.kind {
            NodeType::Job(Brief::Fix | Brief::Repair | Brief::FixCi) => return None,
            NodeType::Job(brief) => brief.name(),
            NodeType::Command => node.name.as_str(),
            _ => return None,
        };
        let ran = facts.node_runs.get(key).copied().unwrap_or(0);
        limit.starting(ran + 1, facts.acknowledged).stop.then(|| {
            (
                limit.reason,
                format!(
                    "the {} node has run {ran} time(s), its limit; no role has acknowledged",
                    node.name
                ),
            )
        })
    }

    /// The first step the record does not show as done, walking from the
    /// start: a done node is passed along the edge of its outcome. A node
    /// reached a second time is on a fix round: a `review` node runs its
    /// verify then, so one set of edges gives the first pass and every
    /// round.
    pub fn walk(&self, shape: Shape, facts: &Facts) -> Step {
        self.walk_to(shape, facts).0
    }

    /// The `park` node the walk stops at, when it stops at one.
    pub fn park_due(&self, shape: Shape, facts: &Facts) -> Option<&Node> {
        match self.walk_to(shape, facts) {
            (Step::Park, node) => node,
            _ => None,
        }
    }

    /// The `command` node the walk stops at, when it stops at one.
    pub fn command_due(&self, shape: Shape, facts: &Facts) -> Option<&Node> {
        match self.walk_to(shape, facts) {
            (Step::Command, node) => node,
            _ => None,
        }
    }

    /// The `review` node the next review is the job of: the one the walk
    /// stops at when it is not yet read on this head, else the first in
    /// declaration order not yet read (the merge guard sends a ticket to a
    /// review without a walk). None when every one is read.
    pub fn review_due(&self, shape: Shape, facts: &Facts) -> Option<&Node> {
        let facts = &*shape.ruled(facts);
        let unread = |node: &Node| {
            matches!(node.kind, NodeType::Review(_))
                && !self.has_read(&node.name, facts)
                // A second review is its own step (`second_review_step`), not
                // one of the reviews this names.
                && node.when != Some(When::SecondReview)
        };
        match self.walk_to(shape, facts) {
            (Step::Review, Some(node)) if unread(node) => Some(node),
            _ => self.nodes.iter().find(|node| unread(node)),
        }
    }

    /// The `job` node the walk stops at when it runs `step`.
    pub fn job_due(&self, shape: Shape, facts: &Facts, step: Step) -> Option<&Node> {
        match self.walk_to(shape, facts) {
            (found, Some(node)) if found == step && matches!(node.kind, NodeType::Job(_)) => {
                Some(node)
            }
            _ => None,
        }
    }

    /// [`Pipeline::walk`], with the node it stopped at when a node's own
    /// rule stopped it: a group's member, when the walk stops in a group. A
    /// role's `yard ticket place` starts the walk at the node it names in
    /// place of the first, and at the group of a member it names.
    fn walk_to(&self, shape: Shape, facts: &Facts) -> (Step, Option<&Node>) {
        let (step, node, _) = self.walk_visit(shape, facts);
        (step, node)
    }

    /// [`Self::walk_to`], with which visit of the node, or of the member's
    /// group, it stopped on.
    fn walk_visit(&self, shape: Shape, facts: &Facts) -> (Step, Option<&Node>, u32) {
        let facts = &*shape.ruled(facts);
        // The claim comes before the first node; it is not one.
        if facts.worktree.is_none() {
            return (Step::Claim, None, 1);
        }
        // An answer named a node: it runs next, whether or not the walk's
        // edges would come to it.
        if let Some(node) = facts.sent_back.as_deref().and_then(|name| self.node(name))
            && let NodeType::Job(brief) = node.kind
            && let Some(step) = brief.step()
        {
            return (step, Some(node), 1);
        }
        let mut visits: Vec<(&str, u32)> = Vec::new();
        // The `park` nodes this walk has passed: each is released by an
        // unpark of a park at a `park` node, in order.
        let mut parks = 0;
        // A review's `findings` taken since the last job node.
        let mut carried = false;
        let start = facts
            .placed
            .as_deref()
            .and_then(|name| self.group_of(name).or_else(|| self.node(name)))
            .or_else(|| self.nodes.first());
        let Some(mut at) = start else {
            return (self.guard(facts), None, 1);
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
            // A park node its `when` does not match passes the ticket along
            // `released`, and is not one an unpark releases.
            if at.kind == NodeType::Park && at.when.is_none_or(|when| when.runs(shape)) {
                parks += 1;
                if facts.park_releases < parks {
                    return (Step::Park, Some(at), count);
                }
            }
            let outcome = if at.kind == NodeType::Group {
                match self.group_state(at, shape, facts, count) {
                    Ok(outcome) => outcome,
                    Err((step, member)) => return (step, Some(member), count),
                }
            } else {
                match self.state(at, shape, facts, count) {
                    State::Run(step) => return (step, Some(at), count),
                    State::Done(outcome) => outcome,
                }
            };
            // A review's findings are held by the reviews its `findings`
            // leads to, up to a job node: one approving after them does not
            // send the ticket on to the push. The merge guard takes it, and
            // sends it to the fix or the verify those findings are owed. A
            // group is held as a review is: its `pass` is its reviews'
            // approvals, its `fail` their findings.
            let approved = matches!(
                (at.kind, outcome),
                (NodeType::Review(_), "approved") | (NodeType::Group, "pass")
            );
            if approved && carried {
                return (self.guard(facts), None, 1);
            }
            match at.kind {
                NodeType::Job(_) => carried = false,
                NodeType::Review(_) if outcome == "findings" => carried = true,
                NodeType::Group if outcome == "fail" => carried = true,
                _ => {}
            }
            match at.edge(outcome).and_then(|to| self.node(to)) {
                Some(next) => at = next,
                None => return (self.guard(facts), None, 1),
            }
        }
    }

    /// The failed check on the head when the check is a `group` node's
    /// member: the group's fix takes it, not a repair of its own.
    pub fn group_failure<'a>(&self, facts: &'a Facts) -> Option<&'a CheckFailed> {
        let failure = facts.check_failed.as_ref()?;
        (facts.failed_here(None) && self.groups_check()).then_some(failure)
    }

    /// Whether the check is a `group` node's member.
    pub fn groups_check(&self) -> bool {
        self.nodes
            .iter()
            .any(|node| node.kind == NodeType::Check && self.group_of(&node.name).is_some())
    }

    /// The outcome of `group` on this visit, or the first of its members not
    /// done and its step (pipeline.md section 1, "Groups"). Every review ends
    /// before the group does, whatever an earlier one found.
    fn group_state<'a>(
        &'a self,
        group: &'a Node,
        shape: Shape,
        facts: &Facts,
        visit: u32,
    ) -> Result<&'static str, (Step, &'a Node)> {
        let mut outcome = "pass";
        for member in self.members(group) {
            match self.member_state(member, shape, facts, visit) {
                State::Run(step) => return Err((step, member)),
                State::Done("fail" | "findings") => outcome = "fail",
                State::Done(_) => {}
            }
        }
        Ok(outcome)
    }

    /// Whether `member` of a group is done on this visit of the group.
    fn member_state(&self, member: &Node, shape: Shape, facts: &Facts, visit: u32) -> State {
        // A check passed on the head since the last fix stands however
        // often the walk comes round: after a fix it runs again, though
        // the fix left the head as it was. One that failed there has
        // ended: the reviews run, then the fix takes the failure with
        // their findings (D-1738-1).
        if member.kind != NodeType::Check {
            return self.state(member, shape, facts, visit);
        }
        if facts.failed_here(None) {
            return State::Done("fail");
        }
        let passed = facts.checked.is_some() && facts.checked == facts.head;
        match passed && !facts.check_before_fix {
            true => State::Done("pass"),
            false => State::Run(Step::Check),
        }
    }

    /// Whether it has a `group` node.
    pub fn has_group(&self) -> bool {
        (self.nodes.iter()).any(|node| matches!(node.kind, NodeType::Group))
    }

    /// The members the walk waits on when it stops in a `group` node, in
    /// `members` order, each with its step: they run side by side. Empty when
    /// the walk stops anywhere else.
    pub fn group_waits(&self, shape: Shape, facts: &Facts) -> Vec<(Step, &Node)> {
        let facts = &*shape.ruled(facts);
        let (_, node, visit) = self.walk_visit(shape, facts);
        let Some(group) = node.and_then(|node| self.group_of(&node.name)) else {
            return Vec::new();
        };
        self.members(group)
            .filter_map(
                |member| match self.member_state(member, shape, facts, visit) {
                    State::Run(step) => Some((step, member)),
                    State::Done(_) => None,
                },
            )
            .collect()
    }

    /// [`Self::group_waits`] less the members parked on the head: those a
    /// pass has yet to run.
    pub fn group_due(&self, shape: Shape, facts: &Facts) -> Vec<(Step, &Node)> {
        let mut due = self.group_waits(shape, facts);
        due.retain(|(_, node)| facts.member_park(&node.name).is_none());
        due
    }

    /// Whether `review` left a finding that is still open.
    pub fn left_open_finding(&self, review: &Node, facts: &Facts) -> bool {
        !facts.open_findings.is_empty() && self.owns_findings(review, facts)
    }

    /// Whether `node` is done, by its type's rule.
    fn state(&self, node: &Node, shape: Shape, facts: &Facts, visit: u32) -> State {
        let again = visit > 1;
        let head = facts.head.as_ref();
        // A revisit of a job node needs its own record: the work it did
        // before is not the work this visit asks for.
        let runs =
            |brief: &str| visit == 1 || facts.node_runs.get(brief).copied().unwrap_or(0) >= visit;
        match node.kind {
            // An answer sent the ticket back here: it runs again, whatever
            // its rule says (its `when` too), until a job of it ends done.
            NodeType::Job(brief) if facts.rerunning(&node.name) => match brief.step() {
                Some(step) => State::Run(step),
                None => State::Done("done"),
            },
            NodeType::Job(_) if node.when.is_some_and(|when| !when.runs(shape)) => {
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
                if (head.is_some() || diagnosed) && runs("diagnose") {
                    State::Done("done")
                } else {
                    State::Run(Step::Diagnose)
                }
            }
            // A walk placed here starts here: its first visit runs the
            // build until one has ended since the placement, whatever the
            // head (t-1037).
            NodeType::Job(Brief::Build) if self.placed_owed(node, facts, visit) => {
                State::Run(Step::Build)
            }
            NodeType::Job(Brief::Build) if facts.build_refresh_pending => State::Run(Step::Build),
            NodeType::Job(Brief::Build) => match head {
                Some(_) if runs("build") => State::Done("done"),
                _ => State::Run(Step::Build),
            },
            // A walk placed here starts here: once a repair has ended
            // since the placement, its first visit is done and the walk
            // goes on to the check's own result.
            NodeType::Job(Brief::Repair)
                if visit == 1
                    && facts.placed_repaired
                    && facts.placed.as_deref() == Some(node.name.as_str()) =>
            {
                State::Done("done")
            }
            // Otherwise reached only on a check failed on the head, or on a
            // placement here: the check step runs the repair, on the failure,
            // or on the placement's decision (t-1037, t-1534).
            NodeType::Job(Brief::Repair) => State::Run(Step::Check),
            // A placement is honoured whatever an earlier fix's claims are
            // yet to be verified: until a fix has ended since it, the fix
            // runs, with no open finding too, and the placement's decision
            // is what it answers (t-1037).
            NodeType::Job(Brief::Fix) if self.placed_owed(node, facts, visit) => {
                State::Run(Step::Fix)
            }
            NodeType::Job(Brief::Fix) if facts.fix_unverified && runs("fix") => State::Done("done"),
            // The walk came round to a fix whose claims no verify has read
            // yet: the verify judges them, not another fix (D-921-1). A walk
            // placed at the fix reaches its review on a first visit, so the
            // review's own verify arm never holds (t-921).
            NodeType::Job(Brief::Fix) if facts.fix_unverified => State::Run(Step::Verify),
            // A walk placed here starts here: once a fix has ended since
            // the placement, its first visit is done and the walk goes on
            // to the check (t-898).
            NodeType::Job(Brief::Fix)
                if visit == 1
                    && facts.placed_fixed
                    && facts.placed.as_deref() == Some(node.name.as_str()) =>
            {
                State::Done("done")
            }
            // A fix answers open findings or a failing check (D-803-1): with
            // neither, on a head whose CI passed, it has nothing to answer
            // and the walk goes on.
            NodeType::Job(Brief::Fix)
                if facts.open_findings.is_empty()
                    && self.group_failure(facts).is_none()
                    && facts.fix_owed.is_none()
                    && head.is_some()
                    && facts.ci_passed.as_ref() == head =>
            {
                State::Done("done")
            }
            NodeType::Job(Brief::Fix) => State::Run(Step::Fix),
            // Reached by `wait_ci` `fail`: it runs while that failure stands
            // on the head, and a new head ends it.
            NodeType::Job(Brief::FixCi) if facts.ci_failed_on(head) => State::Run(Step::Fix),
            NodeType::Job(Brief::FixCi) => State::Done("done"),
            // The k-th visit needs the k-th plan: a revisit came by the plan
            // verify's findings, and the plan revises with them.
            NodeType::Job(Brief::Plan) => {
                let base = self.plan_base(facts).0;
                match facts.node_runs.get("plan").copied().unwrap_or(0) >= base + visit {
                    true => State::Done("done"),
                    false => State::Run(Step::Plan),
                }
            }
            // The k-th visit is done by the k-th verify of a plan.
            NodeType::Job(Brief::PlanVerify) => {
                match facts.plan_verdict(self.plan_base(facts).1 + visit as usize - 1) {
                    Some(true) => State::Done("done"),
                    Some(false) => State::Done("findings"),
                    None => State::Run(Step::PlanVerify),
                }
            }
            // A fix must be checked even when it leaves the head unchanged.
            // A failure of that check follows the normal fail edge.
            NodeType::Check
                if facts.fix_unverified && facts.check_before_fix && self.one_always_review() =>
            {
                if facts.failed_here(None) {
                    State::Done("fail")
                } else {
                    State::Run(Step::Check)
                }
            }
            // A visit in a cycle is done by its own record: the k-th visit
            // needs the k-th check that ended on the head.
            NodeType::Check if !facts.check_results.is_empty() => {
                match facts.check_results.get(visit as usize - 1) {
                    Some(true) => State::Done("pass"),
                    Some(false) => State::Done("fail"),
                    None => State::Run(Step::Check),
                }
            }
            NodeType::Check if again => State::Run(Step::Check),
            NodeType::Check if head.is_some() && facts.checked.as_ref() == head => {
                State::Done("pass")
            }
            NodeType::Check if facts.failed_here(None) => State::Done("fail"),
            NodeType::Check => State::Run(Step::Check),
            // Done only on the head, as the check is: a later commit runs
            // it again, whatever its tree. A command with no `receipt` runs
            // each time the walk reaches it: its visit needs a pass of its
            // own on the head.
            NodeType::Command
                if head.is_some_and(|head| {
                    let receipted = node.command.as_ref().is_some_and(|command| command.receipt);
                    // Without a receipt, only passes since the last fix count.
                    let passes: u32 = facts
                        .commands
                        .iter()
                        .filter(|pass| pass.node == node.name && pass.commit == *head)
                        .map(|pass| match receipted {
                            true => pass.passes,
                            false if pass.fix == facts.command_fixes => pass.since,
                            false => 0,
                        })
                        .sum();
                    passes >= visit
                }) =>
            {
                State::Done("pass")
            }
            NodeType::Command if facts.failed_here(Some(&node.name)) => State::Done("fail"),
            NodeType::Command => State::Run(Step::Command),
            // A changed CI fix must be judged before its first push, even
            // when the configured pipeline normally publishes before review.
            NodeType::Publish
                if facts.pushed.as_ref() != head
                    && facts.fix_unverified
                    && facts
                        .ci_fix_verify
                        .as_ref()
                        .is_some_and(|verify| verify.has_ci_fix) =>
            {
                State::Run(Step::Verify)
            }
            NodeType::Publish if facts.pushed.as_ref() != head => State::Run(Step::Push),
            NodeType::Publish if facts.pr.is_none() => State::Run(Step::OpenPr),
            NodeType::Publish => State::Done("done"),
            NodeType::WaitCi if facts.ci_passed.as_ref() == head => State::Done("pass"),
            NodeType::WaitCi if node.edge("fail").is_some() && facts.ci_failed_on(head) => {
                State::Done("fail")
            }
            NodeType::WaitCi => State::Run(Step::WaitCi),
            // Not run yet: it runs only for a head the merge found due one,
            // and after the findings already open are fixed. Once run, its
            // findings and their verifies follow the rule of every review.
            NodeType::Review(_)
                if node.when == Some(When::SecondReview) && !self.has_read(&node.name, facts) =>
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
                if !self.has_read(&node.name, facts) || !facts.resolution.is_empty() =>
            {
                State::Run(Step::Review)
            }
            // Its findings went to a fix and the walk came round: the fix's
            // scoped verify is this node's job.
            NodeType::Review(_)
                if facts.fix_unverified
                    && (again || (self.one_always_review() && !facts.check_before_fix))
                    && self.owns_findings(node, facts) =>
            {
                State::Run(Step::Verify)
            }
            NodeType::Review(_) if self.owns_findings(node, facts) => State::Done("findings"),
            NodeType::Review(_) => State::Done("approved"),
            // Released: the walk checked the unparks before it asked.
            NodeType::Park => State::Done("released"),
            // `group_state` reads a group's members; the walk asks it.
            NodeType::Group => match self.group_state(node, shape, facts, visit) {
                Ok(outcome) => State::Done(outcome),
                Err((step, _)) => State::Run(step),
            },
            NodeType::Merge => State::Run(self.guard(facts)),
        }
    }

    /// The plans and verdicts a visit of the plan nodes does not count: those
    /// before a placement at a plan or plan-verify node (t-1198).
    fn plan_base(&self, facts: &Facts) -> (u32, usize) {
        let at_plan = facts
            .placed
            .as_deref()
            .and_then(|name| self.node(name))
            .is_some_and(|node| {
                matches!(node.kind, NodeType::Job(Brief::Plan | Brief::PlanVerify))
            });
        if at_plan {
            facts.placed_plan_base
        } else {
            (0, 0)
        }
    }

    /// Whether a walk placed at job node `node` must run its job on this
    /// visit: it is the first, and no job of it has ended since the
    /// placement (t-1037).
    fn placed_owed(&self, node: &Node, facts: &Facts, visit: u32) -> bool {
        if visit != 1 || facts.placed.as_deref() != Some(node.name.as_str()) {
            return false;
        }
        match node.kind {
            // A check failed on the head goes to its repair, which a placement
            // at the build sends to the build job with the failure (t-912).
            NodeType::Job(Brief::Build) => {
                !facts.placed_built && !facts.placed_repaired && facts.check_failed.is_none()
            }
            NodeType::Job(Brief::Fix) => !facts.placed_fixed,
            NodeType::Job(Brief::Repair) => !facts.placed_repaired,
            // No plan has ended since the placement: the replan answers it
            // (t-1260).
            NodeType::Job(Brief::Plan) => {
                facts.node_runs.get("plan").copied().unwrap_or(0) <= facts.placed_plan_base.0
            }
            _ => false,
        }
    }

    /// The decision a job the walk stops at for `step` answers: the
    /// placement's, when the ticket was placed at that job node and its job
    /// has not ended since (t-1037).
    pub fn placed_job_decision<'f>(
        &self,
        shape: Shape,
        facts: &'f Facts,
        step: Step,
    ) -> Option<&'f str> {
        match self.walk_to(shape, facts) {
            (found, Some(node)) if found == step && self.placed_owed(node, facts, 1) => {
                facts.placed_decision.as_deref()
            }
            _ => None,
        }
    }

    /// The first `review` node: it takes the findings no node is known to
    /// have raised, and a fix's verify when no finding is open.
    fn first_review(&self) -> Option<&Node> {
        self.nodes
            .iter()
            .find(|node| matches!(node.kind, NodeType::Review(_)))
    }

    /// An unconditional review can take responsibility for findings from a
    /// review removed while tickets were open.
    fn first_always_review(&self) -> Option<&Node> {
        self.nodes
            .iter()
            .find(|node| matches!(node.kind, NodeType::Review(_)) && node.when.is_none())
    }

    /// Whether the pipeline has exactly one unconditional review.
    fn one_always_review(&self) -> bool {
        self.nodes
            .iter()
            .filter(|node| matches!(node.kind, NodeType::Review(_)) && node.when.is_none())
            .count()
            == 1
    }

    /// Whether `node` has a finding of its own open. A fix with no finding
    /// open (a CI fix) is still unverified: the first `review` node has it.
    /// With review off it is the second review alone that owns any.
    fn owns_findings(&self, node: &Node, facts: &Facts) -> bool {
        if facts.review == ReviewAsk::Off {
            return node.name == SECOND_REVIEW
                && (facts.fix_unverified || !facts.open_findings.is_empty());
        }
        let first = self
            .first_review()
            .is_some_and(|first| first.name == node.name);
        if facts.open_findings.is_empty() {
            return first && facts.fix_unverified;
        }
        facts.open_findings.iter().any(|id| {
            match facts.raised_under.iter().find(|(_, known)| known == id) {
                Some((raised, _)) => {
                    *raised == node.name
                        || (self.node(raised).is_none()
                            && self
                                .first_always_review()
                                .is_some_and(|first| first.name == node.name))
                }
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

    /// The `review` node a review job runs as now, the one its dispatch stop
    /// is keyed under: a behaviour review (`behaviour`) or any other. When
    /// the reviews of a `group` node run side by side it is the unread one of
    /// the job's own kind; else it is
    /// the next one unread, else the merge review when a merge resolution
    /// is unread, else the second review when it is due and not yet
    /// recorded, else the node of the job's own kind.
    pub fn reviewer_node(&self, shape: Shape, facts: &Facts, behaviour: bool) -> String {
        let facts = &*shape.ruled(facts);
        let beside = self
            .group_waits(shape, facts)
            .into_iter()
            .find(|(step, node)| {
                *step == Step::Review
                    && !self.has_read(&node.name, facts)
                    && (node.kind == NodeType::Review(ReviewKind::Behaviour)) == behaviour
            });
        if let Some((_, node)) = beside {
            return node.name.clone();
        }
        if let Some(node) = self.review_due(shape, facts) {
            return node.name.clone();
        }
        if !facts.resolution.is_empty() {
            return self.review_node(ReviewKind::Merge).to_string();
        }
        if facts.second_review_runs() && !self.has_read(SECOND_REVIEW, facts) {
            return SECOND_REVIEW.to_string();
        }
        let kind = match behaviour {
            true => ReviewKind::Behaviour,
            false => ReviewKind::Code,
        };
        self.review_node(kind).to_string()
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
    /// to the first of these not done, whatever the edges say: in the order
    /// the pipeline runs them, so one that reviews before its `publish`
    /// reviews, verifies and fixes before it pushes.
    fn guard(&self, facts: &Facts) -> Step {
        let head = facts.head.as_ref();
        if head.is_none() {
            return Step::Build;
        }
        let unchecked = facts.checked.as_ref() != head
            && self.nodes.iter().any(|node| node.kind == NodeType::Check);
        // Respect a reviews-first graph even when carried findings send
        // the walk here rather than along an edge.
        let reviews_first = self.reviews_before(NodeType::Check);
        if unchecked && !reviews_first {
            return Step::Check;
        }
        let published = || {
            if facts.pushed.as_ref() != head {
                Some(Step::Push)
            } else if facts.pr.is_none() {
                Some(Step::OpenPr)
            } else if facts.ci_passed.as_ref() != head {
                Some(Step::WaitCi)
            } else {
                None
            }
        };
        let all_read = self.all_read(facts);
        let reviewed = || {
            if !all_read || !facts.resolution.is_empty() {
                Some(Step::Review)
            } else if facts.fix_unverified {
                Some(Step::Verify)
            } else if !facts.open_findings.is_empty() {
                Some(Step::Fix)
            } else {
                None
            }
        };
        let step = if reviews_first && reviewed().is_some() {
            reviewed()
        } else if unchecked {
            Some(Step::Check)
        } else if facts.pushed.as_ref() != head
            && facts.fix_unverified
            && facts
                .ci_fix_verify
                .as_ref()
                .is_some_and(|verify| verify.has_ci_fix)
        {
            Some(Step::Verify)
        } else if self.reviews_before_publish() {
            reviewed().or_else(published)
        } else {
            published().or_else(reviewed)
        };
        step.unwrap_or(Step::Merge)
    }

    /// Whether every `review` node the head is due has read it.
    fn all_read(&self, facts: &Facts) -> bool {
        self.nodes
            .iter()
            .filter(|node| matches!(node.kind, NodeType::Review(_)))
            .filter(|node| node.when != Some(When::SecondReview) || facts.second_review_runs())
            .all(|node| self.has_read(&node.name, facts))
    }

    /// Whether the review of `node` on record stands for the head: it ended,
    /// and again since every placement that covers it. The walk and the merge
    /// guard both ask this, so a review a role placed the ticket at is never
    /// passed by.
    pub fn has_read(&self, node: &str, facts: &Facts) -> bool {
        facts.reviewed_nodes.iter().any(|read| read == node)
            && self.owing(node, facts).next().is_none()
    }

    /// The placements the review of `node` is still owed to: each covers it,
    /// and no review of it has begun and ended since.
    pub fn owing<'f>(
        &self,
        node: &str,
        facts: &'f Facts,
    ) -> impl Iterator<Item = &'f PlacedReview> {
        facts.placed_reviews.iter().filter(move |placed| {
            !placed.read.iter().any(|read| read == node) && self.covers(&placed.node, node)
        })
    }

    /// Whether a placement at `placed` runs the review `review` again: it is
    /// the node placed at, a member of the group placed at, or a code or
    /// behaviour review the walk comes to after it before any job. A
    /// `second_review` node is covered only when it is itself placed at: its
    /// own rule says when it runs (D-1773-1). A placement at any other node
    /// covers none.
    fn covers(&self, placed: &str, review: &str) -> bool {
        let Some(start) = self.node(placed) else {
            return false;
        };
        if !matches!(start.kind, NodeType::Review(_) | NodeType::Group) {
            return false;
        }
        if placed == review {
            return true;
        }
        if self
            .node(review)
            .is_none_or(|node| node.when == Some(When::SecondReview))
        {
            return false;
        }
        // A member has no edges: its group's later members come after it,
        // then what follows the group.
        let from = match self.group_of(placed) {
            Some(group) => {
                let mut later = self
                    .members(group)
                    .skip_while(|member| member.name != placed);
                if later.any(|member| member.name == review) {
                    return true;
                }
                group
            }
            None => start,
        };
        let mut seen: Vec<&str> = Vec::new();
        let mut queue = vec![from];
        while let Some(node) = queue.pop() {
            if seen.contains(&node.name.as_str()) {
                continue;
            }
            seen.push(&node.name);
            // The group of a member placed at was read above.
            let whole = node.name != from.name || from.name == placed;
            if whole && self.members(node).any(|m| m.name == review) {
                return true;
            }
            if node.name == review {
                return true;
            }
            queue.extend(node.edges.iter().filter_map(|(outcome, to)| {
                let to = self.node(to)?;
                let reads = matches!(to.kind, NodeType::Review(_) | NodeType::Group);
                let failed = matches!(outcome.as_str(), "findings" | "fail");
                let job = matches!(to.kind, NodeType::Job(_));
                (!job && (reads || !failed)).then_some(to)
            }));
        }
        false
    }

    /// Whether a placement at `node` sends the ticket to a step that writes
    /// code: a `build`, `fix` or `repair` job, or a group that starts at one.
    pub fn writes_code(&self, node: &str) -> bool {
        let first = self.node(node).and_then(|node| match node.kind {
            NodeType::Group => self.members(node).next(),
            _ => Some(node),
        });
        first.is_some_and(|node| {
            matches!(
                node.kind,
                NodeType::Job(Brief::Build | Brief::Fix | Brief::Repair)
            )
        })
    }

    /// Why a placement cannot run on the record's head, including a second
    /// review that is not due and a node that requires a missing commit.
    pub fn placement_refused(&self, ticket: TicketId, node: &str, facts: &Facts) -> Option<String> {
        let second = self
            .node(node)
            .is_some_and(|node| node.when == Some(When::SecondReview));
        if facts.head.is_none() {
            let start = self.group_of(node).or_else(|| self.node(node));
            let first = start.and_then(|start| match start.kind {
                NodeType::Group => self.members(start).next(),
                _ => Some(start),
            });
            let needs_commit = first.is_some_and(|node| {
                matches!(
                    node.kind,
                    NodeType::Review(_)
                        | NodeType::Command
                        | NodeType::Publish
                        | NodeType::WaitCi
                        | NodeType::Merge
                        | NodeType::Job(Brief::Repair | Brief::FixCi)
                )
            });
            if needs_commit {
                let use_node = self
                    .nodes
                    .iter()
                    .find(|candidate| candidate.kind == NodeType::Job(Brief::Build))
                    .or_else(|| {
                        self.nodes
                            .iter()
                            .find(|candidate| candidate.kind == NodeType::Job(Brief::Fix))
                    });
                let remedy = match use_node {
                    Some(node) => format!("place it at {} instead", node.name),
                    None => "place it at a build node instead".to_string(),
                };
                return Some(format!(
                    "{ticket} has no recorded commit; {node} cannot run without one: {remedy}"
                ));
            }
        }
        if !second || facts.second_review_runs() {
            return None;
        }
        let due = facts
            .second_review
            .as_ref()
            .filter(|due| Some(&due.head) == facts.head.as_ref());
        let Some(due) = due else {
            return Some(format!(
                "{ticket} is not due a {node} on this head: the merge step has recorded no \
                 second_review.due for it. Yard runs that review by itself if the merge step \
                 finds the head touches a named path"
            ));
        };
        let head = &due.head;
        let approved = facts.approvals.iter().find(|(role, at)| {
            (*role == due.role || role == crate::values::ticket::ADMIN) && at == head
        });
        Some(match approved {
            Some((role, _)) => format!(
                "{role} has approved {ticket} at {head}, and that approval stands in for the {node}"
            ),
            None => format!(
                "{ticket} is due a {node} on {head} only for a change to a required check, which \
                 only {}'s approval satisfies: yard approve {ticket} --head {head}",
                due.role
            ),
        })
    }

    /// Whether the ticket has passed every review node: each has read the
    /// head, any fix is verified and no finding is open, as the merge guard
    /// reads them. An overlap wait's order reads it (conductor-holes.md
    /// section 4, "Overlap waits for the ticket ahead").
    pub fn reviews_passed(&self, facts: &Facts) -> bool {
        self.all_read(facts)
            && facts.resolution.is_empty()
            && !facts.fix_unverified
            && facts.open_findings.is_empty()
    }

    /// Whether the walk can come to a `review` node before any `publish`
    /// node: the pipeline reviews a head before its first push.
    fn reviews_before_publish(&self) -> bool {
        self.reviews_before(NodeType::Publish)
    }

    fn reviews_before(&self, stop: NodeType) -> bool {
        let mut seen: Vec<&str> = Vec::new();
        let mut queue: Vec<&Node> = self.nodes.first().into_iter().collect();
        while let Some(node) = queue.pop() {
            if seen.contains(&node.name.as_str()) {
                continue;
            }
            seen.push(&node.name);
            if node.kind == stop
                || (stop == NodeType::Check
                    && self
                        .members(node)
                        .any(|member| member.kind == NodeType::Check))
            {
                continue;
            }
            if matches!(node.kind, NodeType::Review(_)) {
                return true;
            }
            queue.extend(self.members(node));
            queue.extend(node.edges.iter().filter_map(|(_, to)| self.node(to)));
        }
        false
    }

    /// The node of this pipeline `event` is the result of, or the name it
    /// gives when this pipeline has no such node. An event that names its
    /// node (a job's, a review's, a verify's, a command's) is of the node so
    /// named; a job's that names none is of the default pipeline's node of
    /// its brief, by name, so a node renamed with its brief kept is gone
    /// (a repair an older record holds for a group's check is of that
    /// check); any other is of the one node of its type.
    pub fn node_of(&self, event: &Event) -> Result<&Node, String> {
        let typed = |kind: NodeType, name: &str| {
            self.nodes
                .iter()
                .find(|node| node.kind == kind)
                .ok_or_else(|| name.to_string())
        };
        let named = |name: &str, fits: &dyn Fn(NodeType) -> bool| match self.node(name) {
            Some(node) if fits(node.kind) => Ok(node),
            _ => Err(name.to_string()),
        };
        let review = |kind: NodeType| matches!(kind, NodeType::Review(_));
        let job = |brief: Brief, node: &Option<String>| {
            let name = node
                .as_deref()
                .or(event.default_job_node())
                .unwrap_or_default();
            named(name, &|kind| kind == NodeType::Job(brief))
        };
        match event {
            Event::QuestionsAsked { node, .. } => job(Brief::Questions, node),
            Event::Diagnosed { node, .. } => job(Brief::Diagnose, node),
            Event::Built { node, .. } => job(Brief::Build, node),
            Event::CheckRepaired { node, .. } => job(Brief::Repair, node).or_else(|gone| {
                let check = typed(NodeType::Check, "check")?;
                match node.is_none() && self.group_of(&check.name).is_some() {
                    true => Ok(check),
                    false => Err(gone),
                }
            }),
            Event::Fixed { node, .. } if node.as_deref() == Some(FIX_CI_NODE) => {
                job(Brief::FixCi, node)
            }
            Event::Fixed { node, .. } | Event::CheckFixed { node, .. } => job(Brief::Fix, node),
            Event::Planned { node, .. } => job(Brief::Plan, node),
            Event::PlanVerified { node, .. } => job(Brief::PlanVerify, node),
            Event::Checked { .. } | Event::CheckFailed { .. } | Event::CheckRerunPassed { .. } => {
                typed(NodeType::Check, "check")
            }
            Event::Pushed { .. } | Event::PrOpened { .. } => typed(NodeType::Publish, "publish"),
            Event::CiPassed { .. } => typed(NodeType::WaitCi, "wait_ci"),
            Event::Merged { .. } => typed(NodeType::Merge, "merge"),
            Event::Reviewed {
                node: Some(name), ..
            }
            | Event::Verified {
                node: Some(name), ..
            } => named(name, &review),
            // A record from before pipelines names no node: the default's
            // node of its kind, or this pipeline's first of that kind.
            Event::Reviewed { kind, .. } => named(default_review_node(*kind), &review)
                .or_else(|_| typed(NodeType::Review(*kind), default_review_node(*kind))),
            Event::Verified { .. } => {
                named("code_review", &review).or_else(|gone| self.first_review().ok_or(gone))
            }
            Event::CommandPassed { node, .. } | Event::CommandFailed { node, .. } => {
                named(node, &|kind| kind == NodeType::Command)
            }
            _ => Err(String::new()),
        }
    }

    /// The node the ticket last did that this pipeline no longer has, when
    /// it has none: the pipeline changed under an open ticket, which then
    /// parks `pipeline_changed` (pipeline.md, "How the position is
    /// derived"). A placement since it names where the walk starts, and is
    /// gone itself only when its node is.
    pub fn gone(&self, facts: &Facts) -> Option<String> {
        if let Some(placed) = &facts.placed
            && self.node(placed).is_none()
        {
            return Some(placed.clone());
        }
        let last = facts.last_done.as_ref()?;
        match self.node_of(last) {
            Ok(_) => None,
            Err(name) if name.is_empty() => None,
            Err(name)
                if self.node(&name).is_none()
                    && matches!(last, Event::Reviewed { .. } | Event::Verified { .. })
                    && self.first_always_review().is_some() =>
            {
                None
            }
            Err(name) => Some(name),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha(text: &str) -> crate::values::ids::CommitSha {
        crate::values::ids::CommitSha(text.to_string())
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
            Shape::from(crate::values::ticket::TicketKind::Task),
            facts,
            u32::from(again) + 1,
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
            pr: Some(crate::values::ids::PrNumber(5)),
            ci_passed: Some(sha("c1")),
            reviewed: vec![ReviewKind::Code, ReviewKind::Behaviour],
            reviewed_nodes: vec!["code_review".to_string(), "behaviour_review".to_string()],
            raised_under: vec![(
                "behaviour_review".to_string(),
                crate::values::ids::FindingId(3),
            )],
            open_findings: vec![crate::values::ids::FindingId(3)],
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

    /// A pipeline with no `check` node never asks for the local check at
    /// the merge: it goes on to the push.
    #[test]
    fn the_merge_guard_asks_for_no_local_check_a_pipeline_lacks() {
        let mut pipeline = Pipeline::default_pipeline().clone();
        let mut facts = facts_with_a_behaviour_finding();
        facts.checked = None;
        assert_eq!(pipeline.guard(&facts), Step::Check);
        pipeline.nodes.retain(|node| node.kind != NodeType::Check);
        assert_ne!(pipeline.guard(&facts), Step::Check);
    }

    /// A head checked and neither pushed nor reviewed: the default, which
    /// reviews before its first push, goes back to the review; a pipeline
    /// that publishes first goes back to the push.
    #[test]
    fn the_merge_guard_goes_back_in_the_pipeline_s_own_order() {
        let mut facts = facts_with_a_behaviour_finding();
        facts.open_findings.clear();
        facts.raised_under.clear();
        facts.reviewed.clear();
        facts.reviewed_nodes.clear();
        facts.pushed = None;
        facts.pr = None;
        facts.ci_passed = None;
        let pipeline = Pipeline::default_pipeline();
        assert_eq!(pipeline.guard(&facts), Step::Review);
        facts.reviewed_nodes = vec!["code_review".to_string(), "behaviour_review".to_string()];
        assert_eq!(pipeline.guard(&facts), Step::Push);
        let mut publish_first = pipeline.clone();
        for node in &mut publish_first.nodes {
            if node.name == "check" {
                node.edges = vec![
                    ("pass".to_string(), "publish".to_string()),
                    ("fail".to_string(), "repair".to_string()),
                ];
            }
        }
        facts.reviewed_nodes.clear();
        assert_eq!(publish_first.guard(&facts), Step::Push);
    }

    /// An answer's `--then` runs that node whatever its `when` says and
    /// whether or not the walk's edges would come to it.
    #[test]
    fn an_answer_s_node_runs_even_when_its_condition_or_the_edges_skip_it() {
        let pipeline = Pipeline::default_pipeline();
        let task = Shape::from(crate::values::ticket::TicketKind::Task);
        let mut facts = facts_with_a_behaviour_finding();
        facts.worktree = Some(crate::values::git::Worktree {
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
