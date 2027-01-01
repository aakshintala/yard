//! `yard role add` and `yard role remove` (`docs/design/roles.md`,
//! "Amendment 2026-12-09: adding and removing a role"): a role's table and
//! charter are two files in `roles.d` beside the config file, written or
//! moved aside and put in force by a reload, with no restart.
//!
//! Holds: `yard role add` and `yard role remove`: a role's two files in
//! `roles.d`, put in force by a reload, and their `role.added` and
//! `role.removed` records (roles.md (`yard role add`), roles.md (`yard role
//! remove`)).
//!
//! Edit it for: What adding or removing a role checks, refuses, writes or
//! records.

#[cfg(test)]
use crate::StoreConfig;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::Shared;
use crate::cli::Output;
use crate::config::{Live, Model, ROLES_DIR};
use crate::store::{CommitmentState, PostKind, Revoke, Store, YARDD};

/// The longest name `yard role add` takes, in bytes.
pub(crate) const NAME_MAX_BYTES: usize = 32;

/// Names `yard role add` refuses whatever the config holds: the owner,
/// `yardd`'s own, the addressee of all, and the kinds of identity that are
/// not roles.
pub(crate) const REFUSED_NAMES: [&str; 7] = [
    crate::store::OWNER,
    "admin",
    "yardd",
    "all",
    "lane",
    "worker",
    "review",
];

pub(crate) use crate::config::authority::{MAY_DECIDE, has_may_decide};

/// The directory under `roles.d` a removed role's files move to.
pub(crate) const REMOVED_DIR: &str = "removed";

/// What `yard role add` was given.
#[derive(Debug, Clone)]
pub(crate) struct NewRole<'a> {
    pub(crate) name: &'a str,
    /// The charter's text, sent by the client.
    pub(crate) charter: &'a str,
    pub(crate) model: &'a str,
    pub(crate) max_tokens_per_day: u64,
}

/// Why `name` cannot be a new role's, or `None` when it can, under the
/// roles `taken` already names.
pub(crate) fn name_refusal(name: &str, taken: &[&str]) -> Option<String> {
    let charset = name
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    let starts = name.bytes().next().is_some_and(|b| b.is_ascii_lowercase());
    if name.is_empty() || name.len() > NAME_MAX_BYTES || !charset || !starts {
        return Some(format!(
            "a role name is 1 to {NAME_MAX_BYTES} bytes of a-z, 0-9 and -, starting with a letter"
        ));
    }
    if REFUSED_NAMES.contains(&name) {
        return Some(format!(
            "{name} is not a role's name: {} are refused",
            REFUSED_NAMES.join(", ")
        ));
    }
    if taken.contains(&name) {
        return Some(format!("{name} is already a configured role"));
    }
    None
}

/// The text of `roles.d/<name>.toml` for a new role: the keys of its
/// `[roles.<name>]` table, with no header. Every key left out takes its
/// default.
fn role_file(name: &str, entry: &Model, max_tokens_per_day: u64) -> String {
    let mut model = toml::Table::new();
    model.insert("model".into(), entry.model.clone().into());
    let optional = [
        ("effort", &entry.effort),
        ("provider", &entry.provider),
        ("quota_key", &entry.quota_key),
        ("display", &entry.display),
        ("harness", &entry.harness),
    ];
    for (key, value) in optional {
        if let Some(value) = value {
            model.insert(key.into(), value.clone().into());
        }
    }
    model.insert("family".into(), entry.family.clone().into());
    let charter = format!("{ROLES_DIR}/{name}.md");
    format!(
        "charter = {}\nmodel = {}\nmax_tokens_per_day = {max_tokens_per_day}\n",
        crate::config::inline(&toml::Value::from(charter)),
        crate::config::inline(&toml::Value::Table(model))
    )
}

/// The directory beside the config file `live` was loaded from that holds
/// the role files.
fn roles_dir(live: &Live) -> Result<PathBuf, String> {
    let source = live
        .get()
        .source
        .clone()
        .ok_or("yardd's config was not read from a file, so it has no roles.d")?;
    Ok(source.parent().unwrap_or(Path::new("/")).join(ROLES_DIR))
}

/// Write a file that must not exist yet, mode 0640: every `yard` command
/// in the config file's group reads it, as it reads the config file.
fn create(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write as _;
    use std::os::unix::fs::PermissionsExt as _;
    create_with(path, |file| {
        file.set_permissions(std::fs::Permissions::from_mode(0o640))?;
        file.write_all(text.as_bytes())
    })
}

/// Create `path`, which must not exist, and `fill` it. When `fill` fails
/// the file this made is removed: a failure leaves no file, and a file that
/// was there before is never touched.
fn create_with(
    path: &Path,
    fill: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("{}: {error}", path.display());
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(failed)?;
    if let Err(error) = fill(&mut file) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(failed(error));
    }
    Ok(())
}

/// `yard role add`: write the role's two files, check the whole config with
/// them and put it in force as `yard config reload` does, then append
/// `role.added`. Refused, leaving no file, for a name, charter, model or
/// config that does not hold. Issues no token.
pub(crate) fn add(
    live: &Live,
    store: &Store,
    shared: &Shared,
    by: &str,
    new: &NewRole<'_>,
) -> Result<Output, String> {
    // Held from the first file written to the last reload: no other reload
    // reads the files half changed.
    let held = super::reload::hold();
    let config = live.get();
    let name = new.name;
    if let Some(why) = name_refusal(name, &config.role_names()) {
        return Err(why);
    }
    if !has_may_decide(new.charter) {
        return Err(format!(
            "the charter has no {MAY_DECIDE:?} section: the owner's part of a charter is \
             required (docs/design/roles.md, section 1)"
        ));
    }
    let Some(entry) = config.model_entry(new.model) else {
        return Err(format!(
            "model {:?} is not one [models] lists or [[models.pool]] holds",
            new.model
        ));
    };
    let dir = roles_dir(live)?;
    std::fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let charter = dir.join(format!("{name}.md"));
    let table = dir.join(format!("{name}.toml"));
    create(&charter, new.charter)?;
    if let Err(why) = create(&table, &role_file(name, &entry, new.max_tokens_per_day)) {
        let _ = std::fs::remove_file(&charter);
        return Err(why);
    }
    let changed = match super::reload::reload_held(&held, live, store, shared, by) {
        Ok(changed) => changed,
        Err(why) => {
            let _ = std::fs::remove_file(&table);
            let _ = std::fs::remove_file(&charter);
            return Err(why);
        }
    };
    if let Err(error) = store.record_role_added(name, by) {
        // Without its record the role is not added: take it back, so a
        // retry can finish.
        let _ = std::fs::remove_file(&table);
        let _ = std::fs::remove_file(&charter);
        return Err(undone(
            format!("recording role.added failed: {error}"),
            super::reload::reload_held(&held, live, store, shared, by),
        ));
    }
    Ok(Output {
        value: json!({ "name": name, "changed": changed }),
        text: format!(
            "role {name} added: {} and {} written, config reloaded",
            table.display(),
            charter.display()
        ),
        code: 0,
        raw: false,
        notes: Vec::new(),
    })
}

/// What keeps `role` from being removed: each running activation, open
/// park it takes and open commitment it holds, one line each.
fn holds(store: &Store, role: &str) -> Result<Vec<String>, String> {
    let error = |error: crate::store::StoreError| error.to_string();
    let mut held = Vec::new();
    for activation in store.running_activations().map_err(error)? {
        if activation.role == role {
            held.push(format!(
                "activation {} is running on {}",
                activation.id, activation.subject
            ));
        }
    }
    for park in store.parks().map_err(error)? {
        if park.taker == role {
            held.push(format!(
                "it takes the open park of {} ({})",
                park.ticket, park.reason
            ));
        }
    }
    let open = [CommitmentState::Open, CommitmentState::Fired];
    for commitment in store.commitments(Some(role), &open).map_err(error)? {
        held.push(format!(
            "it holds open commitment C-{}: {}",
            commitment.id, commitment.text
        ));
    }
    Ok(held)
}

/// Move each `(from, to)`; on a failure, move back the ones done.
fn move_all(moves: &[(PathBuf, PathBuf)]) -> Result<(), String> {
    for (done, (from, to)) in moves.iter().enumerate() {
        if let Err(error) = std::fs::rename(from, to) {
            move_back(&moves[..done]);
            return Err(format!("{}: {error}", from.display()));
        }
    }
    Ok(())
}

fn move_back(moves: &[(PathBuf, PathBuf)]) {
    for (from, to) in moves.iter().rev() {
        let _ = std::fs::rename(to, from);
    }
}

/// `yard role remove`: move the role's two files to `roles.d/removed/`,
/// check the config without them and put it in force, revoke the role's
/// live tokens, close each open topic addressed to it, and append
/// `role.removed`. Refused, changing nothing, for a role whose table is in
/// the config file, one that runs, takes or holds work, and a config that
/// names it elsewhere.
pub(crate) fn remove(
    live: &Live,
    store: &Store,
    shared: &Shared,
    by: &str,
    name: &str,
) -> Result<Output, String> {
    remove_with(live, store, shared, by, name, &|| {})
}

/// `why`, with what the reload that took the change back said, when it failed.
fn undone(why: String, reloaded: Result<Vec<String>, String>) -> String {
    match reloaded {
        Ok(_) => why,
        Err(again) => format!("{why}; putting the config back failed too: {again}"),
    }
}

/// [`remove`], calling `checked` once the role is found to be at no work and
/// before its files move: where a test starts work the check missed.
fn remove_with(
    live: &Live,
    store: &Store,
    shared: &Shared,
    by: &str,
    name: &str,
    checked: &dyn Fn(),
) -> Result<Output, String> {
    let held = super::reload::hold();
    let config = live.get();
    let Some(table) = config.role_files.get(name).cloned() else {
        let source = config
            .source
            .as_deref()
            .map_or("the config file".to_string(), |path| {
                path.display().to_string()
            });
        return Err(
            match config.roles.iter().flatten().any(|(role, _)| role == name) {
                true => format!(
                    "role {name}'s table is in {source}: move it to {ROLES_DIR}/{name}.toml first \
                 (deploy/INSTALL.md, \"Moving a role to roles.d\")"
                ),
                false => format!("no role named {name} has a table in {ROLES_DIR}"),
            },
        );
    };
    let at_work = holds(store, name)?;
    if !at_work.is_empty() {
        return Err(format!("{name} is still at work: {}", at_work.join("; ")));
    }
    checked();
    let dir = table.parent().unwrap_or(Path::new("/")).to_path_buf();
    let removed = dir.join(REMOVED_DIR);
    std::fs::create_dir_all(&removed).map_err(|error| format!("{}: {error}", removed.display()))?;
    let ms = store.now().0;
    let mut moves = vec![(table, removed.join(format!("{name}-{ms}.toml")))];
    // The charter moves with the table when it is one of roles.d's.
    if let Some(charter) = config.role(name).charter
        && charter.parent() == Some(dir.as_path())
        && charter.exists()
    {
        moves.push((charter, removed.join(format!("{name}-{ms}.md"))));
    }
    if let Some((_, to)) = moves.iter().find(|(_, to)| to.exists()) {
        return Err(format!("{} already exists", to.display()));
    }
    move_all(&moves)?;
    if let Err(why) = super::reload::reload_held(&held, live, store, shared, by) {
        move_back(&moves);
        return Err(why);
    }
    // Work that began between the check and the reload is caught here, and
    // anything the rest fails on takes the role back: with it live again a
    // retry finishes what this began.
    let take_back = |why: String| {
        move_back(&moves);
        undone(
            why,
            super::reload::reload_held(&held, live, store, shared, by),
        )
    };
    // The last check, the revoking, the closing and `role.removed` share one
    // write transaction: work another request begins cannot slip between
    // them, and a park or commitment written for the role after it commits
    // is refused, as the store reads `role.removed` inside the write's own
    // transaction.
    let finished = store.atomically(|| {
        let at_work = holds(store, name)?;
        if !at_work.is_empty() {
            return Err(Why(format!(
                "{name} is still at work: {}",
                at_work.join("; ")
            )));
        }
        let identity = format!("role:{name}");
        let tokens: Vec<i64> = store
            .revoke_tokens(&Revoke::Identity(&identity), by)?
            .into_iter()
            .map(|token| token.id)
            .collect();
        let closed = close_topics(store, name)?;
        store
            .record_role_removed(name, by, &tokens, &closed)
            .map_err(|error| Why(format!("recording role.removed failed: {error}")))?;
        Ok::<_, Why>((tokens, closed))
    });
    let (tokens, closed) = match finished {
        Ok(done) => done,
        Err(Why(why)) => return Err(take_back(why)),
    };
    Ok(Output {
        value: json!({
            "name": name,
            "tokens_revoked": tokens,
            "topics_closed": closed,
            "moved_to": moves.iter().map(|(_, to)| to.display().to_string()).collect::<Vec<_>>(),
        }),
        text: format!(
            "role {name} removed: its files moved to {}, {} token(s) revoked, {} topic(s) closed",
            removed.display(),
            tokens.len(),
            closed.len()
        ),
        code: 0,
        raw: false,
        notes: Vec::new(),
    })
}

/// Why a removal's last step failed; also what a store error becomes there.
struct Why(String);

impl From<String> for Why {
    fn from(why: String) -> Self {
        Self(why)
    }
}

impl From<crate::store::StoreError> for Why {
    fn from(error: crate::store::StoreError) -> Self {
        Self(error.to_string())
    }
}

/// Close each open alert topic addressed to `name`, as `yardd`. Returns the
/// roots of the topics.
fn close_topics(store: &Store, name: &str) -> Result<Vec<i64>, String> {
    let error = |error: crate::store::StoreError| error.to_string();
    let why = format!("{name} was removed as a role (yard role remove)");
    let mut closed = Vec::new();
    for topic in store.open_topics(name).map_err(error)? {
        if topic.root.addressee != name || topic.root.kind != PostKind::Alert {
            continue;
        }
        store
            .resolve_topic(topic.root.id, YARDD, Some(&why))
            .map_err(|failed| format!("topic {} is still open: {failed}", topic.root.id))?;
        closed.push(topic.root.id);
    }
    Ok(closed)
}

#[cfg(test)]
mod tests {
    use crate::store::testing::TicketEvents;
    use std::path::Path;
    use std::sync::Arc;

    use super::*;
    use crate::cli::{Cli, Command, RoleCommand};
    use crate::config::Config;
    use crate::ports::clock::fake::FakeClock;
    use crate::ports::clock::{Clock, SystemClock};
    use crate::ports::job_runner::fake::FakeJobRunner;
    use crate::service::actor::{self, Actor};
    use crate::service::authz;
    use crate::service::reload::tests::{live, write, write_from};
    use crate::store::{LessonKind, NewLesson, NewPost, NewToken};
    use crate::testing::TempDir;
    use crate::types::{TicketId, Timestamp};

    const CHARTER: &str = "# Scout\n\nScout the repos for stale tickets.\n\n## May decide\n\nWhich ticket to look at first.\n";

    fn clock() -> Arc<dyn Clock> {
        Arc::new(SystemClock)
    }

    fn store(live: &Live) -> Store {
        Store::open_configured(&live.get(), clock()).unwrap()
    }

    /// The store as `yardd` opens one for each request, on `clock`.
    fn store_on(live: &Live, clock: &Arc<FakeClock>) -> Store {
        Store::open_configured(&live.get(), clock.clone()).unwrap()
    }

    /// Make every later append of `action` to the audit record fail, as a
    /// full disk would.
    fn fail_audit_of(live: &Live, action: &str) {
        let db = rusqlite::Connection::open(&live.get().database).unwrap();
        db.execute_batch(&format!(
            "CREATE TRIGGER fail_{n} BEFORE INSERT ON audit WHEN NEW.action = '{action}' \
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
            n = action.replace('.', "_")
        ))
        .unwrap();
    }

    /// Every row of the tokens table, as text.
    fn token_rows(live: &Live) -> Vec<String> {
        let db = rusqlite::Connection::open(&live.get().database).unwrap();
        let mut statement = db
            .prepare("SELECT id || '|' || identity || '|' || ifnull(revoked_at, '') FROM tokens ORDER BY id")
            .unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    fn mend_audit_of(live: &Live, action: &str) {
        let db = rusqlite::Connection::open(&live.get().database).unwrap();
        db.execute_batch(&format!("DROP TRIGGER fail_{}", action.replace('.', "_")))
            .unwrap();
    }

    fn new_role(name: &str) -> NewRole<'_> {
        NewRole {
            name,
            charter: CHARTER,
            model: "model-a",
            max_tokens_per_day: 1_000_000,
        }
    }

    /// The files of `roles.d` beside `path`, by name.
    fn files(path: &Path) -> Vec<String> {
        let dir = path.parent().unwrap().join(ROLES_DIR);
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
                    // An activation's own directory sits beside its charter.
                    .filter(|name| !name.starts_with('.'))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    /// Write `roles.d/<name>.toml` holding `table` and its charter.
    fn role_files(path: &Path, name: &str, table: &str) {
        let dir = path.parent().unwrap().join(ROLES_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{name}.md")), CHARTER).unwrap();
        std::fs::write(dir.join(format!("{name}.toml")), table).unwrap();
    }

    fn table(name: &str) -> String {
        format!(
            "charter = \"roles.d/{name}.md\"\n\
             model = {{ model = \"model-a\", family = \"family-a\" }}\n\
             max_tokens_per_day = 1000000\n"
        )
    }

    fn post(store: &Store, sender: &str, to: &str) -> Result<i64, crate::store::StoreError> {
        let new = NewPost {
            sender: sender.to_string(),
            addressee: Some(to.to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "a look at the stale ones, please".to_string(),
        };
        store.new_post(&new).map(|post| post.id)
    }

    /// A note from surveyor to flywheel that tags `role`.
    fn tag(store: &Store, role: &str) -> Result<crate::store::Post, crate::store::StoreError> {
        let new = NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("flywheel".to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "have a look too".to_string(),
        };
        store.new_post_tagged(&new, &[role.to_string()])
    }

    /// Post to `role` from surveyor and start what it queues: the brief
    /// of the activation it started.
    fn brief_of_a_post(live: &Live, role: &str) -> String {
        let store = store(live);
        post(&store, "surveyor", role).unwrap();
        let jobs = FakeJobRunner::new();
        let started = crate::activations::tick(&store, &live.get(), &jobs).unwrap();
        assert_eq!(started.len(), 1, "{role}: one activation starts");
        let [spec] = jobs.started().try_into().unwrap();
        assert_eq!(store.activation(started[0]).unwrap().role, role);
        spec.brief
    }

    fn lesson(store: &Store, role: &str, text: &str) -> i64 {
        let evidence = post(store, "owner", "surveyor").unwrap();
        let new = NewLesson {
            role: role.to_string(),
            kind: LessonKind::Fact,
            scopes: vec!["always".to_string()],
            evidence: format!("P-{evidence}"),
            text: text.to_string(),
            replaces: None,
        };
        store.add_lesson(&new, 8000).unwrap().id
    }

    /// [`write`] with no role table, for a test whose one role is scout.
    fn write_scouts(dir: &Path, edit: impl Fn(String) -> String) -> PathBuf {
        write_from(dir, crate::config::testing::only("yard.db", "scout"), edit)
    }

    /// A role token for `role`, as `yard token issue` makes one.
    fn token(store: &Store, role: &str) -> String {
        let token = actor::generate(actor::Kind::Role).unwrap();
        let new = NewToken {
            identity: format!("role:{role}"),
            hash: actor::hash(&token),
            scope: serde_json::json!({}),
            bind_uid: None,
            ticket: None,
            claim_gen: None,
            expires_at: None,
        };
        store.issue_token(&new, "admin").unwrap();
        token
    }

    #[test]
    fn a_role_in_roles_d_is_a_role_to_the_brief_and_the_activation_start() {
        let dir = TempDir::new("roles-d", "load");
        let path = write_scouts(&dir, |text| text);
        role_files(&path, "scout", &table("scout"));
        let live = live(&path);
        let config = live.get();
        assert!(config.role_names().contains(&"scout"));
        assert_eq!(
            config.role_files["scout"],
            path.parent().unwrap().join("roles.d/scout.toml")
        );
        assert!(config.move_warnings().is_empty());
        // The same table in the config file gives the same role.
        let other = TempDir::new("roles-d", "load-file");
        let in_file = write_scouts(&other, |text| text + "\n[roles.scout]\n" + &table("scout"));
        let charter = other.join("roles.d/scout.md");
        std::fs::create_dir_all(charter.parent().unwrap()).unwrap();
        std::fs::write(&charter, CHARTER).unwrap();
        let mut from_file = Config::load(&in_file).unwrap().role("scout");
        from_file.charter = config.role("scout").charter;
        assert_eq!(config.role("scout"), from_file);
        let brief = brief_of_a_post(&live, "scout");
        assert!(
            brief.contains("Scout the repos for stale tickets."),
            "{brief}"
        );
    }

    #[test]
    fn a_name_in_both_places_fails_the_load_naming_both_files() {
        let dir = TempDir::new("roles-d", "both");
        let path = write(&dir, |text| text + "\n[roles.scout]\n" + &table("scout"));
        role_files(&path, "scout", &table("scout"));
        let error = Config::load(&path).unwrap_err().to_string();
        assert!(error.contains("role scout is in both"), "{error}");
        assert!(error.contains(&path.display().to_string()), "{error}");
        assert!(error.contains("roles.d/scout.toml"), "{error}");
        // A bad key is named in its own file.
        std::fs::write(
            &path,
            std::fs::read_to_string(&path)
                .unwrap()
                .replace("[roles.scout]", "[roles.other]"),
        )
        .unwrap();
        role_files(&path, "scout", &(table("scout") + "colour = 1\n"));
        let error = Config::load(&path).unwrap_err().to_string();
        assert!(
            error.contains("roles.d/scout.toml") && error.contains("colour"),
            "{error}"
        );
    }

    #[test]
    fn a_table_in_the_config_file_loads_with_one_warning_naming_where_it_moves() {
        let dir = TempDir::new("roles-d", "warn");
        let path = write_scouts(&dir, |text| {
            text + "\n[roles.scout]\nmax_tokens_per_day = 5\n"
        });
        let config = Config::load(&path).unwrap();
        let warnings = config.move_warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("role scout"), "{warnings:?}");
        assert!(warnings[0].contains("roles.d/scout.toml"), "{warnings:?}");
        // Parsed from text, nothing is warned: there is no file to move from.
        assert!(
            Config::parse(&config.file.0, &config.file.1)
                .unwrap()
                .move_warnings()
                .is_empty()
        );
    }

    /// The move by hand, then a reload: the same role, with its tokens,
    /// lessons and open session as they were.
    #[test]
    fn a_table_moved_by_hand_to_roles_d_reloads_to_the_same_role() {
        let dir = TempDir::new("roles-d", "move");
        let charters = dir.join("roles");
        std::fs::create_dir_all(&charters).unwrap();
        std::fs::write(charters.join("scout.md"), CHARTER).unwrap();
        let keys = "model = { model = \"model-a\", family = \"family-a\" }\n\
                    max_tokens_per_day = 1000000\nwake_on = [\"ticket:*:new\"]\n";
        let path = write_scouts(&dir, |text| {
            text + "\n[roles.scout]\ncharter = \"roles/scout.md\"\n" + keys
        });
        let live = live(&path);
        let before = live.get().role("scout");
        let store = store(&live);
        let token = token(&store, "scout");
        let lesson = lesson(&store, "scout", "the stale ones are labelled old");
        let topic = post(&store, "surveyor", "scout").unwrap();
        let session = store.activations(Some("scout"), None).unwrap();
        assert_eq!(session.len(), 1);
        // The move: the table's lines without the header, the charter beside it.
        write_scouts(&dir, |text| text);
        role_files(
            &path,
            "scout",
            &format!("charter = \"roles.d/scout.md\"\n{keys}"),
        );
        std::fs::remove_file(charters.join("scout.md")).unwrap();
        let shared = Shared::new(1);
        crate::service::reload::reload(&live, &store, &shared, "admin").unwrap();
        let config = live.get();
        assert!(config.move_warnings().is_empty());
        let mut after = config.role("scout");
        assert_eq!(after.charter, Some(dir.join("roles.d/scout.md")));
        after.charter = before.charter.clone();
        assert_eq!(after, before);
        let store = super::tests::store(&live);
        let caller = actor::resolve(&store, &config, Some(&token), 4242, 0).unwrap();
        assert_eq!(caller.actor, Actor::Identity("role:scout".to_string()));
        assert_eq!(store.lessons(Some("scout"), false).unwrap()[0].id, lesson);
        assert_eq!(store.activations(Some("scout"), None).unwrap(), session);
        assert!(
            store
                .open_topics("scout")
                .unwrap()
                .iter()
                .any(|t| t.root.id == topic)
        );
    }

    #[test]
    fn add_writes_the_files_reloads_and_records_it_and_issues_no_token() {
        let dir = TempDir::new("roles-d", "add");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let store = store(&live);
        token(&store, "surveyor");
        let audit = store.audit_rows().unwrap();
        let tokens = token_rows(&live);
        assert_eq!(tokens.len(), 1);
        let output = add(&live, &store, &Shared::new(1), "admin", &new_role("scout")).unwrap();
        assert_eq!(output.value["name"], "scout");
        assert_eq!(files(&path), ["scout.md", "scout.toml"]);
        let charter = dir.join("roles.d/scout.md");
        assert_eq!(std::fs::read_to_string(&charter).unwrap(), CHARTER);
        let config = live.get();
        let role = config.role("scout");
        assert_eq!(role.charter, Some(charter));
        assert_eq!(role.max_tokens_per_day, Some(1_000_000));
        assert!(role.activations && role.parks.is_empty() && role.wake_on.is_empty());
        assert_eq!(
            role.model.unwrap().get(crate::types::Tier::Normal)[0].family,
            "family-a"
        );
        assert_eq!(
            store.role_changes().unwrap(),
            [(
                "role.added".to_string(),
                serde_json::json!({"name": "scout", "by": "admin"})
            )]
        );
        let reloads = store.config_reloads().unwrap();
        assert_eq!(reloads.len(), 1);
        assert!(
            reloads[0]["changed"]
                .to_string()
                .contains("roles.scout.charter"),
            "{reloads:?}"
        );
        // No token is issued: the audit record holds no token row.
        let after = store.audit_rows().unwrap();
        assert!(
            after[audit.len()..]
                .iter()
                .all(|(_, action, _)| !action.starts_with("token.")),
            "{after:?}"
        );
        assert!(store.tokens_of("role:scout").unwrap().is_empty());
        assert_eq!(audit.len() + 2, after.len(), "{after:?}");
        // The whole tokens table is as it was, for every identity.
        assert_eq!(token_rows(&live), tokens);
    }

    /// With no restart: a post to the new role is accepted and starts an
    /// activation, and a tag of it is accepted.
    #[test]
    fn after_add_a_post_to_the_role_starts_an_activation_and_a_tag_is_accepted() {
        let dir = TempDir::new("roles-d", "after-add");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let before = store(&live);
        let refused = tag(&before, "scout").unwrap_err().to_string();
        assert!(refused.contains("not a configured role"), "{refused}");
        add(&live, &before, &Shared::new(1), "admin", &new_role("scout")).unwrap();
        let brief = brief_of_a_post(&live, "scout");
        assert!(
            brief.contains("Scout the repos for stale tickets."),
            "{brief}"
        );
        let tagged = tag(&store(&live), "scout").unwrap();
        assert_eq!(tagged.tags, ["scout"]);
    }

    #[test]
    fn add_refuses_each_bad_name_charter_and_model_and_leaves_no_file() {
        let dir = TempDir::new("roles-d", "refused");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let store = store(&live);
        let shared = Shared::new(1);
        let long = "a".repeat(NAME_MAX_BYTES + 1);
        let mut names = vec![
            ("", "1 to 32 bytes"),
            (long.as_str(), "1 to 32 bytes"),
            ("9lives", "starting with a letter"),
            ("-scout", "starting with a letter"),
            ("Scout", "a-z"),
            ("sc_out", "a-z"),
            ("sc.out", "a-z"),
            ("surveyor", "already a configured role"),
        ];
        names.extend(REFUSED_NAMES.iter().map(|name| (*name, "are refused")));
        for (name, why) in names {
            let error = add(&live, &store, &shared, "admin", &new_role(name)).unwrap_err();
            assert!(error.contains(why), "{name:?}: {error}");
        }
        let error = add(
            &live,
            &store,
            &shared,
            "admin",
            &NewRole {
                charter: "# Scout\n\n## May decide later\n",
                ..new_role("scout")
            },
        )
        .unwrap_err();
        assert!(error.contains("## May decide"), "{error}");
        let error = add(
            &live,
            &store,
            &shared,
            "admin",
            &NewRole {
                model: "model-z",
                ..new_role("scout")
            },
        )
        .unwrap_err();
        assert!(error.contains("model \"model-z\""), "{error}");
        // A failed check of the whole config removes both files: a charter
        // over charter_max_bytes.
        let big = format!("{CHARTER}{}", "x".repeat(12_000));
        let error = add(
            &live,
            &store,
            &shared,
            "admin",
            &NewRole {
                charter: &big,
                ..new_role("scout")
            },
        )
        .unwrap_err();
        assert!(error.contains("charter_max_bytes"), "{error}");
        assert!(files(&path).is_empty(), "{:?}", files(&path));
        assert!(!live.get().role_names().contains(&"scout"));
        assert!(store.role_changes().unwrap().is_empty());
        assert!(store.config_reloads().unwrap().is_empty());
    }

    #[test]
    fn add_needs_a_cap_and_only_admin_adds_or_removes_whatever_enforce_says() {
        let charter = [
            "yard",
            "role",
            "add",
            "scout",
            "--charter",
            "c.md",
            "--model",
            "model-a",
        ];
        assert!(
            Cli::try_parse_from(charter).is_err(),
            "no --max-tokens-per-day"
        );
        let given = [&charter[..], &["--max-tokens-per-day", "5"]].concat();
        assert!(Cli::try_parse_from(given).is_ok());
        let dir = TempDir::new("roles-d", "admin");
        let live = live(&write(&dir, |text| text));
        let config = live.get();
        let store = store(&live);
        let commands = [
            Command::Role {
                command: RoleCommand::Add {
                    name: "scout".to_string(),
                    charter: "-".into(),
                    model: "model-a".to_string(),
                    max_tokens_per_day: 5,
                },
            },
            Command::Role {
                command: RoleCommand::Remove {
                    name: "scout".to_string(),
                },
            },
        ];
        for command in &commands {
            assert!(authz::always_applied(command));
            assert!(authz::authorize(&Actor::Admin, command, &store, &config).is_ok());
            for actor in [
                Actor::Owner,
                Actor::Identity("role:surveyor".to_string()),
                Actor::Identity("lane:t-1".to_string()),
                Actor::Identity("worker:lane-host".to_string()),
            ] {
                let refused = authz::authorize(&actor, command, &store, &config).unwrap_err();
                assert!(refused.0.contains("only admin"), "{actor:?}: {}", refused.0);
            }
        }
    }

    #[test]
    fn remove_moves_the_files_revokes_the_tokens_closes_the_topics_and_records_it() {
        let dir = TempDir::new("roles-d", "remove");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let shared = Shared::new(1);
        let clock = Arc::new(FakeClock::new(Timestamp(1_700_000_000_000)));
        add(
            &live,
            &store_on(&live, &clock),
            &shared,
            "admin",
            &new_role("scout"),
        )
        .unwrap();
        let store = store_on(&live, &clock);
        let token = token(&store, "scout");
        let config = live.get();
        let caller = actor::resolve(&store, &config, Some(&token), 4242, 0).unwrap();
        assert_eq!(caller.actor, Actor::Identity("role:scout".to_string()));
        // Queued, not running: no refusal. Only the alert is closed; the
        // plain conversation and the owner's Direct thread remain open.
        let plain = post(&store, "surveyor", "scout").unwrap();
        let direct = post(&store, "owner", "scout").unwrap();
        let alert = store
            .new_post(&NewPost {
                sender: "yardd".to_string(),
                addressee: Some("scout".to_string()),
                kind: PostKind::Alert,
                ticket: None,
                reply_to: None,
                body: "An alert needing attention".to_string(),
            })
            .unwrap()
            .id;
        let output = remove(&live, &store, &shared, "admin", "scout").unwrap();
        assert_eq!(files(&path), ["removed"]);
        let mut moved: Vec<String> = std::fs::read_dir(dir.join("roles.d/removed"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        moved.sort();
        assert_eq!(
            moved,
            ["scout-1700000000000.md", "scout-1700000000000.toml"]
        );
        assert!(!live.get().role_names().contains(&"scout"));
        let store = store_on(&live, &clock);
        // The revoked token is refused on its next use.
        let caller = actor::resolve(&store, &live.get(), Some(&token), 4242, 0).unwrap();
        assert_eq!(caller.actor, Actor::Uid(4242));
        // Its alert is resolved by yardd, saying why; the other threads stay open.
        let open = store.open_topics("scout").unwrap();
        assert!(open.iter().any(|topic| topic.root.id == plain));
        assert!(open.iter().any(|topic| topic.root.id == direct));
        assert!(!open.iter().any(|topic| topic.root.id == alert));
        let settled = store.settled_topics("scout").unwrap();
        assert_eq!(settled.len(), 1);
        assert_eq!(settled[0].root.id, alert);
        let last = settled[0].replies.last().unwrap();
        assert!(crate::store::resolves(last), "{last:?}");
        assert_eq!(
            (last.kind, last.sender.as_str()),
            (PostKind::Event, "yardd")
        );
        assert!(last.body.contains("scout was removed"), "{}", last.body);
        // A post to the removed name is refused, and so is a tag of it; a
        // post to a name that was never a role is not.
        let queued = store.activations(Some("scout"), None).unwrap().len();
        let refused = post(&store, "surveyor", "scout").unwrap_err().to_string();
        assert!(refused.contains("removed as a role"), "{refused}");
        let refused = tag(&store, "scout").unwrap_err().to_string();
        assert!(refused.contains("not a configured role"), "{refused}");
        assert!(post(&store, "surveyor", "lane-t-1").is_ok());
        assert_eq!(
            store.activations(Some("scout"), None).unwrap().len(),
            queued
        );
        let revoked = store.tokens_of("role:scout").unwrap()[0].id;
        assert_eq!(output.value["tokens_revoked"], serde_json::json!([revoked]));
        assert_eq!(
            store.role_changes().unwrap()[1],
            (
                "role.removed".to_string(),
                serde_json::json!({
                    "name": "scout",
                    "by": "admin",
                    "tokens_revoked": [revoked],
                    "topics_closed": [alert],
                })
            )
        );
    }

    #[test]
    fn remove_refuses_a_role_at_work_listing_what_holds_it() {
        let dir = TempDir::new("roles-d", "at-work");
        let path = write(&dir, |text| text);
        role_files(
            &path,
            "scout",
            &(table("scout") + "parks = [\"job_failed\"]\n"),
        );
        let live = live(&path);
        let shared = Shared::new(1);
        let store = store(&live);
        // A running activation.
        post(&store, "surveyor", "scout").unwrap();
        let jobs = FakeJobRunner::new();
        let [running] = crate::activations::tick(&store, &live.get(), &jobs)
            .unwrap()
            .try_into()
            .unwrap();
        // An open park it takes.
        let ticket = crate::store::testing::ticket(&store, "t", &[]).id;
        let payload = serde_json::json!({"step": "build", "reason": "job_failed"});
        store.append_event(ticket, "parked", &payload).unwrap();
        // An open commitment.
        let commitment = store
            .add_commitment("scout", &format!("ticket:{ticket}:merged"), "check it", 30)
            .unwrap()
            .id;
        let error = remove(&live, &store, &shared, "admin", "scout").unwrap_err();
        for held in [
            format!("activation {running} is running"),
            format!("open park of {ticket} (job_failed)"),
            format!("commitment C-{commitment}"),
        ] {
            assert!(error.contains(&held), "{held}: {error}");
        }
        assert_eq!(files(&path), ["scout.md", "scout.toml"]);
        assert!(live.get().role_names().contains(&"scout"));
        assert!(store.role_changes().unwrap().is_empty());
    }

    #[test]
    fn remove_refuses_a_role_in_the_config_file_and_one_the_config_names_elsewhere() {
        let dir = TempDir::new("roles-d", "remove-refused");
        let path = write(&dir, |text| {
            text.replacen(
                "[roles]\nauthority = ",
                "[roles]\nstandup_chair = \"scout\"\nauthority = ",
                1,
            ) + "\n[roles.lookout]\nmax_tokens_per_day = 5\n"
        });
        role_files(&path, "scout", &table("scout"));
        let live = live(&path);
        let store = store(&live);
        let shared = Shared::new(1);
        let error = remove(&live, &store, &shared, "admin", "lookout").unwrap_err();
        assert!(
            error.contains("move it to roles.d/lookout.toml first"),
            "{error}"
        );
        let error = remove(&live, &store, &shared, "admin", "nobody").unwrap_err();
        assert!(error.contains("no role named nobody"), "{error}");
        let before = live.get();
        let error = remove(&live, &store, &shared, "admin", "scout").unwrap_err();
        assert!(error.contains("standup_chair"), "{error}");
        assert!(Arc::ptr_eq(&before, &live.get()));
        assert_eq!(files(&path), ["removed", "scout.md", "scout.toml"]);
        assert!(
            std::fs::read_dir(dir.join("roles.d/removed"))
                .unwrap()
                .next()
                .is_none()
        );
        assert!(store.role_changes().unwrap().is_empty());
    }

    #[test]
    fn a_role_added_again_under_a_removed_name_has_its_lessons_in_its_next_brief() {
        let dir = TempDir::new("roles-d", "again");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let shared = Shared::new(1);
        add(&live, &store(&live), &shared, "admin", &new_role("scout")).unwrap();
        lesson(&store(&live), "scout", "the stale ones are labelled old");
        remove(&live, &store(&live), &shared, "admin", "scout").unwrap();
        add(&live, &store(&live), &shared, "admin", &new_role("scout")).unwrap();
        let brief = brief_of_a_post(&live, "scout");
        assert!(brief.contains("the stale ones are labelled old"), "{brief}");
    }

    #[test]
    fn adding_a_role_leaves_no_two_roles_with_one_name() {
        let dir = TempDir::new("roles-d", "names");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let shared = Shared::new(1);
        let name = |role: &str, name: &str| {
            let config = live.get();
            store(&live)
                .set_role_name(role, name, &config.role_names())
                .unwrap();
        };
        let names = || store(&live).role_names().unwrap();
        add(&live, &store(&live), &shared, "admin", &new_role("scout")).unwrap();
        name("scout", "Lantern");
        // Removed and added again, it has its name; not once another took it.
        remove(&live, &store(&live), &shared, "admin", "scout").unwrap();
        add(&live, &store(&live), &shared, "admin", &new_role("scout")).unwrap();
        assert_eq!(names()["scout"], "Lantern");
        remove(&live, &store(&live), &shared, "admin", "scout").unwrap();
        name("surveyor", "Lantern");
        add(&live, &store(&live), &shared, "admin", &new_role("scout")).unwrap();
        assert_eq!(names().len(), 1, "{:?}", names());
        assert_eq!(names()["surveyor"], "Lantern");
        // A role whose id is the name has it.
        remove(&live, &store(&live), &shared, "admin", "scout").unwrap();
        add(&live, &store(&live), &shared, "admin", &new_role("lantern")).unwrap();
        assert!(names().is_empty(), "{:?}", names());
    }

    #[test]
    fn a_start_with_a_role_added_by_hand_gives_it_its_id_back() {
        let dir = TempDir::new("roles-d", "names-start");
        let path = write(&dir, |text| text);
        let before = live(&path);
        store(&before)
            .set_role_name("surveyor", "Lantern", &before.get().role_names())
            .unwrap();
        role_files(&path, "lantern", &table("lantern"));
        let after = live(&path);
        crate::service::started(&after.get(), &store(&after), Vec::new()).unwrap();
        assert!(store(&after).role_names().unwrap().is_empty());
    }

    #[test]
    fn a_file_that_fails_to_fill_is_removed_and_one_that_was_there_is_kept() {
        let dir = TempDir::new("roles-d", "create");
        let made = dir.join("scout.md");
        let error = create_with(&made, |_| {
            Err(std::io::Error::other("no space left on device"))
        })
        .unwrap_err();
        assert!(error.contains("no space left"), "{error}");
        assert!(!made.exists());
        let theirs = dir.join("theirs.md");
        std::fs::write(&theirs, "kept").unwrap();
        create_with(&theirs, |_| Ok(())).unwrap_err();
        assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "kept");
    }

    #[test]
    fn add_that_cannot_record_takes_the_role_back_and_a_retry_adds_it() {
        let dir = TempDir::new("roles-d", "add-record");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let store = store(&live);
        let shared = Shared::new(1);
        fail_audit_of(&live, "role.added");
        let error = add(&live, &store, &shared, "admin", &new_role("scout")).unwrap_err();
        assert!(error.contains("recording role.added failed"), "{error}");
        assert!(files(&path).is_empty(), "{:?}", files(&path));
        assert!(!live.get().role_names().contains(&"scout"));
        mend_audit_of(&live, "role.added");
        add(&live, &store, &shared, "admin", &new_role("scout")).unwrap();
        assert!(live.get().role_names().contains(&"scout"));
        assert_eq!(store.role_changes().unwrap().len(), 1);
    }

    #[test]
    fn remove_that_cannot_record_takes_the_role_back_and_a_retry_removes_it() {
        let dir = TempDir::new("roles-d", "remove-record");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let store = store(&live);
        let shared = Shared::new(1);
        add(&live, &store, &shared, "admin", &new_role("scout")).unwrap();
        let topic = store
            .new_post(&NewPost {
                sender: "yardd".to_string(),
                addressee: Some("scout".to_string()),
                kind: PostKind::Alert,
                ticket: None,
                reply_to: None,
                body: "An alert needing attention".to_string(),
            })
            .unwrap()
            .id;
        fail_audit_of(&live, "role.removed");
        let error = remove(&live, &store, &shared, "admin", "scout").unwrap_err();
        assert!(error.contains("recording role.removed failed"), "{error}");
        assert_eq!(files(&path), ["removed", "scout.md", "scout.toml"]);
        assert!(live.get().role_names().contains(&"scout"));
        mend_audit_of(&live, "role.removed");
        // The first try's close was undone with its failed record.
        assert!(store.settled_topics("scout").unwrap().is_empty());
        let output = remove(&live, &store, &shared, "admin", "scout").unwrap();
        assert_eq!(output.value["topics_closed"], serde_json::json!([topic]));
        assert_eq!(store.settled_topics("scout").unwrap()[0].root.id, topic);
        assert!(!live.get().role_names().contains(&"scout"));
    }

    /// Work that starts after the check and before the reload still refuses
    /// the removal, and the role stays.
    #[test]
    fn remove_refuses_work_that_began_after_its_check() {
        let dir = TempDir::new("roles-d", "late-work");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let store = store(&live);
        let shared = Shared::new(1);
        add(&live, &store, &shared, "admin", &new_role("scout")).unwrap();
        let started = std::cell::Cell::new(0);
        let begin = || {
            // As a request opens it: with the role in force.
            let store = self::store(&live);
            post(&store, "surveyor", "scout").unwrap();
            let jobs = FakeJobRunner::new();
            let [id] = crate::activations::tick(&store, &live.get(), &jobs)
                .unwrap()
                .try_into()
                .unwrap();
            started.set(id);
        };
        let error = remove_with(&live, &store, &shared, "admin", "scout", &begin).unwrap_err();
        assert!(
            error.contains(&format!("activation {} is running", started.get())),
            "{error}"
        );
        assert_eq!(files(&path), ["removed", "scout.md", "scout.toml"]);
        assert!(live.get().role_names().contains(&"scout"));
        assert_eq!(store.role_changes().unwrap().len(), 1);
    }

    /// A request that checked the config from before the removal cannot
    /// write a park or a commitment for the role once the removal commits.
    #[test]
    fn a_park_or_commitment_for_a_role_removed_after_the_request_checked_is_refused() {
        let dir = TempDir::new("roles-d", "late-park");
        let path = write(&dir, |text| text);
        role_files(
            &path,
            "scout",
            &(table("scout") + "parks = [\"job_failed\"]\n"),
        );
        let live = live(&path);
        let shared = Shared::new(1);
        let store = store(&live);
        let ticket = crate::store::testing::ticket(&store, "t", &[]).id;
        // The request opens its store with the config from before the
        // removal: scout is a role and takes a job_failed park.
        let request = self::store(&live);
        assert_eq!(request.park_taker("job_failed", ticket).unwrap(), "scout");
        remove(&live, &store, &shared, "admin", "scout").unwrap();
        let payload = serde_json::json!({"step": "build", "reason": "job_failed"});
        let error = request
            .append_event(ticket, "parked", &payload)
            .unwrap_err()
            .to_string();
        assert!(error.contains("scout was removed as a role"), "{error}");
        let error = request
            .add_commitment("scout", &format!("ticket:{ticket}:merged"), "check it", 30)
            .unwrap_err()
            .to_string();
        assert!(error.contains("scout was removed as a role"), "{error}");
        assert!(store.parks().unwrap().is_empty());
        assert!(
            store
                .commitments(Some("scout"), &[CommitmentState::Open])
                .unwrap()
                .is_empty()
        );
    }

    /// A role set up with a `job_failed` park, a ticket parked with
    /// owner and a store a request opened with that config: the role is
    /// still in the request's config when the test takes it away.
    fn stale_request(name: &str) -> (Live, Store, Store, TicketId) {
        let dir = TempDir::new("roles-d", name);
        let path = write(&dir, |text| text);
        role_files(
            &path,
            "scout",
            &(table("scout") + "parks = [\"job_failed\"]\n"),
        );
        let live = live(&path);
        let store = store(&live);
        let ticket = crate::store::testing::ticket(&store, "t", &[]).id;
        let request = self::store(&live);
        let parked = serde_json::json!({"step": "build", "reason": "spec_gap"});
        assert_eq!(request.park_taker("spec_gap", ticket).unwrap(), "flywheel");
        request.append_event(ticket, "parked", &parked).unwrap();
        // Keep the directory for the test's length.
        std::mem::forget(dir);
        (live, store, request, ticket)
    }

    fn refused_for_scout(request: &Store, ticket: TicketId) {
        let payload = serde_json::json!({"step": "build", "reason": "job_failed"});
        let error = request
            .append_event(ticket, "parked", &payload)
            .unwrap_err()
            .to_string();
        assert!(error.contains("scout was removed as a role"), "{error}");
        let error = request
            .move_park(ticket, "scout", "admin", Some("to scout"), || Ok(()))
            .unwrap_err()
            .to_string();
        assert!(error.contains("scout was removed as a role"), "{error}");
        let trigger = format!("ticket:{ticket}:merged");
        let error = request
            .add_commitment("scout", &trigger, "check it", 30)
            .unwrap_err()
            .to_string();
        assert!(error.contains("scout was removed as a role"), "{error}");
        let error = request
            .add_repeating_commitment("scout", "every:1h", "look", 30, Some(1000))
            .unwrap_err()
            .to_string();
        assert!(error.contains("scout was removed as a role"), "{error}");
        // Nothing of the refused writes stayed.
        assert_eq!(request.parks().unwrap().len(), 1);
        assert_eq!(request.parks().unwrap()[0].taker, "flywheel");
        let open = [CommitmentState::Open];
        assert!(
            request
                .commitments(Some("scout"), &open)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_park_move_or_repeating_commitment_for_a_removed_role_is_refused_and_leaves_nothing() {
        let (live, store, request, ticket) = stale_request("late-move");
        remove(&live, &store, &Shared::new(1), "admin", "scout").unwrap();
        refused_for_scout(&request, ticket);
        // The owner is no configured role and still takes a park.
        request
            .move_park(
                ticket,
                crate::store::OWNER,
                "admin",
                Some("to the owner"),
                || Ok(()),
            )
            .unwrap();
    }

    /// `docs/design/settings.md` lets an admin edit `roles.d` and reload: a
    /// role taken away that way is refused as one `yard role remove` took.
    #[test]
    fn a_role_removed_by_editing_roles_d_and_reloading_is_refused_too() {
        let (live, store, request, ticket) = stale_request("late-edit");
        let dir = live
            .get()
            .source
            .clone()
            .unwrap()
            .parent()
            .unwrap()
            .join(ROLES_DIR);
        std::fs::remove_file(dir.join("scout.toml")).unwrap();
        crate::service::reload::reload(&live, &store, &Shared::new(1), "admin").unwrap();
        assert!(!live.get().role_names().contains(&"scout"));
        refused_for_scout(&request, ticket);
        // The owner's exemption still applies after a reload.
        request
            .move_park(
                ticket,
                crate::store::OWNER,
                "admin",
                Some("to the owner"),
                || Ok(()),
            )
            .unwrap();

        // A yardd-requested close can finish after the same reload, and a
        // genuine save failure must park for a person or role, not yardd.
        let request = self::store(&live);
        let closing = crate::store::testing::ticket(&request, "split parent", &[]).id;
        request
            .request_close(
                closing,
                "close.requested",
                &serde_json::json!({"by": "yardd", "reason": "split"}),
            )
            .unwrap();
        let code_host = crate::ports::github::fake::FakeCodeHost::new();
        let git = crate::ports::git::fake::FakeGit::new();
        let jobs = FakeJobRunner::new();
        let dir = TempDir::new("roles-d", "close-reload");
        let conductor = crate::conductor::Conductor {
            store: &request,
            code_host: &code_host,
            jobs: &jobs,
            git: &git,
            holder: "lane-a".into(),
            host: "test-host".into(),
            passes: dir.join("passes"),
            repo: "example/widgets".into(),
            config: Arc::new(crate::conductor::settings::testing::config_leased(
                "example/widgets",
                std::time::Duration::from_secs(600),
            )),
            fresh: None,
            hosts: None,
            others: None,
            retake: None,
            told_main_red: Default::default(),
        };
        assert!(matches!(
            conductor.run(closing).unwrap().outcome,
            crate::conductor::Outcome::Done
        ));
        assert_eq!(
            request.ticket(closing).unwrap().state,
            crate::store::TicketState::Closed
        );
        assert!(
            request
                .events(closing)
                .unwrap()
                .iter()
                .all(|row| row.name != "parked")
        );

        let failing = crate::store::testing::ticket(&request, "save failure", &[]).id;
        use crate::ports::git::Git;
        git.worktree("example/widgets", failing).unwrap();
        request
            .request_close(
                failing,
                "close.requested",
                &serde_json::json!({"by": "yardd", "reason": "split"}),
            )
            .unwrap();
        git.fail_next_save();
        assert!(matches!(
            conductor.run(failing).unwrap().outcome,
            crate::conductor::Outcome::Park(_)
        ));
        let rows = request.events(failing).unwrap();
        let park = rows.iter().find(|row| row.name == "parked").unwrap();
        assert_eq!(park.payload["reason"], "job_failed");
        assert_ne!(park.payload["for"], "yardd");
        assert!(git.has_worktree(failing));
        request
            .request_close(
                failing,
                "close.requested",
                &serde_json::json!({"by": "yardd", "reason": "split"}),
            )
            .unwrap();
        assert!(matches!(
            conductor.run(failing).unwrap().outcome,
            crate::conductor::Outcome::Done
        ));
        assert_eq!(
            request.ticket(failing).unwrap().state,
            crate::store::TicketState::Closed
        );
    }

    /// A role `yard role remove` took away and an admin put back by hand,
    /// then reloaded, is a configured role again: no `role.added` is
    /// written, so the last CLI event must not decide.
    #[test]
    fn a_role_restored_by_hand_and_reloaded_takes_parks_and_commitments_again() {
        let (live, store, _, ticket) = stale_request("restored");
        let shared = Shared::new(1);
        remove(&live, &store, &shared, "admin", "scout").unwrap();
        let dir = live
            .get()
            .source
            .clone()
            .unwrap()
            .parent()
            .unwrap()
            .join(ROLES_DIR);
        for entry in std::fs::read_dir(dir.join(REMOVED_DIR)).unwrap() {
            let from = entry.unwrap().path();
            let name = from.file_name().unwrap().to_str().unwrap().to_string();
            let (stem, ext) = name.rsplit_once('.').unwrap();
            let stem = stem.rsplit_once('-').unwrap().0;
            std::fs::rename(&from, dir.join(format!("{stem}.{ext}"))).unwrap();
        }
        crate::service::reload::reload(&live, &store, &shared, "admin").unwrap();
        assert!(live.get().role_names().contains(&"scout"));
        let fresh = self::store(&live);
        let trigger = format!("ticket:{ticket}:merged");
        fresh
            .add_commitment("scout", &trigger, "check it", 30)
            .unwrap();
        fresh
            .move_park(ticket, "scout", "admin", Some("to scout"), || Ok(()))
            .unwrap();
        assert_eq!(fresh.parks().unwrap()[0].taker, "scout");
    }

    #[test]
    fn removal_check_and_writes_hold_the_write_lock_against_other_requests() {
        let dir = TempDir::new("roles-d", "write-lock");
        let path = write(&dir, |text| text);
        let live = live(&path);
        let store = store(&live);
        let other = rusqlite::Connection::open(&live.get().database).unwrap();
        other.busy_timeout(std::time::Duration::ZERO).unwrap();
        let blocked = store
            .atomically(|| {
                // Where the final check runs: a commitment insert from another
                // request cannot land between it and the revoking.
                Ok::<_, crate::store::StoreError>(
                    other.execute_batch("BEGIN IMMEDIATE; ROLLBACK;").is_err(),
                )
            })
            .unwrap();
        assert!(blocked);
        other.execute_batch("BEGIN IMMEDIATE; ROLLBACK;").unwrap();
    }
}
