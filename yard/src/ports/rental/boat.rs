//! boat.dev's HTTP implementation. Credentials are fetched afresh for each call.

use super::*;
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

pub struct Boat {
    base: String,
    key_path: PathBuf,
    agent: ureq::Agent,
    command_agent: ureq::Agent,
}

impl Boat {
    pub fn new(key_path: PathBuf) -> Self {
        Self::with_base(key_path, "https://boat.dev/api/v1".into())
    }
    /// Intended for a local test server; never include a credential in the URL.
    pub fn with_base(key_path: PathBuf, base: String) -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(70)))
            .build()
            .into();
        let command_agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(670)))
            .build()
            .into();
        Self {
            base,
            key_path,
            agent,
            command_agent,
        }
    }
    fn request(
        &self,
        method: &str,
        path: &str,
        query: &[(&str, &str)],
        body: Option<Value>,
        idem: Option<&str>,
    ) -> Result<Value> {
        let key = std::fs::read_to_string(&self.key_path)
            .map_err(|_| Failure::Refused("Cannot read rental key".into()))?;
        let key = key.trim();
        if key.is_empty() {
            return Err(Failure::Refused("Empty rental key".into()));
        }
        let mut url =
            url::Url::parse(&format!("{}{}", self.base, path)).map_err(|_| Failure::NoAnswer)?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query.iter().copied());
        }
        let synchronous_command = path.ends_with("/commands")
            && body
                .as_ref()
                .is_some_and(|v| v.get("timeoutSeconds").is_some());
        let mut req = ureq::http::Request::builder()
            .method(method)
            .uri(url.as_str())
            .header("Authorization", format!("Bearer {key}"));
        if body.is_some() {
            req = req.header("Content-Type", "application/json");
        }
        if let Some(idem) = idem {
            if method == "DELETE" {
                req = req.header("X-Ascii-Confirm-Delete", idem);
            } else {
                req = req.header("Idempotency-Key", idem);
            }
        }
        let req = req
            .body(body.map(|v| v.to_string()).unwrap_or_default())
            .map_err(|_| Failure::NoAnswer)?;
        let agent = if synchronous_command {
            &self.command_agent
        } else {
            &self.agent
        };
        let response = agent.run(req).map_err(|_| Failure::NoAnswer)?;
        let status = response.status().as_u16();
        let wait = response
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse().ok());
        let mut response = response;
        let value: Value = match response.body_mut().read_json() {
            Ok(value) => value,
            Err(_) if status >= 400 => Value::Null,
            Err(_) => return Err(Failure::NoAnswer),
        };
        if status >= 400 {
            return Err(match status {
                404 => Failure::Gone,
                429 => Failure::Busy(wait),
                503 if value["code"].as_str() == Some("no_ready_machine") => Failure::Busy(wait),
                409 if matches!(
                    value["code"].as_str(),
                    Some("sandbox_stopping" | "idempotency_in_progress" | "boat_starting")
                ) =>
                {
                    Failure::Busy(wait)
                }
                500..=599 => Failure::NoAnswer,
                _ => {
                    let mut message = value["message"]
                        .as_str()
                        .unwrap_or("Service refused request")
                        .replace(key, "[redacted]");
                    if matches!(status, 401 | 403) {
                        message.push_str(". Check the key's permissions or make a new key.");
                    }
                    Failure::Refused(message)
                }
            });
        }
        Ok(value)
    }
    fn machine_path(id: &str) -> String {
        format!("/sandboxes/{}", segment(id))
    }
    fn action(&self, id: &str, suffix: &str, body: Value) -> Result<Machine> {
        let value = self.request(
            "POST",
            &format!("{}{suffix}", Self::machine_path(id)),
            &[],
            Some(body),
            None,
        )?;
        if value["sandbox"].is_object() {
            machine(&value["sandbox"])
        } else {
            self.read(id)
        }
    }
}
fn segment(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}
fn multiplier(size: &str) -> Result<f64> {
    match size {
        "small" => Ok(0.5),
        "default" => Ok(1.0),
        "large" => Ok(2.0),
        "xlarge" => Ok(50.0 / 9.0),
        _ => Err(Failure::Refused("Unknown machine size".into())),
    }
}
fn text(v: &Value, key: &str) -> Option<String> {
    v[key].as_str().map(str::to_owned)
}
fn state(s: &str) -> State {
    match s {
        "init" | "provisioning" | "provisioned" | "cloning" => State::Starting,
        "ready" | "idle" | "running" => State::Up,
        "archiving" => State::Stopping,
        "archived" => State::Stopped,
        "error" | "cancelled" => State::Failed,
        _ => State::Unknown,
    }
}
fn machine(v: &Value) -> Result<Machine> {
    Ok(Machine {
        id: text(v, "id").ok_or(Failure::NoAnswer)?,
        state: state(v["state"].as_str().unwrap_or("")),
        size: text(v, "type"),
        deadline: text(v, "archiveAfter"),
        started: text(v, "awakeSince"),
        stopped_reason: text(v, "error"),
        created: text(v, "createdAt"),
        billing_multiplier: v["billingMultiplier"].as_f64(),
    })
}
fn command_status(v: &Value) -> CommandStatus {
    CommandStatus {
        state: match v["status"].as_str() {
            Some("running") => CommandState::Running,
            Some("exited") => CommandState::Exited,
            Some("lost") => CommandState::Lost,
            None if v["exitCode"].is_i64() => CommandState::Exited,
            _ => CommandState::Unknown,
        },
        exit_code: v["exitCode"].as_i64(),
        stdout: text(v, "stdout").unwrap_or_default(),
        stderr: text(v, "stderr").unwrap_or_default(),
    }
}
impl Rental for Boat {
    fn make(&self, r: &Make) -> Result<Machine> {
        if r.disk_gb.is_some() {
            return Err(Failure::Refused(
                "Explicit disk size is not implemented by this adapter".into(),
            ));
        }
        if r.label.is_empty() || r.key.is_empty() {
            return Err(Failure::Refused(
                "A label and idempotency key are required".into(),
            ));
        }
        let matches = self.find(&r.label)?;
        match matches.as_slice() {
            [one] => return Ok(one.clone()),
            [] => (),
            _ => return Err(Failure::Refused("Multiple machines have the label".into())),
        }
        let v = self.request("POST", "/sandboxes", &[], Some(json!({"name":r.name,"type":r.size,"ttlSeconds":remaining(r.deadline)?,"labels":{"yard":r.label},"noEnv":true,"monitoring":false,"requireDiskRetention":true})), Some(&r.key))?;
        machine(&v["sandbox"])
    }
    fn find(&self, label: &str) -> Result<Vec<Machine>> {
        let label = format!("yard={label}");
        let mut cursor = String::new();
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        loop {
            let mut q = vec![("label", label.as_str()), ("limit", "200")];
            if !cursor.is_empty() {
                q.push(("cursor", &cursor));
            }
            let v = self.request("GET", "/sandboxes", &q, None, None)?;
            for item in v["sandboxes"].as_array().ok_or(Failure::NoAnswer)? {
                out.push(machine(item)?);
            }
            match v["pageInfo"]["nextCursor"].as_str() {
                Some(next) if !next.is_empty() && seen.insert(next.to_owned()) => {
                    cursor = next.to_string()
                }
                Some(next) if !next.is_empty() => return Err(Failure::NoAnswer),
                _ => break,
            }
        }
        Ok(out)
    }
    fn read(&self, id: &str) -> Result<Machine> {
        machine(&self.request("GET", &Self::machine_path(id), &[], None, None)?["sandbox"])
    }
    fn start(&self, id: &str, ttl: u64) -> Result<Machine> {
        let m = self.read(id)?;
        match m.state {
            State::Up | State::Starting => Ok(m),
            State::Stopping => Err(Failure::Busy(None)),
            State::Stopped => self.action(id, "/resume", json!({"ttlSeconds":remaining(ttl)?})),
            _ => Err(Failure::Refused("Machine is not stopped".into())),
        }
    }
    fn stop(&self, id: &str) -> Result<Machine> {
        let m = self.read(id)?;
        if matches!(m.state, State::Stopped | State::Stopping) {
            Ok(m)
        } else {
            self.action(id, "/stop", json!({"requireDiskRetention":true}))
        }
    }
    fn delete(&self, id: &str, confirmation: &str) -> Result<State> {
        if id.is_empty() || id != confirmation {
            return Err(Failure::Refused(
                "Machine id confirmation does not match".into(),
            ));
        }
        let answer = self.request(
            "DELETE",
            &Self::machine_path(id),
            &[],
            None,
            Some(confirmation),
        )?;
        match answer["operation"]["status"].as_str() {
            Some("pending" | "processing" | "blocked" | "completed") => Ok(State::Deleting),
            _ => Err(Failure::NoAnswer),
        }
    }
    fn set_deadline(&self, id: &str, ttl: u64) -> Result<Machine> {
        let v = self.request(
            "PATCH",
            &Self::machine_path(id),
            &[],
            Some(json!({"ttlSeconds":remaining(ttl)?})),
            None,
        )?;
        machine(&v["sandbox"])
    }
    fn limits(&self) -> Result<Limits> {
        let v = self.request("GET", "/limits", &[], None, None)?;
        Ok(Limits {
            hours_remaining: v["planIncluded"]["vmHoursRemaining"].as_f64(),
            period_end: text(&v["planIncluded"], "periodEnd"),
            hourly_dollars: v["overagePrices"]["vmHourDollars"].as_f64(),
        })
    }
    fn cost(&self, id: &str, since: &str, until: &str) -> Result<Option<f64>> {
        let v = self.request(
            "GET",
            &format!("{}/usage", Self::machine_path(id)),
            &[("since", since), ("until", until)],
            None,
            None,
        )?;
        Ok(v["dollars"].as_f64())
    }
    fn price(&self, size: &str) -> Result<Option<f64>> {
        let factor = multiplier(size)?;
        Ok(self.limits()?.hourly_dollars.map(|rate| rate * factor))
    }
    fn price_details(&self, size: &str) -> Result<Price> {
        Ok(Price {
            hourly: self.price(size)?,
            // No call states these two. https://docs.boat.dev/pricing: a
            // stopped sandbox costs no machine time, and plans start at $20.
            stopped_monthly: Some(0.0),
            plan: Some("$20 a month".into()),
        })
    }
    fn longest_deadline(&self) -> Result<Option<u64>> {
        let v = self.request("GET", "/limits", &[], None, None)?;
        // https://docs.boat.dev/long-running-tasks/auto-stop: at most 2 hours
        // on a free trial, whose plan key is `trial`.
        let trial = (v["sandboxPlanKey"] == "trial").then_some(2 * 60 * 60);
        let gift = v["giftLimit"]["maxTtlSeconds"].as_u64();
        let longest = self.facts().max_deadline_seconds;
        Ok([longest, trial, gift].into_iter().flatten().min())
    }
    fn facts(&self) -> Facts {
        Facts {
            // https://docs.boat.dev/ssh
            terminal: "boat ssh".into(),
            disk_retention_days: Some(14),
            max_deadline_seconds: Some(30 * 24 * 60 * 60),
            start_charge: 0.0,
            sizes: [
                ("small", 0.5),
                ("default", 1.0),
                ("large", 2.0),
                ("xlarge", 50.0 / 9.0),
            ]
            .into_iter()
            .map(|(s, n)| (s.into(), Some(n)))
            .collect(),
        }
    }
    fn run(
        &self,
        id: &str,
        command: &str,
        user: &str,
        stdin: Input<'_>,
        timeout: u64,
    ) -> Result<CommandStatus> {
        if !(1..=600).contains(&timeout) {
            return Err(Failure::Refused(
                "Command timeout must be between 1 and 600 seconds".into(),
            ));
        }
        let secret = std::str::from_utf8(stdin.expose())
            .map_err(|_| Failure::Refused("This adapter requires UTF-8 standard input".into()))?;
        let v = self
            .request(
                "POST",
                &format!("{}/commands", Self::machine_path(id)),
                &[],
                Some(
                    json!({"command":command,"user":user,"stdin":secret,"timeoutSeconds":timeout}),
                ),
                None,
            )
            .map_err(|e| match e {
                Failure::Refused(message) if !secret.is_empty() => {
                    Failure::Refused(message.replace(secret, "[redacted]"))
                }
                other => other,
            })?;
        let mut result = command_status(&v);
        if !secret.is_empty() {
            result.stdout = result.stdout.replace(secret, "[redacted]");
            result.stderr = result.stderr.replace(secret, "[redacted]");
        }
        Ok(result)
    }
    fn start_command(&self, id: &str, command: &str, user: &str) -> Result<u64> {
        self.request(
            "POST",
            &format!("{}/commands", Self::machine_path(id)),
            &[],
            Some(json!({"command":command,"user":user,"detached":true})),
            None,
        )?["processId"]
            .as_u64()
            .ok_or(Failure::NoAnswer)
    }
    fn command(&self, id: &str, process: u64) -> Result<CommandStatus> {
        Ok(command_status(&self.request(
            "GET",
            &format!("{}/commands/{process}", Self::machine_path(id)),
            &[],
            None,
            None,
        )?))
    }
    fn stop_command(&self, id: &str, process: u64) -> Result<()> {
        self.request(
            "DELETE",
            &format!("{}/commands/{process}", Self::machine_path(id)),
            &[],
            None,
            None,
        )
        .map(|_| ())
    }
    fn read_file(&self, id: &str, path: &str) -> Result<String> {
        text(
            &self.request(
                "GET",
                &format!("{}/files", Self::machine_path(id)),
                &[("path", path)],
                None,
                None,
            )?,
            "content",
        )
        .ok_or(Failure::NoAnswer)
    }
}
