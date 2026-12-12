//! `yard role add` and `yard role remove` (`docs/design/roles.md`,
//! "Amendment 2026-12-09: adding and removing a role"): a role's table and
//! charter are two files in `roles.d` beside the config file, written or
//! moved aside and put in force by a reload, with no restart.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::json;

use super::Shared;
use crate::cli::Output;
use crate::config::{Live, Model, ROLES_DIR};
use crate::store::{CommitmentState, Revoke, Store, YARDD};

/// The longest name `yard role add` takes, in bytes.
pub const NAME_MAX_BYTES: usize = 32;

/// Names `yard role add` refuses whatever the config holds: the owner,
/// `yardd`'s own, the addressee of all, and the kinds of identity that are
/// not roles.
pub const REFUSED_NAMES: [&str; 7] = [
    crate::store::OWNER,
    "admin",
    "yardd",
    "all",
    "lane",
    "worker",
    "review",
];

/// The heading a new role's charter must hold: the part the owner decides
/// (section 1).
pub const MAY_DECIDE: &str = "## May decide";

/// The directory under `roles.d` a removed role's files move to.
pub const REMOVED_DIR: &str = "removed";

/// One add or remove at a time: each reads the files the last one wrote.
static CHANGING: Mutex<()> = Mutex::new(());

/// What `yard role add` was given.
#[derive(Debug, Clone)]
pub struct NewRole<'a> {
    pub name: &'a str,
    /// The charter's text, sent by the client.
    pub charter: &'a str,
    pub model: &'a str,
    pub max_tokens_per_day: u64,
}

/// Why `name` cannot be a new role's, or `None` when it can, under the
/// roles `taken` already names.
pub fn name_refusal(name: &str, taken: &[&str]) -> Option<String> {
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

/// Whether `charter` holds the `## May decide` section's heading.
pub fn has_may_decide(charter: &str) -> bool {
    charter.lines().any(|line| line.trim_end() == MAY_DECIDE)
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
    let failed = |error: std::io::Error| format!("{}: {error}", path.display());
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(failed)?;
    file.set_permissions(std::fs::Permissions::from_mode(0o640))
        .map_err(failed)?;
    file.write_all(text.as_bytes()).map_err(failed)
}

/// `yard role add`: write the role's two files, check the whole config with
/// them and put it in force as `yard config reload` does, then append
/// `role.added`. Refused, leaving no file, for a name, charter, model or
/// config that does not hold. Issues no token.
pub fn add(
    live: &Live,
    store: &Store,
    shared: &Shared,
    by: &str,
    new: &NewRole<'_>,
) -> Result<Output, String> {
    let _one = CHANGING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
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
    let changed = match super::reload::reload(live, store, shared, by) {
        Ok(changed) => changed,
        Err(why) => {
            let _ = std::fs::remove_file(&table);
            let _ = std::fs::remove_file(&charter);
            return Err(why);
        }
    };
    store
        .record_role_added(name, by)
        .map_err(|error| error.to_string())?;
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
pub fn remove(
    live: &Live,
    store: &Store,
    shared: &Shared,
    by: &str,
    name: &str,
) -> Result<Output, String> {
    let _one = CHANGING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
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
    let held = holds(store, name)?;
    if !held.is_empty() {
        return Err(format!("{name} is still at work: {}", held.join("; ")));
    }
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
    if let Err(why) = super::reload::reload(live, store, shared, by) {
        move_back(&moves);
        return Err(why);
    }
    let error = |error: crate::store::StoreError| error.to_string();
    let identity = format!("role:{name}");
    let tokens: Vec<i64> = store
        .revoke_tokens(&Revoke::Identity(&identity), by)
        .map_err(error)?
        .into_iter()
        .map(|token| token.id)
        .collect();
    let why = format!("{name} was removed as a role (yard role remove)");
    let mut closed = Vec::new();
    let mut notes = Vec::new();
    for topic in store.open_topics(name).map_err(error)? {
        if topic.root.addressee != name {
            continue;
        }
        match store.close_topic(topic.root.id, YARDD, Some(&why)) {
            Ok(_) => closed.push(topic.root.id),
            Err(error) => notes.push(format!("topic {} is still open: {error}", topic.root.id)),
        }
    }
    store
        .record_role_removed(name, by, &tokens, &closed)
        .map_err(error)?;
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
        notes,
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use super::*;
    use crate::cli::{Cli, Command, RoleCommand};
    use crate::config::Config;
    use crate::ports::clock::{Clock, SystemClock};
    use crate::ports::job_runner::fake::FakeJobRunner;
    use crate::service::actor::{self, Actor};
    use crate::service::authz;
    use crate::service::reload::tests::{live, write};
    use crate::store::{LessonKind, NewLesson, NewPost, NewToken, PostKind};
    use crate::testing::TempDir;

    const CHARTER: &str = "# Scout\n\nScout the repos for stale tickets.\n\n## May decide\n\nWhich ticket to look at first.\n";

    fn clock() -> Arc<dyn Clock> {
        Arc::new(SystemClock)
    }

    fn store(live: &Live) -> Store {
        Store::open_configured(&live.get(), clock()).unwrap()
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
            kind: PostKind::Note,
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
            kind: PostKind::Note,
            ticket: None,
            reply_to: None,
            body: "have a look too".to_string(),
        };
        store.write_post(
            &new,
            &[role.to_string()],
            &[],
            None,
            (None, None),
            None,
            false,
        )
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
        let path = write(&dir, |text| text);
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
        let in_file = write(&other, |text| text + "\n[roles.scout]\n" + &table("scout"));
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
        let path = write(&dir, |text| {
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
        let path = write(&dir, |text| {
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
        write(&dir, |text| text);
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
        let tokens = store.audit_rows().unwrap();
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
            after
                .iter()
                .all(|(_, action, _)| !action.starts_with("token.")),
            "{after:?}"
        );
        assert!(store.tokens_of("role:scout").unwrap().is_empty());
        assert_eq!(tokens.len() + 2, after.len(), "{after:?}");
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
        add(&live, &store(&live), &shared, "admin", &new_role("scout")).unwrap();
        let store = store(&live);
        let token = token(&store, "scout");
        let config = live.get();
        let caller = actor::resolve(&store, &config, Some(&token), 4242, 0).unwrap();
        assert_eq!(caller.actor, Actor::Identity("role:scout".to_string()));
        // Queued, not running: no refusal.
        let topic = post(&store, "surveyor", "scout").unwrap();
        let output = remove(&live, &store, &shared, "admin", "scout").unwrap();
        assert_eq!(files(&path), ["removed"]);
        let ms = store.now().0;
        let mut moved: Vec<String> = std::fs::read_dir(dir.join("roles.d/removed"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        moved.sort();
        assert_eq!(moved.len(), 2, "{moved:?}");
        let stamp: i64 = moved[0]
            .strip_prefix("scout-")
            .and_then(|rest| rest.strip_suffix(".md"))
            .unwrap()
            .parse()
            .unwrap();
        assert!(stamp <= ms);
        assert_eq!(moved[1], format!("scout-{stamp}.toml"));
        assert!(!live.get().role_names().contains(&"scout"));
        let store = super::tests::store(&live);
        // The revoked token is refused on its next use.
        let caller = actor::resolve(&store, &live.get(), Some(&token), 4242, 0).unwrap();
        assert_eq!(caller.actor, Actor::Uid(4242));
        // Its topic is closed by yardd, saying why.
        let closed = store.closed_topics("scout").unwrap();
        assert_eq!(closed[0].root.id, topic);
        let last = closed[0].replies.last().unwrap();
        assert_eq!(
            (last.kind, last.sender.as_str()),
            (PostKind::Closed, "yardd")
        );
        assert!(last.body.contains("scout was removed"), "{}", last.body);
        // A post to the name is as one to any name that is no role: a tag
        // of it is refused, and a note to it starts nothing.
        let refused = tag(&store, "scout").unwrap_err().to_string();
        assert!(refused.contains("not a configured role"), "{refused}");
        let queued = store.activations(Some("scout"), None).unwrap().len();
        post(&store, "surveyor", "scout").unwrap();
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
                    "topics_closed": [topic],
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
            text + "\n[roles]\nstandup_chair = \"scout\"\n\n[roles.lookout]\nmax_tokens_per_day = 5\n"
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
}
