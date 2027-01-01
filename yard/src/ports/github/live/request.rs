//! Sending a request: the App and token it goes as, rate-limit waits and
//! retries, the call log, and the review gate's time bound.

use std::collections::BTreeMap;

use super::*;
use crate::ports::github::reader::reader;

/// The route of the merge request, the one call whose lost answer matters
/// after the call: see [`PortError::Unknown`].
pub(super) const MERGE_ROUTE: &str = "/repos/{owner}/{repo}/pulls/{pull_number}/merge";

/// The route a token is made at. Its call-log row says so when the answer
/// gave other permissions than were asked for.
const TOKEN_ROUTE: &str = "/app/installations/{installation_id}/access_tokens";
/// The outcome of such a row.
const WRONG_PERMISSIONS: &str = "wrong_permissions";

/// The conductor's permission set (identities.md section 5): what a lane-host
/// worker, a role and admin get from `yard gh-token`, and what `yardd`'s
/// working token has.
pub(crate) fn conductor_permissions() -> Value {
    json!({
        "contents": "write",
        "pull_requests": "write",
        "issues": "write",
        "actions": "write",
        "checks": "read",
        "statuses": "read",
    })
}

/// What `yardd`'s working token is asked for: the conductor's set and
/// `workflows` write, each no wider than the installation's `granted`.
fn working_permissions(granted: &BTreeMap<String, String>) -> Value {
    let mut wanted = conductor_permissions();
    if granted
        .get("workflows")
        .is_some_and(|level| level == "write")
    {
        wanted["workflows"] = json!("write");
    }
    if let Some(wanted) = wanted.as_object_mut() {
        wanted.retain(|name, _| granted.contains_key(name));
        for (name, level) in wanted {
            if granted[name] == "read" {
                *level = json!("read");
            }
        }
    }
    wanted
}

/// Why a token answered with `body` may not be used, when it was asked for
/// with `asked`: it lists no permissions, or more than those. `metadata` read
/// comes with every token.
fn wrong_permissions(asked: &Value, body: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Given {
        permissions: BTreeMap<String, String>,
    }
    let Ok(given) = serde_json::from_str::<Given>(body) else {
        return Some("GitHub's answer does not list its permissions".to_string());
    };
    let extra: Vec<String> = (given.permissions.iter())
        .filter(|(name, level)| {
            let asked = asked[name.as_str()].as_str();
            let within = asked == Some(level.as_str())
                || (asked == Some("write") && *level == "read")
                || (*name == "metadata" && *level == "read");
            !within
        })
        .map(|(name, level)| format!("{name} {level}"))
        .collect();
    (!extra.is_empty()).then(|| format!("it has more than was asked for: {}", extra.join(", ")))
}

/// Only installation core responses describe the installation's allowance.
pub(super) enum RequestAuth<'a> {
    Installation(&'a str, &'a str),
    App(&'a str, Option<&'a str>),
}

impl LiveGitHub {
    /// The key of `app`. Neither App has one with no `[github]`.
    pub(super) fn app(&self, app: App) -> Result<&AppConfig, PortError> {
        match (app, &self.config.agents) {
            (_, TokenSource::NotConnected) => {
                Err(failed(crate::ports::github::NOT_CONNECTED.to_string()))
            }
            (App::Agents, TokenSource::Key(config)) => Ok(config),
            (App::Reviewer, _) => Ok(&self.config.reviewer),
        }
    }

    /// A request to the repo's API as `app`, with an installation token. A
    /// 401 on a cached token means GitHub no longer takes it: the token is
    /// dropped and a new one made, and the request is sent once more.
    pub(super) fn call(
        &self,
        app: App,
        repo: &str,
        method: &'static str,
        route: &'static str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Answer, PortError> {
        let token = self.token(app, repo)?;
        let answer = self.send(
            app,
            RequestAuth::Installation(&token, repo),
            method,
            route,
            path,
            body,
        )?;
        if answer.status != 401 {
            return Ok(answer);
        }
        {
            let mut held = self.cache.holdings.lock();
            if let Some(dropped) = held.tokens.remove(&(app, repo.to_string())) {
                self.caches().retire(&mut held, dropped, self.clock.now());
            }
        }
        let token = self.token(app, repo)?;
        self.send(
            app,
            RequestAuth::Installation(&token, repo),
            method,
            route,
            path,
            body,
        )
    }

    /// A request authenticated with a JWT as `app`. Each JWT is signed just
    /// before it is sent. A 401 gets one more try with a JWT signed afresh.
    pub(super) fn send_as_app(
        &self,
        app: App,
        repo: Option<&str>,
        method: &'static str,
        route: &'static str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Answer, PortError> {
        let config = self.app(app)?;
        let key_path = config
            .key_path
            .as_ref()
            .map_err(|why| failed(format!("the key for App {}: {why}", config.app_id)))?;
        let sign = || auth::jwt(app.name(), config.app_id, key_path, self.clock.as_ref());
        let answer = self.send(
            app,
            RequestAuth::App(&sign()?, repo),
            method,
            route,
            path,
            body,
        )?;
        if answer.status != 401 {
            return Ok(answer);
        }
        self.send(
            app,
            RequestAuth::App(&sign()?, repo),
            method,
            route,
            path,
            body,
        )
    }

    /// The installation token for `app` on `repo`: the cached one until it is
    /// near its hour, then a new one. The agents App's is the working token,
    /// asked for within the installation's grant, which is read afresh for
    /// each; the reviewer App's is the posting token, which can write commit
    /// statuses and nothing else. They stay two tokens when both are one App.
    pub(super) fn token(&self, app: App, repo: &str) -> Result<String, PortError> {
        let key = (app, repo.to_string());
        let fresh = || {
            let now = self.clock.now();
            let held = self.cache.holdings.lock();
            let token = held.tokens.get(&key)?;
            (now < token.renew_at).then(|| token.value.clone())
        };
        if let Some(value) = fresh() {
            return Ok(value);
        }
        // Another pass may be making this token: wait for it, then look again.
        let _minting = (self.cache.state.minting)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(value) = fresh() {
            return Ok(value);
        }
        let now = self.clock.now();
        let permissions = match app {
            App::Agents => working_permissions(&self.find_installation(app, repo)?),
            App::Reviewer => json!({ "statuses": "write" }),
        };
        let value = self.access_token(app, repo, &permissions)?.token;
        let token = Token {
            value: value.clone(),
            renew_at: now.plus(TOKEN_LIFE),
        };
        let mut held = self.cache.holdings.lock();
        if let Some(renewed) = held.tokens.insert(key, token) {
            self.caches().retire(&mut held, renewed, now);
        }
        drop(held);
        Ok(value)
    }

    /// A token of the agents App on `repo` alone with `permissions`: what
    /// `yard gh-token` hands out. The one made for the same actor, repo and
    /// permissions is reused until it is near its hour. Needs the key. Its
    /// value is also kept for [`GitHub::held_tokens`].
    /// A token whose issuing calls could not be logged is withheld: every
    /// token has an actor-attributed record. One that could write a review or
    /// CI result, or change the rule that requires them, is refused.
    pub(crate) fn scoped_token(
        &self,
        repo: &str,
        permissions: &Value,
    ) -> Result<GhToken, PortError> {
        for name in ["statuses", "checks", "administration"] {
            if permissions.get(name).is_some_and(|level| level != "read") {
                return Err(failed(format!("no token is handed out with {name} write")));
            }
        }
        let key = ScopedKey {
            actor: self.actor.clone(),
            repo: repo.to_string(),
            permissions: permissions.to_string(),
        };
        let state = &self.cache.state;
        let made = || state.scoped.lock().unwrap_or_else(PoisonError::into_inner);
        let fresh = || {
            let now = self.clock.now();
            made()
                .get(&key)
                .filter(|scoped| now < scoped.renew_at)
                .map(|scoped| scoped.token.clone())
        };
        if let Some(token) = fresh() {
            return Ok(token);
        }
        // Another call may be making this token: wait for it, then look again.
        let _minting = (state.scoped_minting)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(token) = fresh() {
            return Ok(token);
        }
        *self.log_error.borrow_mut() = None;
        let issued = self.access_token(App::Agents, repo, permissions)?;
        if let Some(error) = self.log_error.borrow_mut().take() {
            return Err(failed(format!(
                "a token was issued for {repo} but its calls cannot be logged, so it is withheld: {error}"
            )));
        }
        let now = self.clock.now();
        let mut held = self.cache.holdings.lock();
        held.scoped.retain(|held| now < held.renew_at);
        held.scoped.push(Token {
            value: issued.token.clone(),
            renew_at: now.plus(SCOPED_HELD),
        });
        drop(held);
        let mut made = made();
        made.retain(|_, scoped| now < scoped.renew_at);
        made.insert(
            key,
            ScopedToken {
                token: issued.clone(),
                renew_at: now.plus(TOKEN_LIFE),
            },
        );
        Ok(issued)
    }

    /// The App's installation on `repo`, found once with a JWT.
    pub(super) fn installation(&self, app: App, repo: &str) -> Result<Installation, PortError> {
        let key = (app, repo.to_string());
        if let Some(installation) = self.caches().installations.get(&key).cloned() {
            return Ok(installation);
        }
        self.find_installation(app, repo)?;
        (self.caches().installations.get(&key).cloned())
            .ok_or_else(|| failed(format!("no installation is kept for {repo}")))
    }

    /// Ask GitHub for the App's installation on `repo`, keep it, and give the
    /// permissions it was granted now.
    pub(super) fn find_installation(
        &self,
        app: App,
        repo: &str,
    ) -> Result<BTreeMap<String, String>, PortError> {
        #[derive(Deserialize)]
        struct Found {
            id: i64,
            app_slug: String,
            #[serde(default)]
            permissions: BTreeMap<String, String>,
        }
        let what = format!("find the {} App's installation on {repo}", app.name());
        let answer = self
            .send_as_app(
                app,
                Some(repo),
                "GET",
                "/repos/{owner}/{repo}/installation",
                &format!("/repos/{repo}/installation"),
                None,
            )?
            .expect_ok(&what)?;
        let found = answer.json::<Found>(&what)?;
        let installation = Installation {
            id: found.id,
            login: format!("{}[bot]", found.app_slug),
        };
        self.caches()
            .installations
            .insert((app, repo.to_string()), installation);
        Ok(found.permissions)
    }

    /// A new installation token for `app` on `repo` alone, with `permissions`
    /// and no more: a token GitHub answers with others is dropped.
    fn access_token(
        &self,
        app: App,
        repo: &str,
        permissions: &Value,
    ) -> Result<GhToken, PortError> {
        let what = format!("make a token for the {} App", app.name());
        // GitHub reads a request that names none as one for all of them.
        if permissions.as_object().is_none_or(|set| set.is_empty()) {
            return Err(failed(format!(
                "{what}: its installation on {repo} grants none of the permissions yard needs"
            )));
        }
        let installation_id = self.installation(app, repo)?.id;
        let name = repo.rsplit('/').next().unwrap_or(repo);
        let body = json!({ "repositories": [name], "permissions": permissions });
        let answer = self
            .send_as_app(
                app,
                Some(repo),
                "POST",
                TOKEN_ROUTE,
                &format!("/app/installations/{installation_id}/access_tokens"),
                Some(&body),
            )?
            .expect_ok(&what)?;
        if let Some(why) = wrong_permissions(permissions, &answer.body) {
            return Err(failed(format!("{what}: the token is dropped: {why}")));
        }
        answer.json::<GhToken>(&what)
    }

    /// Send one request, log it, and retry while GitHub says to wait.
    pub(super) fn send(
        &self,
        app: App,
        auth: RequestAuth<'_>,
        method: &'static str,
        route: &'static str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Answer, PortError> {
        let (bearer, installation_token, account) = match auth {
            RequestAuth::Installation(token, repo) => {
                (token, true, repo.split_once('/').map(|(owner, _)| owner))
            }
            RequestAuth::App(token, repo) => (
                token,
                false,
                repo.and_then(|repo| repo.split_once('/').map(|(owner, _)| owner)),
            ),
        };
        let url = format!("{}{path}", self.config.api.trim_end_matches('/'));
        let mut attempt = 0;
        // All the retries of one call sleep no longer than this in total, so a
        // call cannot outlast the conductor's claim.
        let mut slept = Duration::ZERO;
        loop {
            if self
                .watch
                .borrow()
                .as_ref()
                .is_some_and(|watch| !watch.holds_for(self.clock.now(), REQUEST_TIMEOUT))
            {
                return Err(PortError::LockLost { port: "github" });
            }
            if self.within_left().is_some_and(|left| left.is_zero()) {
                return Err(unavailable(format!(
                    "{method} {route}: the read used the time it was given"
                )));
            }
            if self.gated_spent() >= GATED_START_BEFORE {
                return Err(unavailable(format!(
                    "{method} {route}: the call under the review gate used its time"
                )));
            }
            let sent = self.send_once(bearer, method, &url, body);
            let asked = body.filter(|_| route == TOKEN_ROUTE);
            let outcome = match (asked, &sent.result) {
                (Some(asked), Ok((answer, _))) if answer.ok() => {
                    wrong_permissions(&asked["permissions"], &answer.body)
                        .map(|_| WRONG_PERMISSIONS.to_string())
                }
                _ => None,
            };
            self.log_call(
                GithubCall {
                    caller: reader().map(str::to_string),
                    app: app.name().to_string(),
                    method: method.to_string(),
                    route: route.to_string(),
                    status: sent.status,
                    remaining: sent.remaining,
                    rate_limit: sent.rate_limit,
                    rate_reset: sent.rate_reset,
                    rate_resource: sent.rate_resource,
                    installation_token: Some(installation_token),
                    ticket: self.ticket.get(),
                    actor: self.actor.clone(),
                    outcome,
                },
                account,
            );
            let merges = route == MERGE_ROUTE;
            let (answer, wait) = match sent.result {
                // The request went and its answer did not come: GitHub may
                // still merge, so a merge is never sent again from here.
                Err(error) if merges => return Err(unknown(error.to_string())),
                sent => sent?,
            };
            if answer.status >= 500 {
                let message = format!(
                    "{method} {route}: GitHub answered {}: {}",
                    answer.status,
                    answer.message()
                );
                return Err(match merges {
                    true => unknown(message),
                    false => unavailable(message),
                });
            }
            match wait {
                Some(wait)
                    if attempt < RETRIES
                        && slept + wait <= LONGEST_WAIT
                        && self.within_left().is_none_or(|left| wait < left)
                        && (self.gated.get().is_none()
                            || self.gated_spent() + wait < GATED_START_BEFORE) =>
                {
                    (self.sleep)(wait);
                    slept += wait;
                    if let Some((began, tally)) = self.gated.get() {
                        self.gated.set(Some((began, tally + wait)));
                    }
                    attempt += 1;
                }
                Some(wait) => {
                    return Err(PortError::RateLimited {
                        port: "github",
                        wait,
                        message: format!(
                            "{method} {route}: status {}, after {attempt} retries: {}",
                            answer.status,
                            answer.message()
                        ),
                        held_by: crate::ports::HeldBy::Port,
                    });
                }
                None => return Ok(answer),
            }
        }
    }

    /// Write one call-log row. A failure is reported once and the call goes on.
    pub(super) fn log_call(&self, call: GithubCall, account: Option<&str>) {
        if let Err(error) = (self.log)(&call, account) {
            *self.log_error.borrow_mut() = Some(error.to_string());
            if !self.log_failed.replace(true) {
                (self.warn)(&format!(
                    "yard: the GitHub call log cannot be written, further failures are not reported: {error}"
                ));
            }
        }
    }

    /// One request. The status and rate limit are kept even when the body
    /// cannot be read, so the call log shows the answer that came.
    ///
    /// A merge call is never given up while its request is on the wire,
    /// even when the merge lock's keeper sets its flag meanwhile: the
    /// request cannot be taken back, and the lock is held until it ends so
    /// no other merge lands before it. The request ends at the timeout, and
    /// `send` sent it only with more than the timeout left on the lease.
    pub(super) fn send_once(
        &self,
        bearer: &str,
        method: &str,
        url: &str,
        body: Option<&Value>,
    ) -> Attempt {
        if let Some(left) = self.within_left() {
            let bounded: ureq::Agent = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .timeout_global(Some(left.min(REQUEST_TIMEOUT)))
                .user_agent("yard")
                .build()
                .into();
            return attempt(
                &bounded,
                &*self.clock,
                bearer,
                method,
                url,
                body,
                Some(&self.cache),
            );
        }
        let http = match self.gated.get() {
            Some(_) => &self.gated_http,
            None => &self.http,
        };
        attempt(
            http,
            &*self.clock,
            bearer,
            method,
            url,
            body,
            Some(&self.cache),
        )
    }

    /// What is left of the time a bounded read was given; `None` for any
    /// other call.
    pub(super) fn within_left(&self) -> Option<Duration> {
        let (began, within) = self.within.get()?;
        let passed = u64::try_from(self.clock.now().0.saturating_sub(began.0)).unwrap_or(0);
        Some(within.saturating_sub(Duration::from_millis(passed)))
    }

    /// Time a call under the review gate has used so far; zero for any other.
    pub(super) fn gated_spent(&self) -> Duration {
        let Some((began, slept)) = self.gated.get() else {
            return Duration::ZERO;
        };
        let now = self.clock.now();
        let passed = u64::try_from(now.0.saturating_sub(began.0)).unwrap_or(0);
        Duration::from_millis(passed) + slept
    }

    /// Run `call` as a call under the review gate: bounded by
    /// [`GITHUB_TIMEOUT`] as a whole.
    pub(super) fn gated<T>(&self, call: impl FnOnce() -> T) -> T {
        self.gated.set(Some((self.clock.now(), Duration::ZERO)));
        let result = call();
        self.gated.set(None);
        result
    }
}

pub(super) fn attempt(
    http: &ureq::Agent,
    clock: &dyn Clock,
    bearer: &str,
    method: &str,
    url: &str,
    body: Option<&Value>,
    cache: Option<&TokenCache>,
) -> Attempt {
    let eligible = method == "GET"
        && !url.contains("/logs")
        && !url.contains("/artifacts")
        && !url.contains("/installation")
        && !url.ends_with("/graphql");
    let cache = cache.filter(|_| eligible);
    let kept = cache.and_then(|c| {
        c.state
            .caches
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .responses
            .get(bearer, url)
    });
    let transport = |error: ureq::Error| unavailable(format!("{method} {url}: {error}"));
    let mut response = match exchange_conditional(
        http,
        bearer,
        method,
        url,
        body,
        kept.as_ref().map(|(etag, _)| etag.as_str()),
    ) {
        Ok(response) => response,
        Err(error) => {
            return Attempt {
                status: None,
                remaining: None,
                rate_limit: None,
                rate_reset: None,
                rate_resource: None,
                result: Err(error),
            };
        }
    };
    let status = response.status().as_u16();
    let remaining = header(&response, "x-ratelimit-remaining");
    let rate_limit = header(&response, "x-ratelimit-limit");
    let rate_reset = header(&response, "x-ratelimit-reset");
    let rate_resource = header(&response, "x-ratelimit-resource");
    let wait = rate_limit_wait(clock, &response);
    let header_wait = header_wait(clock, &response);
    let last_page = header::<String>(&response, "link").and_then(|link| last_page(&link));
    let etag = header::<String>(&response, "etag");
    let result = match response.body_mut().read_to_string() {
        Ok(body) => {
            let answer = Answer {
                status,
                body,
                last_page,
            };
            if status == 304 {
                return Attempt {
                    status: Some(status),
                    remaining,
                    rate_limit,
                    rate_reset,
                    rate_resource,
                    result: kept.map(|(_, answer)| (answer, None)).ok_or_else(|| {
                        failed("GitHub returned 304 without a kept answer".to_string())
                    }),
                };
            }
            if let Some(cache) = cache {
                cache
                    .state
                    .caches
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .responses
                    .put(bearer, url, etag, &answer);
            }
            // GitHub answers a GraphQL rate limit with 200 and an `errors`
            // list: the headers give the wait, and a minute stands in when
            // they give none.
            let wait = wait.or_else(|| {
                (status == 200 && url.ends_with("/graphql") && answer.graphql_rate_limited())
                    .then(|| header_wait.unwrap_or(DEFAULT_WAIT))
            });
            let wait = wait.or_else(|| {
                let secondary = status == 403
                    && answer
                        .message()
                        .to_lowercase()
                        .contains("secondary rate limit");
                (status == 429 || secondary).then_some(DEFAULT_WAIT)
            });
            Ok((answer, wait))
        }
        // A 401 is retried whatever its body says, so an unreadable body
        // still answers it. The read error stands in for the body.
        Err(error) if status == 401 => Ok((
            Answer {
                status,
                body: format!("the body cannot be read: {error}"),
                last_page: None,
            },
            None,
        )),
        Err(error) => Err(transport(error)),
    };
    Attempt {
        status: Some(status),
        remaining,
        rate_limit,
        rate_reset,
        rate_resource,
        result,
    }
}

/// The page number of the `rel="last"` link of a `link` header.
fn last_page(link: &str) -> Option<usize> {
    let last = link.split(',').find(|part| part.contains("rel=\"last\""))?;
    let (_, query) = last.split_once('<')?.1.split_once('>')?.0.split_once('?')?;
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix("page="))?
        .parse()
        .ok()
}

pub(super) fn exchange(
    http: &ureq::Agent,
    bearer: &str,
    method: &str,
    url: &str,
    body: Option<&Value>,
) -> Result<Response<ureq::Body>, PortError> {
    exchange_conditional(http, bearer, method, url, body, None)
}

fn exchange_conditional(
    http: &ureq::Agent,
    bearer: &str,
    method: &str,
    url: &str,
    body: Option<&Value>,
    etag: Option<&str>,
) -> Result<Response<ureq::Body>, PortError> {
    let transport = |error: ureq::Error| unavailable(format!("{method} {url}: {error}"));
    let request = Request::builder()
        .method(method)
        .uri(url)
        .header("accept", "application/vnd.github+json")
        .header("x-github-api-version", "2022-11-28")
        .header("authorization", format!("Bearer {bearer}"));
    let request = match etag {
        Some(etag) => request.header("if-none-match", etag),
        None => request,
    };
    match body {
        Some(body) => {
            let request = request
                .header("content-type", "application/json")
                .body(body.to_string())
                .map_err(|error| failed(error.to_string()))?;
            http.run(request).map_err(transport)
        }
        None => {
            let request = request
                .body(())
                .map_err(|error| failed(error.to_string()))?;
            http.run(request).map_err(transport)
        }
    }
}

/// The wait a 403 or 429 answer gives: `retry-after`, or the time to
/// `x-ratelimit-reset` when no requests are left. `None` for anything else,
/// so a 403 that is a missing permission is not retried.
pub(super) fn rate_limit_wait(
    clock: &dyn Clock,
    response: &Response<ureq::Body>,
) -> Option<Duration> {
    if !matches!(response.status().as_u16(), 403 | 429) {
        return None;
    }
    header_wait(clock, response)
}

/// The wait the rate-limit headers give, whatever the status: `retry-after`,
/// or the time to `x-ratelimit-reset` when no requests are left.
pub(super) fn header_wait(clock: &dyn Clock, response: &Response<ureq::Body>) -> Option<Duration> {
    if let Some(seconds) = header::<u64>(response, "retry-after") {
        return Some(Duration::from_secs(seconds));
    }
    if header::<i64>(response, "x-ratelimit-remaining") == Some(0) {
        let reset = header::<i64>(response, "x-ratelimit-reset")?;
        let millis = reset.saturating_mul(1_000) - clock.now().0;
        // One second past the reset, so the window has surely turned.
        return Some(Duration::from_millis(
            u64::try_from(millis).unwrap_or(0) + 1_000,
        ));
    }
    None
}

/// `text` percent-encoded: every byte but the unreserved ones, so it is one
/// query value or one path segment.
pub(super) fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// A query string with every name and value percent-encoded, so a branch
/// named `fix/a&b` is searched as that and not as `fix/a`.
/// `text` as one segment of a URL path: every byte but an unreserved one
/// percent-encoded.
pub(super) fn path_part(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}
