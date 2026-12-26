//! `yard import github` (`docs/design/move.md`, section 3): a repo's open
//! issues become tickets. [`plan`] reads GitHub and the store and decides
//! every ticket; [`apply`] writes them, one issue per transaction, blockers
//! before the tickets they block, so a run stopped part way and run again
//! ends where one full run would. An issue that has a ticket is left alone.
//! Then the archive: closed issues and every comment, one issue per
//! transaction, a text archived once.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use regex::Regex;
use serde::Serialize;

use crate::config::{BlockerThen, Config, HoldWord, Import, ImportState, Repo, StateWord};
use crate::ports::PortError;
use crate::ports::github::{GitHub, Issue, IssueComment, IssueState};
use crate::store::{
    ArchiveRow, FromLabels, Hold, ImportedText, ImportedTicket, IssueImport, Moved, NewTicket,
    OWNER, Store, StoreError, TicketKind,
};
use crate::types::{IssueNumber, TicketId, Tier};

/// The most bytes of a ruling a decision keeps (D-70-1, item 8).
pub const RULING_MAX: usize = 2_000;
/// The most bytes of a plan the note keeps.
pub const PLAN_MAX: usize = 6_000;

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Port(#[from] PortError),
    #[error("{0}")]
    Refused(String),
}

fn refused(text: impl Into<String>) -> ImportError {
    ImportError::Refused(text.into())
}

/// A park file (D-70-1, item 3): `for:`, `round:` and `branch:` lines up to
/// the first blank line, then what the ticket waits on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ParkFile {
    pub taker: Option<String>,
    pub round: Option<u32>,
    pub branch: Option<String>,
    pub seen: String,
}

/// Every file of `dir`, by name, with its text.
pub fn read_park_dir(dir: &Path) -> Result<Vec<(String, String)>, ImportError> {
    let failed = |error: std::io::Error| refused(format!("--parks {}: {error}", dir.display()));
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(entry.path())
            .map_err(|error| refused(format!("--parks {}/{name}: {error}", dir.display())))?;
        files.push((name, text));
    }
    files.sort();
    Ok(files)
}

/// The park files by issue. A name that is not `<issue number>.md`, a header
/// that mixes keys with other lines, a key given twice and a `round:` that
/// is not a number each fail, naming the file.
pub fn park_files(
    files: &[(String, String)],
) -> Result<BTreeMap<IssueNumber, ParkFile>, ImportError> {
    let key =
        Regex::new(r"^(for|round|branch):\s*(.*?)\s*$").map_err(|e| refused(e.to_string()))?;
    let mut parks = BTreeMap::new();
    for (name, text) in files {
        let number = name
            .strip_suffix(".md")
            .filter(|n| {
                !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && !n.starts_with('0')
            })
            .and_then(|n| n.parse::<i64>().ok())
            .ok_or_else(|| {
                refused(format!(
                    "park file {name}: name each file <issue number>.md"
                ))
            })?;
        let text = text.replace("\r\n", "\n");
        let (head, rest) = match text.split_once("\n\n") {
            Some((head, rest)) => (head, rest),
            None => (text.as_str(), ""),
        };
        let lines: Vec<&str> = head.lines().collect();
        let keyed = lines.iter().filter(|line| key.is_match(line)).count();
        let mut park = ParkFile {
            taker: None,
            round: None,
            branch: None,
            seen: String::new(),
        };
        if keyed == 0 {
            park.seen = text.trim().to_string();
        } else if keyed < lines.len() {
            let line = lines.iter().find(|line| !key.is_match(line)).unwrap_or(&"");
            return Err(refused(format!(
                "park file {name}: {line:?} is not a for:, round: or branch: line; \
                 end the keys with a blank line"
            )));
        } else {
            for line in lines {
                let Some(found) = key.captures(line) else {
                    continue;
                };
                let value = found[2].to_string();
                let twice = || refused(format!("park file {name}: {} is given twice", &found[1]));
                match &found[1] {
                    "for" if park.taker.is_none() => park.taker = Some(value),
                    "round" if park.round.is_none() => {
                        park.round = Some(value.parse().map_err(|_| {
                            refused(format!(
                                "park file {name}: round: {value:?} is not a number"
                            ))
                        })?);
                    }
                    "branch" if park.branch.is_none() => park.branch = Some(value),
                    _ => return Err(twice()),
                }
            }
            park.seen = rest.trim().to_string();
        }
        if park.seen.is_empty() {
            park.seen = "The park file gives no reason.".to_string();
        }
        parks.insert(IssueNumber(number), park);
    }
    Ok(parks)
}

/// What the import would do with one issue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Planned {
    pub issue: IssueNumber,
    pub title: String,
    /// The ticket the issue already has: the import writes nothing for it.
    pub existing: Option<TicketId>,
    /// The priority and mark that ticket has now, as the dry run prints them:
    /// a role or the owner may have changed what the labels set.
    pub current: Option<String>,
    /// The process label the state came from.
    pub state: String,
    /// The blocking sentences read.
    pub sentences: Vec<String>,
    #[serde(skip)]
    pub ticket: Option<ImportedTicket>,
}

/// Everything a run would write, in the order it writes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Plan {
    pub repo: String,
    pub issues: Vec<Planned>,
    /// Gate titles no ticket has yet, in the order they would be made.
    pub new_gates: Vec<String>,
    pub warnings: Vec<String>,
    #[serde(skip)]
    pub triage: String,
    /// What the archive keeps, one issue's texts each: the comments of the
    /// open issues taken, then the closed issues of the fence, skip labels
    /// left out, each with its body and comments.
    #[serde(skip)]
    pub archive: Vec<Vec<ArchiveRow>>,
}

/// A rule's regex, compiled.
struct Rule {
    pattern: Regex,
    then: BlockerThen,
}

/// The repo's import settings, checked and compiled.
struct Settings<'a> {
    repo: &'a Repo,
    marker: Regex,
    ruling: Option<Regex>,
    plan: Option<Regex>,
    rules: Vec<Rule>,
    unmapped: String,
    /// The repo's triage role, as `Config::repo_triage` resolves it.
    triage: String,
}

fn compile(pattern: &str) -> Result<Regex, ImportError> {
    Regex::new(pattern).map_err(|error| refused(format!("pattern {pattern:?}: {error}")))
}

fn settings<'a>(config: &'a Config, repo: &str) -> Result<Settings<'a>, ImportError> {
    let settings = config
        .repos
        .get(repo)
        .ok_or_else(|| refused(format!("repo {repo} is not in the config")))?;
    let import = &settings.import;
    if let Some(label) = settings
        .ci_labels
        .iter()
        .find(|label| !settings.labels.iter().any(|glob| glob.matches(label)))
    {
        return Err(refused(format!(
            "[repos.{repo:?}] ci_labels names {label:?}, which labels does not carry"
        )));
    }
    let roles = config.role_names();
    let triage = config.repo_triage(repo);
    let unmapped = import
        .unmapped_blocker
        .clone()
        .unwrap_or_else(|| triage.to_string());
    let mut takers = vec![
        ("triage", triage),
        ("scheduler", config.repo_scheduler(repo)),
        ("unmapped_blocker", unmapped.as_str()),
    ];
    for state in import.state.values() {
        if let ImportState::Park { park } = state {
            takers.push(("state", park));
        }
    }
    for rule in &import.blockers {
        if let BlockerThen::Park(park) = &rule.then {
            takers.push(("blockers", park));
        }
    }
    if let Some((key, name)) = takers
        .into_iter()
        .find(|(_, name)| *name != OWNER && !roles.contains(name))
    {
        return Err(refused(format!(
            "[repos.{repo:?}.import] {key} names {name:?}, which is not a role or owner"
        )));
    }
    Ok(Settings {
        repo: settings,
        marker: compile(&import.blocked_marker)?,
        ruling: import.ruling_pattern.as_deref().map(compile).transpose()?,
        plan: import.plan_pattern.as_deref().map(compile).transpose()?,
        rules: import
            .blockers
            .iter()
            .map(|rule| {
                Ok(Rule {
                    pattern: compile(&rule.pattern)?,
                    then: rule.then.clone(),
                })
            })
            .collect::<Result<_, ImportError>>()?,
        unmapped,
        triage: triage.to_string(),
    })
}

/// `text` cut to at most `max` bytes on a character boundary, with a last
/// line naming `url` when cut.
pub fn cut(text: &str, max: usize, url: &str) -> String {
    let text = text.trim_end();
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n(cut; full text: {url})", &text[..end])
}

/// A list item's start: `-`, `*` or `+`, or a number and `.` or `)`, then a
/// space.
fn list_item(line: &str) -> bool {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let rest = &line[digits..];
    match digits {
        0 => ["- ", "* ", "+ "]
            .iter()
            .any(|start| rest.starts_with(start)),
        _ => rest.starts_with(". ") || rest.starts_with(") "),
    }
}

/// The sentences and list items of `text`: a list item whole, other text
/// split after `.`, `!` or `?` and a space. A paragraph's lines are joined.
pub fn sentences(text: &str) -> Vec<String> {
    fn flush(units: &mut Vec<String>, current: &mut String, item: bool) {
        let text = std::mem::take(current);
        if text.is_empty() {
            return;
        }
        if item {
            units.push(text);
            return;
        }
        let mut start = 0;
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        for (i, (at, c)) in chars.iter().enumerate() {
            let ends = matches!(c, '.' | '!' | '?')
                && chars
                    .get(i + 1)
                    .is_some_and(|(_, next)| next.is_whitespace());
            if ends {
                let sentence = text[start..at + c.len_utf8()].trim();
                if !sentence.is_empty() {
                    units.push(sentence.to_string());
                }
                start = at + c.len_utf8();
            }
        }
        let tail = text[start..].trim();
        if !tail.is_empty() {
            units.push(tail.to_string());
        }
    }
    let mut units = Vec::new();
    let mut current = String::new();
    let mut item = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("```") {
            flush(&mut units, &mut current, item);
            item = false;
            continue;
        }
        if list_item(line) {
            flush(&mut units, &mut current, item);
            item = true;
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(line);
    }
    flush(&mut units, &mut current, item);
    units
}

/// Every `#N` in `text`.
fn issue_refs(text: &str) -> Vec<IssueNumber> {
    let mut found = Vec::new();
    let bytes = text.as_bytes();
    for (at, _) in text.match_indices('#') {
        let before = at.checked_sub(1).map(|i| bytes[i]);
        if before.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'&') {
            continue;
        }
        let digits: String = text[at + 1..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        let after = text[at + 1 + digits.len()..].chars().next();
        if digits.is_empty() || after.is_some_and(|c| c.is_alphanumeric() || c == '_') {
            continue;
        }
        if let Ok(n) = digits.parse::<i64>()
            && n > 0
        {
            found.push(IssueNumber(n));
        }
    }
    found
}

/// A ruling read from one comment: its id and its text from the id on.
struct Ruling {
    id: String,
    text: String,
    comment: IssueComment,
}

fn rulings(settings: &Settings<'_>, comments: &[IssueComment]) -> Vec<Ruling> {
    let Some(pattern) = &settings.ruling else {
        return Vec::new();
    };
    let mut found: Vec<Ruling> = Vec::new();
    for comment in comments {
        let mut ids: Vec<regex::Match<'_>> = pattern
            .captures_iter(&comment.body)
            .filter_map(|captured| captured.get(1))
            .collect();
        // One ruling to a comment, but an export's comment holds every
        // decision of its ticket, last: each runs to the next.
        match crate::export::decisions_from(&comment.body) {
            Some(from) => ids.retain(|id| id.start() >= from),
            None => ids.truncate(1),
        }
        for (index, id) in ids.iter().enumerate() {
            let text = match ids.get(index + 1) {
                Some(next) => comment.body[id.start()..next.start()].trim_end(),
                None => &comment.body[id.start()..],
            };
            // A ruling given again under the same id replaces the earlier one.
            found.retain(|earlier| earlier.id != id.as_str());
            found.push(Ruling {
                id: id.as_str().to_string(),
                text: text.to_string(),
                comment: comment.clone(),
            });
        }
    }
    found
}

fn author(login: &str) -> String {
    format!("github:{login}")
}

/// The archive's rows for `issue`: its body when `body`, then its comments.
pub fn archive_rows(
    repo: &str,
    issue: &Issue,
    body: bool,
    comments: &[IssueComment],
) -> Vec<ArchiveRow> {
    let row = |comment: bool, login: &str, text: &str, url: String| ArchiveRow {
        repo: repo.to_string(),
        issue: issue.number,
        comment,
        title: issue.title.clone(),
        author: author(login),
        body: text.to_string(),
        url,
    };
    let url = format!("https://github.com/{repo}/issues/{}", issue.number);
    body.then(|| row(false, &issue.author, &issue.body, url))
        .into_iter()
        .chain(
            comments
                .iter()
                .map(|c| row(true, &c.author, &c.body, c.url.clone())),
        )
        .collect()
}

/// The kind `issue`'s labels map to, and, when they map to more than one,
/// the default kind with a line saying so.
fn kind_of(import: &Import, issue: &Issue) -> (TicketKind, Option<String>) {
    let mut kinds: Vec<TicketKind> = Vec::new();
    for kind in issue
        .labels
        .iter()
        .filter_map(|label| import.kind.get(label))
    {
        if !kinds.contains(kind) {
            kinds.push(*kind);
        }
    }
    match kinds.len() {
        1 => (kinds[0], None),
        0 => (import.default_kind, None),
        _ => {
            let mut mapped: Vec<&str> = issue
                .labels
                .iter()
                .filter(|label| import.kind.contains_key(*label))
                .map(String::as_str)
                .collect();
            mapped.sort_unstable();
            let seen = format!(
                "The labels {} map to different kinds; the import took {}.",
                mapped.join(", "),
                serde_json::to_value(import.default_kind)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_string))
                    .unwrap_or_default()
            );
            (import.default_kind, Some(seen))
        }
    }
}

/// The ticket the issue poll makes of a new issue (D-165-1, item 5): the
/// import's kind, carried labels, milestone and `diagnose_first`, no state
/// label read, parked `imported` for the triage role.
/// `triage` is the repo's, from `Config::repo_triage`.
pub fn polled_ticket(settings: &Repo, repo: &str, triage: &str, issue: &Issue) -> ImportedTicket {
    let import = &settings.import;
    let (kind, conflict) = kind_of(import, issue);
    let outside = !settings.team_logins.contains(&issue.author);
    let mut seen = format!("A new issue filed on GitHub by {}.", issue.author);
    if let Some(conflict) = conflict {
        seen.push('\n');
        seen.push_str(&conflict);
    }
    ImportedTicket {
        new: NewTicket {
            github_issue: Some(issue.number),
            repo: repo.to_string(),
            title: issue.title.clone(),
            body: issue.body.clone(),
            kind,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::default(),
        },
        moved: Moved {
            labels: carried(settings, &issue.labels),
            milestone: issue.milestone.clone(),
            branch: None,
            rounds_before: 0,
            diagnose_first: import
                .diagnose_first
                .iter()
                .any(|rule| issue.title.starts_with(&rule.title_prefix)),
            imported_label: None,
            outside,
        },
        from_labels: from_labels(import, &issue.labels),
        filed_by: crate::store::YARDD.to_string(),
        holds: Vec::new(),
        blocked_by: Vec::new(),
        gates: Vec::new(),
        park: Some((triage.to_string(), seen)),
        rulings: Vec::new(),
        plan: None,
    }
}

/// The labels of `labels` the repo carries (`labels` globs), sorted.
pub fn carried(settings: &Repo, labels: &[String]) -> Vec<String> {
    let mut carried: Vec<String> = labels
        .iter()
        .filter(|label| settings.labels.iter().any(|glob| glob.matches(label)))
        .cloned()
        .collect();
    carried.sort();
    carried.dedup();
    carried
}

/// The park candidates of one issue, most binding first.
#[derive(Default)]
struct Parks {
    file: Option<(String, String)>,
    state: Option<(String, String)>,
    rule: Option<(String, String)>,
    kinds: Option<(String, String)>,
    unlabelled: Option<(String, String)>,
    unmapped: Option<(String, String)>,
}

impl Parks {
    /// The taker of the most binding, and every reason's text.
    fn park(self) -> Option<(String, String)> {
        // The park file overrides all. Conflicting kinds go to the triage
        // role whatever the state or a rule says (D-70-1, item 2).
        let all: Vec<(String, String)> = [
            self.file,
            self.kinds,
            self.state,
            self.rule,
            self.unlabelled,
            self.unmapped,
        ]
        .into_iter()
        .flatten()
        .collect();
        let taker = all.first()?.0.clone();
        let seen: Vec<String> = all.into_iter().map(|(_, seen)| seen).collect();
        Some((taker, seen.join("\n")))
    }
}

/// What `labels` set on a new ticket by `import`'s `low_labels` and
/// `fixes_main_labels` (order.md section 5): of several matching labels,
/// the first in byte order. The import and the issue poll both use it.
pub fn from_labels(import: &Import, labels: &[String]) -> FromLabels {
    let first = |wanted: &[String]| {
        labels
            .iter()
            .filter(|label| wanted.contains(label))
            .min()
            .cloned()
    };
    FromLabels {
        low: first(&import.low_labels),
        fixes_main: first(&import.fixes_main_labels),
    }
}

/// `ticket`'s priority and mark as the dry run prints them, who set each
/// and why: the second run writes neither, so this is what stays.
fn current_priority(ticket: &crate::store::Ticket) -> String {
    let set = |by: &Option<String>, why: &Option<String>| match (by, why) {
        (Some(by), Some(why)) => format!(" (by {by}: {why})"),
        (Some(by), None) => format!(" (by {by})"),
        _ => String::new(),
    };
    let mut line = format!(
        "priority: {}{}",
        ticket.priority,
        set(&ticket.priority_by, &ticket.priority_why)
    );
    if ticket.fixes_main {
        line += &format!(
            "; fixes main{}",
            set(&ticket.fixes_main_by, &ticket.fixes_main_why)
        );
    }
    line
}

/// The comments of each of `issues`, oldest first: read from the repo-wide
/// list, or issue by issue when that is fewer requests or the list cannot be
/// read to its end.
fn comments_of<'a>(
    github: &dyn GitHub,
    repo: &str,
    issues: impl Iterator<Item = &'a Issue>,
) -> Result<BTreeMap<IssueNumber, Vec<IssueComment>>, PortError> {
    let mut of: BTreeMap<IssueNumber, Vec<IssueComment>> =
        issues.map(|issue| (issue.number, Vec::new())).collect();
    // One issue, or none, is never more requests than the list.
    let listed = match of.len() {
        0 | 1 => None,
        count => github.repo_comments(repo, count)?,
    };
    match listed {
        Some(listed) => {
            for (issue, comment) in listed {
                // Not a pull request's, a skipped issue's or one the fence
                // leaves out.
                if let Some(comments) = of.get_mut(&issue) {
                    comments.push(comment);
                }
            }
        }
        None => {
            for (issue, comments) in &mut of {
                *comments = github.issue_comments(repo, *issue)?;
            }
        }
    }
    Ok(of)
}

/// What the import archives of `issue`. The comments of an issue that has a
/// ticket are left to the issue poll, which acts only on those it finds new.
fn texts(
    repo: &str,
    issue: &Issue,
    closed: bool,
    comments: &[IssueComment],
    ticketed: bool,
) -> Vec<ArchiveRow> {
    let mut rows = archive_rows(repo, issue, closed, comments);
    rows.retain(|row| !(ticketed && row.comment));
    rows
}

/// Read the repo's open issues and decide every ticket. Writes nothing.
pub fn plan(
    store: &Store,
    config: &Config,
    github: &dyn GitHub,
    repo: &str,
    park_files: &BTreeMap<IssueNumber, ParkFile>,
    by: &str,
) -> Result<Plan, ImportError> {
    let settings = settings(config, repo)?;
    let import = &settings.repo.import;
    let roles = config.role_names();
    let fenced = |issue: &Issue| {
        settings
            .repo
            .only_label
            .as_ref()
            .is_none_or(|label| issue.labels.contains(label))
    };
    let skipped = |issue: &Issue| {
        issue
            .labels
            .iter()
            .any(|label| import.skip_labels.contains(label))
    };
    let issues: Vec<Issue> = github
        .open_issues(repo)?
        .into_iter()
        .filter(|issue| fenced(issue) && !skipped(issue))
        .collect();
    let taken: BTreeSet<IssueNumber> = issues.iter().map(|issue| issue.number).collect();
    let closed: Vec<Issue> = github
        .closed_issues(repo)?
        .into_iter()
        .filter(|issue| fenced(issue) && !skipped(issue))
        .collect();
    let mut comments_of = comments_of(github, repo, issues.iter().chain(&closed))?;
    let mut warnings = Vec::new();
    for issue in park_files.keys() {
        if !taken.contains(issue) {
            warnings.push(format!(
                "park file {issue}.md: #{issue} is not imported (closed, skipped or outside the \
                 fence), so the file is not used"
            ));
        }
    }
    let mut planned = Vec::new();
    let mut archive = Vec::new();
    // An open issue outside the set: asked once each.
    let mut open_elsewhere: BTreeMap<IssueNumber, bool> = BTreeMap::new();
    for issue in &issues {
        let comments = comments_of.remove(&issue.number).unwrap_or_default();
        let existing = store.ticket_for_issue(repo, issue.number)?;
        archive.push(texts(repo, issue, false, &comments, existing.is_some()));
        if let Some(existing) = existing {
            planned.push(Planned {
                issue: issue.number,
                title: issue.title.clone(),
                existing: Some(existing),
                current: Some(current_priority(&store.ticket(existing)?)),
                state: String::new(),
                sentences: Vec::new(),
                ticket: None,
            });
            continue;
        }
        if let Some(taker) = park_files
            .get(&issue.number)
            .and_then(|park| park.taker.as_deref())
            && taker != OWNER
            && !roles.contains(&taker)
        {
            return Err(refused(format!(
                "park file {}.md: for: {taker:?} is not a role or owner",
                issue.number
            )));
        }
        let mut parks = Parks::default();
        let (kind, conflict) = kind_of(import, issue);
        if let Some(seen) = conflict {
            parks.kinds = Some((settings.triage.clone(), seen));
        }
        // State: park over blocked over ready; of two parks, owner's, else
        // the label first in byte order.
        let states: Vec<(&String, &ImportState)> = issue
            .labels
            .iter()
            .filter_map(|label| import.state.get_key_value(label))
            .collect::<BTreeMap<_, _>>()
            .into_iter()
            .collect();
        let park_state = states
            .iter()
            .filter(|(_, state)| matches!(state, ImportState::Park { park } if park == OWNER))
            .chain(
                states
                    .iter()
                    .filter(|(_, state)| matches!(state, ImportState::Park { .. })),
            )
            .next();
        let word = |want: StateWord| {
            states
                .iter()
                .find(|(_, state)| **state == ImportState::Word(want))
        };
        let chosen = park_state
            .or_else(|| word(StateWord::Blocked))
            .or_else(|| word(StateWord::Ready));
        let imported_label = chosen.map(|(label, _)| (*label).clone());
        let mut holds = Vec::new();
        let mut blocked_by = Vec::new();
        let mut gates: Vec<String> = Vec::new();
        let mut sentences_used = Vec::new();
        let issue_rulings = rulings(&settings, &comments);
        match chosen.map(|(_, state)| *state) {
            None => {
                parks.unlabelled = Some((
                    settings.triage.clone(),
                    "The issue has no state label.".to_string(),
                ));
            }
            Some(ImportState::Park { park }) => {
                parks.state = Some((
                    park.clone(),
                    format!(
                        "The issue had the label {}.",
                        imported_label.as_deref().unwrap_or_default()
                    ),
                ));
            }
            Some(ImportState::Word(StateWord::Ready)) => {}
            Some(ImportState::Word(StateWord::Blocked)) => {
                let last = issue_rulings.last().map(|ruling| ruling.text.as_str());
                sentences_used = [issue.body.as_str()]
                    .into_iter()
                    .chain(last)
                    .flat_map(sentences)
                    .filter(|sentence| settings.marker.is_match(sentence))
                    .collect();
                let mut dates = Vec::new();
                for sentence in &sentences_used {
                    for number in issue_refs(sentence) {
                        if number == issue.number || blocked_by.contains(&number) {
                            continue;
                        }
                        // An open issue of the set has, or will have, a ticket.
                        if taken.contains(&number) {
                            blocked_by.push(number);
                            continue;
                        }
                        let open = match open_elsewhere.get(&number) {
                            Some(open) => *open,
                            None => {
                                let open = github.issue_state(repo, number)? == IssueState::Open;
                                open_elsewhere.insert(number, open);
                                open
                            }
                        };
                        if !open {
                            continue;
                        }
                        if store.ticket_for_issue(repo, number)?.is_some() {
                            blocked_by.push(number);
                            continue;
                        }
                        let hold = Hold::Issue { issue: number };
                        if !holds.contains(&hold) {
                            holds.push(hold);
                        }
                    }
                    for rule in &settings.rules {
                        let Some(found) = rule.pattern.captures(sentence) else {
                            continue;
                        };
                        match &rule.then {
                            BlockerThen::Hold(HoldWord::Date) => {
                                let day = found.get(1).map_or("", |m| m.as_str());
                                let until =
                                    store.day_named(day).map(|day| day.start).ok_or_else(|| {
                                        refused(format!(
                                            "#{}: the date rule {:?} read {day:?}, which is not \
                                         YYYY-MM-DD",
                                            issue.number,
                                            rule.pattern.as_str()
                                        ))
                                    })?;
                                dates.push(until);
                            }
                            BlockerThen::Hold(HoldWord::Sighting) => {
                                if !holds.contains(&Hold::Sighting) {
                                    holds.push(Hold::Sighting);
                                }
                            }
                            BlockerThen::Gate(title) => {
                                if !gates.contains(title) {
                                    gates.push(title.clone());
                                }
                            }
                            BlockerThen::Park(taker) => {
                                if parks.rule.is_none() {
                                    parks.rule = Some((taker.clone(), sentence.clone()));
                                }
                            }
                        }
                    }
                }
                // One date hold: the latest date named.
                if let Some(until) = dates.into_iter().max() {
                    holds.insert(0, Hold::Date { until });
                }
                if blocked_by.is_empty()
                    && holds.is_empty()
                    && gates.is_empty()
                    && parks.rule.is_none()
                {
                    let seen = match sentences_used.is_empty() {
                        true => "The issue is blocked and names no blocker.".to_string(),
                        false => sentences_used.join("\n"),
                    };
                    parks.unmapped = Some((settings.unmapped.clone(), seen));
                }
            }
        }
        let park_file = park_files.get(&issue.number);
        if let Some(file) = park_file {
            parks.file = Some((
                file.taker
                    .clone()
                    .unwrap_or_else(|| config.repo_scheduler(repo).to_string()),
                file.seen.clone(),
            ));
        }
        let plan_comment = settings.plan.as_ref().and_then(|pattern| {
            comments.iter().rev().find_map(|comment| {
                let found = pattern.find(&comment.body)?;
                Some((
                    comment.author.as_str(),
                    ImportedText {
                        text: cut(&comment.body[found.start()..], PLAN_MAX, &comment.url),
                        author: author(&comment.author),
                        url: comment.url.clone(),
                        reference: None,
                    },
                ))
            })
        });
        let (plan_login, plan_comment) = match plan_comment {
            Some((login, note)) => (Some(login), Some(note)),
            None => (None, None),
        };
        // Text from outside the team: the issue's author, or the author of a
        // ruling or plan comment the ticket carries (identities.md section 3).
        let team = |login: &str| settings.repo.team_logins.iter().any(|name| name == login);
        let outside = !team(&issue.author)
            || issue_rulings
                .iter()
                .any(|ruling| !team(&ruling.comment.author))
            || plan_login.is_some_and(|login| !team(login));
        let labels: Vec<String> = issue
            .labels
            .iter()
            .filter(|label| settings.repo.labels.iter().any(|glob| glob.matches(label)))
            .cloned()
            .collect();
        let ticket = ImportedTicket {
            new: NewTicket {
                github_issue: Some(issue.number),
                repo: repo.to_string(),
                title: issue.title.clone(),
                body: issue.body.clone(),
                kind,
                internal: false,
                blocked_by: Vec::new(),
                tier: Tier::default(),
            },
            moved: Moved {
                labels,
                milestone: issue.milestone.clone(),
                branch: park_file.and_then(|file| file.branch.clone()),
                rounds_before: park_file.and_then(|file| file.round).unwrap_or(0),
                diagnose_first: import
                    .diagnose_first
                    .iter()
                    .any(|rule| issue.title.starts_with(&rule.title_prefix)),
                imported_label: imported_label.clone(),
                outside,
            },
            filed_by: by.to_string(),
            holds,
            blocked_by,
            gates,
            park: parks.park(),
            rulings: issue_rulings
                .iter()
                .map(|ruling| ImportedText {
                    text: cut(&ruling.text, RULING_MAX, &ruling.comment.url),
                    author: author(&ruling.comment.author),
                    url: ruling.comment.url.clone(),
                    reference: Some(ruling.id.clone()),
                })
                .collect(),
            plan: plan_comment,
            from_labels: from_labels(import, &issue.labels),
        };
        planned.push(Planned {
            issue: issue.number,
            title: issue.title.clone(),
            existing: None,
            current: None,
            state: imported_label.unwrap_or_default(),
            sentences: sentences_used,
            ticket: Some(ticket),
        });
    }
    for issue in &closed {
        let comments = comments_of.remove(&issue.number).unwrap_or_default();
        let ticketed = store.ticket_for_issue(repo, issue.number)?.is_some();
        archive.push(texts(repo, issue, true, &comments, ticketed));
    }
    archive.retain(|rows| !rows.is_empty());
    let planned = blockers_first(planned, &settings.triage);
    let mut new_gates: Vec<String> = Vec::new();
    for title in planned
        .iter()
        .filter_map(|p| p.ticket.as_ref())
        .flat_map(|ticket| &ticket.gates)
    {
        if !new_gates.contains(title) && store.gate_ticket(repo, title)?.is_none() {
            new_gates.push(title.clone());
        }
    }
    Ok(Plan {
        repo: repo.to_string(),
        issues: planned,
        new_gates,
        warnings,
        triage: settings.triage.clone(),
        archive,
    })
}

/// `planned` with the issues that have a ticket first, then each new
/// ticket after the new tickets that block it, else by issue number. A run
/// that resumes a stopped one thus writes the rest in the order the full
/// run would have. In a cycle the lowest issue goes first, and its edge to
/// a ticket not yet written becomes an `issue` hold. The store takes no edge
/// that closes a cycle, and the issues wait on each other, so that ticket is
/// also parked `imported` for `triage`: a person decides which waits.
fn blockers_first(planned: Vec<Planned>, triage: &str) -> Vec<Planned> {
    let (mut ordered, new): (Vec<Planned>, Vec<Planned>) =
        planned.into_iter().partition(|p| p.ticket.is_none());
    ordered.sort_by_key(|p| p.issue);
    let mut left: BTreeMap<IssueNumber, Planned> = new.into_iter().map(|p| (p.issue, p)).collect();
    while !left.is_empty() {
        let free = |p: &&Planned| {
            p.ticket
                .as_ref()
                .is_none_or(|t| t.blocked_by.iter().all(|n| !left.contains_key(n)))
        };
        let free_one = left.values().find(free).map(|p| p.issue);
        let cycle = free_one.is_none();
        let next = free_one.or_else(|| left.keys().next().copied());
        let Some(mut next) = next.and_then(|issue| left.remove(&issue)) else {
            break;
        };
        if cycle && let Some(ticket) = next.ticket.as_mut() {
            let waits: Vec<String> = ticket
                .blocked_by
                .iter()
                .filter(|n| left.contains_key(n))
                .map(|n| format!("#{n}"))
                .collect();
            let seen = format!(
                "#{} and {} wait on each other. Yard takes no edge that closes a cycle, so \
                 this ticket is held until the issue of {} closes on GitHub.",
                next.issue,
                waits.join(", "),
                waits.join(", ")
            );
            ticket.park = Some(match ticket.park.take() {
                Some((taker, earlier)) => (taker, format!("{seen}\n{earlier}")),
                None => (triage.to_string(), seen),
            });
        }
        ordered.push(next);
    }
    ordered
}

/// Write the plan's tickets in order, at most `limit` of them. Returns the
/// tickets written, by issue.
pub fn apply(
    store: &Store,
    plan: &Plan,
    limit: Option<usize>,
) -> Result<Vec<(IssueNumber, TicketId)>, ImportError> {
    let mut written = Vec::new();
    let todo = plan
        .issues
        .iter()
        .filter_map(|p| Some((p.issue, p.ticket.as_ref()?)));
    for (issue, ticket) in todo.take(limit.unwrap_or(usize::MAX)) {
        if let Some(made) = store.import_ticket(ticket, &plan.triage)? {
            written.push((issue, made.id));
        }
    }
    Ok(written)
}

fn hold_text(store: &Store, hold: &Hold) -> String {
    match hold {
        Hold::Date { until } => format!("until {}", store.hold_end(*until)),
        Hold::Sighting => "sighting".to_string(),
        Hold::Issue { issue } => format!("issue #{issue}"),
    }
}

/// The dry run's text: every ticket the run would make, and every issue it
/// leaves alone.
pub fn render(store: &Store, plan: &Plan) -> String {
    let mut text = String::new();
    for warning in &plan.warnings {
        text += &format!("warning: {warning}\n");
    }
    for title in &plan.new_gates {
        text += &format!(
            "gate {title:?}: a new internal task, parked imported for {}\n",
            plan.triage
        );
    }
    for planned in &plan.issues {
        let Some(ticket) = &planned.ticket else {
            if let Some(existing) = planned.existing {
                text += &format!("#{} {}: already {existing}\n", planned.issue, planned.title);
                if let Some(current) = &planned.current {
                    text += &format!("  {current}\n");
                }
            }
            continue;
        };
        let moved = &ticket.moved;
        text += &format!("#{} {}: a new ticket\n", planned.issue, planned.title);
        let kind = serde_json::to_value(ticket.new.kind)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        let mut line = format!("  kind: {kind}");
        if moved.diagnose_first {
            line += ", diagnose first";
        }
        line += &format!("; labels: {}", list(&moved.labels));
        if let Some(milestone) = &moved.milestone {
            line += &format!("; milestone: {milestone}");
        }
        text += &format!("{line}\n");
        if moved.outside {
            text += "  outside: text from a login not on team_logins\n";
        }
        let state = match &moved.imported_label {
            Some(label) => label.as_str(),
            None => "no state label",
        };
        text += &format!("  state: {state}\n");
        let mut line = match &ticket.from_labels.low {
            Some(label) => format!("  priority: low (label {label})"),
            None => "  priority: normal".to_string(),
        };
        if let Some(label) = &ticket.from_labels.fixes_main {
            line += &format!("; fixes main (label {label})");
        }
        text += &format!("{line}\n");
        for sentence in &planned.sentences {
            text += &format!("  blocking sentence: {sentence}\n");
        }
        let edges: Vec<String> = ticket
            .blocked_by
            .iter()
            .map(|n| format!("#{n}"))
            .chain(ticket.gates.iter().map(|title| format!("gate {title:?}")))
            .collect();
        if !edges.is_empty() {
            text += &format!("  blocked by: {}\n", edges.join(", "));
        }
        if !ticket.holds.is_empty() {
            let holds: Vec<String> = ticket
                .holds
                .iter()
                .map(|hold| hold_text(store, hold))
                .collect();
            text += &format!("  holds: {}\n", holds.join(", "));
        }
        if let Some((taker, seen)) = &ticket.park {
            text += &format!(
                "  park: imported for {taker}: {}\n",
                seen.replace('\n', " / ")
            );
        }
        if moved.branch.is_some() || moved.rounds_before > 0 {
            text += &format!(
                "  branch: {}; rounds before: {}\n",
                moved.branch.as_deref().unwrap_or("none"),
                moved.rounds_before
            );
        }
        let refs: Vec<&str> = ticket
            .rulings
            .iter()
            .filter_map(|ruling| ruling.reference.as_deref())
            .collect();
        if !refs.is_empty() {
            text += &format!("  decisions: {}\n", refs.join(", "));
        }
        if let Some(note) = &ticket.plan {
            text += &format!("  note (not a decision): the plan in {}\n", note.url);
        }
    }
    let rows = plan.archive.iter().flatten();
    text += &format!(
        "archive: {} closed issue(s), {} comment(s)\n",
        rows.clone().filter(|row| !row.comment).count(),
        rows.filter(|row| row.comment).count()
    );
    text
}

fn list(items: &[String]) -> String {
    match items.is_empty() {
        true => "none".to_string(),
        false => items.join(", "),
    }
}

/// The issue poll's making of tickets (move.md section 5): one ticket for
/// each open issue of the repo that has none, made as the import makes it,
/// so `low_labels` and `fixes_main_labels` are applied once, at creation
/// (D-137-1). An issue that has a ticket is not read again for labels. Returns
/// the tickets made, by issue.
pub fn poll(
    store: &Store,
    config: &Config,
    github: &dyn GitHub,
    repo: &str,
    by: &str,
) -> Result<Vec<(IssueNumber, TicketId)>, ImportError> {
    let plan = plan(store, config, github, repo, &BTreeMap::new(), by)?;
    apply(store, &plan, None)
}

/// What a run did, or would do with `dry_run`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    pub dry_run: bool,
    pub plan: Plan,
    /// The tickets made, by issue; empty on a dry run.
    pub made: Vec<(IssueNumber, TicketId)>,
    pub text: String,
}

/// `yard import github <repo> [--parks <dir>] [--dry-run]`, with the park
/// files already read as `(name, text)`.
pub fn github(
    store: &Store,
    config: &Config,
    github: &dyn GitHub,
    repo: &str,
    parks: &[(String, String)],
    dry_run: bool,
    by: &str,
) -> Result<Report, ImportError> {
    let parks = park_files(parks)?;
    // Read before the first GitHub read: the poll after this import starts
    // from here (move.md section 5).
    let began = store.now();
    let had_tickets = store.any_issue_ticketed(repo)?;
    let plan = plan(store, config, github, repo, &parks, by)?;
    if dry_run {
        let text = render(store, &plan);
        return Ok(Report {
            dry_run,
            plan,
            made: Vec::new(),
            text,
        });
    }
    // Before the tickets: a run stopped and started again must not find the
    // comments of the tickets it made unarchived.
    let mut archived = 0;
    for rows in &plan.archive {
        archived += store.archive(rows)?;
    }
    let made = apply(store, &plan, None)?;
    let only_label = settings(config, repo)?.repo.only_label.clone();
    store.record_import(
        repo,
        &IssueImport { began, had_tickets },
        only_label.as_deref(),
    )?;
    let mut text = String::new();
    for warning in &plan.warnings {
        text += &format!("warning: {warning}\n");
    }
    for (issue, ticket) in &made {
        text += &format!("#{issue}: {ticket}\n");
    }
    for title in &plan.new_gates {
        if let Some(gate) = store.gate_ticket(repo, title)? {
            text += &format!("gate {title:?}: {gate}\n");
        }
    }
    let existing = plan.issues.iter().filter(|p| p.existing.is_some()).count();
    text += &format!(
        "imported {} issue(s) of {repo}; {existing} had a ticket already\n",
        made.len()
    );
    text += &format!("archived {archived} new text(s)\n");
    Ok(Report {
        dry_run,
        plan,
        made,
        text,
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use super::*;
    use crate::ports::github::fake::FakeCodeHost;
    use crate::ports::github::{
        BaseCi, CommentWrite, FailedLog, IssueClose, IssueWrite, NewIssue, PolledIssue, PrSnapshot,
        Rerun, Reruns, ReviewStatus,
    };
    use crate::store::testing::{execute, store};
    use crate::store::{GATE_BODY, parse_day};
    use crate::types::{CommitSha, PrNumber, Timestamp};

    const REPO: &str = "example/widgets";

    const IMPORT: &str = r#"
[repos."example/widgets".import]
triage = "surveyor"
kind = { "bug" = "bug", "enhancement" = "task", "sweep" = "sweep" }
diagnose_first = [{ title_prefix = "Flaky tests:" }]
skip_labels = ["security"]
ruling_pattern = '(?m)^(D-\d+-\d+)\b'
plan_pattern = '(?m)^## Plan'
low_labels = ["after-0.1.0", "future-candidate"]
fixes_main_labels = ["red-main"]

[repos."example/widgets".import.state]
"ready-for-agent" = "ready"
"blocked" = "blocked"
"needs-owner" = { park = "owner" }
"needs-triage" = { park = "surveyor" }

[[repos."example/widgets".import.blockers]]
pattern = '(?i)until (\d{4}-\d{2}-\d{2})'
then = { hold = "date" }

[[repos."example/widgets".import.blockers]]
pattern = '(?i)next sighting'
then = { hold = "sighting" }

[[repos."example/widgets".import.blockers]]
pattern = '(?i)macOS 27'
then = { gate = "macOS 27 ships" }

[[repos."example/widgets".import.blockers]]
pattern = '(?i)owner decision'
then = { park = "owner" }
"#;

    fn config() -> Config {
        let text = crate::config::testing::full("yard.db").replacen(
            "[repos.\"example/widgets\"]\n",
            "[repos.\"example/widgets\"]\nlabels = [\"bug\", \"area:*\"]\nonly_label = \"yard\"\n\
             team_logins = [\"owner-login\", \"flywheel-bot\", \"planner\", \"member\"]\n",
            1,
        ) + IMPORT;
        Config::parse(&text, Path::new("etc")).unwrap()
    }

    fn issue(number: i64, title: &str, labels: &[&str], body: &str) -> Issue {
        let mut labels: Vec<String> = labels.iter().map(|l| l.to_string()).collect();
        labels.push("yard".to_string());
        Issue {
            number: IssueNumber(number),
            title: title.to_string(),
            body: body.to_string(),
            labels,
            milestone: None,
            author: "member".to_string(),
        }
    }

    fn comment(n: i64, author: &str, body: &str) -> IssueComment {
        IssueComment {
            author: author.to_string(),
            body: body.to_string(),
            url: format!("https://github.com/example/widgets/issues/1#issuecomment-{n}"),
            created_at: crate::types::Timestamp(0),
        }
    }

    /// The repo of the Done-when cases.
    fn github() -> FakeCodeHost {
        let github = FakeCodeHost::new();
        github.add_issue(Issue {
            milestone: Some("v1".to_string()),
            ..issue(
                1,
                "Ready one",
                &["ready-for-agent", "bug", "area:tui"],
                "Do it.",
            )
        });
        github.add_comment(IssueNumber(1), comment(11, "flywheel-bot", "Looks fine."));
        github.add_comment(
            IssueNumber(1),
            comment(
                12,
                "owner-login",
                "Context first.\nD-1-1 Use the TUI crate.\nThat is all.",
            ),
        );
        github.add_comment(IssueNumber(1), comment(13, "planner", "## Plan\nOld plan."));
        github.add_comment(IssueNumber(1), comment(14, "planner", "## Plan\nNew plan."));
        github.add_issue(issue(
            2,
            "Waits on one",
            &["blocked"],
            "This is blocked on #1.",
        ));
        github.add_issue(issue(3, "Waits outside", &["blocked"], "Blocked on #50."));
        github.add_issue(issue(
            4,
            "Waits on both",
            &["blocked"],
            "Some context.\n\nBlocked on #1 until 2027-01-15. Nothing else.",
        ));
        github.add_issue(issue(
            5,
            "Waits on a date",
            &["blocked"],
            "Blocked until 2027-02-01.",
        ));
        github.add_issue(issue(6, "Gate a", &["blocked"], "Blocked by macOS 27."));
        github.add_issue(issue(7, "Gate b", &["blocked"], "- blocked: macOS 27 beta"));
        github.add_issue(issue(
            8,
            "Unmapped",
            &["blocked"],
            "Blocked by the vendor's answer.",
        ));
        github.add_issue(issue(
            9,
            "Secret",
            &["security", "ready-for-agent"],
            "A hole.",
        ));
        github.add_issue(issue(
            10,
            "Owner's",
            &["needs-triage", "needs-owner"],
            "Ask.",
        ));
        github.add_issue(issue(
            11,
            "Two kinds",
            &["bug", "sweep", "ready-for-agent"],
            "Both.",
        ));
        github.add_issue(issue(
            12,
            "Flaky tests: one",
            &["ready-for-agent"],
            "Flakes.",
        ));
        // Open, but outside the fence: no `yard` label.
        github.add_issue(Issue {
            labels: vec!["blocked".to_string()],
            ..issue(50, "Not yard's", &[], "Elsewhere.")
        });
        github.add_comment(IssueNumber(9), comment(91, "member", "The hole's details."));
        // Closed: the archive's.
        github.add_issue(issue(20, "Old parser", &["bug"], "The parser drops tabs."));
        github.add_comment(
            IssueNumber(20),
            comment(201, "owner-login", "D-20-1 Keep the old parser for tabs."),
        );
        github.set_issue_state(IssueNumber(20), IssueState::Closed);
        github.add_issue(issue(21, "Old secret", &["security"], "A closed hole."));
        github.add_comment(
            IssueNumber(21),
            comment(211, "member", "The closed hole's details."),
        );
        github.set_issue_state(IssueNumber(21), IssueState::Closed);
        github.add_issue(Issue {
            labels: Vec::new(),
            ..issue(22, "Not yard's, closed", &[], "Closed elsewhere.")
        });
        github.set_issue_state(IssueNumber(22), IssueState::Closed);
        github
    }

    /// The store's rows, but for the record each finished import leaves for
    /// the issue poll, which names that run.
    fn dump(store: &Store) -> String {
        execute(store, "DELETE FROM issue_imports", []);
        crate::store::testing::dump(store)
    }

    fn run(store: &Store, github: &FakeCodeHost, parks: &[(String, String)], dry: bool) -> Report {
        super::github(store, &config(), github, REPO, parks, dry, "surveyor").unwrap()
    }

    fn ticket(store: &Store, issue: i64) -> crate::store::Ticket {
        let id = store
            .ticket_for_issue(REPO, IssueNumber(issue))
            .unwrap()
            .unwrap();
        store.ticket(id).unwrap()
    }

    fn ready(store: &Store, id: TicketId) -> bool {
        store.ready_list().unwrap().iter().any(|t| t.id == id)
    }

    fn last_park(store: &Store, id: TicketId) -> serde_json::Value {
        store
            .events(id)
            .unwrap()
            .into_iter()
            .rev()
            .find(|e| e.name == "parked")
            .map(|e| e.payload)
            .unwrap_or_default()
    }

    #[test]
    fn a_second_run_writes_nothing() {
        let (store, _) = store();
        let github = github();
        let first = run(&store, &github, &[], false);
        assert_eq!(first.made.len(), 11);
        let before = dump(&store);
        let second = run(&store, &github, &[], false);
        assert!(second.made.is_empty());
        assert_eq!(dump(&store), before);
    }

    #[test]
    fn a_run_stopped_half_way_and_run_again_ends_as_one_full_run() {
        let (full, _) = store();
        let github = github();
        run(&full, &github, &[], false);
        for stop in [1, 4, 7] {
            let (resumed, _) = store();
            let plan = plan(
                &resumed,
                &config(),
                &github,
                REPO,
                &BTreeMap::new(),
                "surveyor",
            )
            .unwrap();
            // A run stops with its texts archived: that comes first.
            for rows in &plan.archive {
                resumed.archive(rows).unwrap();
            }
            assert_eq!(apply(&resumed, &plan, Some(stop)).unwrap().len(), stop);
            run(&resumed, &github, &[], false);
            assert_eq!(dump(&resumed), dump(&full), "stopped after {stop}");
        }
    }

    #[test]
    fn a_blocked_issue_naming_an_open_issue_gets_an_edge() {
        let (store, _) = store();
        run(&store, &github(), &[], false);
        let one = ticket(&store, 1);
        let two = ticket(&store, 2);
        assert_eq!(store.open_blockers(two.id).unwrap(), [one.id]);
        assert!(store.holds(two.id).unwrap().is_empty());
        assert!(!store.parked(two.id).unwrap());
        assert!(!ready(&store, two.id));
        store.close_ticket(one.id).unwrap();
        assert!(ready(&store, two.id));
    }

    #[test]
    fn an_open_issue_outside_the_fence_is_a_hold_that_ends_when_it_closes() {
        let (store, _) = store();
        let github = github();
        run(&store, &github, &[], false);
        assert!(
            store
                .ticket_for_issue(REPO, IssueNumber(50))
                .unwrap()
                .is_none()
        );
        let three = ticket(&store, 3);
        assert_eq!(
            store.holds(three.id).unwrap(),
            [Hold::Issue {
                issue: IssueNumber(50)
            }]
        );
        assert!(store.open_blockers(three.id).unwrap().is_empty());
        assert!(!ready(&store, three.id));
        let closed = |repo: &str, issue| -> Result<bool, ImportError> {
            Ok(github.issue_state(repo, issue)? == IssueState::Closed)
        };
        assert!(store.end_issue_holds(closed).unwrap().is_empty());
        assert!(!ready(&store, three.id));
        github.set_issue_state(IssueNumber(50), IssueState::Closed);
        assert_eq!(store.end_issue_holds(closed).unwrap(), [three.id]);
        assert!(store.holds(three.id).unwrap().is_empty());
        assert!(ready(&store, three.id));
    }

    #[test]
    fn an_issue_and_a_date_give_an_edge_and_a_hold_and_ready_needs_both() {
        let (store, clock) = store();
        run(&store, &github(), &[], false);
        let one = ticket(&store, 1);
        let four = ticket(&store, 4);
        let until = parse_day("2027-01-15").unwrap();
        assert_eq!(store.open_blockers(four.id).unwrap(), [one.id]);
        assert_eq!(store.holds(four.id).unwrap(), [Hold::Date { until }]);
        store.close_ticket(one.id).unwrap();
        assert!(!ready(&store, four.id), "the date has not come");
        clock.advance(Duration::from_millis(
            (until.0 - clock_now(&store)) as u64 + 1,
        ));
        assert!(ready(&store, four.id));

        // The other order: the date passes first.
        let (store, clock) = crate::store::testing::store();
        run(&store, &github(), &[], false);
        let four = ticket(&store, 4);
        clock.advance(Duration::from_millis(
            (until.0 - clock_now(&store)) as u64 + 1,
        ));
        assert!(!ready(&store, four.id), "the edge is open");
        store.close_ticket(ticket(&store, 1).id).unwrap();
        assert!(ready(&store, four.id));
    }

    fn clock_now(store: &Store) -> i64 {
        store.now().0
    }

    /// An issue's title is GitHub's: the import keeps one over `[tickets]
    /// title_max` (descriptions.md, section 7).
    #[test]
    fn an_issue_with_a_title_over_title_max_is_imported_with_it() {
        let (store, _) = store();
        let github = FakeCodeHost::new();
        let title = "w".repeat(120);
        github.add_issue(issue(40, &title, &["ready-for-agent"], "Do it."));
        run(&store, &github, &[], false);
        assert_eq!(ticket(&store, 40).title, title);
    }

    #[test]
    fn an_issue_matching_a_date_rule_gets_a_hold() {
        let (store, _) = store();
        run(&store, &github(), &[], false);
        let five = ticket(&store, 5);
        let until = parse_day("2027-02-01").unwrap();
        assert_eq!(store.holds(five.id).unwrap(), [Hold::Date { until }]);
        assert!(!store.parked(five.id).unwrap());
    }

    #[test]
    fn two_issues_matching_one_gate_rule_share_one_gate_ticket() {
        let (store, _) = store();
        run(&store, &github(), &[], false);
        let gate = store.gate_ticket(REPO, "macOS 27 ships").unwrap().unwrap();
        assert_eq!(store.open_blockers(ticket(&store, 6).id).unwrap(), [gate]);
        assert_eq!(store.open_blockers(ticket(&store, 7).id).unwrap(), [gate]);
        let gate = store.ticket(gate).unwrap();
        assert!(gate.internal);
        assert_eq!(gate.github_issue, None);
        assert_eq!(gate.kind, TicketKind::Task);
        assert_eq!(gate.body, GATE_BODY);
        assert_eq!(last_park(&store, gate.id)["for"], "surveyor");
        assert_eq!(last_park(&store, gate.id)["reason"], "imported");
        let gates = (1..=20)
            .filter_map(|n| store.ticket(TicketId(n)).ok())
            .filter(|t| t.body == GATE_BODY)
            .count();
        assert_eq!(gates, 1);
    }

    /// D-1064-1: with `import.triage` omitted, a park for the repo's triage
    /// role goes to the repo's role, whatever `[console] triage` names.
    #[test]
    fn an_import_without_a_triage_key_parks_for_the_repos_role() {
        let (store, _) = store();
        let text = crate::config::testing::full("yard.db")
            + &IMPORT.replace("triage = \"surveyor\"\n", "")
            + "\n[console]\nlisten = \"127.0.0.1:7878\"\ntriage = \"switchyard\"\n";
        let console = Config::parse(&text, Path::new("etc")).unwrap();
        assert_eq!(console.repo_triage(REPO), "flywheel");
        super::github(&store, &console, &github(), REPO, &[], false, "surveyor").unwrap();
        let eight = ticket(&store, 8);
        assert_eq!(last_park(&store, eight.id)["for"], "flywheel");
        let parks = store.parks().unwrap();
        let park = parks.iter().find(|p| p.ticket == eight.id).unwrap();
        assert_eq!(park.taker, "flywheel");
    }

    #[test]
    fn an_issue_matching_nothing_is_parked_with_its_blocking_sentences() {
        let (store, _) = store();
        run(&store, &github(), &[], false);
        let eight = ticket(&store, 8);
        assert!(store.parked(eight.id).unwrap());
        let park = last_park(&store, eight.id);
        assert_eq!(park["reason"], "imported");
        assert_eq!(park["for"], "surveyor");
        assert_eq!(park["seen"], "Blocked by the vendor's answer.");
        let parks = store.parks().unwrap();
        let park = parks.iter().find(|p| p.ticket == eight.id).unwrap();
        assert_eq!(
            (park.reason.as_str(), park.taker.as_str()),
            ("imported", "surveyor")
        );
    }

    #[test]
    fn an_issue_with_a_skip_label_is_in_neither_the_store_nor_the_archive() {
        let (store, _) = store();
        let report = run(&store, &github(), &[], false);
        assert!(
            store
                .ticket_for_issue(REPO, IssueNumber(9))
                .unwrap()
                .is_none()
        );
        assert!(!report.text.contains("Secret"));
        let dump = dump(&store);
        for text in ["A hole.", "hole's details", "A closed hole.", "Old secret"] {
            assert!(!dump.contains(text), "{text}");
        }
        for issue in [9, 21] {
            assert!(
                store
                    .archived_issue(REPO, IssueNumber(issue))
                    .unwrap()
                    .is_empty()
            );
        }
        assert!(
            store
                .archive_search("hole", None, 0)
                .unwrap()
                .hits
                .is_empty()
        );
    }

    #[test]
    fn a_ruling_id_in_a_closed_issues_comment_is_found_by_search() {
        let (store, _) = store();
        run(&store, &github(), &[], false);
        let hits = store.archive_search("D-20-1", None, 0).unwrap().hits;
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].issue, IssueNumber(20));
        assert_eq!(hits[0].title, "Old parser");
        assert!(hits[0].url.ends_with("issuecomment-201"));
        assert!(
            hits[0].snippet.contains("Keep the old parser"),
            "{}",
            hits[0].snippet
        );
        let shown = store.archived_issue(REPO, IssueNumber(20)).unwrap();
        assert_eq!(shown.len(), 2);
        assert_eq!(shown[0].body, "The parser drops tabs.");
        assert_eq!(shown[0].url, "https://github.com/example/widgets/issues/20");
        assert_eq!(shown[1].author, "github:owner-login");
        // An open issue's comments are archived; outside the fence nothing is.
        assert_eq!(store.archived_issue(REPO, IssueNumber(1)).unwrap().len(), 4);
        assert!(
            store
                .archived_issue(REPO, IssueNumber(22))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn nothing_in_the_archive_is_a_ticket_or_offered_to_launch() {
        let (store, _) = store();
        let report = run(&store, &github(), &[], false);
        assert!(
            report.text.contains("archived 6 new text(s)"),
            "{}",
            report.text
        );
        assert!(
            store
                .ticket_for_issue(REPO, IssueNumber(20))
                .unwrap()
                .is_none()
        );
        let ready = store.ready_list().unwrap();
        assert!(ready.iter().all(|t| t.title != "Old parser"));
        assert!(
            ready
                .iter()
                .all(|t| t.github_issue != Some(IssueNumber(20)))
        );
        // A second run archives nothing again.
        let again = run(&store, &github(), &[], false);
        assert!(
            again.text.contains("archived 0 new text(s)"),
            "{}",
            again.text
        );
    }

    #[test]
    fn a_dry_run_writes_nothing_and_prints_every_ticket() {
        let (store, _) = store();
        let before = dump(&store);
        let report = run(&store, &github(), &[], true);
        assert_eq!(dump(&store), before);
        assert!(report.made.is_empty());
        for issue in [1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 12] {
            assert!(
                report.text.contains(&format!("\n#{issue} "))
                    || report.text.starts_with(&format!("#{issue} ")),
                "#{issue} missing from:\n{}",
                report.text
            );
        }
        assert!(!report.text.contains("#9 "));
        assert!(
            report
                .text
                .contains("  blocking sentence: Blocked on #1 until 2027-01-15.\n")
        );
        assert!(
            report
                .text
                .contains("gate \"macOS 27 ships\": a new internal task")
        );
        assert!(report.text.contains("  holds: issue #50\n"));
        assert!(report.text.contains("  decisions: D-1-1\n"));
        assert!(
            report
                .text
                .contains("archive: 1 closed issue(s), 5 comment(s)\n"),
            "{}",
            report.text
        );
    }

    #[test]
    fn rulings_become_decisions_and_the_newest_plan_a_note() {
        let (store, _) = store();
        run(&store, &github(), &[], false);
        let one = ticket(&store, 1);
        assert_eq!(one.kind, TicketKind::Bug);
        assert_eq!(one.labels, ["area:tui", "bug"]);
        assert_eq!(one.milestone.as_deref(), Some("v1"));
        assert_eq!(one.imported_label.as_deref(), Some("ready-for-agent"));
        assert_eq!(one.filed_by, "surveyor");
        assert!(ready(&store, one.id));
        // Only the ruling is a decision; the plan is a note.
        let decisions = store.decisions(one.id).unwrap();
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0].reference.as_deref(), Some("D-1-1"));
        assert_eq!(decisions[0].text, "D-1-1 Use the TUI crate.\nThat is all.");
        assert_eq!(
            decisions[0].decided_by.as_deref(),
            Some("github:owner-login")
        );
        assert!(
            decisions[0]
                .url
                .as_deref()
                .unwrap()
                .ends_with("issuecomment-12")
        );
        let note = store.ticket_note(one.id).unwrap().unwrap();
        assert_eq!(note.text, "## Plan\nNew plan.");
        assert_eq!(note.author, "github:planner");
        assert!(note.url.ends_with("issuecomment-14"));
        assert_eq!(store.ticket_note(ticket(&store, 2).id).unwrap(), None);
        assert_eq!(store.holding_decisions(one.id).unwrap().0.len(), 1);
        assert!(ticket(&store, 12).diagnose_first);
        assert!(!one.diagnose_first);
    }

    #[test]
    fn several_state_and_kind_labels_take_the_most_cautious() {
        let (store, _) = store();
        run(&store, &github(), &[], false);
        let ten = ticket(&store, 10);
        assert_eq!(ten.imported_label.as_deref(), Some("needs-owner"));
        let park = last_park(&store, ten.id);
        assert_eq!(park["for"], "owner");
        let eleven = ticket(&store, 11);
        assert_eq!(eleven.kind, TicketKind::Task);
        let park = last_park(&store, eleven.id);
        assert_eq!(park["for"], "surveyor");
        assert!(park["seen"].as_str().unwrap().contains("bug, sweep"));
    }

    fn file(name: &str, text: &str) -> (String, String) {
        (name.to_string(), text.to_string())
    }

    #[test]
    fn a_park_file_adds_a_park_round_and_branch_and_keeps_the_holds() {
        let (store, _) = store();
        let parks = [
            file(
                "4.md",
                "round: 3\nbranch: fix/four\nfor: owner\n\nWaits on the owner's call.",
            ),
            file("1.md", "Just a reason."),
            file("10.md", "for: switchyard\n\nThe file's park."),
            file("77.md", "for: owner\n\nNo such issue."),
        ];
        let report = run(&store, &github(), &parks, false);
        assert!(report.text.contains("warning: park file 77.md"));
        let four = ticket(&store, 4);
        assert_eq!(four.rounds_before, 3);
        assert_eq!(four.branch.as_deref(), Some("fix/four"));
        assert_eq!(store.holds(four.id).unwrap().len(), 1);
        assert_eq!(store.open_blockers(four.id).unwrap().len(), 1);
        let park = last_park(&store, four.id);
        assert_eq!(park["for"], "owner");
        assert_eq!(park["seen"], "Waits on the owner's call.");
        let one = ticket(&store, 1);
        assert_eq!(last_park(&store, one.id)["for"], "flywheel");
        assert_eq!(last_park(&store, one.id)["seen"], "Just a reason.");
        // The file's park is written over the state map's.
        assert_eq!(
            last_park(&store, ticket(&store, 10).id)["for"],
            "switchyard"
        );
    }

    #[test]
    fn a_park_file_not_named_by_issue_number_fails_the_run_naming_it() {
        let (store, _) = store();
        for name in ["notes.txt", "4.txt", "04.md", "x4.md"] {
            let error = super::github(
                &store,
                &config(),
                &github(),
                REPO,
                &[file(name, "Why.")],
                true,
                "surveyor",
            )
            .unwrap_err();
            assert!(error.to_string().contains(name), "{error}");
        }
        let error = park_files(&[file("4.md", "for: owner\nWhy.\n\nMore.")]).unwrap_err();
        assert!(error.to_string().contains("4.md"), "{error}");
        let error = park_files(&[file("4.md", "round: three\n\nWhy.")]).unwrap_err();
        assert!(error.to_string().contains("round"), "{error}");
    }

    #[test]
    fn a_park_file_for_an_issue_not_imported_is_a_warning_in_the_dry_run_too() {
        let (store, _) = store();
        let report = run(&store, &github(), &[file("9.md", "Why.")], true);
        assert!(
            report.text.starts_with("warning: park file 9.md"),
            "{}",
            report.text
        );
    }

    fn github_with(extra: impl FnOnce(&FakeCodeHost)) -> FakeCodeHost {
        let github = github();
        extra(&github);
        github
    }

    #[test]
    fn conflicting_kinds_are_parked_for_triage_whatever_the_state_or_a_blocker_rule_says() {
        let (store, _) = store();
        let github = github_with(|github| {
            github.add_issue(issue(
                13,
                "Kinds and owner",
                &["bug", "sweep", "needs-owner"],
                "Both.",
            ));
            github.add_issue(issue(
                14,
                "Kinds and rule",
                &["bug", "sweep", "blocked"],
                "Blocked on an owner decision.",
            ));
        });
        run(&store, &github, &[], false);
        for number in [13, 14] {
            let park = last_park(&store, ticket(&store, number).id);
            assert_eq!(park["for"], "surveyor", "#{number}");
            assert!(park["seen"].as_str().unwrap().contains("bug, sweep"));
        }
        // The owner's park is still there in `seen` for the triage role.
        let park = last_park(&store, ticket(&store, 13).id);
        assert!(park["seen"].as_str().unwrap().contains("needs-owner"));
        // A park file still overrides.
        let (store, _) = crate::store::testing::store();
        run(
            &store,
            &github,
            &[file("13.md", "for: owner\n\nThe file.")],
            false,
        );
        assert_eq!(last_park(&store, ticket(&store, 13).id)["for"], "owner");
    }

    #[test]
    fn the_import_records_whether_text_came_from_outside_the_team() {
        let (store, _) = store();
        let github = github_with(|github| {
            github.add_issue(Issue {
                author: "stranger".to_string(),
                ..issue(13, "From outside", &["ready-for-agent"], "Please.")
            });
            github.add_issue(issue(
                14,
                "A stranger's ruling",
                &["ready-for-agent"],
                "Ok.",
            ));
            github.add_comment(IssueNumber(14), comment(21, "stranger", "D-14-1 Do evil."));
            github.add_issue(issue(15, "A stranger's plan", &["ready-for-agent"], "Ok."));
            github.add_comment(IssueNumber(15), comment(22, "stranger", "## Plan\nEvil."));
            github.add_issue(issue(16, "A stranger's chat", &["ready-for-agent"], "Ok."));
            github.add_comment(IssueNumber(16), comment(23, "stranger", "Hello."));
        });
        let report = run(&store, &github, &[], true);
        assert!(report.text.contains("  outside: "), "{}", report.text);
        run(&store, &github, &[], false);
        for (number, outside) in [
            (1, false),
            (2, false),
            (13, true),
            (14, true),
            (15, true),
            // A comment that is neither a ruling nor the plan is not carried.
            (16, false),
        ] {
            assert_eq!(ticket(&store, number).outside, outside, "#{number}");
        }
    }

    #[test]
    fn a_park_file_for_an_issue_not_imported_is_a_warning_whatever_its_for_line_says() {
        let (store, _) = store();
        for dry in [true, false] {
            let report = run(
                &store,
                &github(),
                &[
                    file("9.md", "for: former-role\n\nSkipped."),
                    file("50.md", "for: former-role\n\nOutside the fence."),
                ],
                dry,
            );
            assert!(report.text.contains("warning: park file 9.md"));
            assert!(report.text.contains("warning: park file 50.md"));
        }
        // An imported issue's file still fails on an unknown taker.
        let (store, _) = crate::store::testing::store();
        let error = super::github(
            &store,
            &config(),
            &github(),
            REPO,
            &[file("1.md", "for: former-role\n\nWhy.")],
            true,
            "surveyor",
        )
        .unwrap_err();
        assert!(error.to_string().contains("1.md"), "{error}");
    }

    #[test]
    fn a_blocker_that_closed_on_github_gives_no_edge_though_it_has_a_ticket() {
        let (store, _) = store();
        let github = github();
        run(&store, &github, &[], false);
        github.set_issue_state(IssueNumber(1), IssueState::Closed);
        github.add_issue(issue(13, "Late", &["blocked"], "Blocked on #1 and #50."));
        run(&store, &github, &[], false);
        let late = ticket(&store, 13);
        assert!(store.open_blockers(late.id).unwrap().is_empty());
        assert_eq!(
            store.holds(late.id).unwrap(),
            [Hold::Issue {
                issue: IssueNumber(50)
            }]
        );
        // An issue GitHub does not show is an error, not a close.
        let github = github_with(|github| {
            github.add_issue(issue(13, "Typo", &["blocked"], "Blocked on #999."));
        });
        let (store, _) = crate::store::testing::store();
        let error = super::github(&store, &config(), &github, REPO, &[], false, "surveyor")
            .unwrap_err()
            .to_string();
        assert!(error.contains("#999"), "{error}");
    }

    #[test]
    fn two_issues_that_block_each_other_are_held_and_parked_for_triage() {
        let (store, _) = store();
        let github = github_with(|github| {
            github.add_issue(issue(13, "Left", &["blocked"], "Blocked on #14."));
            github.add_issue(issue(14, "Right", &["blocked"], "Blocked on #13."));
        });
        run(&store, &github, &[], false);
        let (left, right) = (ticket(&store, 13), ticket(&store, 14));
        // The second waits on the first by an edge; the first, which the store
        // cannot give a cycle, waits on the issue and a person is asked.
        assert_eq!(store.open_blockers(right.id).unwrap(), [left.id]);
        assert!(store.open_blockers(left.id).unwrap().is_empty());
        assert_eq!(
            store.holds(left.id).unwrap(),
            [Hold::Issue {
                issue: IssueNumber(14)
            }]
        );
        let park = last_park(&store, left.id);
        assert_eq!(park["reason"], "imported");
        assert_eq!(park["for"], "surveyor");
        assert!(park["seen"].as_str().unwrap().contains("#14"));
        assert!(!store.parked(right.id).unwrap());
    }

    /// Issues with the priority labels of order.md section 5.
    fn priority_github() -> FakeCodeHost {
        let github = FakeCodeHost::new();
        github.add_issue(issue(
            30,
            "Later",
            &["ready-for-agent", "future-candidate", "after-0.1.0"],
            "Later.",
        ));
        github.add_issue(issue(
            31,
            "Fix main",
            &["ready-for-agent", "red-main", "bug"],
            "Main is red.",
        ));
        github.add_issue(issue(32, "Plain", &["ready-for-agent", "bug"], "Plain."));
        github
    }

    fn named(store: &Store, id: TicketId, name: &str) -> Vec<serde_json::Value> {
        store
            .events(id)
            .unwrap()
            .into_iter()
            .filter(|e| e.name == name)
            .map(|e| e.payload)
            .collect()
    }

    #[test]
    fn labels_set_low_and_the_fixes_main_mark_by_import_naming_the_label() {
        use crate::types::Priority;
        let (store, _) = store();
        run(&store, &priority_github(), &[], false);
        let later = ticket(&store, 30);
        assert_eq!(later.priority, Priority::Low);
        assert_eq!(later.priority_by.as_deref(), Some("import"));
        assert_eq!(later.priority_why.as_deref(), Some("label after-0.1.0"));
        assert!(!later.fixes_main);
        assert_eq!(
            named(&store, later.id, "ticket.priority"),
            vec![serde_json::json!({"level": "low", "by": "import", "why": "label after-0.1.0"})]
        );
        let fix = ticket(&store, 31);
        assert_eq!(fix.priority, Priority::Normal);
        assert!(fix.fixes_main);
        assert_eq!(fix.fixes_main_by.as_deref(), Some("import"));
        assert_eq!(fix.fixes_main_why.as_deref(), Some("label red-main"));
        assert_eq!(
            named(&store, fix.id, "ticket.fixes_main"),
            vec![serde_json::json!({"by": "import", "set": true, "why": "label red-main"})]
        );
        assert!(named(&store, fix.id, "ticket.priority").is_empty());
        let plain = ticket(&store, 32);
        assert_eq!(plain.priority, Priority::Normal);
        assert_eq!(plain.priority_by, None);
        assert!(!plain.fixes_main);
        assert!(named(&store, plain.id, "ticket.priority").is_empty());
        assert!(named(&store, plain.id, "ticket.fixes_main").is_empty());
    }

    /// The lines of the dry run's text under issue `number`'s heading, up to
    /// the next heading (a line not indented).
    fn section(text: &str, number: i64) -> Vec<String> {
        let heading = format!("#{number} ");
        let mut lines = text.lines().skip_while(|line| !line.starts_with(&heading));
        let mut section: Vec<String> = lines.next().map(str::to_string).into_iter().collect();
        section.extend(
            lines
                .take_while(|line| line.starts_with(' '))
                .map(str::to_string),
        );
        section
    }

    #[test]
    fn the_dry_run_prints_each_tickets_priority_and_mark() {
        let (store, _) = store();
        let report = run(&store, &priority_github(), &[], true);
        let has = |number: i64, line: &str| section(&report.text, number).iter().any(|l| l == line);
        let fixes = |number: i64| {
            section(&report.text, number)
                .iter()
                .any(|l| l.contains("fixes main"))
        };
        assert!(
            has(30, "  priority: low (label after-0.1.0)"),
            "{}",
            report.text
        );
        assert!(!fixes(30), "{}", report.text);
        assert!(
            has(31, "  priority: normal; fixes main (label red-main)"),
            "{}",
            report.text
        );
        assert!(has(32, "  priority: normal"), "{}", report.text);
        assert!(!fixes(32), "{}", report.text);
    }

    #[test]
    fn a_second_dry_run_prints_the_priority_and_mark_a_ticket_has_now() {
        use crate::types::Priority;
        let (store, _) = store();
        let github = priority_github();
        run(&store, &github, &[], false);
        let later = ticket(&store, 30).id;
        let fix = ticket(&store, 31).id;
        let plain = ticket(&store, 32).id;
        store
            .set_priority(later, Priority::Normal, "flywheel", Some("now due"))
            .unwrap();
        store
            .set_fixes_main(fix, true, "surveyor", Some("main again"))
            .unwrap();
        store
            .set_priority(plain, Priority::Urgent, "owner", Some("needed"))
            .unwrap();
        let report = run(&store, &github, &[], true);
        let lines = |number: i64| section(&report.text, number);
        assert_eq!(
            lines(30)[1..],
            ["  priority: normal (by flywheel: now due)"],
            "{}",
            report.text
        );
        assert_eq!(
            lines(31)[1..],
            ["  priority: normal; fixes main (by surveyor: main again)"],
            "{}",
            report.text
        );
        assert_eq!(
            lines(32)[1..],
            ["  priority: urgent (by owner: needed)"],
            "{}",
            report.text
        );
    }

    #[test]
    fn an_issue_after_the_import_is_made_with_its_label_and_a_later_label_changes_nothing() {
        use crate::types::Priority;
        let (store, _) = store();
        run(&store, &priority_github(), &[], false);
        // The second read: #32 gained both labels, and #33 is new with one.
        let github = FakeCodeHost::new();
        github.add_issue(issue(
            30,
            "Later",
            &["ready-for-agent", "future-candidate", "after-0.1.0"],
            "Later.",
        ));
        github.add_issue(issue(
            31,
            "Fix main",
            &["ready-for-agent", "red-main", "bug"],
            "Main is red.",
        ));
        github.add_issue(issue(
            32,
            "Plain",
            &["ready-for-agent", "bug", "after-0.1.0", "red-main"],
            "Plain.",
        ));
        github.add_issue(issue(
            33,
            "New",
            &["ready-for-agent", "future-candidate"],
            "New.",
        ));
        let events_before = store.events(ticket(&store, 32).id).unwrap().len();
        let second = run(&store, &github, &[], false);
        assert_eq!(second.made.len(), 1);
        let new = ticket(&store, 33);
        assert_eq!(new.priority, Priority::Low);
        assert_eq!(new.priority_by.as_deref(), Some("import"));
        assert_eq!(new.priority_why.as_deref(), Some("label future-candidate"));
        let old = ticket(&store, 32);
        assert_eq!(old.priority, Priority::Normal);
        assert!(!old.fixes_main);
        assert_eq!(store.events(old.id).unwrap().len(), events_before);
    }

    #[test]
    fn the_poll_makes_a_low_ticket_from_an_issue_that_arrives_after_the_import() {
        use crate::types::Priority;
        let (store, _) = store();
        run(&store, &priority_github(), &[], false);
        let github = priority_github();
        github.add_issue(issue(
            34,
            "Arrived",
            &["ready-for-agent", "future-candidate", "red-main"],
            "Arrived.",
        ));
        let made = poll(&store, &config(), &github, REPO, "surveyor").unwrap();
        assert_eq!(made.len(), 1);
        assert_eq!(made[0].0, IssueNumber(34));
        let new = ticket(&store, 34);
        assert_eq!(new.priority, Priority::Low);
        assert_eq!(
            named(&store, new.id, "ticket.priority"),
            vec![serde_json::json!({
                "level": "low", "by": "import", "why": "label future-candidate"
            })]
        );
        assert!(new.fixes_main);
        assert_eq!(
            named(&store, new.id, "ticket.fixes_main"),
            vec![serde_json::json!({"by": "import", "set": true, "why": "label red-main"})]
        );
    }

    #[test]
    fn the_poll_reads_labels_once_a_later_label_or_role_change_stands() {
        use crate::types::Priority;
        let (store, _) = store();
        run(&store, &priority_github(), &[], false);
        let plain = ticket(&store, 32);
        let github = FakeCodeHost::new();
        github.add_issue(issue(
            30,
            "Later",
            &["ready-for-agent", "future-candidate", "after-0.1.0"],
            "Later.",
        ));
        github.add_issue(issue(
            31,
            "Fix main",
            &["ready-for-agent", "red-main", "bug"],
            "Main is red.",
        ));
        // #32 gained both labels, and #30 lost its own, since the import.
        github.add_issue(issue(
            32,
            "Plain",
            &["ready-for-agent", "bug", "after-0.1.0", "red-main"],
            "Plain.",
        ));
        let before = store.events(plain.id).unwrap().len();
        assert!(
            poll(&store, &config(), &github, REPO, "surveyor")
                .unwrap()
                .is_empty()
        );
        assert_eq!(store.events(plain.id).unwrap().len(), before);
        let plain = ticket(&store, 32);
        assert_eq!(plain.priority, Priority::Normal);
        assert!(!plain.fixes_main);
        // A role set #30 to normal; a poll that reads it again does not undo it.
        let later = ticket(&store, 30);
        store
            .set_priority(later.id, Priority::Normal, "surveyor", None)
            .unwrap();
        assert!(
            poll(&store, &config(), &github, REPO, "surveyor")
                .unwrap()
                .is_empty()
        );
        let later = ticket(&store, 30);
        assert_eq!(later.priority, Priority::Normal);
        assert_eq!(later.priority_by.as_deref(), Some("surveyor"));
    }

    #[test]
    fn a_label_too_long_for_a_why_is_cut_and_the_ticket_is_still_made() {
        use crate::types::Priority;
        let long = "\u{1F600}".repeat(50);
        let mut cfg = config();
        let import = &mut cfg.repos.get_mut(REPO).unwrap().import;
        import.low_labels = vec![long.clone()];
        import.fixes_main_labels = vec![long.clone()];
        let github = FakeCodeHost::new();
        github.add_issue(issue(40, "Long", &["ready-for-agent", &long], "Long."));
        let (store, _) = store();
        let report = super::github(&store, &cfg, &github, REPO, &[], false, "surveyor").unwrap();
        assert_eq!(report.made.len(), 1);
        let made = ticket(&store, 40);
        assert_eq!(made.priority, Priority::Low);
        assert!(made.fixes_main);
        for why in [made.priority_why.unwrap(), made.fixes_main_why.unwrap()] {
            assert!(
                why.len() <= 200 && why.starts_with("label \u{1F600}"),
                "{why}"
            );
        }
    }

    #[test]
    fn a_second_run_keeps_a_priority_or_mark_set_since() {
        use crate::types::Priority;
        let (store, _) = store();
        let github = priority_github();
        run(&store, &github, &[], false);
        let later = ticket(&store, 30).id;
        let fix = ticket(&store, 31).id;
        let plain = ticket(&store, 32).id;
        store
            .set_priority(later, Priority::Normal, "flywheel", None)
            .unwrap();
        store.set_fixes_main(fix, false, "surveyor", None).unwrap();
        store
            .set_priority(plain, Priority::Urgent, "owner", Some("now"))
            .unwrap();
        let before = dump(&store);
        let second = run(&store, &github, &[], false);
        assert!(second.made.is_empty());
        assert_eq!(dump(&store), before);
        assert_eq!(ticket(&store, 30).priority, Priority::Normal);
        assert!(!ticket(&store, 31).fixes_main);
        assert_eq!(ticket(&store, 32).priority_by.as_deref(), Some("owner"));
    }

    #[test]
    fn priority_is_not_written_to_the_issue() {
        let (store, _) = store();
        let github = priority_github();
        let before = github.open_issues(REPO).unwrap();
        run(&store, &github, &[], false);
        assert_eq!(github.open_issues(REPO).unwrap(), before);
        assert!(github.comments().is_empty());
        assert!(github.closed_issues().is_empty());
    }

    #[test]
    fn of_several_matching_labels_the_first_in_byte_order_is_named() {
        let import = Import {
            low_labels: vec!["later".to_string(), "after".to_string()],
            fixes_main_labels: vec!["red-main".to_string()],
            ..Import::default()
        };
        let labels: Vec<String> = ["later", "bug", "after"].map(String::from).to_vec();
        assert_eq!(
            from_labels(&import, &labels),
            FromLabels {
                low: Some("after".to_string()),
                fixes_main: None
            }
        );
        assert_eq!(from_labels(&import, &[]), FromLabels::default());
    }

    #[test]
    fn text_is_cut_on_a_character_boundary_with_the_url() {
        assert_eq!(cut("short", 10, "u"), "short");
        let cut = cut("aé", 2, "https://x/1");
        assert_eq!(cut, "a\n(cut; full text: https://x/1)");
    }

    #[test]
    fn blocking_sentences_are_sentences_and_list_items() {
        assert_eq!(
            sentences(
                "First one. Blocked on\n#3 here! Last\n\n- item one\n- item\n  two\n1. three"
            ),
            [
                "First one.",
                "Blocked on #3 here!",
                "Last",
                "- item one",
                "- item two",
                "1. three"
            ]
        );
        assert_eq!(
            issue_refs("#1, (#22) and x#3 #4a &#5; #6."),
            [IssueNumber(1), IssueNumber(22), IssueNumber(6)]
        );
    }

    /// The fake `GitHub` for reading only: every read is the fake's, and
    /// every call that writes to GitHub panics, naming the call. What the
    /// rehearsal of the switch runs against the real repo is a dry run, so a
    /// dry run must make no write (move.md section 7, V7).
    struct ReadsOnly<'a>(&'a FakeCodeHost);

    fn wrote(call: &str) -> ! {
        panic!("a dry run wrote to GitHub: {call}")
    }

    impl GitHub for ReadsOnly<'_> {
        fn open_pr(&self, _: &crate::ports::github::OpenPr) -> Result<PrNumber, PortError> {
            wrote("open_pr")
        }
        fn find_pr(
            &self,
            repo: &str,
            branch: &str,
            created_since: Option<Timestamp>,
        ) -> Result<Option<PrNumber>, PortError> {
            self.0.find_pr(repo, branch, created_since)
        }
        fn fetch_pr(&self, repo: &str, pr: PrNumber) -> Result<PrSnapshot, PortError> {
            self.0.fetch_pr(repo, pr)
        }
        fn post_status(&self, _: &str, _: &CommitSha, _: ReviewStatus) -> Result<(), PortError> {
            wrote("post_status")
        }
        fn set_pr_body(&self, _: &str, _: PrNumber, _: &str) -> Result<(), PortError> {
            wrote("set_pr_body")
        }
        fn set_pr_title(&self, _: &str, _: PrNumber, _: &str) -> Result<(), PortError> {
            wrote("set_pr_title")
        }
        fn mark_ready(&self, _: &str, _: PrNumber) -> Result<(), PortError> {
            wrote("mark_ready")
        }
        fn merge(
            &self,
            _: &str,
            _: PrNumber,
            _: &CommitSha,
            _: &crate::ports::github::Squash,
        ) -> Result<CommitSha, PortError> {
            wrote("merge")
        }
        fn post_resolution(
            &self,
            _: &str,
            _: IssueNumber,
            _: &str,
            _: &str,
        ) -> Result<(), PortError> {
            wrote("post_resolution")
        }
        fn close_issue(&self, _: &str, _: IssueNumber, _: IssueClose) -> Result<(), PortError> {
            wrote("close_issue")
        }
        fn close_pr(&self, _: &str, _: PrNumber, _: &str, _: &str) -> Result<(), PortError> {
            wrote("close_pr")
        }
        fn rerun_failed(&self, _: &str, _: &CommitSha) -> Result<Rerun, PortError> {
            wrote("rerun_failed")
        }
        fn past_reruns(&self, repo: &str, commit: &CommitSha) -> Result<Reruns, PortError> {
            self.0.past_reruns(repo, commit)
        }
        fn ended_runs(
            &self,
            repo: &str,
            commit: &CommitSha,
            runs: &[crate::ports::github::RunAttempt],
        ) -> Result<Vec<crate::ports::github::RunAttempt>, PortError> {
            self.0.ended_runs(repo, commit, runs)
        }

        fn ended_failed_logs(
            &self,
            repo: &str,
            commit: &CommitSha,
        ) -> Result<Vec<FailedLog>, PortError> {
            self.0.ended_failed_logs(repo, commit)
        }

        fn failed_logs(&self, repo: &str, commit: &CommitSha) -> Result<Vec<FailedLog>, PortError> {
            self.0.failed_logs(repo, commit)
        }
        fn base_ci(&self, repo: &str) -> Result<BaseCi, PortError> {
            self.0.base_ci(repo)
        }
        fn open_issues(&self, repo: &str) -> Result<Vec<Issue>, PortError> {
            self.0.open_issues(repo)
        }
        fn closed_issues(&self, repo: &str) -> Result<Vec<Issue>, PortError> {
            GitHub::closed_issues(self.0, repo)
        }
        fn issue_comments(
            &self,
            repo: &str,
            issue: IssueNumber,
        ) -> Result<Vec<IssueComment>, PortError> {
            self.0.issue_comments(repo, issue)
        }
        fn repo_comments(
            &self,
            repo: &str,
            instead_of: usize,
        ) -> Result<Option<Vec<(IssueNumber, IssueComment)>>, PortError> {
            self.0.repo_comments(repo, instead_of)
        }
        fn issue_state(&self, repo: &str, issue: IssueNumber) -> Result<IssueState, PortError> {
            self.0.issue_state(repo, issue)
        }
        fn issues_since(
            &self,
            repo: &str,
            since: Option<&str>,
        ) -> Result<Vec<PolledIssue>, PortError> {
            self.0.issues_since(repo, since)
        }
        fn own_login(&self, repo: &str) -> Result<String, PortError> {
            self.0.own_login(repo)
        }
        fn polled_issue(&self, repo: &str, issue: IssueNumber) -> Result<PolledIssue, PortError> {
            self.0.polled_issue(repo, issue)
        }
        fn create_issue(&self, _: &NewIssue) -> Result<IssueNumber, PortError> {
            wrote("create_issue")
        }
        fn write_issue(&self, _: &str, _: IssueNumber, _: &IssueWrite) -> Result<(), PortError> {
            wrote("write_issue")
        }
        fn upsert_comment(
            &self,
            _: &str,
            _: IssueNumber,
            _: &str,
            _: &str,
        ) -> Result<CommentWrite, PortError> {
            wrote("upsert_comment")
        }
        fn add_label(&self, _: &str, _: IssueNumber, _: &str) -> Result<(), PortError> {
            wrote("add_label")
        }
        fn remove_label(&self, _: &str, _: IssueNumber, _: &str) -> Result<(), PortError> {
            wrote("remove_label")
        }
    }

    /// Before the rehearsal reads the real repo: a dry run, park files and
    /// all, makes no write to GitHub (no label, issue, comment or publish),
    /// leaves the fake's issues and comments as they were, and writes
    /// nothing to the store.
    #[test]
    fn a_dry_run_makes_no_write_to_github() {
        let (store, _) = store();
        let fake = github();
        let issues_before: Vec<Option<Issue>> =
            (1..=60).map(|n| fake.issue(IssueNumber(n))).collect();
        let before = dump(&store);
        let parks = [
            file("4.md", "round: 2\nbranch: fix/four\nfor: owner\n\nWaits."),
            file("77.md", "No such issue."),
        ];
        let report = super::github(
            &store,
            &config(),
            &ReadsOnly(&fake),
            REPO,
            &parks,
            true,
            "surveyor",
        )
        .unwrap();
        assert!(report.made.is_empty());
        assert!(report.text.contains("#4 "), "{}", report.text);
        assert_eq!(dump(&store), before);
        assert!(fake.issue_writes().is_empty());
        assert!(fake.comments().is_empty());
        assert!(fake.closed_issues().is_empty());
        assert!(fake.opened().is_empty());
        let issues_after: Vec<Option<Issue>> =
            (1..=60).map(|n| fake.issue(IssueNumber(n))).collect();
        assert_eq!(issues_after, issues_before);
    }

    /// The rehearsal's scratch config (`deploy/rehearsal.toml`) loads with
    /// the repo named, sets no `only_label`, and its maps read the first
    /// repo's labels, rulings and plans as the step list says.
    #[test]
    fn the_rehearsal_config_loads_and_its_maps_read_rulings_and_plans() {
        let text = include_str!("../deploy/rehearsal.toml")
            .replace("<owner>/<name>", REPO)
            .replace("<owner login>", "owner-login")
            .replace("<agents App slug>", "agents")
            .replace("<reviewer App slug>", "reviewer");
        // The install document's worked example is the file's tables.
        let file = include_str!("../deploy/rehearsal.toml");
        let start = file.find("[repos.").unwrap();
        let end = file.find("[hosts.rehearsal]").unwrap();
        let tables = file[start..end].trim_end();
        assert!(
            include_str!("../deploy/INSTALL.md").contains(&format!("```toml\n{tables}\n```")),
            "deploy/INSTALL.md section 13 differs from deploy/rehearsal.toml's tables"
        );
        let config = Config::parse(&text, Path::new("scratch")).unwrap();
        let repo = &config.repos[REPO];
        assert_eq!(repo.only_label, None);
        let fake = FakeCodeHost::new();
        let plain = |number: i64, labels: &[&str], body: &str| Issue {
            number: IssueNumber(number),
            title: format!("Issue {number}"),
            body: body.to_string(),
            labels: labels.iter().map(|l| l.to_string()).collect(),
            milestone: None,
            author: "owner-login".to_string(),
        };
        fake.add_issue(plain(1, &["ready-for-agent", "bug", "area:tui"], "Do it."));
        fake.add_comment(
            IssueNumber(1),
            comment(1, "owner-login", "**RULING-1-2** Use the TUI crate."),
        );
        fake.add_comment(
            IssueNumber(1),
            comment(2, "agents[bot]", "RATIFIED DECISION-1-1"),
        );
        fake.add_comment(
            IssueNumber(1),
            comment(3, "agents[bot]", "<!-- post-plan 1/1 run=r1 -->\nThe plan."),
        );
        fake.add_issue(plain(2, &["blocked"], "Blocked on #1."));
        fake.add_issue(plain(3, &["ready-for-human"], "Which one?"));
        fake.add_issue(plain(
            4,
            &["blocked"],
            "Blocked until the next CI sighting.",
        ));
        fake.add_issue(plain(5, &["security"], "A hole."));
        let (store, _) = store();
        let report = super::github(
            &store,
            &config,
            &ReadsOnly(&fake),
            REPO,
            &[],
            true,
            "surveyor",
        )
        .unwrap();
        let one = section(&report.text, 1).join("\n");
        assert!(one.contains("decisions: RULING-1-2"), "{one}");
        assert!(!one.contains("DECISION-1-1"), "{one}");
        assert!(one.contains("note"), "{one}");
        assert!(
            section(&report.text, 2).join("\n").contains("#1"),
            "{}",
            report.text
        );
        assert!(
            section(&report.text, 3).join("\n").contains("owner"),
            "{}",
            report.text
        );
        assert!(
            section(&report.text, 4).join("\n").contains("sighting"),
            "{}",
            report.text
        );
        assert!(section(&report.text, 5).is_empty(), "{}", report.text);
    }
}
