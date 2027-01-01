//! Fill checked pages with the results of their queries, run by whoever's
//! rights the caller gives.

use super::{Page, table::PICK_NAMES};
use crate::store::{QueryRows, Store, StoreError};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::Duration;

/// The longest one query of a page may run.
pub(crate) const QUERY_TIME: Duration = Duration::from_secs(1);

pub(crate) type Results = BTreeMap<String, Result<QueryRows, String>>;

/// [`fill_with`] the rights of `store`'s caller.
pub fn fill(page: &Page, store: &Store) -> Result<Value, String> {
    fill_at(page, store, |sql| store.query_within(sql, QUERY_TIME))
}

/// [`fill`] with the rights of `role`, whoever the caller is.
pub fn fill_as(page: &Page, store: &Store, role: &str) -> Result<Value, String> {
    fill_at(page, store, |sql| store.query_as(role, sql, QUERY_TIME))
}

/// [`fill_with`] at the time of `store`'s clock.
fn fill_at(
    page: &Page,
    store: &Store,
    run: impl Fn(&str) -> Result<QueryRows, StoreError>,
) -> Result<Value, String> {
    fill_with(page, store.now().0, |sql| {
        run(sql).map_err(|e| e.to_string())
    })
}

/// Evaluate each query once through `run`, holding one to 500 rows and all
/// of them to 512 KiB.
pub(crate) fn run_all(
    queries: &BTreeMap<String, String>,
    run: impl Fn(&str) -> Result<QueryRows, String>,
) -> Results {
    let mut results = Results::new();
    let mut bytes = 0;
    for (name, sql) in queries {
        let result = run(sql).and_then(|rows| {
            if rows.more {
                return Err("query returned more than 500 rows".into());
            }
            let size = serde_json::to_vec(&rows).map_err(|e| e.to_string())?.len();
            if bytes + size > 512 * 1024 {
                return Err("page query results exceed 512 KiB".into());
            }
            bytes += size;
            Ok(rows)
        });
        results.insert(name.clone(), result);
    }
    results
}

/// Evaluate each declared query once through `run` and fill its parts,
/// retaining errors locally. `now` is the time the figures are given.
pub(crate) fn fill_with(
    page: &Page,
    now: i64,
    run: impl Fn(&str) -> Result<QueryRows, String>,
) -> Result<Value, String> {
    let results = run_all(&page.queries, run);
    let mut result = serde_json::to_value(page).map_err(|e| e.to_string())?;
    let parts = result["parts"].as_array_mut().ok_or("page parts missing")?;
    fill_parts(parts, &results)?;
    result["filled_at"] = json!(now);
    result["errors"] = json!(
        results
            .iter()
            .filter_map(|(name, r)| r.as_ref().err().map(|e| (name, e)))
            .collect::<BTreeMap<_, _>>()
    );
    Ok(result)
}

fn rows<'a>(results: &'a Results, name: &str) -> Result<&'a QueryRows, String> {
    results
        .get(name)
        .ok_or_else(|| format!("unknown query {name}"))?
        .as_ref()
        .map_err(Clone::clone)
}
fn col(rows: &QueryRows, name: &str) -> Result<usize, String> {
    rows.columns
        .iter()
        .position(|c| c == name)
        .ok_or_else(|| format!("missing column {name}"))
}
fn string(value: &Value) -> Result<Value, String> {
    if value.is_string() {
        Ok(value.clone())
    } else {
        Err("expected text".into())
    }
}
fn number(value: &Value) -> Result<Value, String> {
    if value.as_f64().is_some_and(f64::is_finite) {
        Ok(value.clone())
    } else {
        Err("expected a finite number".into())
    }
}
fn field<'a>(obj: &'a Value, name: &str) -> Result<&'a str, String> {
    obj[name]
        .as_str()
        .ok_or_else(|| format!("missing text field {name}"))
}

fn fill_parts(parts: &mut [Value], results: &Results) -> Result<(), String> {
    for part in parts {
        if let Some(nested) = part.get_mut("parts").and_then(Value::as_array_mut) {
            fill_parts(nested, results)?;
        }
        if let Some(items) = part.get_mut("items").and_then(Value::as_array_mut) {
            for item in items {
                if let Some(nested) = item.get_mut("parts").and_then(Value::as_array_mut) {
                    fill_parts(nested, results)?;
                }
            }
        }
        let kind = part["type"].as_str().unwrap_or("").to_owned();
        if kind == "stats" {
            let items = part["items"]
                .as_array()
                .ok_or("stats items missing")?
                .clone();
            let filled = items
                .into_iter()
                .map(|mut item| {
                    if item["value"].is_object() {
                        let source = &item["value"];
                        let result = (|| {
                            let rows = rows(results, field(source, "query")?)?;
                            let column = col(rows, field(source, "column")?)?;
                            let value =
                                rows.rows.first().ok_or("query returned no rows")?[column].clone();
                            if value.is_string() || value.is_number() {
                                Ok(value)
                            } else {
                                Err("expected text or number".to_string())
                            }
                        })()?;
                        item["value"] = result;
                    }
                    if item["trend"].is_object() {
                        let source = &item["trend"];
                        let rows = rows(results, field(source, "query")?)?;
                        let column = col(rows, field(source, "column")?)?;
                        if rows.rows.len() > 64 {
                            return Err("trend exceeds 64 points".into());
                        }
                        let values = rows
                            .rows
                            .iter()
                            .map(|row| number(&row[column]))
                            .collect::<Result<Vec<_>, _>>()?;
                        item["trend"] = json!(values);
                    }
                    Ok(item)
                })
                .collect::<Result<Vec<_>, String>>();
            match filled {
                Ok(items) => part["items"] = json!(items),
                Err(e) => {
                    part.as_object_mut()
                        .ok_or("part is not an object")?
                        .remove("items");
                    part["error"] = json!(e);
                }
            }
        } else if let Some(source) = part.get("from").filter(|v| v.is_object()).cloned() {
            let result = fill_source(&kind, part, &source, results);
            let object = part.as_object_mut().ok_or("part is not an object")?;
            object.remove("from");
            // A filled one comes back with the rows; a failed part keeps none.
            object.remove("pick");
            match result {
                Ok(fields) => object.extend(fields),
                Err(e) => {
                    object.insert("error".into(), json!(e));
                }
            }
        }
    }
    Ok(())
}

/// Each of `rows` as an object of the cells `columns` name, in order.
fn table_rows(columns: &Value, rows: &QueryRows) -> Result<Vec<Value>, String> {
    let cols = columns.as_array().ok_or("table columns missing")?;
    let indexes = cols
        .iter()
        .map(|c| col(rows, field(c, "id")?))
        .collect::<Result<Vec<_>, _>>()?;
    let mut data = Vec::new();
    for row in &rows.rows {
        let mut result = serde_json::Map::new();
        for (column, index) in cols.iter().zip(&indexes) {
            let value = &row[*index];
            if column["kind"] == "number" && !value.is_null() {
                number(value)?;
            }
            if column["kind"] == "text" && !value.is_null() {
                string(value)?;
            }
            result.insert(field(column, "id")?.to_string(), value.clone());
        }
        data.push(Value::Object(result));
    }
    Ok(data)
}

/// `pick` with its query's rows under the bar each names in the column
/// `key`, in the query's order.
fn fill_pick(pick: &Value, results: &Results) -> Result<Value, String> {
    let rows = rows(results, field(pick, "query")?)?;
    let key = col(rows, field(pick, "key")?)?;
    let mut groups: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
    for (row, cells) in rows.rows.iter().zip(table_rows(&pick["columns"], rows)?) {
        let name = row[key].as_str().ok_or("pick key must be text")?;
        groups.entry(name).or_default().push(cells);
    }
    if groups.len() > PICK_NAMES {
        return Err(format!("pick exceeds {PICK_NAMES} names"));
    }
    Ok(json!({"chart": pick["chart"], "columns": pick["columns"], "rows": groups}))
}

fn fill_source(
    kind: &str,
    part: &Value,
    source: &Value,
    results: &Results,
) -> Result<serde_json::Map<String, Value>, String> {
    let rows = rows(results, field(source, "query")?)?;
    let mut out = serde_json::Map::new();
    match kind {
        "bar_chart" | "donut_chart"
            if kind == "donut_chart" || source.get("name").and_then(Value::as_str).is_some() =>
        {
            let donut = kind == "donut_chart";
            let limit = if donut { 8 } else { 64 };
            if rows.rows.len() > limit {
                return Err(format!("chart exceeds {limit} points"));
            }
            let n = col(rows, field(source, "name")?)?;
            let v = col(rows, field(source, "value")?)?;
            let bars = rows
                .rows
                .iter()
                .map(|r| {
                    let value = number(&r[v])?;
                    if donut && value.as_f64().is_none_or(|n| !n.is_finite() || n < 0.0) {
                        return Err("slice value must be finite and nonnegative".to_string());
                    }
                    Ok(json!({"name":string(&r[n])?,"value":value}))
                })
                .collect::<Result<Vec<_>, String>>()?;
            out.insert(if donut { "slices" } else { "bars" }.into(), json!(bars));
        }
        "line_chart" | "bar_chart" => {
            if rows.rows.len() > 64 {
                return Err("chart exceeds 64 points".into());
            }
            let l = col(rows, field(source, "label")?)?;
            let labels = rows
                .rows
                .iter()
                .map(|r| string(&r[l]))
                .collect::<Result<Vec<_>, _>>()?;
            let series = source["series"]
                .as_array()
                .ok_or("line series missing")?
                .iter()
                .map(|s| {
                    let c = col(rows, field(s, "column")?)?;
                    let values = rows
                        .rows
                        .iter()
                        .map(|r| {
                            let value = number(&r[c])?;
                            if kind == "bar_chart" && value.as_f64().is_some_and(|v| v < 0.0) {
                                return Err(String::from("stacked values must be nonnegative"));
                            }
                            Ok(value)
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(json!({"name":field(s,"name")?,"values":values}))
                })
                .collect::<Result<Vec<_>, String>>()?;
            out.insert("labels".into(), json!(labels));
            out.insert("series".into(), json!(series));
        }
        "table" => {
            let data = table_rows(&part["columns"], rows)?;
            if let Some(pick) = part.get("pick") {
                out.insert("pick".into(), fill_pick(pick, results)?);
            }
            out.insert("rows".into(), json!(data));
        }
        "timeline" => {
            if rows.rows.len() > 40 {
                return Err("timeline exceeds 40 items".into());
            }
            let w = col(rows, field(source, "when")?)?;
            let t = col(rows, field(source, "title")?)?;
            let items = rows
                .rows
                .iter()
                .map(|r| Ok(json!({"when":string(&r[w])?,"title":string(&r[t])?})))
                .collect::<Result<Vec<_>, String>>()?;
            out.insert("items".into(), json!(items));
        }
        _ => return Err("unknown query part".into()),
    }
    Ok(out)
}
