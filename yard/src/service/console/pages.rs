//! The live pages: their list, one page with its figures, and the figures
//! of an HTML file that names queries (`docs/design/pages.md`, "Filling an
//! open page" and "HTML with live figures").
//!
//! Holds: The figures of the pages being read, in memory only, when a page is
//! filled again, and the three reads.
//!
//! Edit it for: When a page fills, what is kept of a failed fill, or what the
//! app is told about a page. What a page may hold is in [`crate::pages`].
//!
//! A page is open while someone asks for it: only a read starts a fill, so a
//! page nobody reads costs nothing. A fill runs on its own thread and its own
//! read-only connections, and the lock here is never held over a query.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::places::{Count, Place};
use super::{Answer, Console};
use crate::config::Config;
use crate::pages::SharedRows;
use crate::service::Shared;
use crate::settings::opening::StoreConfig;
use crate::store::{FileRow, LivePage, QueryLimits, QueryRows, Store, query_at};

/// The shortest time between the starts of two fills of one page.
const REFRESH: Duration = Duration::from_secs(60);
/// The most one page's figures take, as JSON.
const PAGE_MAX_BYTES: usize = 512 * 1024;
/// The most all pages' figures take together, as JSON.
const ALL_MAX_BYTES: usize = 8 * 1024 * 1024;
/// Fills running at once. One more waits for a later read of its page.
const FILLS_AT_ONCE: usize = 2;

/// What a fill runs.
enum Definition {
    /// A page's JSON text.
    Page(String),
    /// The queries an HTML file names.
    Queries(BTreeMap<String, String>),
}

/// The name an HTML file's figures are held under. No live page has it: a
/// page's name holds no colon.
fn file_name(id: i64) -> String {
    format!("file:{id}")
}

/// The figures of the live pages one `yardd` holds.
pub(crate) struct Figures {
    kept: Mutex<Kept>,
    running: Count,
}

impl Default for Figures {
    fn default() -> Figures {
        Figures {
            kept: Mutex::default(),
            running: Count::new(FILLS_AT_ONCE),
        }
    }
}

#[derive(Default)]
struct Kept {
    pages: HashMap<String, Entry>,
    /// Counts opens, to order the pages by the last one.
    opens: u64,
    /// Counts fills, to tell one from another.
    fills: u64,
}

/// What is held of one page. It is of one definition: a page replaced, or
/// removed and added again, starts a new one.
struct Entry {
    of: LivePage,
    opened: u64,
    /// When the last fill started, on the monotonic clock.
    started: Option<Duration>,
    /// The fill that is running.
    filling: Option<u64>,
    filled: Option<Arc<Filled>>,
    /// Why the last fill gave no page at all.
    failure: Option<String>,
}

/// A filled page as JSON text, which takes far less memory than its values.
struct Filled {
    page: String,
    /// By a part's place, the failure and the time of the figures it kept.
    failures: String,
}

impl Filled {
    fn bytes(&self) -> usize {
        self.page.len() + self.failures.len()
    }
}

/// What a read of a page is told.
struct Seen {
    filled: Option<Arc<Filled>>,
    failure: Option<String>,
    filling: bool,
    refresh_secs: u64,
}

impl Figures {
    fn lock(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn forget(&self, name: &str) {
        self.lock().pages.remove(name);
    }

    fn clear(&self) {
        self.lock().pages.clear();
    }

    /// Drop what `config`, just put in force, lets no page show: every page
    /// with pages off, else those of a role it does not name. Done at the
    /// reload, so a later reload that allows them again finds nothing old,
    /// whether or not anyone read a page in between.
    pub(crate) fn reloaded(&self, config: &Config) {
        let roles = config.role_names();
        let on = config.pages_on();
        self.lock()
            .pages
            .retain(|_, entry| on && roles.contains(&entry.of.role.as_str()));
    }

    /// Note that `page` was read at `now`: what is held of it, and its next
    /// fill when one is due and may run.
    fn open(shared: &Arc<Shared>, page: &LivePage, now: Duration) -> (Seen, Option<Fill>) {
        let mut kept = shared.pages.lock();
        kept.opens += 1;
        let opened = kept.opens;
        let next = kept.fills + 1;
        let new = || Entry {
            of: page.clone(),
            opened,
            started: None,
            filling: None,
            filled: None,
            failure: None,
        };
        let entry = kept.pages.entry(page.name.clone()).or_insert_with(new);
        if entry.of != *page {
            *entry = new();
        }
        entry.opened = opened;
        let left = |entry: &Entry| {
            entry.started.map_or(Duration::ZERO, |started| {
                REFRESH.saturating_sub(now.saturating_sub(started))
            })
        };
        let due = entry.filling.is_none() && left(entry).is_zero();
        let place = due.then(|| shared.pages.running.place()).flatten();
        let fill = place.map(|place| {
            entry.started = Some(now);
            entry.filling = Some(next);
            Fill {
                shared: shared.clone(),
                of: page.clone(),
                id: next,
                last: entry.filled.clone(),
                ended: false,
                _place: place,
            }
        });
        let seen = Seen {
            filled: entry.filled.clone(),
            failure: entry.failure.clone(),
            // One waiting for a place is told as filling: read again soon.
            filling: due || entry.filling.is_some(),
            refresh_secs: left(entry).as_millis().div_ceil(1000) as u64,
        };
        if fill.is_some() {
            kept.fills = next;
        }
        (seen, fill)
    }

    #[cfg(test)]
    pub(super) fn fills_started(&self) -> u64 {
        self.lock().fills
    }

    /// Whether a fill runs, of a page still held or not.
    #[cfg(test)]
    pub(super) fn busy(&self) -> bool {
        self.running.open() > 0
    }
}

impl Kept {
    /// Drop the figures of the least recently opened pages until the rest
    /// fit. When such a page last filled is kept for its minute, so pages
    /// that do not fit together cannot make each other fill at every read.
    fn fit(&mut self, now: Duration) {
        loop {
            let held = self.pages.values().filter_map(|e| e.filled.as_ref());
            if held.map(|f| f.bytes()).sum::<usize>() <= ALL_MAX_BYTES {
                break;
            }
            let oldest = self
                .pages
                .values_mut()
                .filter(|e| e.filled.is_some())
                .min_by_key(|e| e.opened);
            let Some(oldest) = oldest else { break };
            oldest.filled = None;
        }
        self.pages.retain(|_, e| {
            e.filled.is_some()
                || e.filling.is_some()
                || e.started
                    .is_some_and(|started| now.saturating_sub(started) < REFRESH)
        });
    }
}

/// One fill of a page. Dropped before its end, by a panic or because no
/// thread could start, it says so and frees the page for the next.
struct Fill {
    shared: Arc<Shared>,
    of: LivePage,
    id: u64,
    last: Option<Arc<Filled>>,
    ended: bool,
    _place: Place,
}

impl Fill {
    fn end(&mut self, now: Duration, result: Result<Filled, String>) {
        self.ended = true;
        let mut kept = self.shared.pages.lock();
        // Not this fill's any more once the page was replaced, removed or
        // turned off.
        let Some(entry) = kept
            .pages
            .get_mut(&self.of.name)
            .filter(|entry| entry.filling == Some(self.id))
        else {
            return;
        };
        entry.filling = None;
        match result {
            Ok(filled) => {
                entry.filled = Some(Arc::new(filled));
                entry.failure = None;
            }
            Err(failure) => entry.failure = Some(failure),
        }
        kept.fit(now);
    }

    fn run(mut self, console: &Reads, definition: &Definition) {
        let result = self.filled(console, definition);
        let now = console.clock.monotonic();
        if console.allowed(&self.of.role) {
            self.end(now, result);
        } else {
            // Turned off, or its role removed, while it ran: nothing is kept.
            self.ended = true;
            let mut kept = self.shared.pages.lock();
            if kept.pages.get(&self.of.name).and_then(|e| e.filling) == Some(self.id) {
                kept.pages.remove(&self.of.name);
            }
        }
    }

    fn filled(&self, console: &Reads, definition: &Definition) -> Result<Filled, String> {
        let database = &console.config.get().database;
        let run = |sql: &str, limits: QueryLimits| {
            // Asked before each query: a page turned off part way stops.
            if !console.allowed(&self.of.role) {
                return Err("pages are off or the page's role was removed".into());
            }
            query_at(database, &self.of.role, sql, limits).map_err(|e| e.to_string())
        };
        let now = console.clock.now().0;
        let filled = match definition {
            Definition::Page(text) => self.filled_page(text, now, run)?,
            Definition::Queries(queries) => self.filled_queries(queries, now, run),
        };
        if filled.bytes() > PAGE_MAX_BYTES {
            return Err("the filled page is over 512 KiB".into());
        }
        Ok(filled)
    }

    /// Each query's columns and rows with their time. One that failed has
    /// its `error`, and beside it the last figures it gave, if any.
    fn filled_queries(
        &self,
        queries: &BTreeMap<String, String>,
        now: i64,
        run: impl Fn(&str, QueryLimits) -> Result<QueryRows, String>,
    ) -> Filled {
        let last = self.last.as_ref();
        let last = last.and_then(|last| serde_json::from_str::<Value>(&last.page).ok());
        let results: Map<String, Value> = crate::pages::run_all(queries, &BTreeSet::new(), run)
            .into_iter()
            .map(|(name, result)| {
                let result = match result {
                    Ok(rows) => {
                        json!({ "columns": rows.columns, "rows": rows.rows, "figures_at": now })
                    }
                    Err(error) => {
                        let mut kept = match last.as_ref().map(|last| &last["queries"][&name]) {
                            Some(Value::Object(kept)) => kept.clone(),
                            _ => Map::new(),
                        };
                        kept.insert("error".into(), error.into());
                        Value::Object(kept)
                    }
                };
                (name, result)
            })
            .collect();
        Filled {
            page: json!({ "filled_at": now, "queries": results }).to_string(),
            failures: "{}".into(),
        }
    }

    fn filled_page(
        &self,
        definition: &str,
        now: i64,
        run: impl Fn(&str, QueryLimits) -> Result<QueryRows, String>,
    ) -> Result<Filled, String> {
        let page = crate::pages::parse(definition.as_bytes())
            .map_err(|_| "the page no longer passes yard page check".to_string())?;
        let mut page = crate::pages::fill_with(&page, now, run)?;
        let read = |text: &str| serde_json::from_str::<Value>(text).ok();
        let last = self
            .last
            .as_ref()
            .and_then(|last| Some((read(&last.page)?, read(&last.failures)?)));
        if let Some((last, _)) = &last {
            keep_last_data(&mut page, last);
        }
        // What the parts are drawn from now, be it new or kept.
        let data = serde_json::from_value(page["data"].clone()).unwrap_or_default();
        let mut failures = Map::new();
        if let Some(parts) = page["parts"].as_array_mut() {
            let last = last.as_ref().map(|(page, failures)| Last {
                at: &page["filled_at"],
                failures,
                parts: &page["parts"],
            });
            keep_last(parts, last, &data, "parts", &mut failures);
        }
        Ok(Filled {
            page: page.to_string(),
            failures: Value::Object(failures).to_string(),
        })
    }
}

impl Drop for Fill {
    fn drop(&mut self) {
        if !self.ended {
            // The time only prunes pages with nothing held; zero prunes none.
            self.end(
                Duration::ZERO,
                Err("the fill stopped before its end".into()),
            );
        }
    }
}

/// The same parts as they were filled before.
#[derive(Clone, Copy)]
struct Last<'a> {
    at: &'a Value,
    failures: &'a Value,
    parts: &'a Value,
}

/// Give each failed query that parts share its last rows, when it has any.
fn keep_last_data(page: &mut Value, last: &Value) {
    let Some(last) = last["data"].as_object() else {
        return;
    };
    let failed = page["errors"].as_object().cloned().unwrap_or_default();
    for (name, rows) in last {
        if failed.contains_key(name) {
            page["data"][name] = rows.clone();
        }
    }
}

/// Give each part that failed its last figures, when it has any, and note
/// under its place the failure and those figures' time. A part that shares
/// rows holds no figures itself: when it cannot group the rows in `data`, as
/// when a working query gave too many groups, it keeps its failure.
fn keep_last(
    parts: &mut [Value],
    last: Option<Last<'_>>,
    data: &BTreeMap<String, SharedRows>,
    place: &str,
    failures: &mut Map<String, Value>,
) {
    for (n, part) in parts.iter_mut().enumerate() {
        let place = format!("{place}[{n}]");
        let before = last.map(|last| (last, &last.parts[n]));
        if let Some(error) = part.get("error").cloned() {
            let good = before.filter(|(_, part)| {
                part.is_object() && part.get("error").is_none() && crate::pages::draws(part, data)
            });
            let at = good.map(|(last, _)| {
                let failed = &last.failures[&place]["figures_at"];
                if failed.is_null() { last.at } else { failed }
            });
            failures.insert(place, json!({ "error": error, "figures_at": at }));
            if let Some((_, good)) = good {
                *part = good.clone();
            }
            continue;
        }
        if let Some(nested) = part.get_mut("parts").and_then(Value::as_array_mut) {
            let last = before.map(|(last, part)| Last {
                parts: &part["parts"],
                ..last
            });
            keep_last(nested, last, data, &format!("{place}.parts"), failures);
        }
        if let Some(items) = part.get_mut("items").and_then(Value::as_array_mut) {
            for (m, item) in items.iter_mut().enumerate() {
                if let Some(nested) = item.get_mut("parts").and_then(Value::as_array_mut) {
                    let last = before.map(|(last, part)| Last {
                        parts: &part["items"][m]["parts"],
                        ..last
                    });
                    keep_last(
                        nested,
                        last,
                        data,
                        &format!("{place}.items[{m}].parts"),
                        failures,
                    );
                }
            }
        }
    }
}

/// What a fill reads by itself, after the request that started it was
/// answered.
struct Reads {
    config: crate::config::Live,
    clock: Arc<dyn crate::ports::clock::Clock>,
}

impl Reads {
    /// Whether a page of `role` may run its queries now.
    fn allowed(&self, role: &str) -> bool {
        let config = self.config.get();
        config.pages_on() && config.role_names().contains(&role)
    }
}

impl Console {
    /// `GET /api/pages`: whether pages are on, and every live page without
    /// its figures. It fills none.
    pub(super) fn pages(&self) -> Answer {
        let config = self.config.get();
        if !config.pages_on() {
            self.shared.pages.clear();
            return Answer::json(200, &json!({ "on": false, "pages": [] }));
        }
        let roles = config.role_names();
        self.read("/api/pages", |store| {
            let pages: Vec<Value> = store
                .live_pages()?
                .into_iter()
                .map(|page| {
                    let configured = roles.contains(&page.role.as_str());
                    let mut page = json!(page);
                    page["role_configured"] = configured.into();
                    page
                })
                .collect();
            Ok(Some(json!({ "on": true, "pages": pages })))
        })
    }

    /// `GET /api/pages/{name}`: the page with the figures held, at once,
    /// starting a fill behind the answer when one is due.
    pub(super) fn page(&self, name: &str) -> Answer {
        let figures = &self.shared.pages;
        let config = self.config.get();
        if !config.pages_on() {
            figures.clear();
            return Answer::error(404, true);
        }
        let kept = Store::open_configured(&config, self.clock.clone())
            .and_then(|store| store.live_page(name));
        let (page, definition) = match kept {
            Ok(Some(kept)) => kept,
            Ok(None) => {
                figures.forget(name);
                return Answer::error(404, true);
            }
            Err(error) => {
                eprintln!("yardd: console /api/pages/{{name}}: {error}");
                return Answer::error(500, true);
            }
        };
        let head = json!(page);
        self.with_figures(head, &page, Definition::Page(definition), "page")
    }

    /// `GET /api/files/{id}/figures`: the results of the queries the HTML
    /// file `row` names, held and filled as a live page's are, with the
    /// rights of the role that added the file. `queries` is what it names.
    pub(super) fn file_figures(
        &self,
        row: &FileRow,
        queries: Result<BTreeMap<String, String>, String>,
    ) -> Answer {
        let figures = &self.shared.pages;
        if !self.config.get().pages_on() {
            figures.clear();
            return super::writes::Refusal::new(404, "live pages are turned off").answer();
        }
        let head = json!({ "file": row.id, "role": row.by });
        match queries {
            Ok(queries) => {
                // A file never changes, so its row is one definition.
                let page = LivePage {
                    name: file_name(row.id),
                    role: row.by.clone(),
                    revision: 1,
                    created_at: crate::types::Timestamp(row.at),
                    updated_at: crate::types::Timestamp(row.at),
                };
                self.with_figures(head, &page, Definition::Queries(queries), "results")
            }
            Err(failure) => {
                let mut head = head;
                head["role_configured"] = self
                    .config
                    .get()
                    .role_names()
                    .contains(&row.by.as_str())
                    .into();
                head["filling"] = false.into();
                head["refresh_secs"] = 0.into();
                head["failure"] = failure.into();
                head["failures"] = json!({});
                head["results"] = Value::Null;
                Answer::json(200, &head)
            }
        }
    }

    /// Drop the figures of a file no longer served.
    pub(super) fn forget_file(&self, id: i64) {
        self.shared.pages.forget(&file_name(id));
    }

    /// `head` with the figures held of `page` under `field`, at once,
    /// starting a fill behind the answer when one is due.
    fn with_figures(
        &self,
        mut head: Value,
        page: &LivePage,
        definition: Definition,
        field: &str,
    ) -> Answer {
        let figures = &self.shared.pages;
        let name = &page.name;
        let configured = self.config.get().role_names().contains(&page.role.as_str());
        let seen = if configured {
            let (seen, fill) = Figures::open(&self.shared, page, self.clock.monotonic());
            if let Some(fill) = fill {
                let reads = Reads {
                    config: self.config.clone(),
                    clock: self.clock.clone(),
                };
                let work = self.shared.work.clone();
                let spawned = std::thread::Builder::new()
                    .name("page-fill".to_string())
                    .spawn(move || {
                        let _cpu = work.cpu_span("page fill");
                        fill.run(&reads, &definition);
                    });
                // The closure that was not run ended its fill as it dropped.
                if let Err(error) = spawned {
                    eprintln!("yardd: no thread to fill page {name}: {error}");
                }
            }
            seen
        } else {
            figures.forget(name);
            Seen {
                filled: None,
                failure: None,
                filling: false,
                refresh_secs: 0,
            }
        };
        head["role_configured"] = configured.into();
        head["filling"] = seen.filling.into();
        head["refresh_secs"] = seen.refresh_secs.into();
        head["failure"] = json!(seen.failure);
        let (filled, failures) = match &seen.filled {
            Some(filled) => (filled.page.as_str(), filled.failures.as_str()),
            None => ("null", "{}"),
        };
        // The figures are JSON text already: put in as they are, not parsed
        // and written again at every read.
        let head = head.to_string();
        let head = head.strip_suffix('}').unwrap_or(&head);
        let body = format!("{head},\"failures\":{failures},\"{field}\":{filled}}}");
        Answer::new(200, "application/json", body)
    }
}
