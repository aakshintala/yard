//! Anonymous, bounded reads of Yard's public GitHub releases. No credentials or
//! environment proxies are used, and redirects are refused.

use crate::ports::PortError;
use serde::Deserialize;
use std::time::Duration;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    published_at: Option<String>,
}
#[derive(Deserialize)]
struct Commit {
    sha: String,
}

fn failure(message: impl ToString) -> PortError {
    PortError::Failed {
        port: "public releases",
        message: message.to_string(),
    }
}

fn get<T: serde::de::DeserializeOwned>(agent: &ureq::Agent, url: &str) -> Result<T, PortError> {
    let mut response = agent.get(url).call().map_err(failure)?;
    response.body_mut().read_json().map_err(failure)
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .user_agent("yard")
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into()
}
fn base() -> String {
    format!("https://api.github.com/repos/{}", crate::config::YARD_REPO)
}

/// Resolve every published release tag to a full commit, in publication order.
pub(super) fn list() -> Result<Vec<String>, PortError> {
    list_from(&agent(), &base())
}

fn list_from(agent: &ureq::Agent, base: &str) -> Result<Vec<String>, PortError> {
    let mut releases = Vec::new();
    for page in 1..=100 {
        let items: Vec<Release> = get(agent, &format!("{base}/releases?per_page=100&page={page}"))?;
        let count = items.len();
        releases.extend(
            items
                .into_iter()
                .filter(|r| !r.draft && r.published_at.is_some()),
        );
        if count < 100 {
            break;
        }
        if page == 100 {
            return Err(failure("release listing too large"));
        }
    }
    releases.sort_by(|a, b| b.published_at.cmp(&a.published_at));
    let mut commits = Vec::new();
    for release in releases {
        let mut url = url::Url::parse(&format!("{base}/commits/")).map_err(failure)?;
        url.path_segments_mut()
            .map_err(|_| failure("invalid release URL"))?
            .pop_if_empty()
            .push(&release.tag_name);
        let commit: Commit = get(agent, url.as_str())?;
        if commit.sha.len() != 40
            || !commit
                .sha
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(failure("release tag did not resolve to a full commit"));
        }
        commits.push(commit.sha);
    }
    Ok(commits)
}

#[derive(Deserialize)]
struct CheckPage {
    check_runs: Vec<CheckRun>,
}
#[derive(Deserialize)]
struct CheckRun {
    id: i64,
    name: String,
    conclusion: Option<String>,
    check_suite: Option<Suite>,
}
#[derive(Deserialize)]
struct Suite {
    id: i64,
}

/// Apply the same newest non-skipped attempt rule as the authenticated port.
pub(super) fn mac_tested(sha: &str) -> Result<bool, PortError> {
    let agent = agent();
    let mut newest = std::collections::HashMap::<Option<i64>, CheckRun>::new();
    for page in 1..=100 {
        let response: CheckPage = get(
            &agent,
            &format!(
                "{}/commits/{sha}/check-runs?check_name=check-macos&filter=all&per_page=100&page={page}",
                base()
            ),
        )?;
        let count = response.check_runs.len();
        for run in response.check_runs {
            if run.name != "check-macos" || run.conclusion.as_deref() == Some("skipped") {
                continue;
            }
            let key = run.check_suite.as_ref().map(|suite| suite.id);
            if newest.get(&key).is_none_or(|old| old.id < run.id) {
                newest.insert(key, run);
            }
        }
        if count < 100 {
            break;
        }
        if page == 100 {
            return Err(failure("check listing too large"));
        }
    }
    let mut passed = false;
    for run in newest.values() {
        match run.conclusion.as_deref() {
            Some("success") => passed = true,
            None | Some("neutral") => {}
            _ => return Ok(false),
        }
    }
    Ok(passed)
}

#[derive(Deserialize)]
struct Comparison {
    files: Vec<ChangedFile>,
}
#[derive(Deserialize)]
struct ChangedFile {
    filename: String,
    previous_filename: Option<String>,
}

/// Refuse an incomplete GitHub comparison rather than miss a changed unit.
pub(super) fn paths_changed(
    from: &str,
    to: &str,
    paths: &[&str],
) -> Result<Vec<String>, PortError> {
    let comparison: Comparison = get(
        &agent(),
        &format!("{}/compare/{from}...{to}?per_page=100", base()),
    )?;
    if comparison.files.len() >= 300 {
        return Err(failure(
            "comparison has too many changed files; use the hand step",
        ));
    }
    let mut found = Vec::new();
    for file in comparison.files {
        for name in std::iter::once(&file.filename).chain(file.previous_filename.iter()) {
            for path in paths {
                if (name == path
                    || name
                        .strip_prefix(path)
                        .is_some_and(|rest| rest.starts_with('/')))
                    && !found.contains(&path.to_string())
                {
                    found.push(path.to_string());
                }
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::github::live::stub::{Stub, reply};

    #[test]
    fn anonymous_listing_excludes_drafts_and_resolves_tags_in_publication_order() {
        let stub = Stub::start(vec![
            reply(
                "GET /releases?per_page=100&page=1",
                200,
                r#"[{"tag_name":"old","draft":false,"published_at":"2026-01-01T00:00:00Z"},{"tag_name":"draft","draft":true,"published_at":null},{"tag_name":"new","draft":false,"published_at":"2026-02-01T00:00:00Z"}]"#,
            ),
            reply(
                "GET /commits/new",
                200,
                r#"{"sha":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#,
            ),
            reply(
                "GET /commits/old",
                200,
                r#"{"sha":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}"#,
            ),
        ]);
        assert_eq!(
            list_from(&agent(), &stub.url).unwrap(),
            vec!["a".repeat(40), "b".repeat(40)]
        );
        assert!(
            stub.sent()
                .iter()
                .all(|request| request.authorization.is_empty())
        );
    }
}
