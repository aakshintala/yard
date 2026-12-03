//! The one redaction pass every free-text field yard sends to GitHub goes
//! through (descriptions.md, section 4): PR titles and bodies, issue
//! comments, resolution notes and close reasons, whoever wrote them. It
//! works on values yardd knows, and on the shape of a home path.

use std::path::{Path, PathBuf};

use super::{
    BaseCi, FailedLog, GitHub, IssueClose, OpenPr, PrSnapshot, Rerun, Reruns, ReviewStatus,
};
use crate::config::Config;
use crate::ports::PortError;
use crate::types::{CommitSha, IssueNumber, PrNumber, TicketId};

/// What [`Redactor::redact`] removes.
pub struct Redactor<'a> {
    /// Secret values: loaded tokens and the App keys' text.
    secrets: Vec<String>,
    /// Whether a `yard_<kind>_<code>` word is a token yardd issued.
    issued: Box<dyn Fn(&str) -> bool + 'a>,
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
        let mut secrets: Vec<String> = secrets
            .into_iter()
            .map(|secret| secret.trim().to_string())
            .filter(|secret| secret.len() >= 8)
            .collect();
        // The longest first, so a key's whole text goes before its lines.
        secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
        let hosts = hosts
            .into_iter()
            .map(|host| host.to_ascii_lowercase())
            .filter(|host| host.chars().count() >= 4)
            .collect();
        Redactor {
            secrets,
            issued,
            worktrees: worktrees.map(|root| root.display().to_string()),
            hosts,
        }
    }

    /// The redactor for yardd's config: the token files it loads, the App
    /// keys, `YARD_TOKEN`, the configured hosts and the console's origin.
    /// `issued` says whether a word is a token yardd issued.
    pub fn from_config(config: &Config, issued: Box<dyn Fn(&str) -> bool + 'a>) -> Redactor<'a> {
        let mut files: Vec<&PathBuf> = vec![&config.github.agents.key_path];
        files.push(&config.github.reviewer.key_path);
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
            let origin = console.origin.as_deref().unwrap_or_default();
            let host = origin.split_once("://").map_or(origin, |(_, rest)| rest);
            let host = host.split(['/', ':']).next().unwrap_or_default();
            hosts.push(host.to_string());
            hosts.extend(console.rp_id.clone());
        }
        Redactor::new(secrets, issued, Some(&config.worktrees), hosts)
    }

    /// `text` with every secret, worktree root, home path and host name
    /// replaced.
    pub fn redact(&self, text: &str) -> String {
        let mut text = text.to_string();
        for secret in &self.secrets {
            text = text.replace(secret.as_str(), "[redacted]");
        }
        let text = self.words(
            &text,
            |c| c.is_ascii_alphanumeric() || c == '_',
            |word| {
                (word.starts_with("yard_") && (self.issued)(word)).then(|| "[redacted]".to_string())
            },
        );
        let text = match &self.worktrees {
            Some(root) => inside_worktree(&text, root),
            None => text,
        };
        let text = home_paths(&text);
        let host_char = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '.';
        self.words(&text, host_char, |word| {
            let name = word.trim_end_matches('.');
            let lower = name.to_ascii_lowercase();
            let host = self.hosts.contains(&lower) || lower.ends_with(".ts.net");
            host.then(|| format!("[host]{}", &word[name.len()..]))
        })
    }

    /// `text` with each run of `part` characters that `swap` answers for
    /// replaced by its answer.
    fn words(
        &self,
        text: &str,
        part: impl Fn(char) -> bool,
        swap: impl Fn(&str) -> Option<String>,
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

/// `text` with each `<root>/<owner>/<repo>/<ticket>/` cut, so a path inside
/// a worktree reads from the repo's root, and a worktree's own path is `.`.
fn inside_worktree(text: &str, root: &str) -> String {
    let root = root.trim_end_matches('/');
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(root) {
        out.push_str(&rest[..at]);
        let after = &rest[at + root.len()..];
        let path_end = after.find(char::is_whitespace).unwrap_or(after.len());
        let parts: Vec<&str> = after[..path_end].splitn(5, '/').collect();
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

/// `text` with each `/Users/<x>` and `/home/<x>` prefix replaced by `~`.
fn home_paths(text: &str) -> String {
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
    pub github: &'a dyn GitHub,
    pub redactor: &'a Redactor<'a>,
}

impl GitHub for Redacting<'_> {
    fn open_pr(&self, request: &OpenPr) -> Result<PrNumber, PortError> {
        let request = OpenPr {
            title: self.redactor.redact(&request.title),
            body: self.redactor.redact(&request.body),
            ..request.clone()
        };
        self.github.open_pr(&request)
    }

    fn find_pr(&self, repo: &str, branch: &str) -> Result<Option<PrNumber>, PortError> {
        self.github.find_pr(repo, branch)
    }

    fn fetch_pr(&self, repo: &str, pr: PrNumber) -> Result<PrSnapshot, PortError> {
        self.github.fetch_pr(repo, pr)
    }

    fn post_status(
        &self,
        repo: &str,
        commit: &CommitSha,
        status: ReviewStatus,
    ) -> Result<(), PortError> {
        self.github.post_status(repo, commit, status)
    }

    fn set_pr_body(&self, repo: &str, pr: PrNumber, body: &str) -> Result<(), PortError> {
        self.github
            .set_pr_body(repo, pr, &self.redactor.redact(body))
    }

    fn merge(&self, repo: &str, pr: PrNumber, head: &CommitSha) -> Result<CommitSha, PortError> {
        self.github.merge(repo, pr, head)
    }

    fn post_resolution(
        &self,
        repo: &str,
        issue: IssueNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        let body = self.redactor.redact(body);
        self.github.post_resolution(repo, issue, marker, &body)
    }

    fn close_issue(
        &self,
        repo: &str,
        issue: IssueNumber,
        how: IssueClose,
    ) -> Result<(), PortError> {
        self.github.close_issue(repo, issue, how)
    }

    fn close_pr(
        &self,
        repo: &str,
        pr: PrNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        self.github
            .close_pr(repo, pr, marker, &self.redactor.redact(body))
    }

    fn rerun_failed(&self, repo: &str, commit: &CommitSha) -> Result<Rerun, PortError> {
        self.github.rerun_failed(repo, commit)
    }

    fn past_reruns(&self, repo: &str, commit: &CommitSha) -> Result<Reruns, PortError> {
        self.github.past_reruns(repo, commit)
    }

    fn failed_logs(&self, repo: &str, commit: &CommitSha) -> Result<Vec<FailedLog>, PortError> {
        self.github.failed_logs(repo, commit)
    }

    fn base_ci(&self, repo: &str) -> Result<BaseCi, PortError> {
        self.github.base_ci(repo)
    }

    fn set_ticket(&self, ticket: Option<TicketId>) {
        self.github.set_ticket(ticket);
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
            "Token [redacted] and [redacted]. Edited src/a.rs and ~/notes.txt; ran on \
             [host]. and [host]."
        );
    }

    #[test]
    fn ordinary_words_and_short_or_partial_names_pass() {
        let text = "yard merged acme/yard on the box; lane-hosting, /root/x, \
                    yard_role_unknown and /srv/home/x stay.";
        assert_eq!(redactor().redact(text), text);
    }
}
