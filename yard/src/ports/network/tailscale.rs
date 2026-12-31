//! Tailscale private-network adapter. Credentials and tokens never leave a call.

use super::*;
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

pub struct Tailscale {
    base: String,
    key_path: PathBuf,
    tag: String,
}

impl Tailscale {
    pub fn new(key_path: PathBuf, tag: String) -> Self {
        Self::with_base(key_path, tag, "https://api.tailscale.com/api/v2".into())
    }

    /// The alternate base is for an isolated local test server.
    pub fn with_base(key_path: PathBuf, tag: String, base: String) -> Self {
        Self {
            base,
            key_path,
            tag,
        }
    }

    fn send(
        &self,
        method: &str,
        url: &str,
        content_type: Option<&str>,
        body: &str,
        token: Option<&str>,
    ) -> Result<Value> {
        // A fresh agent prevents retries on a stale pooled connection.
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .into();
        let mut request = ureq::http::Request::builder().method(method).uri(url);
        if let Some(content_type) = content_type {
            request = request.header("Content-Type", content_type);
        }
        if let Some(token) = token {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        let request = request
            .body(body.to_owned())
            .map_err(|_| Failure::NoAnswer)?;
        let mut response = agent.run(request).map_err(|_| Failure::NoAnswer)?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            let wait = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse().ok());
            return Err(match status {
                404 => Failure::Gone,
                429 => Failure::Busy(wait),
                501 | 400..=499 => Failure::Refused("Tailscale refused request".into()),
                _ => Failure::NoAnswer,
            });
        }
        if method == "DELETE" {
            return Ok(Value::Null);
        }
        response
            .body_mut()
            .read_json()
            .map_err(|_| Failure::NoAnswer)
    }

    fn token(&self) -> Result<String> {
        let file = std::fs::read_to_string(&self.key_path)
            .map_err(|_| Failure::Refused("Cannot read network credential".into()))?;
        let mut lines = file.lines();
        let id = lines.next().unwrap_or("").trim();
        let secret = lines.next().unwrap_or("").trim();
        if id.is_empty() || secret.is_empty() || lines.next().is_some() {
            return Err(Failure::Refused("Invalid network credential".into()));
        }
        let body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("client_id", id)
            .append_pair("client_secret", secret)
            .append_pair("grant_type", "client_credentials")
            .finish();
        let value = self.send(
            "POST",
            &format!("{}/oauth/token", self.base),
            Some("application/x-www-form-urlencoded"),
            &body,
            None,
        )?;
        value["access_token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or(Failure::NoAnswer)
    }

    fn device_url(&self, id: &str) -> Result<String> {
        let mut url =
            url::Url::parse(&format!("{}/device/", self.base)).map_err(|_| Failure::NoAnswer)?;
        url.path_segments_mut()
            .map_err(|_| Failure::NoAnswer)?
            .pop_if_empty()
            .push(id);
        Ok(url.into())
    }
}

impl PrivateNetwork for Tailscale {
    fn join_key(&self) -> Result<JoinKey> {
        let token = self.token()?;
        let body = json!({"keyType":"auth", "expirySeconds":600, "capabilities":{"devices":{"create":{"reusable":false,"ephemeral":false,"preauthorized":true,"tags":[self.tag]}}}});
        let value = self.send(
            "POST",
            &format!("{}/tailnet/-/keys", self.base),
            Some("application/json"),
            &body.to_string(),
            Some(&token),
        )?;
        value["key"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|s| JoinKey::new(s.to_owned()))
            .ok_or(Failure::NoAnswer)
    }

    fn find(&self, name: &str) -> Result<Vec<Device>> {
        let token = self.token()?;
        let mut url = url::Url::parse(&format!("{}/tailnet/-/devices", self.base))
            .map_err(|_| Failure::NoAnswer)?;
        url.query_pairs_mut().append_pair("hostname", name);
        let value = self.send("GET", url.as_str(), None, "", Some(&token))?;
        let devices = value["devices"].as_array().ok_or(Failure::NoAnswer)?;
        let mut found = Vec::new();
        for device in devices {
            let hostname = device["hostname"].as_str().ok_or(Failure::NoAnswer)?;
            let id = device["nodeId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or(Failure::NoAnswer)?;
            if hostname == name {
                found.push(Device {
                    id: id.to_owned(),
                    name: hostname.to_owned(),
                });
            }
        }
        Ok(found)
    }

    fn remove(&self, id: &str) -> Result<()> {
        let token = self.token()?;
        let url = self.device_url(id)?;
        let device = self.send("GET", &url, None, "", Some(&token))?;
        if !device["tags"]
            .as_array()
            .is_some_and(|tags| tags.iter().any(|tag| tag.as_str() == Some(&self.tag)))
        {
            return Err(Failure::Refused("Device lacks configured tag".into()));
        }
        self.send("DELETE", &url, None, "", Some(&token))?;
        Ok(())
    }
}
