//! The owner's question for a workflow push that needs approval
//! (console-api.md Amendment 14, "The question"): what each job may do
//! before and after, the reasons for asking, and each file's diff.

use std::collections::{BTreeMap, BTreeSet};

use yaml_rust2::{Yaml, YamlLoader};

use super::posts::fit_template;
use super::{QuestionBody, QuestionDiff, QuestionOption};
use crate::values::ids::TicketId;
use crate::values::workflow_edit::WorkflowChange;
use crate::values::workflow_edit::WorkflowRisk;

/// The key of the option that approves the push.
pub(super) const APPROVE: &str = "A";

/// The scopes GitHub documents for a workflow's token.
const SCOPES: [&str; 15] = [
    "actions",
    "attestations",
    "checks",
    "contents",
    "deployments",
    "discussions",
    "id-token",
    "issues",
    "models",
    "packages",
    "pages",
    "pull-requests",
    "repository-projects",
    "security-events",
    "statuses",
];

const DEFAULT: &str = "the repository's default";

/// The question for all workflow files changed by a held push. Each diff
/// draws its first `max_lines` lines.
pub(super) fn permissions_question(
    title: &str,
    id: TicketId,
    repo: &str,
    changes: &[WorkflowChange],
    max_lines: usize,
) -> QuestionBody {
    let mut context = Vec::new();
    let mut widens = Widens::default();
    let mut unchanged = !changes.is_empty();
    for change in changes {
        context.push(file_context(change, &mut widens, &mut unchanged));
    }
    let reasons: Vec<String> = changes
        .iter()
        .flat_map(|change| {
            change
                .reasons
                .iter()
                .map(move |reason| reason_line(&change.path, reason))
        })
        .collect();
    let unchanged = unchanged && reasons.is_empty();
    if unchanged {
        context.push("No permission changes.".to_string());
    } else if reasons.is_empty() {
        context.push(
            widens
                .line()
                .unwrap_or_else(|| "Nothing is widened.".to_string()),
        );
    }
    context.extend(reasons.iter().cloned());
    // The headline names the ticket by its id alone: its title is here.
    context.push(format!(
        "Ticket: {}",
        title.trim().replace(['\r', '\n'], " ")
    ));
    let options = vec![
        QuestionOption {
            key: APPROVE.to_string(),
            label: "Approve the push".to_string(),
            recommended: false,
            body: Vec::new(),
            for_: Some(vec![
                "The holder of the `workflows` grant pushes it, and the ticket goes on."
                    .to_string(),
            ]),
            against: Some(reasons),
        },
        QuestionOption {
            key: "B".to_string(),
            label: "Do not approve".to_string(),
            recommended: false,
            body: Vec::new(),
            for_: Some(vec![
                if unchanged {
                    "The workflow stays as it is now."
                } else {
                    "The workflow change is not pushed."
                }
                .to_string(),
            ]),
            against: Some(vec![
                "The ticket stays stopped until its change is reworked.".to_string(),
            ]),
        },
    ];
    let recommendation = if unchanged {
        "Approve: no permission changes."
    } else {
        "Yard recommends nothing: what a workflow may do is yours to weigh."
    }
    .to_string();
    QuestionBody {
        topic: repo.to_string(),
        keep_list: true,
        title: if unchanged {
            fit_template(&format!(
                "{id} edits a workflow that may do more than read code"
            ))
        } else {
            question_title(id, changes)
        },
        context,
        options,
        recommendation,
        diffs: changes
            .iter()
            .map(|change| {
                let text = diff(
                    change.before.as_deref().unwrap_or(""),
                    change.after.as_deref().unwrap_or(""),
                );
                let shown = text.lines().count().min(max_lines);
                QuestionDiff {
                    path: change.path.clone(),
                    text,
                    shown,
                }
            })
            .collect(),
    }
}

/// A plain title for the highest-priority reason, within the template limit.
fn question_title(id: TicketId, changes: &[WorkflowChange]) -> String {
    let risks = || changes.iter().flat_map(|change| change.reasons.iter());
    let title = if risks()
        .any(|r| matches!(r, WorkflowRisk::Write { scope, .. } if scope == "contents"))
    {
        "a job could write to the repo".to_string()
    } else if let Some(scope) = risks()
        .filter_map(|r| match r {
            WorkflowRisk::Write { scope, .. } if scope != "id-token" => Some(scope),
            _ => None,
        })
        .min()
    {
        format!("a job could write to {scope}")
    } else if risks().any(|r| matches!(r, WorkflowRisk::Write { scope, .. } if scope == "id-token"))
    {
        "a job could sign in to outside services".to_string()
    } else if risks().any(|r| matches!(r, WorkflowRisk::Secret { .. })) {
        "a job could use a secret".to_string()
    } else if risks().any(|r| matches!(r, WorkflowRisk::Environment { .. })) {
        "a job could use an environment".to_string()
    } else if let Some(trigger) = risks()
        .filter_map(|r| match r {
            WorkflowRisk::Trigger(name) => Some(name),
            _ => None,
        })
        .min()
    {
        format!("a workflow could run on {trigger}")
    } else if risks().any(|r| matches!(r, WorkflowRisk::Default(_))) {
        "a job could get the repository's default access".to_string()
    } else {
        "Yard can't tell what a workflow could do".to_string()
    };
    fit_template(&format!("{id}: {title}"))
}

fn reason_line(path: &str, reason: &WorkflowRisk) -> String {
    match reason {
        WorkflowRisk::Write { job, scope } if scope == "id-token" => format!(
            "{path}: job {job} gains id-token access and could sign in to outside services."
        ),
        WorkflowRisk::Write { job, scope } => format!("{path}: job {job} gains {scope}: write."),
        WorkflowRisk::Secret { job, name } if name == "inherit" => {
            format!("{path}: job {job} uses secrets: inherit.")
        }
        WorkflowRisk::Secret { job, name } => format!("{path}: job {job} uses secret {name}."),
        WorkflowRisk::Environment { job, name } => {
            let name = name
                .strip_prefix("String(\"")
                .and_then(|s| s.strip_suffix("\")"))
                .unwrap_or(name);
            format!("{path}: job {job} uses environment {name}.")
        }
        WorkflowRisk::Trigger(name) => format!("{path}: the workflow can run on {name}."),
        WorkflowRisk::Default(job) => {
            format!("{path}: job {job} uses the repository's default permissions.")
        }
        WorkflowRisk::Unknown => format!("{path}: Yard cannot tell what the workflow could do."),
    }
}

/// What the change widens, over every file.
#[derive(Default)]
struct Widens {
    scopes: BTreeSet<String>,
    default: bool,
    cannot_tell: Vec<String>,
}

impl Widens {
    /// "Widens: …" and "Cannot tell: …" as one line, or `None` when nothing
    /// is widened.
    fn line(&self) -> Option<String> {
        let mut widened: Vec<String> = self.scopes.iter().cloned().collect();
        if self.default {
            widened.push(DEFAULT.to_string());
        }
        let mut parts = Vec::new();
        if !widened.is_empty() {
            parts.push(format!("Widens: {}.", widened.join(", ")));
        }
        if !self.cannot_tell.is_empty() {
            parts.push(format!("Cannot tell: {}.", self.cannot_tell.join("; ")));
        }
        (!parts.is_empty()).then(|| parts.join(" "))
    }
}

/// One file's part of the card: its path, its blocks before and after, and
/// the change in words.
fn file_context(change: &WorkflowChange, widens: &mut Widens, unchanged: &mut bool) -> String {
    let path = &change.path;
    let read = |text: &Option<String>| text.as_deref().map(Workflow::parse).transpose();
    let (before, after) = match (read(&change.before), read(&change.after)) {
        (Ok(before), Ok(after)) => (before, after),
        (before, _) => {
            *unchanged = false;
            let side = if before.is_err() { "before" } else { "after" };
            let unread = format!("Yard cannot read {path} {side} the change");
            widens.cannot_tell.push(unread.clone());
            return format!("**{path}**\n\n{unread}.");
        }
    };
    let lines = in_words(before.as_ref(), after.as_ref(), widens);
    *unchanged &= before.is_some() && after.is_some() && lines.is_empty();
    let mut text = format!(
        "**{path}**\n\nBefore:{}\n\nAfter:{}",
        blocks(before.as_ref(), "New file"),
        blocks(after.as_ref(), "File removed"),
    );
    if !lines.is_empty() {
        text.push_str("\n\n");
        let bullets: Vec<String> = lines.iter().map(|line| format!("- {line}")).collect();
        text.push_str(&bullets.join("\n"));
    }
    text
}

/// A side's `permissions:` blocks, the workflow's and each job's that has
/// one, as YAML; `absent` when the file is not there.
fn blocks(side: Option<&Workflow>, absent: &str) -> String {
    let Some(workflow) = side else {
        return format!(" {absent}.");
    };
    let mut yaml = String::new();
    let mut lead = String::new();
    match &workflow.top {
        Some(block) => yaml.push_str(&block.yaml(0)),
        None => lead
            .push_str(" None set. Jobs without their own block then get the repository's default."),
    }
    let jobs: Vec<_> = workflow
        .jobs
        .iter()
        .filter_map(|(name, block)| block.as_ref().map(|block| (name, block)))
        .collect();
    if !jobs.is_empty() {
        yaml.push_str("jobs:\n");
        for (name, block) in jobs {
            yaml.push_str(&format!("  {name}:\n{}", block.yaml(4)));
        }
    }
    match (lead.is_empty(), yaml.is_empty()) {
        (_, true) => lead,
        (true, false) => format!("\n\n```yaml\n{yaml}```"),
        (false, false) => format!("{lead}\n\n```yaml\n{yaml}```"),
    }
}

/// One line per job and scope whose access differs, adding to `widens`.
fn in_words(
    before: Option<&Workflow>,
    after: Option<&Workflow>,
    widens: &mut Widens,
) -> Vec<String> {
    let mut names: Vec<&str> = Vec::new();
    for side in [after, before].into_iter().flatten() {
        for (name, _) in &side.jobs {
            if !names.contains(&name.as_str()) {
                names.push(name);
            }
        }
    }
    // A job missing from a side has no access there.
    let access = |side: Option<&Workflow>, name: &str| {
        side.and_then(|workflow| workflow.access(name))
            .unwrap_or_else(|| Access::Scopes(BTreeMap::new()))
    };
    let mut scoped: Vec<(&str, Vec<String>)> = Vec::new();
    let mut whole: Vec<String> = Vec::new();
    for name in names {
        match (access(before, name), access(after, name)) {
            (Access::Default, Access::Default) => {}
            (Access::Scopes(_), Access::Default) => {
                widens.default = true;
                whole.push(format!(
                    "{name} falls back to the repository's default, which may allow writes"
                ));
            }
            (Access::Default, Access::Scopes(scopes)) => {
                widens
                    .cannot_tell
                    .push(format!("{name} had the repository's default"));
                whole.push(format!(
                    "{name} moves from the repository's default to {}",
                    inline(&scopes)
                ));
            }
            (Access::Scopes(was), Access::Scopes(will)) => {
                let keys: BTreeSet<&String> = was.keys().chain(will.keys()).collect();
                let mut lines = Vec::new();
                for scope in keys {
                    let from = was.get(scope).copied().unwrap_or(Level::None);
                    let to = will.get(scope).copied().unwrap_or(Level::None);
                    if from == to {
                        continue;
                    }
                    if to > from {
                        widens.scopes.insert(scope.clone());
                    }
                    lines.push(match (from, to) {
                        (Level::None, to) => format!("{scope} is added with {}", to.word()),
                        (_, Level::None) => format!("{scope} is removed"),
                        (from, to) => format!("{scope} goes from {} to {}", from.word(), to.word()),
                    });
                }
                scoped.push((name, lines));
            }
        }
    }
    // When every job changes alike its name is left off.
    let alike = whole.is_empty()
        && scoped
            .first()
            .is_some_and(|(_, first)| scoped.iter().all(|(_, lines)| lines == first));
    let mut lines: Vec<String> = match alike {
        true => scoped.swap_remove(0).1,
        false => scoped
            .into_iter()
            .flat_map(|(name, lines)| lines.into_iter().map(move |line| format!("{name}: {line}")))
            .collect(),
    };
    lines.extend(whole);
    lines
}

/// A block's scopes on one line: `contents: read, issues: write`.
fn inline(scopes: &BTreeMap<String, Level>) -> String {
    let set: Vec<String> = scopes
        .iter()
        .filter(|(_, level)| **level != Level::None)
        .map(|(scope, level)| format!("{scope}: {}", level.word()))
        .collect();
    match set.is_empty() {
        true => "no access".to_string(),
        false => set.join(", "),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    None,
    Read,
    Write,
}

impl Level {
    /// The level `scope` takes in a mapping, or `None` when GitHub does not
    /// document it for that scope: `id-token` has no `read`, `models` no
    /// `write`.
    fn parse_for(scope: &str, word: &str) -> Option<Level> {
        let level = Level::parse(word)?;
        (level <= Level::ceiling(scope) && !(scope == "id-token" && level == Level::Read))
            .then_some(level)
    }

    /// The most `scope` can be granted.
    fn ceiling(scope: &str) -> Level {
        match scope {
            "models" => Level::Read,
            _ => Level::Write,
        }
    }

    /// What `read-all` or `write-all` (`all`) grants `scope`: the most it
    /// supports up to `all`.
    fn granted(scope: &str, all: Level) -> Level {
        match (scope, all) {
            ("id-token", Level::Read) => Level::None,
            _ => all.min(Level::ceiling(scope)),
        }
    }

    fn parse(word: &str) -> Option<Level> {
        match word {
            "none" => Some(Level::None),
            "read" => Some(Level::Read),
            "write" => Some(Level::Write),
            _ => None,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Level::None => "none",
            Level::Read => "read",
            Level::Write => "write",
        }
    }
}

/// What a job may do: the repository's default, which Yard does not know,
/// or a set of scopes, every one not listed being none.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Access {
    Default,
    Scopes(BTreeMap<String, Level>),
}

/// A `permissions:` block as written: `read-all` or `write-all`, or a
/// mapping of scopes in file order.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Block {
    All(Level),
    Map(Vec<(String, Level)>),
}

impl Block {
    fn parse(value: &Yaml) -> Option<Block> {
        match value {
            Yaml::String(word) => match word.as_str() {
                "read-all" => Some(Block::All(Level::Read)),
                "write-all" => Some(Block::All(Level::Write)),
                _ => None,
            },
            Yaml::Hash(map) => map
                .iter()
                .map(|(scope, level)| {
                    let scope = scope.as_str().filter(|scope| SCOPES.contains(scope))?;
                    Some((scope.to_string(), Level::parse_for(scope, level.as_str()?)?))
                })
                .collect::<Option<Vec<_>>>()
                .map(Block::Map),
            _ => None,
        }
    }

    fn scopes(&self) -> BTreeMap<String, Level> {
        match self {
            Block::All(level) => SCOPES
                .iter()
                .map(|s| (s.to_string(), Level::granted(s, *level)))
                .collect(),
            Block::Map(scopes) => scopes.iter().cloned().collect(),
        }
    }

    /// The block as YAML, its `permissions:` key indented by `indent`.
    fn yaml(&self, indent: usize) -> String {
        let pad = " ".repeat(indent);
        match self {
            Block::All(level) => format!("{pad}permissions: {}-all\n", level.word()),
            Block::Map(scopes) if scopes.is_empty() => format!("{pad}permissions: {{}}\n"),
            Block::Map(scopes) => {
                let mut text = format!("{pad}permissions:\n");
                for (scope, level) in scopes {
                    text.push_str(&format!("{pad}  {scope}: {}\n", level.word()));
                }
                text
            }
        }
    }
}

/// A workflow's blocks: its own, and each job's in file order.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Workflow {
    top: Option<Block>,
    jobs: Vec<(String, Option<Block>)>,
}

impl Workflow {
    /// The blocks of a workflow's text, or `Err` when it is not YAML or its
    /// `permissions:` or jobs are not in a form GitHub documents.
    fn parse(text: &str) -> Result<Workflow, ()> {
        let documents = YamlLoader::load_from_str(text).map_err(|_| ())?;
        let Some(Yaml::Hash(root)) = documents.first() else {
            return Err(());
        };
        let key = |name: &str| Yaml::String(name.to_string());
        let top = root
            .get(&key("permissions"))
            .map(|value| Block::parse(value).ok_or(()))
            .transpose()?;
        let jobs = match root.get(&key("jobs")) {
            Some(Yaml::Hash(jobs)) if !jobs.is_empty() => jobs
                .iter()
                .map(|(name, job)| {
                    let name = name.as_str().ok_or(())?.to_string();
                    let Yaml::Hash(job) = job else {
                        return Err(());
                    };
                    let block = job
                        .get(&key("permissions"))
                        .map(|value| Block::parse(value).ok_or(()))
                        .transpose()?;
                    Ok((name, block))
                })
                .collect::<Result<_, ()>>()?,
            // GitHub requires a `jobs` section with at least one job.
            _ => return Err(()),
        };
        Ok(Workflow { top, jobs })
    }

    /// What job `name` may do: its own block, else the workflow's, else the
    /// repository's default. `None` when the workflow has no such job.
    fn access(&self, name: &str) -> Option<Access> {
        let (_, own) = self.jobs.iter().find(|(job, _)| job == name)?;
        Some(match own.as_ref().or(self.top.as_ref()) {
            Some(block) => Access::Scopes(block.scopes()),
            None => Access::Default,
        })
    }
}

/// The line diff from `before` to `after`: hunks with three lines of
/// context, each line led by ` `, `-` or `+`.
fn diff(before: &str, after: &str) -> String {
    let a: Vec<&str> = before.lines().collect();
    let b: Vec<&str> = after.lines().collect();
    let ops = edit_script(&a, &b);
    const CONTEXT: usize = 3;
    let changed: Vec<usize> = (0..ops.len()).filter(|&i| ops[i].0 != ' ').collect();
    let mut text = String::new();
    let mut i = 0;
    while i < changed.len() {
        let start = changed[i].saturating_sub(CONTEXT);
        let mut end = changed[i];
        while i < changed.len() && changed[i] <= end + 2 * CONTEXT {
            end = changed[i];
            i += 1;
        }
        let end = (end + CONTEXT + 1).min(ops.len());
        let old_from = ops[..start].iter().filter(|op| op.0 != '+').count();
        let new_from = ops[..start].iter().filter(|op| op.0 != '-').count();
        let hunk = &ops[start..end];
        let old_len = hunk.iter().filter(|op| op.0 != '+').count();
        let new_len = hunk.iter().filter(|op| op.0 != '-').count();
        let from = |at: usize, len: usize| if len == 0 { at } else { at + 1 };
        text.push_str(&format!(
            "@@ -{},{old_len} +{},{new_len} @@\n",
            from(old_from, old_len),
            from(new_from, new_len)
        ));
        for (op, line) in hunk {
            text.push_str(&format!("{op}{line}\n"));
        }
    }
    text
}

/// A bounded Myers comparison. If the edit distance or work becomes too
/// large, fall back to replacing the file rather than using unbounded memory.
fn edit_script<'a>(a: &[&'a str], b: &[&'a str]) -> Vec<(char, &'a str)> {
    const BUDGET: usize = 4_000_000;
    let fallback = || {
        a.iter()
            .map(|line| ('-', *line))
            .chain(b.iter().map(|line| ('+', *line)))
            .collect()
    };
    let Some(size) = a
        .len()
        .checked_add(b.len())
        .and_then(|n| n.checked_mul(2))
        .and_then(|n| n.checked_add(3))
    else {
        return fallback();
    };
    let offset = (size / 2) as isize;
    let mut v = vec![0isize; size];
    let mut trace = Vec::new();
    let mut trace_entries = 0usize;
    let mut work = 0usize;
    let work_limit = BUDGET.saturating_add(a.len()).saturating_add(b.len());
    for d in 0..=a.len() + b.len() {
        let width = d.saturating_mul(2).saturating_add(3);
        trace_entries = trace_entries.saturating_add(width);
        if trace_entries > BUDGET {
            return fallback();
        }
        let start = (offset - d as isize - 1) as usize;
        trace.push(v[start..start + width].to_vec());
        let d = d as isize;
        for k in (-d..=d).step_by(2) {
            work += 1;
            if work > work_limit {
                return fallback();
            }
            let idx = (offset + k) as usize;
            let mut x = if k == -d || (k != d && v[idx - 1] < v[idx + 1]) {
                v[idx + 1]
            } else {
                v[idx - 1] + 1
            };
            let mut y = x - k;
            while (x as usize) < a.len() && (y as usize) < b.len() && a[x as usize] == b[y as usize]
            {
                work += 1;
                if work > work_limit {
                    return fallback();
                }
                x += 1;
                y += 1;
            }
            v[idx] = x;
            if x as usize == a.len() && y as usize == b.len() {
                let (mut x, mut y) = (x, y);
                let mut ops = Vec::new();
                for depth in (0..trace.len()).rev() {
                    let d = depth as isize;
                    let k = x - y;
                    let prev = &trace[depth];
                    let idx = (k + d + 1) as usize;
                    let prev_k = if k == -d || (k != d && prev[idx - 1] < prev[idx + 1]) {
                        k + 1
                    } else {
                        k - 1
                    };
                    let prev_x = prev[(prev_k + d + 1) as usize];
                    let prev_y = prev_x - prev_k;
                    while x > prev_x && y > prev_y {
                        x -= 1;
                        y -= 1;
                        ops.push((' ', a[x as usize]));
                    }
                    if depth > 0 {
                        if x == prev_x {
                            y -= 1;
                            ops.push(('+', b[y as usize]));
                        } else {
                            x -= 1;
                            ops.push(('-', a[x as usize]));
                        }
                    }
                }
                ops.reverse();
                return ops;
            }
        }
    }
    fallback()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATH: &str = ".github/workflows/app.yml";

    fn change(before: Option<&str>, after: Option<&str>) -> WorkflowChange {
        WorkflowChange {
            path: PATH.to_string(),
            before: before.map(str::to_string),
            after: after.map(str::to_string),
            permissions: true,
            reasons: Vec::new(),
        }
    }

    fn ask(before: Option<&str>, after: Option<&str>) -> QuestionBody {
        permissions_question(
            "Build the app",
            TicketId(293),
            "yard",
            &[change(before, after)],
            200,
        )
    }

    fn approve_recommended(question: &QuestionBody) -> bool {
        question
            .options
            .iter()
            .any(|option| option.key == APPROVE && option.recommended)
    }

    const APP: &str = "name: app\non: push\npermissions:\n  contents: read\njobs:\n  build:\n    runs-on: macos-latest\n    steps:\n      - run: swift build\n";

    /// t-293: a new workflow file with `contents: read`. The scope counts
    /// as added, so the card says it widens and recommends nothing.
    #[test]
    fn a_new_file_with_contents_read_shows_the_block_and_widens_contents() {
        let question = ask(None, Some(APP));
        assert_eq!(
            question.title,
            "t-293: Yard can't tell what a workflow could do"
        );
        assert!(question.keep_list);
        let file = &question.context[0];
        assert!(file.contains(PATH), "{file}");
        assert!(file.contains("Before: New file."), "{file}");
        assert!(
            file.contains("After:\n\n```yaml\npermissions:\n  contents: read\n```"),
            "{file}"
        );
        assert!(file.contains("- contents is added with read"), "{file}");
        assert_eq!(question.context[1], "Widens: contents.");
        assert!(!approve_recommended(&question));
        assert!(
            question
                .recommendation
                .starts_with("Yard recommends nothing")
        );
        assert_eq!(
            question.options[0].against.as_deref().unwrap(),
            [] as [&str; 0]
        );
        assert!(
            question.options[1]
                .for_
                .as_ref()
                .is_some_and(|f| !f.is_empty())
        );
        assert!(
            question.options[1]
                .against
                .as_ref()
                .is_some_and(|a| !a.is_empty())
        );
        let diff = &question.diffs[0];
        assert_eq!(diff.path, PATH);
        assert!(
            diff.text.starts_with("@@ -0,0 +1,9 @@\n+name: app\n"),
            "{}",
            diff.text
        );
        // The hunk's header and its nine lines.
        assert_eq!(diff.shown, 10);
    }

    #[test]
    fn unchanged_permissions_use_accurate_card_text_across_files() {
        let before = APP.replace("contents: read", "contents: write");
        let after = before.replace("swift build", "swift test");
        let question = ask(Some(&before), Some(&after));
        assert_eq!(
            question.title,
            "t-293 edits a workflow that may do more than read code"
        );
        assert_eq!(question.context[1], "No permission changes.");
        assert_eq!(question.recommendation, "Approve: no permission changes.");
        assert_eq!(
            question.options[1].for_.as_deref().unwrap(),
            ["The workflow stays as it is now."]
        );
        assert!(question.context[0].contains("Before:"));
        assert!(question.context[0].contains("After:"));
        assert!(!approve_recommended(&question));
        let changed = after.replace("contents: write", "contents: read");
        let question = permissions_question(
            "T",
            TicketId(293),
            "yard",
            &[
                change(Some(&before), Some(&after)),
                change(Some(&after), Some(&changed)),
            ],
            200,
        );
        assert_eq!(
            question.title,
            "t-293: Yard can't tell what a workflow could do"
        );
        assert_eq!(question.context[2], "Nothing is widened.");
        assert!(
            question
                .recommendation
                .starts_with("Yard recommends nothing")
        );
        assert_eq!(
            question.options[1].for_.as_deref().unwrap(),
            ["The workflow change is not pushed."]
        );
        let question = ask(Some(&before), Some("permissions: [\n"));
        assert_eq!(
            question.title,
            "t-293: Yard can't tell what a workflow could do"
        );
        assert!(question.context[1].starts_with("Cannot tell"));
        assert!(!approve_recommended(&question));
    }

    #[test]
    fn an_edit_that_adds_a_write_scope_widens_it_and_recommends_nothing() {
        let after = APP.replace("  contents: read\n", "  contents: read\n  issues: write\n");
        let question = ask(Some(APP), Some(&after));
        let file = &question.context[0];
        assert!(
            file.contains("Before:\n\n```yaml\npermissions:\n  contents: read\n```"),
            "{file}"
        );
        assert!(
            file.contains("permissions:\n  contents: read\n  issues: write\n"),
            "{file}"
        );
        assert!(file.contains("- issues is added with write"), "{file}");
        assert!(!file.contains("contents is"), "{file}");
        assert_eq!(question.context[1], "Widens: issues.");
        assert!(!approve_recommended(&question));
        assert!(question.diffs[0].text.contains("+  issues: write\n"));
        assert!(question.diffs[0].text.contains("   contents: read\n"));
    }

    #[test]
    fn a_narrowing_does_not_recommend_approval_when_other_risks_may_exist() {
        let wide = APP.replace("contents: read", "contents: write");
        let question = ask(Some(&wide), Some(APP));
        assert!(question.context[0].contains("- contents goes from write to read"));
        assert_eq!(question.context[1], "Nothing is widened.");
        assert!(!approve_recommended(&question));
        assert!(
            question
                .recommendation
                .starts_with("Yard recommends nothing")
        );
    }

    #[test]
    fn read_to_write_is_named_and_a_job_block_overrides_the_workflows() {
        let job = APP.replace(
            "    runs-on: macos-latest\n",
            "    runs-on: macos-latest\n    permissions:\n      contents: write\n",
        );
        let question = ask(Some(APP), Some(&job));
        let file = &question.context[0];
        assert!(
            file.contains("jobs:\n  build:\n    permissions:\n      contents: write\n"),
            "{file}"
        );
        assert!(
            file.contains("- contents goes from read to write"),
            "{file}"
        );
        assert_eq!(question.context[1], "Widens: contents.");
    }

    #[test]
    fn jobs_that_change_differently_are_named() {
        let two = APP.replace(
            "jobs:\n",
            "jobs:\n  lint:\n    runs-on: x\n    permissions:\n      contents: read\n      checks: write\n",
        );
        let question = ask(
            Some(&two),
            Some(&two.replace("contents: read\njobs", "contents: write\njobs")),
        );
        let file = &question.context[0];
        assert!(
            file.contains("- build: contents goes from read to write"),
            "{file}"
        );
        assert!(!file.contains("- lint"), "{file}");
    }

    #[test]
    fn the_repositorys_default_is_never_a_narrowing() {
        let bare = APP.replace("permissions:\n  contents: read\n", "");
        // Removing the workflow's block: the job falls back to the default.
        let question = ask(Some(APP), Some(&bare));
        assert!(question.context[0].contains(
            "After: None set. Jobs without their own block then get the repository's default."
        ));
        assert!(
            question.context[0]
                .contains("- build falls back to the repository's default, which may allow writes")
        );
        assert_eq!(question.context[1], "Widens: the repository's default.");
        assert!(!approve_recommended(&question));
        // Adding one where there was none: Yard cannot tell.
        let question = ask(Some(&bare), Some(APP));
        assert!(
            question.context[0]
                .contains("- build moves from the repository's default to contents: read")
        );
        assert_eq!(
            question.context[1],
            "Cannot tell: build had the repository's default."
        );
        assert!(!approve_recommended(&question));
        // A new file with no block: its job falls back to the default.
        let question = ask(None, Some(&bare));
        assert_eq!(question.context[1], "Widens: the repository's default.");
    }

    #[test]
    fn an_unreadable_side_cannot_tell_and_still_carries_the_diff() {
        let broken = "permissions: [\n";
        let question = ask(Some(APP), Some(broken));
        assert!(
            question.context[0].contains(&format!("Yard cannot read {PATH} after the change."))
        );
        assert!(!question.context[0].contains("- "));
        assert_eq!(
            question.context[1],
            format!("Cannot tell: Yard cannot read {PATH} after the change.")
        );
        assert!(!approve_recommended(&question));
        assert!(!question.diffs[0].text.is_empty());
        let unknown = APP.replace("contents: read", "contents: admin");
        let question = ask(Some(APP), Some(&unknown));
        assert!(question.context[1].starts_with("Cannot tell"));
    }

    #[test]
    fn read_all_and_write_all_read_as_github_reads_them() {
        let all = APP.replace(
            "permissions:\n  contents: read\n",
            "permissions: read-all\n",
        );
        let question = ask(Some(&all), Some(APP));
        assert!(question.context[0].contains("permissions: read-all"));
        assert!(question.context[0].contains("- issues is removed"));
        assert_eq!(question.context[1], "Nothing is widened.");
        let question = ask(Some(&all), Some(&all.replace("read-all", "write-all")));
        assert!(question.context[0].contains("- contents goes from read to write"));
    }

    #[test]
    fn a_level_github_does_not_support_for_a_scope_cannot_be_told() {
        let write = APP.replace("contents: read", "id-token: write");
        let read = write.replace("id-token: write", "id-token: read");
        let question = ask(Some(&write), Some(&read));
        assert!(
            question.context[1].starts_with("Cannot tell"),
            "{:?}",
            question.context
        );
        assert!(!approve_recommended(&question));
        let models = APP.replace("contents: read", "models: write");
        let question = ask(Some(APP), Some(&models));
        assert!(
            question.context[1].starts_with("Cannot tell"),
            "{:?}",
            question.context
        );
        // The levels GitHub does support still read.
        let ok = APP.replace("contents: read", "id-token: write\n  models: read");
        let question = ask(Some(APP), Some(&ok));
        assert!(
            question.context[1].starts_with("Widens:"),
            "{:?}",
            question.context
        );
    }

    #[test]
    fn read_all_and_write_all_grant_only_what_a_scope_supports() {
        let read = Workflow::parse(&APP.replace(
            "permissions:\n  contents: read\n",
            "permissions: read-all\n",
        ))
        .unwrap();
        let Some(Access::Scopes(scopes)) = read.access("build") else {
            panic!("scopes");
        };
        assert_eq!(scopes["id-token"], Level::None);
        assert_eq!(scopes["models"], Level::Read);
        assert_eq!(scopes["contents"], Level::Read);
        let write = Workflow::parse(&APP.replace(
            "permissions:\n  contents: read\n",
            "permissions: write-all\n",
        ))
        .unwrap();
        let Some(Access::Scopes(scopes)) = write.access("build") else {
            panic!("scopes");
        };
        assert_eq!(scopes["id-token"], Level::Write);
        assert_eq!(scopes["models"], Level::Read);
        assert_eq!(scopes["issues"], Level::Write);
    }

    #[test]
    fn a_workflow_with_no_jobs_cannot_be_read() {
        let none = "name: app\non: push\npermissions:\n  contents: read\n";
        let question = ask(Some(none), Some(&none.replace("read", "write")));
        assert!(
            question.context[1].starts_with("Cannot tell"),
            "{:?}",
            question.context
        );
        assert!(!approve_recommended(&question));
        let empty = format!("{none}jobs: {{}}\n");
        assert!(Workflow::parse(&empty).is_err());
    }

    #[test]
    fn owner_card_names_each_risk_from_the_workflow_comparison() {
        use crate::conductor::workflow_edits;
        use crate::ports::git::WorkflowFile;
        let base =
            "on: push\npermissions: {contents: read}\njobs: {build: {steps: [{run: echo ok}]}}";
        let cases = [
            (
                base.replace("echo ok", "\"echo ${{ secrets.DEPLOY_KEY }}\""),
                "a job could use a secret",
                "secret DEPLOY_KEY",
            ),
            (
                base.replace("steps:", "secrets: inherit, steps:"),
                "a job could use a secret",
                "secrets: inherit",
            ),
            (
                base.replace("steps:", "environment: production, steps:"),
                "a job could use an environment",
                "environment production.",
            ),
            (
                base.replace("on: push", "on: pull_request_target"),
                "a workflow could run on pull_request_target",
                "pull_request_target",
            ),
            (
                base.replace("echo ok", "\"echo ${{ secrets[expr] }}\""),
                "Yard can't tell what a workflow could do",
                "cannot tell",
            ),
            (
                base.replace("on: push", "on: workflow_run"),
                "a workflow could run on workflow_run",
                "workflow_run",
            ),
            (
                base.replace(
                    "build: {",
                    "candidate-publish: {permissions: {contents: write}}, build: {",
                ),
                "a job could write to the repo",
                "candidate-publish gains contents: write",
            ),
            (
                base.replace("permissions: {contents: read}\n", ""),
                "a job could get the repository's default access",
                "repository's default permissions",
            ),
            (
                "jobs: [".to_string(),
                "Yard can't tell what a workflow could do",
                "cannot tell",
            ),
            (
                base.replace("contents: read", "id-token: write"),
                "a job could sign in to outside services",
                "id-token",
            ),
            (
                base.replace("contents: read", "issues: write"),
                "a job could write to issues",
                "issues: write",
            ),
        ];
        for (head, title, detail) in cases {
            let files = [WorkflowFile {
                path: PATH.into(),
                head: Some(head),
                remote: Some(base.into()),
                base: Some(base.into()),
            }];
            let edits = workflow_edits(&files);
            assert_eq!(edits.permissions, [PATH]);
            let card = permissions_question("Build", TicketId(293), "yard", &edits.changes, 200);
            assert_eq!(card.title, format!("t-293: {title}"));
            assert!(card.recommendation.starts_with("Yard recommends nothing"));
            assert_eq!(
                card.options[1].for_.as_deref(),
                Some(["The workflow change is not pushed.".to_string()].as_slice())
            );
            assert!(
                !card
                    .context
                    .iter()
                    .any(|line| line == "No permission changes.")
            );
            assert!(
                card.context
                    .iter()
                    .any(|line| line.contains(PATH) && line.contains(detail)),
                "{detail}: {:?}",
                card.context
            );
            assert!(
                card.options[0]
                    .against
                    .as_ref()
                    .unwrap()
                    .iter()
                    .any(|line| line.contains(PATH) && line.contains(detail))
            );
            assert!(
                !card
                    .context
                    .iter()
                    .any(|line| line.contains("Nothing is widened."))
            );
        }
        let head = base
            .replace("contents: read", "contents: write")
            .replace("echo ok", "\"echo ${{ secrets.KEY }}\"");
        let edits = workflow_edits(&[WorkflowFile {
            path: PATH.into(),
            head: Some(head),
            remote: Some(base.into()),
            base: Some(base.into()),
        }]);
        let card = permissions_question("Build", TicketId(293), "yard", &edits.changes, 200);
        assert_eq!(card.title, "t-293: a job could write to the repo");
        assert_eq!(card.options[0].against.as_ref().unwrap().len(), 2);
        assert!(card.context.iter().any(|line| line.contains("secret KEY")));
        assert!(
            card.context
                .iter()
                .any(|line| line.contains("contents: write"))
        );
    }

    #[test]
    fn every_changed_file_has_its_diff_not_only_the_one_that_asks() {
        let asks = change(Some(APP), Some(&APP.replace("read", "none")));
        let steps = WorkflowChange {
            path: ".github/workflows/ci.yml".to_string(),
            before: Some(APP.to_string()),
            after: Some(APP.replace("swift build", "swift test")),
            permissions: false,
            reasons: Vec::new(),
        };
        let gone = WorkflowChange {
            path: ".github/workflows/old.yml".to_string(),
            before: Some(APP.to_string()),
            after: None,
            permissions: false,
            reasons: Vec::new(),
        };
        let added = WorkflowChange {
            path: ".github/workflows/new.yml".to_string(),
            before: None,
            after: Some(APP.to_string()),
            permissions: false,
            reasons: Vec::new(),
        };
        let narrowed = WorkflowChange {
            path: ".github/workflows/narrowed.yml".to_string(),
            before: Some(APP.replace("contents: read", "contents: write")),
            after: Some(APP.to_string()),
            permissions: false,
            reasons: Vec::new(),
        };
        let default = WorkflowChange {
            path: ".github/workflows/default.yml".to_string(),
            before: Some(APP.replace("permissions:\n  contents: read\n", "")),
            after: Some(APP.to_string()),
            permissions: false,
            reasons: Vec::new(),
        };
        let question = permissions_question(
            "T",
            TicketId(1),
            "yard",
            &[asks, steps, gone, added, narrowed, default],
            200,
        );
        let paths: Vec<_> = question.diffs.iter().map(|d| d.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                PATH,
                ".github/workflows/ci.yml",
                ".github/workflows/old.yml",
                ".github/workflows/new.yml",
                ".github/workflows/narrowed.yml",
                ".github/workflows/default.yml",
            ]
        );
        assert!(
            question.diffs[1]
                .text
                .contains("+      - run: swift test\n")
        );
        assert!(question.diffs[2].text.contains("-name: app\n"));
        assert!(question.context[1].contains("Before:") && question.context[1].contains("After:"));
        assert!(question.context[2].contains("After: File removed."));
        assert!(question.context[3].contains("Before: New file."));
        assert!(question.context[3].contains("contents is added with read"));
        assert!(question.context[4].contains("contents goes from write to read"));
        assert!(
            question.context[5]
                .contains("build moves from the repository's default to contents: read")
        );
        assert!(question.context[6].contains("Widens: contents."));
        assert!(question.context[6].contains("Cannot tell: build had the repository's default."));
    }

    #[test]
    fn a_long_ticket_title_stays_out_of_the_headline_and_the_ticket_id_is_in_it() {
        let long = "word ".repeat(60);
        let question = permissions_question(
            &long,
            TicketId(293),
            "yard",
            &[change(None, Some(APP))],
            200,
        );
        assert_eq!(
            question.title,
            "t-293: Yard can't tell what a workflow could do"
        );
        assert!(question.title.chars().count() <= super::super::posts::TEMPLATE_HEADLINE_CHARS);
        let ticket = question.context.last().unwrap();
        assert_eq!(ticket, &format!("Ticket: {}", long.trim()));
    }

    #[test]
    fn the_diff_is_cut_at_the_setting_and_keeps_the_rest() {
        let long: String = (0..300).map(|i| format!("# line {i}\n")).collect();
        let after = format!("{APP}{long}");
        let question =
            permissions_question("T", TicketId(1), "yard", &[change(None, Some(&after))], 200);
        assert_eq!(question.diffs[0].shown, 200);
        assert_eq!(question.diffs[0].text.lines().count(), 310);
    }

    #[test]
    fn long_workflow_diff_keeps_only_spread_edits() {
        let before: String = (0..3000).map(|i| format!("line {i}\n")).collect();
        let mut after = before.clone();
        for i in [1, 500, 1500, 2500, 2998] {
            after = after.replace(&format!("line {i}\n"), &format!("changed {i}\n"));
        }
        let text = diff(&before, &after);
        assert_eq!(text.lines().filter(|line| line.starts_with('-')).count(), 5);
        assert_eq!(text.lines().filter(|line| line.starts_with('+')).count(), 5);
        for header in [
            "@@ -1,5 +1,5 @@",
            "@@ -498,7 +498,7 @@",
            "@@ -1498,7 +1498,7 @@",
            "@@ -2498,7 +2498,7 @@",
            "@@ -2996,5 +2996,5 @@",
        ] {
            assert!(text.contains(header), "missing {header}: {text}");
        }
        let very_long: String = (0..210_000).map(|i| format!("line {i}\n")).collect();
        let mut changed = very_long.clone();
        for i in [1, 50_000, 100_000, 150_000, 209_998] {
            changed = changed.replace(&format!("line {i}\n"), &format!("changed {i}\n"));
        }
        let text = diff(&very_long, &changed);
        assert_eq!(text.lines().filter(|line| line.starts_with('-')).count(), 5);
        assert_eq!(text.lines().filter(|line| line.starts_with('+')).count(), 5);
        let unrelated: String = (0..3000).map(|i| format!("unrelated {i}\n")).collect();
        let unrelated_diff = diff(&before, &unrelated);
        assert_eq!(
            unrelated_diff
                .lines()
                .filter(|line| line.starts_with('-'))
                .count(),
            3000
        );
    }

    #[test]
    fn diff_hunks_keep_three_lines_of_context() {
        let a: String = (0..20).map(|i| format!("{i}\n")).collect();
        let b = a.replace("10\n", "ten\n");
        assert_eq!(
            diff(&a, &b),
            "@@ -8,7 +8,7 @@\n 7\n 8\n 9\n-10\n+ten\n 11\n 12\n 13\n"
        );
        assert_eq!(diff(&a, &a), "");
    }
}
