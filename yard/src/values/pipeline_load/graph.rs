//! Graph, approval and bounded-cycle validation of a loaded pipeline.

use super::*;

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
pub(super) struct Gates<'a> {
    /// The review nodes' names, by their bit.
    reviews: Vec<&'a str>,
    unreviewed: bool,
}

impl<'a> Gates<'a> {
    const CI: u64 = 1 << 63;
    const FINDINGS: u64 = 1 << 62;
    /// One bit each, below the two above.
    pub(super) const MAX_REVIEWS: usize = 62;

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
