//! Settings in force: merging stored overrides over the file.
//! Edit when the effective configuration or its startup validation changes.

use super::*;

/// A key's path in the file and the value put there.
type Set = (Vec<String>, toml::Value);

/// What `rows` put in the file: each key's path and value, in key order, a
/// tier's list as its whole step. Refused with the key and why for a key or
/// value the file does not allow.
fn sets_of(file: &Config, rows: &[&SettingRow]) -> Result<Vec<Set>, (String, String)> {
    let mut rows = rows.to_vec();
    rows.sort_by(|a, b| a.key.cmp(&b.key));
    // The file as the sets so far leave it, for a tier set inside a step.
    let mut working: toml::Table = toml::from_str(&file.file.0).unwrap_or_default();
    let mut sets = Vec::new();
    for row in rows {
        let refused = |why: String| (row.key.clone(), why);
        let key = Key::of(file, &row.key).map_err(refused)?;
        let mut value = key.value(file, &row.value).map_err(refused)?;
        // A role's value past a file value lowered since is not used.
        limits::one_way(file, &row.key, &value, &row.by).map_err(refused)?;
        if let Some(tier) = key.tier {
            let step = working
                .get("models")
                .and_then(|models| models.get(&key.path[1]))
                .cloned();
            let mut tiers = match step {
                Some(toml::Value::Table(table)) if !table.contains_key("model") => table,
                Some(list) => Tier::ALL
                    .iter()
                    .map(|tier| (tier.to_string(), list.clone()))
                    .collect(),
                None => toml::Table::new(),
            };
            tiers.insert(tier.to_string(), value);
            value = toml::Value::Table(tiers);
        }
        if let Some(toml::Value::Table(models)) = working.get_mut(&key.path[0])
            && key.path.len() == 2
        {
            models.insert(key.path[1].clone(), value.clone());
        }
        let mut path = key.path;
        if path[0] == "repos"
            && let Some(field) = path.pop()
        {
            path.extend(field.split('.').map(str::to_string));
        }
        sets.push((path, value));
    }
    Ok(sets)
}

/// The file with `rows` applied, checked whole as a load checks it.
pub(super) fn merged(
    file: &Config,
    rows: &[&SettingRow],
) -> Result<Config, (Option<String>, String)> {
    let sets = sets_of(file, rows).map_err(|(key, why)| (Some(key), why))?;
    let ordinary: Vec<_> = sets
        .iter()
        .filter(|(path, _)| path[0] != "pipeline")
        .cloned()
        .collect();
    let mut config = Config::parse_with(&file.file.0, &file.file.1, &ordinary)
        .map_err(|error| (None, error.to_string().trim().to_string()))?;
    // Pipeline loading reads the original text to preserve node order. Apply
    // only the skill selections to a copy of its already validated graph.
    for (path, value) in sets.iter().filter(|(path, _)| path[0] == "pipeline") {
        let mut pipeline = config
            .pipelines
            .get(&path[1])
            .ok_or_else(|| {
                (
                    Some(path.join(".")),
                    "pipeline no longer exists".to_string(),
                )
            })?
            .clone();
        let node = pipeline
            .nodes
            .iter_mut()
            .find(|node| node.name == path[2])
            .ok_or_else(|| (Some(path.join(".")), "node no longer exists".to_string()))?;
        node.skills = Some(
            value
                .clone()
                .try_into()
                .map_err(|error: toml::de::Error| (None, error.to_string()))?,
        );
        config.pipelines.pipelines.insert(
            path[1].clone(),
            crate::values::pipeline::Pipeline::keep(pipeline),
        );
    }
    config.source = file.source.clone();
    // Found in roles.d at load; a reparse of the merged text cannot see where.
    config.role_files = file.role_files.clone();
    // Read from the template files at load; a reparse cannot see them.
    config.templates = file.templates.clone();
    // The most `files/` holds is at least the largest file (D-324-1).
    let sizes = ["console.file_max_bytes", "console.files_max_total_bytes"];
    if rows.iter().any(|row| sizes.contains(&row.key.as_str()))
        && let Some(console) = &config.console
        && console.files_max_total_bytes < console.file_max_bytes
    {
        return Err((
            None,
            format!(
                "console.files_max_total_bytes is {}, below console.file_max_bytes ({}): \
                 the most files may hold is at least the largest file",
                console.files_max_total_bytes, console.file_max_bytes
            ),
        ));
    }
    Ok(config)
}

/// What yard keeps with each open store, for every read through it.
#[derive(Default)]
pub(super) struct Kept {
    /// The file a configured store was opened with; none for another store.
    pub(super) file: Option<Arc<Config>>,
    /// The config in force as of the last read of the stored settings that
    /// succeeded, kept for a read that fails after it (settings.md).
    last: Option<Arc<Config>>,
}

/// A merged config and what it was built from: the file and the stored rows.
type Built = (Arc<Config>, Vec<SettingRow>, Arc<Config>);

/// The merged configs built in this process, by database, newest last, for
/// every store to share (settings.md). More than one is kept for a database
/// so a pass still on the file from before a reload does not rebuild at
/// each turn with the dispatcher.
static BUILT: LazyLock<Mutex<HashMap<PathBuf, Vec<Built>>>> = LazyLock::new(Mutex::default);

/// How many merged configs are kept for one database.
const KEPT: usize = 4;

/// [`merged`] over the rows in use, built once for a given `file` and `rows`.
/// A merge that fails is not kept.
fn built(file: &Arc<Config>, rows: Vec<SettingRow>) -> Result<Arc<Config>, String> {
    // Held over the build, so two stores asking at once share one.
    let mut all = BUILT.lock().unwrap_or_else(PoisonError::into_inner);
    let kept = all.entry(file.database.clone()).or_default();
    if let Some((.., config)) = kept
        .iter()
        .find(|(was, read, _)| *read == rows && (Arc::ptr_eq(was, file) || **was == **file))
    {
        return Ok(config.clone());
    }
    let used: Vec<&SettingRow> = rows.iter().filter(|row| row.ignored.is_none()).collect();
    crate::dispatcher::counts::config_built();
    let config = Arc::new(merged(file, &used).map_err(|(_, why)| why)?);
    if kept.len() == KEPT {
        kept.remove(0);
    }
    kept.push((file.clone(), rows, config.clone()));
    Ok(config)
}

/// The config in force: `file` with every stored value start did not
/// ignore. A read of the stored values that fails keeps the config of the
/// last read that succeeded and says so on stderr; with none yet, the error
/// goes to the caller. A stored value that no longer applies (which a set's
/// check and start keep from happening) is logged and the last good config,
/// or the file's, is used.
#[inline(never)]
pub(crate) fn in_force(file: &Config, store: &Store) -> Result<Config, StoreError> {
    let file = Arc::new(file.clone());
    read_in_force(&file, store, || file.clone()).map(Arc::unwrap_or_clone)
}

/// [`in_force`] with no copy of the config, for a caller that only reads it.
pub(crate) fn in_force_shared(
    file: &Arc<Config>,
    store: &Store,
) -> Result<Arc<Config>, StoreError> {
    read_in_force(file, store, || file.clone())
}

/// `own` is `file` as the caller shares it, used when no value applies.
fn read_in_force(
    file: &Arc<Config>,
    store: &Store,
    own: impl Fn() -> Arc<Config>,
) -> Result<Arc<Config>, StoreError> {
    of_read(file, store, store.settings(), own)
}

/// [`in_force_shared`] over `rows`, a read of the stored values `store` has
/// already made.
pub(super) fn in_force_of(
    file: &Arc<Config>,
    store: &Store,
    rows: Result<Vec<SettingRow>, StoreError>,
) -> Result<Arc<Config>, StoreError> {
    of_read(file, store, rows, || file.clone())
}

fn of_read(
    file: &Arc<Config>,
    store: &Store,
    rows: Result<Vec<SettingRow>, StoreError>,
    own: impl Fn() -> Arc<Config>,
) -> Result<Arc<Config>, StoreError> {
    let rows = match rows {
        Ok(rows) => rows,
        Err(error) => {
            return match store.kept_by_opener(|kept: &mut Kept| kept.last.clone()) {
                Some(last) => {
                    eprintln!(
                        "yardd: reading the set values: {error}; the last read's are in force"
                    );
                    Ok(last)
                }
                None => Err(error),
            };
        }
    };
    let config = match rows.iter().all(|row| row.ignored.is_some()) {
        true => own(),
        false => built(file, rows).unwrap_or_else(|why| {
            eprintln!("yardd: the set values do not apply: {why}; the file's are in force");
            own()
        }),
    };
    store.kept_by_opener(|kept: &mut Kept| kept.last = Some(config.clone()));
    Ok(config)
}

/// The limits on a file a post carries, as the config in force sets them;
/// the file's when the stored values cannot be read.
pub(crate) fn file_limits(file: &Config, store: &Store) -> crate::store::FileLimits {
    match in_force(file, store) {
        Ok(config) => config.file_limits(),
        Err(error) => {
            eprintln!("yardd: reading the set values for a file's limits: {error}");
            file.file_limits()
        }
    }
}

/// At start: check each stored value alone against the file, then those
/// left table by table, in key order, with the tables taken so far. A value
/// that fails is not used: it is marked ignored with the reason and
/// `setting.ignored` is appended once. A value that passes is used again.
/// Returns the config in force. The file alone was checked by its load.
/// A set value newly ignored while applying a file.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct NewlyIgnored {
    pub(crate) key: String,
    pub(crate) reason: String,
}

/// Apply the file, returning newly ignored values and telling the chief once.
pub(crate) fn at_start_with_ignored(
    file: &Config,
    store: &Store,
) -> Result<(Config, Vec<NewlyIgnored>), StoreError> {
    let before = store.settings()?;
    let config = at_start_inner(file, store)?;
    let ignored: Vec<NewlyIgnored> = store
        .settings()?
        .into_iter()
        .filter_map(|row| {
            let was_used = before
                .iter()
                .any(|old| old.key == row.key && old.ignored.is_none());
            row.ignored.filter(|_| was_used).map(|reason| NewlyIgnored {
                key: row.key,
                reason,
            })
        })
        .collect();
    if !ignored.is_empty() {
        use crate::store::{NewPost, OWNER, PostKind};
        let lines = ignored
            .iter()
            .map(|item| format!("{}: {}", item.key, item.reason))
            .collect::<Vec<_>>()
            .join("\n");
        if let Err(error) = store.new_post(&NewPost {
            sender: "yardd".to_string(),
            addressee: Some(file.chief().unwrap_or(OWNER).to_string()),
            kind: PostKind::Alert,
            ticket: None,
            reply_to: None,
            body: format!("Set values are no longer in force\n\n{lines}"),
        }) {
            eprintln!("yardd: could not alert about ignored set values: {error}");
        }
    }
    Ok((config, ignored))
}

pub(crate) fn at_start(file: &Config, store: &Store) -> Result<Config, StoreError> {
    at_start_with_ignored(file, store).map(|(config, _)| config)
}

fn at_start_inner(file: &Config, store: &Store) -> Result<Config, StoreError> {
    let rows = store.settings()?;
    let mut left: Vec<&SettingRow> = Vec::new();
    for row in &rows {
        // Only the bound and the pool here; the family and load checks
        // need the other values and come once, whole, below.
        match sets_of(file, &[row]) {
            Ok(_) => left.push(row),
            Err((_, why)) => ignore(store, &row.key, &why)?,
        }
    }
    if merged(file, &left).is_ok() {
        for row in &left {
            if row.ignored.is_some() {
                store.use_setting(&row.key)?;
            }
        }
        return Ok(match left.is_empty() {
            true => file.clone(),
            false => merged(file, &left).unwrap_or_else(|_| file.clone()),
        });
    }
    let mut used: Vec<&SettingRow> = Vec::new();
    let mut tables: Vec<&str> = left.iter().map(|row| table_of(&row.key)).collect();
    tables.dedup();
    for table in tables {
        let group: Vec<&SettingRow> = left
            .iter()
            .copied()
            .filter(|row| table_of(&row.key) == table)
            .collect();
        let tried: Vec<&SettingRow> = used.iter().chain(&group).copied().collect();
        match merged(file, &tried) {
            Ok(_) => used = tried,
            Err((_, why)) => {
                for row in group {
                    ignore(
                        store,
                        &row.key,
                        &format!("with the other [{table}] values: {why}"),
                    )?;
                }
            }
        }
    }
    for row in &used {
        if row.ignored.is_some() {
            store.use_setting(&row.key)?;
        }
    }
    Ok(match used.is_empty() {
        true => file.clone(),
        false => merged(file, &used).unwrap_or_else(|_| file.clone()),
    })
}

fn table_of(key: &str) -> &str {
    key.split('.').next().unwrap_or(key)
}

fn ignore(store: &Store, key: &str, why: &str) -> Result<(), StoreError> {
    if store.ignore_setting(key, why)? {
        eprintln!("yardd: the set value of {key} is ignored, the file's is in force: {why}");
    }
    Ok(())
}
