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
    mac_tested_from(&agent(), &base(), sha)
}

fn mac_tested_from(agent: &ureq::Agent, base: &str, sha: &str) -> Result<bool, PortError> {
    let mut newest = std::collections::HashMap::<Option<i64>, CheckRun>::new();
    for page in 1..=100 {
        let response: CheckPage = get(
            agent,
            &format!(
                "{base}/commits/{sha}/check-runs?check_name=check-macos&filter=all&per_page=100&page={page}"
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
    status: CompareStatus,
    files: Vec<ChangedFile>,
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum CompareStatus {
    Ahead,
    Identical,
    Behind,
    Diverged,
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
    paths_changed_from(&agent(), &base(), from, to, paths)
}

fn paths_changed_from(
    agent: &ureq::Agent,
    base: &str,
    from: &str,
    to: &str,
    paths: &[&str],
) -> Result<Vec<String>, PortError> {
    let compare = |from: &str, to: &str| -> Result<Comparison, PortError> {
        let comparison: Comparison =
            get(agent, &format!("{base}/compare/{from}...{to}?per_page=100"))?;
        if comparison.files.len() >= 300 {
            return Err(failure(
                "comparison has too many changed files; use the hand step",
            ));
        }
        Ok(comparison)
    };
    let forward = compare(from, to)?;
    let reverse = match forward.status {
        CompareStatus::Ahead | CompareStatus::Identical => None,
        CompareStatus::Behind | CompareStatus::Diverged => Some(compare(to, from)?),
    };
    let mut found = Vec::new();
    for file in forward
        .files
        .into_iter()
        .chain(reverse.into_iter().flat_map(|c| c.files))
    {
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
    fn mac_checks_use_newest_non_skipped_attempt_and_refuse_errors() {
        let url =
            "GET /commits/abc/check-runs?check_name=check-macos&filter=all&per_page=100&page=1";
        for (body, expected) in [
            (
                r#"{"check_runs":[{"id":1,"name":"check-macos","conclusion":"failure","check_suite":{"id":1}},{"id":2,"name":"check-macos","conclusion":"success","check_suite":{"id":1}},{"id":3,"name":"check-macos","conclusion":"skipped","check_suite":{"id":1}}]}"#,
                true,
            ),
            (
                r#"{"check_runs":[{"id":1,"name":"check-macos","conclusion":"success","check_suite":{"id":1}},{"id":2,"name":"check-macos","conclusion":"failure","check_suite":{"id":2}}]}"#,
                false,
            ),
            (
                r#"{"check_runs":[{"id":1,"name":"other","conclusion":"success","check_suite":null}]}"#,
                false,
            ),
        ] {
            let stub = Stub::start(vec![reply(url, 200, body)]);
            assert_eq!(
                mac_tested_from(&agent(), &stub.url, "abc").unwrap(),
                expected
            );
            assert!(stub.sent()[0].authorization.is_empty());
        }
        let stub = Stub::start(vec![reply(url, 403, "rate limited")]);
        assert!(mac_tested_from(&agent(), &stub.url, "abc").is_err());
    }

    #[test]
    fn comparisons_cover_both_sides_and_refuse_truncated_or_invalid_results() {
        let forward = "GET /compare/old...new?per_page=100";
        let reverse = "GET /compare/new...old?per_page=100";
        for status in ["behind", "diverged"] {
            let first = format!(
                r#"{{"status":"{status}","files":[{{"filename":"units-extra/no"}},{{"filename":"helper/new","previous_filename":"units/old"}}]}}"#
            );
            let stub = Stub::start(vec![
                reply(forward, 200, &first),
                reply(
                    reverse,
                    200,
                    r#"{"status":"ahead","files":[{"filename":"units/service"},{"filename":"other"}]}"#,
                ),
            ]);
            assert_eq!(
                paths_changed_from(&agent(), &stub.url, "old", "new", &["units", "helper"])
                    .unwrap(),
                ["helper", "units"]
            );
        }
        let stub = Stub::start(vec![reply(
            forward,
            200,
            r#"{"status":"ahead","files":[{"filename":"units-extra/no"},{"filename":"units/service"}]}"#,
        )]);
        assert_eq!(
            paths_changed_from(&agent(), &stub.url, "old", "new", &["units"]).unwrap(),
            ["units"]
        );
        assert_eq!(stub.sent().len(), 1);
        let files = vec![serde_json::json!({"filename":"other"}); 300];
        let large = serde_json::json!({"status":"ahead", "files":files}).to_string();
        let stub = Stub::start(vec![reply(forward, 200, &large)]);
        assert!(paths_changed_from(&agent(), &stub.url, "old", "new", &["units"]).is_err());
        let stub = Stub::start(vec![
            reply(forward, 200, r#"{"status":"behind","files":[]}"#),
            reply(reverse, 200, &large),
        ]);
        assert!(paths_changed_from(&agent(), &stub.url, "old", "new", &["units"]).is_err());
        let stub = Stub::start(vec![reply(
            forward,
            200,
            r#"{"status":"unknown","files":[]}"#,
        )]);
        assert!(paths_changed_from(&agent(), &stub.url, "old", "new", &["units"]).is_err());
    }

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
