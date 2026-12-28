//! Standing reports (console-api.md, "Standing reports"): the shape a written
//! report file must have, and the two replies of
//! `GET /api/reports/standing`.
//!
//! Holds: the file's check, and the replies' shape.
//!
//! Edit it for: a field of the file or of either reply. The rows are
//! `store/standing_reports.rs`; `yard report write` is `cli/report.rs`.

use serde_json::{Map, Value, json};

use crate::config::Config;
use crate::store::{Store, StoreError};

/// The report `text` holds, with what it left out filled in as the reads
/// give it, or why it is refused, naming the field with its place.
pub(crate) fn checked(text: &str) -> Result<Value, String> {
    let file: Value =
        serde_json::from_str(text).map_err(|error| format!("the file is not JSON: {error}"))?;
    let file = Object::new(&file, "", &["verdict", "path", "findings", "detail"])?;
    let verdict = Object::new(
        file.required("verdict")?,
        &file.at("verdict"),
        &["state", "line"],
    )?;
    let verdict = json!({ "state": verdict.state()?, "line": verdict.text("line")? });
    let path = file.list("path", stage)?;
    file.required("findings")?;
    let findings = file.list("findings", finding)?;
    let detail = file.list("detail", section)?;
    Ok(json!({ "verdict": verdict, "path": path, "findings": findings, "detail": detail }))
}

fn stage(value: &Value, place: &str) -> Result<Value, String> {
    let stage = Object::new(value, place, &["name", "note", "here"])?;
    let here = match stage.get("here") {
        None => false,
        Some(here) => here
            .as_bool()
            .ok_or_else(|| stage.not("here", "a boolean"))?,
    };
    Ok(json!({ "name": stage.text("name")?, "note": stage.string("note")?, "here": here }))
}

fn finding(value: &Value, place: &str) -> Result<Value, String> {
    let finding = Object::new(value, place, &["state", "claim", "doing", "figure", "body"])?;
    let doing = finding.string("doing")?;
    if doing.is_some_and(|doing| doing.trim().is_empty()) {
        return Err(format!(
            "`{}` is blank: leave it out when there is nothing to change",
            finding.at("doing")
        ));
    }
    let figure = match finding.get("figure") {
        None => None,
        Some(value) => Some(figure(value, &finding.at("figure"))?),
    };
    Ok(json!({
        "state": finding.state()?,
        "claim": finding.text("claim")?,
        "doing": doing,
        "figure": figure,
        "body": finding.string("body")?.unwrap_or_default(),
    }))
}

fn figure(value: &Value, place: &str) -> Result<Value, String> {
    let figure = Object::new(value, place, &["value", "unit", "series"])?;
    let number = figure.required("value")?;
    if !number.is_number() {
        return Err(figure.not("value", "a number"));
    }
    let series = figure.list("series", |value, place| match value.is_number() {
        true => Ok(value.clone()),
        false => Err(format!("`{place}` is not a number")),
    })?;
    Ok(json!({
        "value": number,
        "unit": figure.string("unit")?.unwrap_or_default(),
        "series": series,
    }))
}

fn section(value: &Value, place: &str) -> Result<Value, String> {
    let section = Object::new(value, place, &["name", "summary", "body"])?;
    Ok(json!({
        "name": section.text("name")?,
        "summary": section.text("summary")?,
        "body": section.text("body")?,
    }))
}

/// One object of the file, and its place in it, such as `findings[1]`.
struct Object<'a> {
    map: &'a Map<String, Value>,
    place: String,
}

impl<'a> Object<'a> {
    /// `value` as an object holding no field outside `fields`.
    fn new(value: &'a Value, place: &str, fields: &[&str]) -> Result<Self, String> {
        let Some(map) = value.as_object() else {
            return Err(match place.is_empty() {
                true => "the file is not a JSON object".to_string(),
                false => format!("`{place}` is not an object"),
            });
        };
        let object = Object {
            map,
            place: place.to_string(),
        };
        match map.keys().find(|key| !fields.contains(&key.as_str())) {
            Some(key) => Err(format!("unknown field `{}`", object.at(key))),
            None => Ok(object),
        }
    }

    fn at(&self, key: &str) -> String {
        match self.place.is_empty() {
            true => key.to_string(),
            false => format!("{}.{key}", self.place),
        }
    }

    fn not(&self, key: &str, kind: &str) -> String {
        format!("`{}` is not {kind}", self.at(key))
    }

    /// The field, when given: null is the same as left out.
    fn get(&self, key: &str) -> Option<&'a Value> {
        self.map.get(key).filter(|value| !value.is_null())
    }

    fn required(&self, key: &str) -> Result<&'a Value, String> {
        self.get(key)
            .ok_or_else(|| format!("`{}` is required", self.at(key)))
    }

    fn string(&self, key: &str) -> Result<Option<&'a str>, String> {
        self.get(key)
            .map(|value| value.as_str().ok_or_else(|| self.not(key, "a string")))
            .transpose()
    }

    /// A required string that is not blank.
    fn text(&self, key: &str) -> Result<&'a str, String> {
        let value = self.required(key)?;
        let text = value.as_str().ok_or_else(|| self.not(key, "a string"))?;
        match text.trim().is_empty() {
            true => Err(format!("`{}` is blank", self.at(key))),
            false => Ok(text),
        }
    }

    fn state(&self) -> Result<&'a str, String> {
        match self.text("state")? {
            state @ ("good" | "watch" | "bad") => Ok(state),
            _ => Err(self.not("state", "one of good, watch or bad")),
        }
    }

    /// Each entry of the array at `key` through `each`; empty when left out.
    fn list(
        &self,
        key: &str,
        each: impl Fn(&Value, &str) -> Result<Value, String>,
    ) -> Result<Vec<Value>, String> {
        let Some(value) = self.get(key) else {
            return Ok(Vec::new());
        };
        let entries = value.as_array().ok_or_else(|| self.not(key, "an array"))?;
        entries
            .iter()
            .enumerate()
            .map(|(index, entry)| each(entry, &format!("{}[{index}]", self.at(key))))
            .collect()
    }
}

/// `GET /api/reports/standing`: the newest report of each repo that names a
/// report owner and has one, in the repos' name order.
pub(in crate::service::console) fn list(
    store: &Store,
    config: &Config,
) -> Result<Value, StoreError> {
    let mut rows = Vec::new();
    for (repo, settings) in &config.repos {
        let Some(setting) = &settings.report else {
            continue;
        };
        let Some(report) = store.latest_report(repo)? else {
            continue;
        };
        rows.push(json!({
            "repo": repo,
            "title": setting.title,
            "by": report.by,
            "at": report.at.0,
            "state": report.body["verdict"]["state"],
            "line": report.body["verdict"]["line"],
        }));
    }
    Ok(Value::Array(rows))
}

/// `?repo=`: the repo's newest report whole; none for a repo that names no
/// report owner or has no report.
pub(in crate::service::console) fn one(
    store: &Store,
    config: &Config,
    repo: &str,
) -> Result<Option<Value>, StoreError> {
    let Some(setting) = config.repos.get(repo).and_then(|r| r.report.as_ref()) else {
        return Ok(None);
    };
    Ok(store.latest_report(repo)?.map(|report| {
        let mut body = report.body;
        body["repo"] = json!(repo);
        body["title"] = json!(setting.title);
        body["by"] = json!(report.by);
        body["at"] = json!(report.at.0);
        body
    }))
}
