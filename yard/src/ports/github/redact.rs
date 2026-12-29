//! The one redaction pass every free-text field yard sends to GitHub goes
//! through (descriptions.md, section 4): PR titles and bodies, issue
//! comments, resolution notes and close reasons, whoever wrote them. It
//! works on values yardd knows, using the shared job-output secret remover,
//! and adds host and path privacy masks.

use std::path::{Path, PathBuf};

use super::{
    BaseCi, Check, FailedLog, GitHub, IssueClose, OpenPr, PrSnapshot, Rerun, Reruns, ReviewStatus,
    Squash,
};
use crate::config::Config;
use crate::ports::PortError;
use crate::session_log::{LogRules, Redactor as SecretRemover};
use crate::types::{CommitSha, IssueNumber, PrNumber, TicketId, Timestamp};

/// What [`Redactor::redact`] removes.
pub struct Redactor<'a> {
    known: Known,
    /// Whether a `yard_<kind>_<code>` word is a token yardd issued.
    issued: Box<dyn Fn(&str) -> bool + 'a>,
}

/// What a redaction replaced, by kind (t-1896): a host name, a home path cut
/// to `~`, a secret or token replaced by `[secret removed]`, a path inside a
/// worktree cut or masked. Text the sender typed as a mask is not counted.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Masks {
    pub host: usize,
    pub home: usize,
    pub redacted: usize,
    pub worktree: usize,
}

impl Masks {
    /// Each kind replaced, as the notice names it: `[host] x5`, `~ x1`. A
    /// kind replaced none is left out.
    pub fn summary(&self) -> Vec<String> {
        [
            ("[host]", self.host),
            ("~", self.home),
            ("[secret removed]", self.redacted),
            ("worktree path", self.worktree),
        ]
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .map(|(kind, count)| format!("{kind} x{count}"))
        .collect()
    }

    /// `other` added to these counts.
    pub fn add(&mut self, other: Masks) {
        self.host += other.host;
        self.home += other.home;
        self.redacted += other.redacted;
        self.worktree += other.worktree;
    }
}

/// The values a redactor removes that yardd knows when it starts: no test
/// for issued tokens, so a [`crate::store::Store`] can keep one and answer
/// that test from its own tokens.
pub(crate) struct Known {
    /// Secret values: loaded tokens and the App keys' text.
    secrets: Vec<String>,
    /// The worktrees' root: a path inside a worktree loses everything up to
    /// the repo's root.
    worktrees: Option<String>,
    /// Configured host names and addresses, lowercase, of 4 or more characters.
    hosts: Vec<String>,
}

impl<'a> Redactor<'a> {
    pub fn new(
        secrets: Vec<String>,
        issued: Box<dyn Fn(&str) -> bool + 'a>,
        worktrees: Option<&Path>,
        hosts: Vec<String>,
    ) -> Redactor<'a> {
        Redactor {
            known: Known::new(secrets, worktrees, hosts),
            issued,
        }
    }

    /// The redactor for yardd's config ([`Known::from_config`]). `issued`
    /// says whether a word is a token yardd issued.
    pub(crate) fn from_config(
        config: &Config,
        issued: Box<dyn Fn(&str) -> bool + 'a>,
    ) -> Redactor<'a> {
        Redactor {
            known: Known::from_config(config),
            issued,
        }
    }

    /// `text` with every secret, GitHub token, worktree root, home path and
    /// host name replaced.
    #[cfg(test)]
    pub(crate) fn redact(&self, text: &str) -> String {
        self.redact_with(text, &[])
    }

    /// [`Redactor::redact`], and also every value in `held`: secrets that
    /// exist only while yardd runs, such as GitHub installation tokens.
    pub(crate) fn redact_with(&self, text: &str, held: &[String]) -> String {
        self.known.redact(text, held, &*self.issued)
    }
}

impl Known {
    pub(crate) fn new(secrets: Vec<String>, worktrees: Option<&Path>, hosts: Vec<String>) -> Known {
        let secrets = secrets
            .into_iter()
            .map(|secret| secret.trim().to_string())
            .filter(|secret| secret.len() >= 8)
            .collect();
        let hosts = hosts
            .into_iter()
            .map(|host| host.to_ascii_lowercase())
            .filter(|host| host.chars().count() >= 4)
            .collect();
        Known {
            secrets,
            worktrees: worktrees.map(|root| root.display().to_string()),
            hosts,
        }
    }

    /// The values for yardd's config: the token files it loads, the App
    /// keys, `YARD_TOKEN`, the configured hosts and the console's origin.
    pub(crate) fn from_config(config: &Config) -> Known {
        let mut files: Vec<&PathBuf> = Vec::new();
        for github in config.github.iter() {
            files.extend(github.agents.key_path.as_ref());
            files.extend(github.reviewer.key_path.as_ref());
        }
        files.extend(config.client.token_file.as_ref());
        files.extend(
            config
                .hosts
                .values()
                .filter_map(|host| host.worker_token.as_ref()),
        );
        let mut secrets: Vec<String> = Vec::new();
        for text in files
            .iter()
            .filter_map(|file| std::fs::read_to_string(file).ok())
        {
            secrets.extend(
                text.lines()
                    .map(str::trim)
                    .filter(|line| line.len() >= 16 && !line.starts_with("-----"))
                    .map(str::to_string),
            );
            secrets.push(text);
        }
        secrets.extend(std::env::var("YARD_TOKEN").ok());
        let mut hosts: Vec<String> = config.hosts.keys().cloned().collect();
        hosts.push(config.service.host.clone());
        hosts.extend(config.service.worker_listen.map(|at| at.ip().to_string()));
        if let Some(console) = &config.console {
            hosts.push(origin_host(console.origin.as_deref().unwrap_or_default()));
            hosts.extend(console.rp_id.clone());
        }
        Known::new(secrets, Some(&config.worktrees), hosts)
    }

    /// Exact values for the job-output boundary; no host or path masks.
    pub(crate) fn into_secrets(self) -> Vec<String> {
        self.secrets
    }

    /// `text` with every secret, every value in `held`, every GitHub token
    /// by its shape, each yard token `issued` accepts, worktree root, home
    /// path and host name replaced.
    pub(crate) fn redact(
        &self,
        text: &str,
        held: &[String],
        issued: &dyn Fn(&str) -> bool,
    ) -> String {
        self.redact_hosts(text, held, issued, true)
    }

    /// [`Known::redact`], and with `mask` false a configured host name
    /// stays, a `.ts.net` one too: for `yardd`'s own posts, which name
    /// their hosts (console-api.md, Secrets).
    pub(crate) fn redact_hosts(
        &self,
        text: &str,
        held: &[String],
        issued: &dyn Fn(&str) -> bool,
        mask: bool,
    ) -> String {
        self.redact_hosts_counted(text, held, issued, mask).0
    }

    /// [`Known::redact_hosts`], and what each kind of mask replaced.
    pub fn redact_hosts_counted(
        &self,
        text: &str,
        held: &[String],
        issued: &dyn Fn(&str) -> bool,
        mask: bool,
    ) -> (String, Masks) {
        let mut masks = Masks::default();
        let held = held.iter().filter(|secret| secret.len() >= 8);
        let text = secrets_removed(text, held.chain(&self.secrets), &mut masks);
        let text = self.words(
            &text,
            |c| c.is_ascii_alphanumeric() || c == '_',
            |word| issued_tokens(word, issued, &mut masks),
        );
        let text = match &self.worktrees {
            Some(root) => inside_worktree(&text, root, &mut masks),
            None => text,
        };
        let text = worker_worktrees(&text, &mut masks);
        let text = home_paths(&text, &mut masks);
        let text = match mask {
            true => mask_hosts(&text, &self.hosts, &mut masks),
            false => text,
        };
        let host_char = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '.';
        let text = self.words(&text, host_char, |word| {
            let name = word.trim_end_matches('.');
            let lower = name.to_ascii_lowercase();
            let hit = lower.ends_with(".ts.net") && (mask || !self.hosts.contains(&lower));
            hit.then(|| {
                masks.host += 1;
                format!("[host]{}", &word[name.len()..])
            })
        });
        (text, masks)
    }
}

/// Shared job-output secret removal, retaining counts for the sender's notice.
fn secrets_removed<'v>(
    text: &str,
    values: impl Iterator<Item = &'v String>,
    masks: &mut Masks,
) -> String {
    #[allow(clippy::expect_used)] // fixed patterns and regex-escaped exact values
    let remover = SecretRemover::new(&LogRules::default(), values.cloned().collect(), None)
        .expect("built-in secret patterns and escaped values are valid");
    let (text, removed) = remover.remove_output_counted(text);
    masks.redacted += removed as usize;
    text
}

/// `word` with each yard token `issued` accepts replaced: a token may sit
/// inside a longer run of letters, digits and underscores.
fn issued_tokens(word: &str, issued: &dyn Fn(&str) -> bool, masks: &mut Masks) -> Option<String> {
    let mut out = String::new();
    let mut from = 0;
    let mut at = 0;
    while let Some(found) = word[at..].find("yard_") {
        let start = at + found;
        // `yard_<kind>_` and a 52-character code, or all the rest.
        let fixed = word[start + 5..]
            .find('_')
            .map(|kind| start + 5 + kind + 1 + TOKEN_CODE)
            .filter(|end| *end <= word.len() && word.is_char_boundary(*end));
        let end = [fixed, Some(word.len())]
            .into_iter()
            .flatten()
            .find(|end| issued(&word[start..*end]));
        match end {
            Some(end) => {
                out.push_str(&word[from..start]);
                out.push_str("[secret removed]");
                masks.redacted += 1;
                from = end;
                at = end;
            }
            None => at = start + 5,
        }
    }
    (from > 0).then(|| out + &word[from..])
}

impl Known {
    /// `text` with each run of `part` characters that `swap` answers for
    /// replaced by its answer.
    fn words(
        &self,
        text: &str,
        part: impl Fn(char) -> bool,
        mut swap: impl FnMut(&str) -> Option<String>,
    ) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while !rest.is_empty() {
            let end = rest.find(|c: char| !part(c)).unwrap_or(rest.len());
            if end == 0 {
                let c = rest.chars().next().unwrap_or_default();
                out.push(c);
                rest = &rest[c.len_utf8()..];
                continue;
            }
            let word = &rest[..end];
            out.push_str(&swap(word).unwrap_or_else(|| word.to_string()));
            rest = &rest[end..];
        }
        out
    }
}

/// The length of the code in a `yard_<kind>_<code>` token: 32 bytes in base32.
const TOKEN_CODE: usize = 52;

/// The host in a console origin such as `https://box.example:8443/x` or
/// `http://[::1]:8080`.
fn origin_host(origin: &str) -> String {
    let rest = origin.split_once("://").map_or(origin, |(_, rest)| rest);
    let authority = rest.split('/').next().unwrap_or_default();
    let authority = authority.rsplit('@').next().unwrap_or_default();
    match authority.strip_prefix('[') {
        Some(inside) => inside.split(']').next().unwrap_or_default().to_string(),
        None => authority.split(':').next().unwrap_or_default().to_string(),
    }
}

/// `text` with each host in `hosts` (lowercase) replaced by `[host]`, where
/// it stands whole: not inside a longer run of letters, digits, `-` and `.`,
/// though a sentence's closing dots may follow it. An IPv6 address is matched
/// whole, colons and all.
fn mask_hosts(text: &str, hosts: &[String], masks: &mut Masks) -> String {
    let lower = text.to_ascii_lowercase();
    let inner = |c: char| c.is_ascii_alphanumeric() || c == '-';
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let before = text[..at].chars().last();
        let hit = hosts
            .iter()
            .filter(|host| lower[at..].starts_with(host.as_str()))
            .filter(|_| !before.is_some_and(|c| inner(c) || c == '.'))
            .filter(|host| {
                let after = text[at + host.len()..].trim_start_matches('.');
                !after.starts_with(inner)
            })
            .max_by_key(|host| host.len());
        match hit {
            Some(host) => {
                masks.host += 1;
                out.push_str("[host]");
                at += host.len();
            }
            None => {
                let c = text[at..].chars().next().unwrap_or_default();
                out.push(c);
                at += c.len_utf8();
            }
        }
    }
    out
}

/// `text` with each `<root>/<owner>/<repo>/<ticket>/` cut, so a path inside
/// a worktree reads from the repo's root, and a worktree's own path is `.`.
fn inside_worktree(text: &str, root: &str, masks: &mut Masks) -> String {
    let root = root.trim_end_matches('/');
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(root) {
        out.push_str(&rest[..at]);
        let after = &rest[at + root.len()..];
        let path_end = after.find(char::is_whitespace).unwrap_or(after.len());
        let parts: Vec<&str> = after[..path_end].splitn(5, '/').collect();
        masks.worktree += 1;
        match parts.as_slice() {
            ["", _, _, _, inner] => {
                out.push_str(inner);
                rest = &after[path_end..];
            }
            ["", _, _, ticket] if !ticket.is_empty() => {
                out.push('.');
                rest = &after[path_end..];
            }
            _ => {
                out.push_str("[path]");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `text` with each path inside a worktree of any root cut to read from the
/// repo's root. A worker's `worktrees` root is its own, so yardd cannot know
/// it, but the layout is fixed: a path with at least a root, an owner and a
/// repo before a `t-<n>` segment is `<root>/<owner>/<repo>/t-<n>/<inner>`.
fn worker_worktrees(text: &str, masks: &mut Masks) -> String {
    let path_char = |c: char| !(c.is_whitespace() || "`'\"(),;<>[]".contains(c));
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut prev: Option<char> = None;
    while let Some(c) = rest.chars().next() {
        let starts = c == '/'
            && !prev
                .is_some_and(|p| p.is_alphanumeric() || matches!(p, '_' | '-' | '.' | ':' | '/'));
        if starts {
            let end = rest.find(|c: char| !path_char(c)).unwrap_or(rest.len());
            let end = rest[..end].trim_end_matches(['.', ':']).len();
            let segments: Vec<&str> = rest[..end].split('/').collect();
            let ticket = segments
                .iter()
                .enumerate()
                .skip(4)
                .position(|(_, segment)| {
                    segment
                        .strip_prefix("t-")
                        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
                });
            if let Some(at) = ticket.map(|at| at + 4) {
                masks.worktree += 1;
                match segments.get(at + 1..) {
                    Some([]) | None => out.push('.'),
                    Some(inner) => out.push_str(&inner.join("/")),
                }
                rest = &rest[end..];
                prev = out.chars().last();
                continue;
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
        prev = Some(c);
    }
    out
}

/// `text` with each `/Users/<x>` and `/home/<x>` prefix replaced by `~`.
fn home_paths(text: &str, masks: &mut Masks) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let found = ["/Users/", "/home/"]
            .iter()
            .filter_map(|prefix| rest.find(prefix).map(|at| (at, prefix.len())))
            .min();
        let Some((at, length)) = found else {
            out.push_str(rest);
            return out;
        };
        let before = rest[..at].chars().last();
        let bounded = !before.is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'));
        let after = &rest[at + length..];
        let name = after
            .find(|c: char| c == '/' || c.is_whitespace() || "`'\"),;:".contains(c))
            .unwrap_or(after.len());
        match bounded && name > 0 {
            true => {
                masks.home += 1;
                out.push_str(&rest[..at]);
                out.push('~');
                rest = &after[name..];
            }
            false => {
                out.push_str(&rest[..at + length]);
                rest = after;
            }
        }
    }
}

/// A [`GitHub`] whose every free-text field is redacted before it is sent.
pub struct Redacting<'a> {
    pub code_host: &'a dyn GitHub,
    pub redactor: &'a Redactor<'a>,
}

impl Redacting<'_> {
    /// `text` redacted, with the tokens the GitHub adapter holds now: the
    /// text as GitHub receives it, which is also what a sync compares with.
    pub(crate) fn clean(&self, text: &str) -> String {
        self.redactor
            .redact_with(text, &self.code_host.held_tokens())
    }

    /// The squash commit's title and message, each redacted.
    fn squash(&self, squash: &Squash) -> Squash {
        Squash {
            title: self.clean(&squash.title),
            message: self.clean(&squash.message),
            method: squash.method,
        }
    }
}

impl GitHub for Redacting<'_> {
    fn main_state_cache(
        &self,
    ) -> Option<(
        &crate::ports::github::main_state_cache::MainStateCache,
        &str,
    )> {
        self.code_host.main_state_cache()
    }
    fn base_reading(
        &self,
        repo: &str,
    ) -> Result<crate::ports::github::main_state_cache::BaseReading, PortError> {
        self.code_host.base_reading(repo)
    }
    fn main_run_cache(&self) -> Option<&crate::ports::github::main_run_cache::MainRunCache> {
        self.code_host.main_run_cache()
    }
    fn open_pr(&self, request: &OpenPr) -> Result<PrNumber, PortError> {
        let request = OpenPr {
            title: self.clean(&request.title),
            body: self.clean(&request.body),
            ..request.clone()
        };
        self.code_host.open_pr(&request)
    }

    fn find_pr(
        &self,
        repo: &str,
        branch: &str,
        created_since: Option<Timestamp>,
    ) -> Result<Option<PrNumber>, PortError> {
        self.code_host.find_pr(repo, branch, created_since)
    }

    fn pr_state(&self, repo: &str, pr: PrNumber) -> Result<super::PrState, PortError> {
        self.code_host.pr_state(repo, pr)
    }

    fn fetch_pr(&self, repo: &str, pr: PrNumber) -> Result<PrSnapshot, PortError> {
        self.code_host.fetch_pr(repo, pr)
    }

    fn fetch_pr_within(
        &self,
        repo: &str,
        pr: PrNumber,
        within: std::time::Duration,
    ) -> Result<PrSnapshot, PortError> {
        self.code_host.fetch_pr_within(repo, pr, within)
    }

    fn post_status(
        &self,
        repo: &str,
        commit: &CommitSha,
        status: ReviewStatus,
    ) -> Result<(), PortError> {
        self.code_host.post_status(repo, commit, status)
    }

    fn pr_body(&self, repo: &str, pr: PrNumber) -> Result<Option<String>, PortError> {
        self.code_host.pr_body(repo, pr)
    }

    fn set_pr_body(&self, repo: &str, pr: PrNumber, body: &str) -> Result<(), PortError> {
        self.code_host.set_pr_body(repo, pr, &self.clean(body))
    }

    fn set_pr_title(&self, repo: &str, pr: PrNumber, title: &str) -> Result<(), PortError> {
        self.code_host.set_pr_title(repo, pr, &self.clean(title))
    }

    fn merge(
        &self,
        repo: &str,
        pr: PrNumber,
        head: &CommitSha,
        squash: &Squash,
    ) -> Result<CommitSha, PortError> {
        self.code_host.merge(repo, pr, head, &self.squash(squash))
    }

    fn mark_ready(&self, repo: &str, pr: PrNumber) -> Result<(), PortError> {
        self.code_host.mark_ready(repo, pr)
    }

    fn merge_held(&self, repo: &str, pr: PrNumber) -> Result<(), PortError> {
        self.code_host.merge_held(repo, pr)
    }

    fn merge_unless_lost(
        &self,
        repo: &str,
        pr: PrNumber,
        head: &CommitSha,
        squash: &Squash,
        watch: &std::sync::Arc<crate::types::LockWatch>,
    ) -> Result<CommitSha, PortError> {
        self.code_host
            .merge_unless_lost(repo, pr, head, &self.squash(squash), watch)
    }

    fn post_resolution(
        &self,
        repo: &str,
        issue: IssueNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        let body = self.clean(body);
        self.code_host.post_resolution(repo, issue, marker, &body)
    }

    fn close_issue(
        &self,
        repo: &str,
        issue: IssueNumber,
        how: IssueClose,
    ) -> Result<(), PortError> {
        self.code_host.close_issue(repo, issue, how)
    }

    fn close_pr(
        &self,
        repo: &str,
        pr: PrNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        self.code_host.close_pr(repo, pr, marker, &self.clean(body))
    }

    fn rerun_failed(&self, repo: &str, commit: &CommitSha) -> Result<Rerun, PortError> {
        self.code_host.rerun_failed(repo, commit)
    }

    fn past_reruns(&self, repo: &str, commit: &CommitSha) -> Result<Reruns, PortError> {
        self.code_host.past_reruns(repo, commit)
    }

    fn job_failures(
        &self,
        repo: &str,
        commit: &CommitSha,
    ) -> Result<Vec<crate::ports::github::JobFailure>, PortError> {
        self.code_host.job_failures(repo, commit)
    }

    fn failed_runs(
        &self,
        repo: &str,
        commit: &CommitSha,
    ) -> Result<crate::ports::github::FailedRuns, PortError> {
        self.code_host.failed_runs(repo, commit)
    }

    fn rerun_failed_jobs(
        &self,
        repo: &str,
        commit: &CommitSha,
        runs: &[crate::ports::github::RunAttempt],
    ) -> Result<Rerun, PortError> {
        self.code_host.rerun_failed_jobs(repo, commit, runs)
    }

    fn ended_runs(
        &self,
        repo: &str,
        commit: &CommitSha,
        runs: &[crate::ports::github::RunAttempt],
    ) -> Result<Vec<crate::ports::github::RunAttempt>, PortError> {
        self.code_host.ended_runs(repo, commit, runs)
    }

    fn ended_failed_logs(
        &self,
        repo: &str,
        commit: &CommitSha,
    ) -> Result<Vec<FailedLog>, PortError> {
        self.code_host.ended_failed_logs(repo, commit)
    }

    fn failed_logs(&self, repo: &str, commit: &CommitSha) -> Result<Vec<FailedLog>, PortError> {
        self.code_host.failed_logs(repo, commit)
    }

    fn main_reading(&self, repo: &str) -> super::MainReading {
        self.code_host.main_reading(repo)
    }

    fn base_ci(&self, repo: &str) -> Result<BaseCi, PortError> {
        self.code_host.base_ci(repo)
    }

    fn open_issues(&self, repo: &str) -> Result<Vec<crate::ports::github::Issue>, PortError> {
        self.code_host.open_issues(repo)
    }

    fn issue_comments(
        &self,
        repo: &str,
        issue: IssueNumber,
    ) -> Result<Vec<crate::ports::github::IssueComment>, PortError> {
        self.code_host.issue_comments(repo, issue)
    }

    fn external_issue(
        &self,
        as_repo: &str,
        repo: &str,
        number: IssueNumber,
    ) -> Result<crate::ports::github::ExternalIssue, PortError> {
        self.code_host.external_issue(as_repo, repo, number)
    }

    fn repo_comments(
        &self,
        repo: &str,
        instead_of: usize,
    ) -> Result<Option<Vec<(IssueNumber, crate::ports::github::IssueComment)>>, PortError> {
        self.code_host.repo_comments(repo, instead_of)
    }

    fn issue_state(
        &self,
        repo: &str,
        issue: IssueNumber,
    ) -> Result<crate::ports::github::IssueState, PortError> {
        self.code_host.issue_state(repo, issue)
    }

    fn issue_labels(&self, repo: &str, issue: IssueNumber) -> Result<Vec<String>, PortError> {
        self.code_host.issue_labels(repo, issue)
    }

    fn reopen_issue(&self, repo: &str, issue: IssueNumber) -> Result<(), PortError> {
        self.code_host.reopen_issue(repo, issue)
    }

    fn base_runs_since(
        &self,
        repo: &str,
        since: crate::types::Timestamp,
    ) -> Result<u32, PortError> {
        self.code_host.base_runs_since(repo, since)
    }

    fn issues_since(
        &self,
        repo: &str,
        since: Option<&str>,
    ) -> Result<Vec<crate::ports::github::PolledIssue>, PortError> {
        self.code_host.issues_since(repo, since)
    }

    fn own_login(&self, repo: &str) -> Result<String, PortError> {
        self.code_host.own_login(repo)
    }

    fn polled_issue(
        &self,
        repo: &str,
        issue: IssueNumber,
    ) -> Result<crate::ports::github::PolledIssue, PortError> {
        self.code_host.polled_issue(repo, issue)
    }

    fn create_issue(
        &self,
        issue: &crate::ports::github::NewIssue,
    ) -> Result<IssueNumber, PortError> {
        let issue = crate::ports::github::NewIssue {
            title: self.clean(&issue.title),
            body: self.clean(&issue.body),
            ..issue.clone()
        };
        self.code_host.create_issue(&issue)
    }

    fn write_issue(
        &self,
        repo: &str,
        issue: IssueNumber,
        write: &crate::ports::github::IssueWrite,
    ) -> Result<(), PortError> {
        let write = crate::ports::github::IssueWrite {
            title: write.title.as_deref().map(|title| self.clean(title)),
            body: write.body.as_deref().map(|body| self.clean(body)),
            ..write.clone()
        };
        self.code_host.write_issue(repo, issue, &write)
    }

    fn set_milestones_closed(
        &self,
        repo: &str,
        closed: &std::collections::BTreeMap<String, bool>,
    ) -> Result<std::collections::BTreeSet<String>, PortError> {
        self.code_host.set_milestones_closed(repo, closed)
    }

    fn upsert_comment(
        &self,
        repo: &str,
        issue: IssueNumber,
        marker: &str,
        body: &str,
    ) -> Result<crate::ports::github::CommentWrite, PortError> {
        self.code_host
            .upsert_comment(repo, issue, marker, &self.clean(body))
    }

    fn add_label(&self, repo: &str, issue: IssueNumber, label: &str) -> Result<(), PortError> {
        self.code_host.add_label(repo, issue, label)
    }

    fn remove_label(&self, repo: &str, issue: IssueNumber, label: &str) -> Result<(), PortError> {
        self.code_host.remove_label(repo, issue, label)
    }

    fn base_finished_run(
        &self,
        repo: &str,
    ) -> Result<Vec<crate::ports::github::FinishedMainRun>, PortError> {
        self.code_host.base_finished_run(repo)
    }

    fn last_finished_run(
        &self,
        repo: &str,
    ) -> Result<Option<Vec<crate::ports::github::FinishedMainRun>>, PortError> {
        self.code_host.last_finished_run(repo)
    }

    fn finished_run_logs(
        &self,
        repo: &str,
        commit: &CommitSha,
        run: i64,
        attempt: u32,
    ) -> Result<Vec<crate::ports::github::FailedLog>, PortError> {
        self.code_host.finished_run_logs(repo, commit, run, attempt)
    }

    fn base_failed(&self, repo: &str) -> Result<Vec<Check>, PortError> {
        self.code_host.base_failed(repo)
    }

    fn base_head(&self, repo: &str) -> Result<Option<CommitSha>, PortError> {
        self.code_host.base_head(repo)
    }

    fn allows_auto_merge(&self, repo: &str) -> Result<bool, PortError> {
        self.code_host.allows_auto_merge(repo)
    }

    fn merged_pr(
        &self,
        repo: &str,
        commit: &CommitSha,
        pr: Option<crate::types::PrNumber>,
    ) -> Result<Option<crate::ports::github::PrText>, PortError> {
        self.code_host.merged_pr(repo, commit, pr)
    }

    fn active_runs(&self, repo: &str) -> Result<Vec<crate::ports::github::ActiveRun>, PortError> {
        self.code_host.active_runs(repo)
    }

    fn cancel_run(
        &self,
        repo: &str,
        run: crate::ports::github::RunAttempt,
    ) -> Result<crate::ports::github::RunAttempt, PortError> {
        self.code_host.cancel_run(repo, run)
    }

    fn rerun_run(
        &self,
        repo: &str,
        run: crate::ports::github::RunAttempt,
    ) -> Result<(), PortError> {
        self.code_host.rerun_run(repo, run)
    }

    fn pending_runs(&self, repo: &str, reference: &str) -> Result<Vec<Check>, PortError> {
        self.code_host.pending_runs(repo, reference)
    }

    fn workflow_runs(
        &self,
        repo: &str,
        workflow: &str,
        branch: &str,
    ) -> Result<Vec<crate::ports::github::WorkflowRun>, PortError> {
        self.code_host.workflow_runs(repo, workflow, branch)
    }

    fn releases(&self, repo: &str) -> Result<Vec<crate::ports::github::Release>, PortError> {
        self.code_host.releases(repo)
    }

    fn commit_contains(&self, repo: &str, tag: &str, commit: &str) -> Result<bool, PortError> {
        self.code_host.commit_contains(repo, tag, commit)
    }

    fn workflow_run(
        &self,
        repo: &str,
        run: i64,
    ) -> Result<Option<crate::ports::github::WorkflowRun>, PortError> {
        self.code_host.workflow_run(repo, run)
    }

    fn run_jobs(
        &self,
        repo: &str,
        run: crate::ports::github::RunAttempt,
    ) -> Result<Vec<crate::ports::github::RunJob>, PortError> {
        self.code_host.run_jobs(repo, run)
    }

    fn commit_runs(
        &self,
        repo: &str,
        commit: &str,
    ) -> Result<Vec<crate::ports::github::CommitRun>, PortError> {
        self.code_host.commit_runs(repo, commit)
    }

    fn open_prs(
        &self,
        repo: &str,
        base: &str,
    ) -> Result<Vec<crate::ports::github::OpenPull>, PortError> {
        self.code_host.open_prs(repo, base)
    }

    fn run_artifact(
        &self,
        repo: &str,
        run: crate::ports::github::RunAttempt,
        name: &str,
    ) -> Result<Option<crate::ports::github::ArtifactFiles>, PortError> {
        self.code_host.run_artifact(repo, run, name)
    }

    fn post_ci_status(
        &self,
        repo: &str,
        commit: &CommitSha,
        state: &str,
        description: &str,
    ) -> Result<(), PortError> {
        self.code_host
            .post_ci_status(repo, commit, state, &self.clean(description))
    }

    fn base_commits(&self, repo: &str, n: usize) -> Result<Vec<CommitSha>, PortError> {
        self.code_host.base_commits(repo, n)
    }

    fn base_commits_from(
        &self,
        repo: &str,
        commit: &str,
    ) -> Result<Option<Vec<CommitSha>>, PortError> {
        self.code_host.base_commits_from(repo, commit)
    }

    fn commit_ci(
        &self,
        repo: &str,
        commit: &str,
    ) -> Result<crate::ports::github::CommitCi, PortError> {
        self.code_host.commit_ci(repo, commit)
    }

    fn commit_main_state(
        &self,
        repo: &str,
        commit: &str,
        counted: &[String],
    ) -> Result<crate::ports::github::BaseCi, PortError> {
        self.code_host.commit_main_state(repo, commit, counted)
    }

    fn commit_check_passed(&self, repo: &str, commit: &str, name: &str) -> Result<bool, PortError> {
        self.code_host.commit_check_passed(repo, commit, name)
    }

    fn commit_passed(
        &self,
        repo: &str,
        commit: &str,
        counted: &[String],
    ) -> Result<bool, PortError> {
        self.code_host.commit_passed(repo, commit, counted)
    }

    fn commit_failed(&self, repo: &str, commit: &str) -> Result<Vec<Check>, PortError> {
        self.code_host.commit_failed(repo, commit)
    }

    fn set_ticket(&self, ticket: Option<TicketId>) {
        self.code_host.set_ticket(ticket);
    }

    fn held_tokens(&self) -> Vec<String> {
        self.code_host.held_tokens()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "yard_role_abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrst";

    fn redactor() -> Redactor<'static> {
        Redactor::new(
            vec!["ghs_loadedsecretvalue".to_string()],
            Box::new(|word| word == TOKEN),
            Some(Path::new("/Users/someone/yard-run/worktrees")),
            vec!["lane-host".to_string(), "box".to_string()],
        )
    }

    #[test]
    fn known_values_and_home_paths_are_replaced() {
        let text = format!(
            "Token {TOKEN} and ghs_loadedsecretvalue. Edited \
             /Users/someone/yard-run/worktrees/acme/app/t-3/src/a.rs and \
             /home/stranger/notes.txt; ran on LANE-HOST. and node.tail1234.ts.net."
        );
        assert_eq!(
            redactor().redact(&text),
            "Token [secret removed] and [secret removed]. Edited src/a.rs and ~/notes.txt; ran on \
             [host]. and [host]."
        );
    }

    #[test]
    fn outbound_text_removes_the_same_key_as_job_output() {
        let key = format!("sk-ant-{}", "a1B2".repeat(8));
        let text = format!("failure: {key}");
        let shared = crate::session_log::Redactor::new(
            &crate::session_log::LogRules::default(),
            Vec::new(),
            None,
        )
        .unwrap();
        assert_eq!(shared.remove_output(&text), "failure: [secret removed]");
        let outbound = Redactor::new(Vec::new(), Box::new(|_| false), None, Vec::new());
        assert_eq!(outbound.redact(&text), "failure: [secret removed]");
        let code_host = crate::ports::github::fake::FakeCodeHost::new();
        let github = Redacting {
            code_host: &code_host,
            redactor: &outbound,
        };
        github
            .upsert_comment("example/app", IssueNumber(1), "result", &text)
            .unwrap();
        assert_eq!(
            code_host.comments(),
            vec![(IssueNumber(1), "result\n\nfailure: [secret removed]".into())]
        );
    }

    #[test]
    fn github_tokens_are_removed_by_shape_as_well_as_by_value() {
        let redactor = Redactor::new(Vec::new(), Box::new(|_| false), None, Vec::new());
        let part = "Ab1-_".repeat(8);
        let tokens = [
            format!("ghs_{}", "a1B2".repeat(9)),
            format!("ghs_1234567_{part}.{part}.{part}"),
            format!("github_pat_{}", "Ab1_".repeat(10)),
        ];
        for token in &tokens {
            for (before, after) in [
                ("", ""),
                (r#"{"token":""#, r#""}"#),
                ("https://x-access-token:", "@github.com/acme/app.git"),
                ("The job saw ", "."),
            ] {
                assert_eq!(
                    redactor.redact(&format!("{before}{token}{after}")),
                    format!("{before}[secret removed]{after}")
                );
            }
        }
        assert_eq!(redactor.redact("ghs_x stays"), "ghs_x stays");
    }

    #[test]
    fn a_github_token_is_removed_whole_when_a_value_matches_part_of_it() {
        let token = format!("ghs_{}", "a1B2".repeat(9));
        let loaded = token[12..24].to_string();
        let redactor = Redactor::new(vec![loaded], Box::new(|_| false), None, Vec::new());
        let text = format!("saw {token}.");
        assert_eq!(redactor.redact(&text), "saw [secret removed].");
        let held = [token[..12].to_string(), token[8..20].to_string()];
        assert_eq!(redactor.redact_with(&text, &held), "saw [secret removed].");
    }

    #[test]
    fn an_issued_token_inside_a_longer_word_is_replaced() {
        let text = format!(
            "prefixyard_worker_{}x and {TOKEN}.",
            &TOKEN["yard_role_".len()..]
        );
        let issued = "yard_worker_abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrst";
        let redactor = Redactor::new(
            Vec::new(),
            Box::new(move |word| word == issued || word == TOKEN),
            None,
            Vec::new(),
        );
        assert_eq!(
            redactor.redact(&text),
            "prefix[secret removed]x and [secret removed]."
        );
        assert_eq!(
            redactor.redact(&format!("a_{issued}")),
            "a_[secret removed]"
        );
    }

    #[test]
    fn ipv6_hosts_and_origins_are_replaced() {
        let redactor = Redactor::new(
            Vec::new(),
            Box::new(|_| false),
            None,
            vec![
                "fd7a:115c:a1e0::1".to_string(),
                origin_host("http://[fd00::abcd]:8080/x"),
                origin_host("https://Box.Example:8443/y"),
            ],
        );
        assert_eq!(origin_host("http://[::1]:8080"), "::1");
        assert_eq!(redactor.redact("at fd00::ABCD ok"), "at [host] ok");
        assert_eq!(
            redactor.redact(
                "bound [fd7a:115c:a1e0::1]:9000, FD7A:115C:A1E0::1. and http://box.example:8443"
            ),
            "bound [[host]]:9000, [host]. and http://[host]:8443"
        );
        assert_eq!(
            redactor.redact("a fd7a:115c:a1e0::10 b"),
            "a fd7a:115c:a1e0::10 b"
        );
    }

    #[test]
    fn a_path_in_another_hosts_worktree_root_is_cut_to_the_repo() {
        let redactor = redactor();
        assert_eq!(
            redactor.redact(
                "Edited /opt/worker/worktrees/acme/app/t-3/src/a.rs:4:2, (/srv/w/o/r/t-12/x/y.rs) \
                 and /srv/w/o/r/t-9 ok. Not /acme/app/t-3/src or https://h.example/o/r/t-3/x."
            ),
            "Edited src/a.rs:4:2, (x/y.rs) and . ok. Not /acme/app/t-3/src or https://h.example/o/r/t-3/x."
        );
    }

    #[test]
    fn each_kind_replaced_is_counted_and_nothing_else() {
        let redactor = redactor();
        let token = format!("ghs_{}", "a1B2".repeat(9));
        let text = format!(
            "{TOKEN} {token} ghs_loadedsecretvalue. \
             /Users/someone/yard-run/worktrees/acme/app/t-3/src/a.rs, \
             /srv/w/o/r/t-12/x/y.rs, /home/stranger/notes.txt, \
             LANE-HOST and node.tail1234.ts.net. [host] ~ [secret removed]"
        );
        let issued = |word: &str| word == TOKEN;
        let (out, masks) = redactor
            .known
            .redact_hosts_counted(&text, &[], &issued, true);
        assert_eq!(
            out,
            "[secret removed] [secret removed] [secret removed]. src/a.rs, x/y.rs, ~/notes.txt, [host] and [host]. [host] ~ [secret removed]"
        );
        assert_eq!(
            masks.summary(),
            [
                "[host] x2",
                "~ x1",
                "[secret removed] x3",
                "worktree path x2"
            ]
        );
    }

    #[test]
    fn ordinary_words_and_short_or_partial_names_pass() {
        let text = "yard merged acme/yard on the box; lane-hosting, /root/x, \
                    yard_role_unknown and /srv/home/x stay.";
        assert_eq!(redactor().redact(text), text);
    }
}
