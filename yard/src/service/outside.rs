//! Approved outside GitHub delivery. Only yardd reads the personal credential;
//! no general GitHub port, command runner, retry layer or call log sees it.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::StoreConfig;
use crate::config::Config;
use crate::ports::clock::SystemClock;
use crate::store::outside::{OutsideDraft, UNCERTAIN};
use crate::store::{Store, StoreError};

/// Absence, an unreadable file, and systemd's sentinel all mean manual posting.
/// Never return a file's contents or an OS error to the caller.
pub(super) fn key_in(config: &Config, dir: Option<&Path>) -> Option<String> {
    let name = &config.github.as_ref()?.outside.as_ref()?.key_credential;
    let bytes = std::fs::read(dir?.join(name)).ok()?;
    let key = String::from_utf8(bytes).ok()?.trim().to_string();
    (!key.is_empty() && key != "not-connected" && !key.contains(['\r', '\n'])).then_some(key)
}

pub(super) fn key(config: &Config) -> Option<String> {
    let dir = std::env::var_os("CREDENTIALS_DIRECTORY");
    key_in(config, dir.as_deref().map(Path::new))
}

/// A separate client deliberately has no retry, redirect, or github_calls hook.
/// Errors from the HTTP library are discarded: they can contain credentials.
fn deliver(api: &str, key: Option<&str>, draft: &OutsideDraft) -> String {
    let Some(key) = key else {
        return draft.fallback();
    };
    let http: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent("yard")
        .build()
        .into();
    let exchange = |method: &str, path: &str, body: Option<serde_json::Value>| {
        let request = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}{path}", api.trim_end_matches('/')))
            .header("authorization", format!("Bearer {key}"))
            .header("accept", "application/vnd.github+json")
            .header("x-github-api-version", "2022-11-28")
            .header("content-type", "application/json")
            .body(body.map(|b| b.to_string()).unwrap_or_default())
            .ok()?;
        let mut response = http.run(request).ok()?;
        let status = response.status().as_u16();
        let value = response.body_mut().read_json::<serde_json::Value>().ok();
        Some((status, value))
    };
    // The ask names the personal login. A different account must not post.
    let Some((status, who)) = exchange("GET", "/user", None) else {
        return "Nothing has been posted. Could not check the posting login; ask again when GitHub is available.".into();
    };
    if matches!(status, 401 | 403) {
        return format!(
            "GitHub refused the request (HTTP {status}): {}.\n{}",
            reason(who.as_ref(), key),
            draft.fallback()
        );
    }
    if status != 200
        || who
            .as_ref()
            .and_then(|v| v["login"].as_str())
            .is_none_or(|login| !login.eq_ignore_ascii_case(&draft.login))
    {
        return "Nothing has been posted. GitHub did not confirm the approved posting login; make a new ask with the correct login or key.".into();
    }
    let (path, body) = if let Some(title) = &draft.title {
        (
            format!("/repos/{}/issues", draft.repo),
            serde_json::json!({"title":title,"body":draft.text}),
        )
    } else {
        (
            format!(
                "/repos/{}/issues/{}/comments",
                draft.repo,
                draft.issue.unwrap_or_default()
            ),
            serde_json::json!({"body":draft.text}),
        )
    };
    let Some((status, value)) = exchange("POST", &path, Some(body)) else {
        return UNCERTAIN.into();
    };
    if matches!(status, 401 | 403) {
        return format!(
            "GitHub refused the post (HTTP {status}): {}.\n{}",
            reason(value.as_ref(), key),
            draft.fallback()
        );
    }
    if status == 201 {
        if let Some(url) = value.as_ref().and_then(|v| v["html_url"].as_str()) {
            // Never publish an arbitrary URL returned by an upstream or an echoed key.
            let destination = url
                .strip_prefix("https://github.com/")
                .and_then(|path| {
                    let mut parts = path.splitn(3, '/');
                    let repo = format!("{}/{}", parts.next()?, parts.next()?);
                    if !repo.eq_ignore_ascii_case(&draft.repo) {
                        return None;
                    }
                    parts.next()?.strip_prefix("issues/")
                })
                .is_some_and(|tail| {
                    let (issue, comment) = tail
                        .split_once('#')
                        .map_or((tail, None), |(i, c)| (i, Some(c)));
                    let positive = |s: &str| s.parse::<u64>().is_ok_and(|n| n > 0);
                    positive(issue)
                        && match draft.issue {
                            Some(expected) => {
                                issue.parse::<u64>() == Ok(expected)
                                    && comment
                                        .and_then(|c| c.strip_prefix("issuecomment-"))
                                        .is_some_and(positive)
                            }
                            None => comment.is_none(),
                        }
                });
            if destination && !url.contains(key) {
                return format!("Posted as {}: {url}", draft.login);
            }
        }
        return UNCERTAIN.into();
    }
    if matches!(status, 400 | 404 | 410 | 422 | 429) {
        return format!(
            "GitHub refused the post (HTTP {status}): {}. Nothing has been posted; Yard will not retry this draft.",
            reason(value.as_ref(), key)
        );
    }
    UNCERTAIN.into()
}

fn reason(value: Option<&serde_json::Value>, key: &str) -> String {
    let reason = value
        .and_then(|v| v["message"].as_str())
        .unwrap_or("request refused");
    // GitHub can echo request data. Mask the personal key explicitly, then
    // use the publisher's redactor and bound the public reason.
    let reason = reason.replace(key, "[credential]");
    let known = crate::values::redact::Known::new(vec![], None, vec![]);
    match known.redact(&reason, &[], &|_| false) {
        Ok(reason) => reason.chars().take(500).collect(),
        Err(_) => "its reason is left out, as it could not be cleaned of secrets".to_string(),
    }
}

fn recover(store: &Store) -> Result<(), StoreError> {
    for root in store.outside_pending(true)? {
        store.outside_finish(root, UNCERTAIN.into())?;
    }
    Ok(())
}

fn sweep(store: &Store, api: &str, key: Option<&str>) -> Result<(), StoreError> {
    for root in store.outside_pending(false)? {
        if let Some(draft) = store.outside_claim(root)? {
            let result = if store.outside_repo_configured(&draft.repo) {
                "Nothing has been posted. This repository is now configured in yard; use the App instead.".into()
            } else {
                deliver(api, key, &draft)
            };
            store.outside_finish(root, result)?;
        }
    }
    Ok(())
}

/// Every pass first settles unfinished intents. The sole sender has no request
/// in flight between passes, so a failed result write can be reported safely
/// as uncertain on the next pass without sending the draft again.
fn tick(store: &Store, api: &str, key: Option<&str>) -> Result<(), StoreError> {
    recover(store)?;
    sweep(store, api, key)
}

fn run(mut tick: impl FnMut() -> Result<(), StoreError>, mut wait: impl FnMut() -> bool) {
    loop {
        if tick().is_err() {
            // No raw store error: a diagnostic can quote post text or secrets.
            eprintln!("yardd: outside posting store unavailable; will check again");
        }
        if !wait() {
            break;
        }
    }
}

pub(super) fn start(current: &crate::config::Live, shared: &super::Shared) {
    let (current, work) = (current.clone(), shared.work.clone());
    super::named_thread("outside-posts", move || {
        run(
            || {
                let _cpu = work.cpu_span("outside posts");
                let config = current.get();
                let store = Store::open_configured(&config, Arc::new(SystemClock))?;
                let api = config
                    .github
                    .as_ref()
                    .map(|g| g.api.as_str())
                    .unwrap_or("https://api.github.com");
                tick(&store, api, key(&config).as_deref())
            },
            || {
                std::thread::sleep(Duration::from_secs(1));
                true
            },
        );
    });
}

#[cfg(test)]
mod tests;
