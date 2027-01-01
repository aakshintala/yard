//! Opt-in target-machine account and protected policy checks (role-machines
//! section 4). The trusted service chooses a role and policy digest, never a
//! socket or policy path. Installation belongs to the administrator.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::ports::job_runner::JobKind;
use crate::ports::job_runner::live::{Order, PolicyFiles};
use crate::ports::job_runner::role::SLOT_GUARDS;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TargetAccount {
    pub(crate) name: String,
    pub(crate) account: String,
    pub(crate) home: PathBuf,
    pub(crate) policy: PathBuf,
    /// Owner homes, keys and other-role homes: actual reads must fail.
    pub(crate) protected: Vec<PathBuf>,
    /// The command that checks a harness's tool here (role-machines.md
    /// section 7). It is run with the tool's name, `--program` and the
    /// program added. Empty: none is set, and yardd holds the role.
    #[serde(default)]
    pub(crate) activation_check: Vec<String>,
    /// The uid that owns the policy in a test, which cannot make it root's;
    /// the folder `policy` is then as far up as the check goes.
    #[cfg(test)]
    #[serde(skip)]
    pub(crate) policy_owner: Option<u32>,
}

impl TargetAccount {
    /// This socket is not a lane runner. Non-launch calls carry only keys in
    /// this account's private job namespace, never a caller-chosen path.
    pub(crate) fn call(&self, message: &crate::worker::protocol::Message) -> Result<(), String> {
        use crate::worker::protocol::{CacheCall, Message};
        let key = match message {
            Message::OpenRoleRelay { route, .. } => Some(&route.key),
            Message::ScrubHandoff { key, .. }
            | Message::RoleInventory { key, .. }
            | Message::RoleLaunch { key, .. }
            | Message::Find { key, .. }
            | Message::Result { key, .. }
            | Message::Tokens { key, .. }
            | Message::Session { key, .. }
            | Message::HubAnswers { key, .. }
            | Message::StopSession { key, .. }
            | Message::Fetch { key, .. }
            | Message::Cancel { key, .. }
            | Message::Events { key, .. } => Some(key),
            Message::Build { .. }
            | Message::Tool { .. }
            | Message::ToolCheck { .. }
            | Message::Jobs { .. }
            | Message::Cache {
                call: CacheCall::Guards,
                ..
            } => None,
            _ => return Err("target role runner refuses lane, git and unscoped calls".into()),
        };
        if let Some(key) = key {
            crate::ports::job_runner::live::check_key(key).map_err(|e| e.to_string())?;
            if crate::values::job_key::key_ticket(key) != Some("t-0")
                || !matches!(
                    crate::values::job_key::key_kind(key),
                    Some(JobKind::Activation | JobKind::Helper)
                )
            {
                return Err("target role runner refuses a lane job key".into());
            }
        }
        Ok(())
    }

    /// Prepare this account before any CLI threads start. OS lookups and
    /// process environment access stay at this boundary; the checks below
    /// also run against scratch files and an isolated environment in tests.
    pub(crate) fn startup(
        &self,
        config: &crate::worker::WorkerConfig,
        file: &Path,
    ) -> Result<(), String> {
        self.startup_with(
            config,
            file,
            protected,
            crate::accounts::user(&self.account).map(|(uid, _)| uid),
            &mut ProcessEnvironment,
        )
    }

    fn startup_with(
        &self,
        config: &crate::worker::WorkerConfig,
        file: &Path,
        check: impl Fn(&Path, bool) -> Result<(), String>,
        uid: Option<u32>,
        env: &mut impl Environment,
    ) -> Result<(), String> {
        self.setup(config, file, check, uid)?;
        for name in env.names() {
            env.remove(&name);
        }
        env.set(OsStr::new("HOME"), self.home.as_os_str());
        env.set(OsStr::new("PATH"), OsStr::new(&config.path));
        Ok(())
    }

    fn setup(
        &self,
        config: &crate::worker::WorkerConfig,
        file: &Path,
        check: impl Fn(&Path, bool) -> Result<(), String>,
        uid: Option<u32>,
    ) -> Result<(), String> {
        check(file, false)?;
        let uid = uid.ok_or("missing target account")?;
        for path in [
            &config.state,
            &config.check_tmp,
            &config.clones,
            &config.worktrees,
            &self.home.join("session"),
        ] {
            if path.parent() != Some(self.home.as_path()) {
                return Err(
                    "target writable directories must be directly inside its private home".into(),
                );
            }
            let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
            if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o777 != 0o700 {
                return Err(
                    "target writable directories must be private and account-owned (0700)".into(),
                );
            }
        }
        Ok(())
    }

    pub(super) fn rebase(&mut self, base: &Path) {
        self.home = base.join(&self.home);
        self.policy = base.join(&self.policy);
        for path in &mut self.protected {
            *path = base.join(&*path);
        }
    }

    pub(super) fn unconfined(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.account != format!("yard-role-{}", self.name) {
            errors.push("target role and account do not match".into());
        }
        if let Err(error) = crate::accounts::dedicated_role(&self.account, &self.home) {
            errors.push(error);
        }
        if self.protected.is_empty() {
            errors.push("target needs protected owner and other-role read probes".into());
        }
        for path in &self.protected {
            if !matches!(fs::File::open(path), Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied)
            {
                errors.push(format!("protected read was not denied: {}", path.display()));
            }
        }
        if let Err(error) = protected(&self.policy, true) {
            errors.push(error);
        }
        errors
    }

    /// The order to launch: the installed policy, and `state`, this runner's
    /// state folder, as where the session's slot guards record themselves.
    pub(crate) fn order(
        &self,
        role: &str,
        digest: &str,
        order: &Order,
        state: &Path,
    ) -> Result<Order, String> {
        #[cfg(test)]
        if let Some(owner) = self.policy_owner {
            return self.order_with(role, digest, order, state, |path, directory| {
                protected_by(path, directory, owner, &self.policy)
            });
        }
        self.order_with(role, digest, order, state, protected)
    }

    fn order_with(
        &self,
        role: &str,
        digest: &str,
        order: &Order,
        state: &Path,
        check: impl Fn(&Path, bool) -> Result<(), String>,
    ) -> Result<Order, String> {
        if role != self.name {
            return Err("target runner refuses another role".into());
        }
        if order.ticket.is_some()
            || order.check.is_some()
            || order.review.is_some()
            || order.edit
            || !matches!(order.kind, JobKind::Activation | JobKind::Helper)
        {
            return Err("target role runner refuses lane jobs".into());
        }
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err("invalid target policy digest".into());
        }
        // Every component is root-owned and unwritable by a role, so a role
        // cannot replace a checked file or its parent before the harness reads it.
        let dir = self.policy.join(digest);
        check(&dir, true)?;
        let settings = dir.join("settings.json");
        let system = dir.join("system.md");
        check(&settings, false)?;
        check(&system, false)?;
        let settings_bytes = fs::read(&settings).map_err(|e| e.to_string())?;
        let system_bytes = fs::read(&system).map_err(|e| e.to_string())?;
        if policy_digest(&settings_bytes, &system_bytes) != digest {
            return Err("installed target policy digest does not match the order".into());
        }
        // Ignore all client-supplied policy paths and inline policy. Only the
        // administrator-installed bundle may supply settings and fixed brief.
        let mut order = order.clone();
        order.policy = Some(PolicyFiles {
            settings: Some(settings),
            system: Some(system),
        });
        order.auto_mode_settings = None;
        order.system = None;
        order.env.retain(|(name, _)| name != SLOT_GUARDS);
        let state = state.display().to_string();
        order.env.push((SLOT_GUARDS.to_string(), state));
        Ok(order)
    }
}

/// SHA-256 of two length-prefixed byte strings, settings then fixed brief.
/// Shared wire contract with deploy/provision-role.py, not JSON reserialization.
fn policy_digest(settings: &[u8], system: &[u8]) -> String {
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    for bytes in [settings, system] {
        hash.update(&(bytes.len() as u64).to_be_bytes());
        hash.update(bytes);
    }
    hash.finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Only the CLI uses the real environment, before starting threads. Tests
/// supply a private map so no parallel test can inherit or lose a credential.
trait Environment {
    fn names(&self) -> Vec<OsString>;
    fn remove(&mut self, name: &OsStr);
    fn set(&mut self, name: &OsStr, value: &OsStr);
}

struct ProcessEnvironment;

impl Environment for ProcessEnvironment {
    fn names(&self) -> Vec<OsString> {
        std::env::vars_os().map(|(name, _)| name).collect()
    }

    fn remove(&mut self, name: &OsStr) {
        // SAFETY: target startup is called by the CLI before any threads start.
        unsafe { std::env::remove_var(name) };
    }

    fn set(&mut self, name: &OsStr, value: &OsStr) {
        // SAFETY: as above; values come from the protected account mapping.
        unsafe { std::env::set_var(name, value) };
    }
}

fn protected(path: &Path, directory: bool) -> Result<(), String> {
    protected_by(path, directory, 0, Path::new("/"))
}

/// The production boundary always checks root ownership through `/`. Tests
/// substitute only the trusted uid/root, retaining real modes, symlinks,
/// ancestors and file reads without needing a root-owned scratch directory.
fn protected_by(path: &Path, directory: bool, owner: u32, root: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("target policy location must be absolute".into());
    }
    if !path.starts_with(root) {
        return Err("target policy is outside the trusted root".into());
    }
    for (i, part) in path.ancestors().enumerate() {
        let meta = fs::symlink_metadata(part).map_err(|e| format!("protected policy: {e}"))?;
        if meta.uid() != owner
            || meta.mode() & 0o022 != 0
            || meta.file_type().is_symlink()
            || (i == 0 && meta.is_dir() != directory)
            || (i > 0 && !meta.is_dir())
        {
            return Err(
                "target policy and its parents must be root-owned, non-writable and not symlinks"
                    .into(),
            );
        }
        if part == root {
            return Ok(());
        }
    }
    Err("target policy is outside the trusted root".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::os::unix::fs::{PermissionsExt, symlink};

    const DIGEST: &str = "c411e8024178806693adfbb904083d854ee6fdff1bd412919f6a6b24527781ab";

    struct Fixture {
        root: crate::testing::TempDir,
        target: TargetAccount,
        config: crate::worker::WorkerConfig,
        file: PathBuf,
        order: Order,
        uid: u32,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let root = crate::testing::TempDir::new("target-boundary", name);
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
            let home = root.join("home");
            fs::create_dir(&home).unwrap();
            fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
            for name in ["jobs", "tmp", "clones", "worktrees", "session"] {
                let dir = home.join(name);
                fs::create_dir(&dir).unwrap();
                fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
            }
            let policy = root.join("policy");
            let bundle = policy.join(DIGEST);
            fs::create_dir_all(&bundle).unwrap();
            for dir in [&policy, &bundle] {
                fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
            }
            for (name, bytes) in [
                ("settings.json", b"{}".as_slice()),
                ("system.md", b"charter".as_slice()),
            ] {
                fs::write(bundle.join(name), bytes).unwrap();
                fs::set_permissions(bundle.join(name), fs::Permissions::from_mode(0o444)).unwrap();
            }
            let file = root.join("role.toml");
            fs::write(&file, "protected config").unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
            let config = serde_json::from_value(serde_json::json!({
                "yardd": "127.0.0.1:1", "host": "role:alpha", "token_file": root.join("worker.token"),
                "yard": "/not-a-harness", "state": home.join("jobs"), "check_tmp": home.join("tmp"),
                "clones": home.join("clones"), "worktrees": home.join("worktrees"),
                "path": "/approved/tools", "runner": root.join("runner.sock")
            })).unwrap();
            let order = serde_json::from_value(serde_json::json!({
                "kind": "activation", "worktree": "", "findings": [],
                "policy": {"settings": "client-settings.json", "system": "client-system.md"},
                "auto_mode_settings": "client settings", "system": "client brief"
            }))
            .unwrap();
            let uid = fs::metadata(&home).unwrap().uid();
            Self {
                target: TargetAccount {
                    name: "alpha".into(),
                    account: "yard-role-alpha".into(),
                    home,
                    policy,
                    protected: vec![],
                    activation_check: Vec::new(),
                    policy_owner: None,
                },
                root,
                config,
                file,
                order,
                uid,
            }
        }

        fn check(&self, path: &Path, directory: bool) -> Result<(), String> {
            protected_by(path, directory, self.uid, &self.root)
        }

        fn order(&self, order: &Order) -> Result<Order, String> {
            self.target
                .order_with("alpha", DIGEST, order, &self.config.state, |p, d| {
                    self.check(p, d)
                })
        }

        fn startup(
            &self,
            config: &crate::worker::WorkerConfig,
            uid: Option<u32>,
            env: &mut impl Environment,
        ) -> Result<(), String> {
            self.target
                .startup_with(config, &self.file, |p, d| self.check(p, d), uid, env)
        }
    }

    #[derive(Default, Clone, PartialEq, Eq, Debug)]
    struct LoginEnvironment(BTreeMap<OsString, OsString>);

    impl Environment for LoginEnvironment {
        fn names(&self) -> Vec<OsString> {
            self.0.keys().cloned().collect()
        }
        fn remove(&mut self, name: &OsStr) {
            self.0.remove(name);
        }
        fn set(&mut self, name: &OsStr, value: &OsStr) {
            self.0.insert(name.into(), value.into());
        }
    }

    #[test]
    fn installed_policy_digest_matches_the_provisioner_wire_example() {
        let f = Fixture::new("bundle");
        for kind in [JobKind::Activation, JobKind::Helper] {
            let mut input = f.order.clone();
            input.kind = kind;
            // A caller's own value is replaced: the role's guards record where
            // its runner lists them, or every `yard slot run` is refused.
            input.env = vec![("YARD_SLOT_GUARDS".into(), "caller-chosen".into())];
            let mut expected = input.clone();
            expected.policy = Some(PolicyFiles {
                settings: Some(f.target.policy.join(DIGEST).join("settings.json")),
                system: Some(f.target.policy.join(DIGEST).join("system.md")),
            });
            expected.auto_mode_settings = None;
            expected.system = None;
            let state = f.target.home.join("jobs").display().to_string();
            expected.env = vec![("YARD_SLOT_GUARDS".into(), state)];
            assert_eq!(f.order(&input).unwrap(), expected);
        }
        for (name, original) in [("settings.json", "{}"), ("system.md", "charter")] {
            let path = f.target.policy.join(DIGEST).join(name);
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            fs::write(&path, "tampered").unwrap();
            assert_eq!(
                f.order(&f.order).unwrap_err(),
                "installed target policy digest does not match the order"
            );
            fs::write(&path, original).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
        }
    }

    #[test]
    fn target_policy_files_and_parents_must_be_protected() {
        let f = Fixture::new("policy-protection");
        let bundle = f.target.policy.join(DIGEST);
        for path in [
            bundle.join("settings.json"),
            bundle.join("system.md"),
            bundle.clone(),
            f.target.policy.clone(),
            f.root.to_path_buf(),
        ] {
            let mode = fs::metadata(&path).unwrap().mode() & 0o777;
            for writable in [0o020, 0o002] {
                fs::set_permissions(&path, fs::Permissions::from_mode(mode | writable)).unwrap();
                assert!(
                    f.order(&f.order).unwrap_err().contains("non-writable"),
                    "{}",
                    path.display()
                );
                fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            }
            let saved = path.with_extension("saved");
            // The root is the fixture's lifetime guard; test links on policy
            // files/directories, and its mode/owner separately above/below.
            if path != f.root.path() {
                fs::rename(&path, &saved).unwrap();
                symlink(&saved, &path).unwrap();
                assert!(f.order(&f.order).unwrap_err().contains("not symlinks"));
                fs::remove_file(&path).unwrap();
                fs::rename(saved, &path).unwrap();
            }
        }
        assert!(
            f.target
                .order_with("alpha", DIGEST, &f.order, &f.config.state, |p, d| {
                    protected_by(p, d, f.uid.wrapping_add(1), &f.root)
                })
                .unwrap_err()
                .contains("root-owned")
        );
        assert!(f.order(&f.order).is_ok());
    }

    #[test]
    fn target_order_refuses_lane_shape_even_on_role_key() {
        let f = Fixture::new("lane-orders");
        for (field, value) in [
            ("ticket", serde_json::json!("t-1")),
            ("edit", serde_json::json!(true)),
            ("kind", serde_json::json!("build")),
            (
                "check",
                serde_json::json!({"check": "true", "base_branch": "main", "check_timeout_ms": 1000, "check_env": []}),
            ),
            (
                "review",
                serde_json::json!({"repo": "sample/repo", "commit": "1234567890123456789012345678901234567890", "base_branch": "main"}),
            ),
        ] {
            let mut input = serde_json::to_value(&f.order).unwrap();
            input[field] = value;
            let input: Order = serde_json::from_value(input).unwrap();
            assert_eq!(
                f.order(&input).unwrap_err(),
                "target role runner refuses lane jobs",
                "{field}"
            );
        }
    }

    #[test]
    fn target_startup_checks_private_paths_and_clears_login_environment() {
        let f = Fixture::new("startup");
        let inherited = LoginEnvironment(
            [
                ("HOME", "owner-home"),
                ("PATH", "owner-tools"),
                ("SSH_AUTH_SOCK", "owner-agent"),
                ("CLAUDE_CONFIG_DIR", "owner-login"),
                ("DBUS_SESSION_BUS_ADDRESS", "owner-desktop"),
                ("YARD_TOKEN", "worker-token"),
                ("UNRECOGNIZED_CONNECTOR", "owner-connector"),
            ]
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect(),
        );
        let mut env = inherited.clone();
        f.startup(&f.config, Some(f.uid), &mut env).unwrap();
        assert_eq!(
            env,
            LoginEnvironment(
                [
                    (
                        OsString::from("HOME"),
                        f.target.home.clone().into_os_string()
                    ),
                    (OsString::from("PATH"), OsString::from("/approved/tools")),
                ]
                .into_iter()
                .collect()
            )
        );
        for path in [
            &f.config.state,
            &f.config.check_tmp,
            &f.config.clones,
            &f.config.worktrees,
            &f.target.home.join("session"),
        ] {
            for mode in [0o750, 0o707] {
                fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
                let mut env = inherited.clone();
                assert!(
                    f.startup(&f.config, Some(f.uid), &mut env)
                        .unwrap_err()
                        .contains("private and account-owned")
                );
                assert_eq!(env, inherited);
            }
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
            let saved = path.with_extension("saved");
            fs::rename(path, &saved).unwrap();
            symlink(&saved, path).unwrap();
            assert!(
                f.startup(&f.config, Some(f.uid), &mut env)
                    .unwrap_err()
                    .contains("private and account-owned")
            );
            fs::remove_file(path).unwrap();
            fs::rename(saved, path).unwrap();
        }
        assert_eq!(
            f.startup(&f.config, None, &mut env).unwrap_err(),
            "missing target account"
        );
        assert!(
            f.startup(&f.config, Some(f.uid.wrapping_add(1)), &mut env)
                .unwrap_err()
                .contains("private and account-owned")
        );
        let mut outside = f.config.clone();
        outside.state = f.root.join("outside-home");
        assert!(
            f.startup(&outside, Some(f.uid), &mut env)
                .unwrap_err()
                .contains("directly inside")
        );
        fs::set_permissions(&f.file, fs::Permissions::from_mode(0o666)).unwrap();
        assert!(
            f.startup(&f.config, Some(f.uid), &mut env)
                .unwrap_err()
                .contains("non-writable")
        );
    }

    #[test]
    fn target_unconfined_reports_account_and_protected_read_failures() {
        let mut f = Fixture::new("unconfined");
        f.target.account = "invalid\0account".into();
        let errors = f.target.unconfined();
        for expected in [
            "target role and account do not match",
            "role account does not exist",
            "target needs protected owner and other-role read probes",
        ] {
            assert!(errors.iter().any(|e| e == expected), "{errors:?}");
        }
        f.target.protected = vec![f.file.clone(), f.root.join("absent")];
        fs::set_permissions(&f.target.policy, fs::Permissions::from_mode(0o777)).unwrap();
        let errors = f.target.unconfined();
        for path in &f.target.protected {
            assert!(
                errors.contains(&format!(
                    "protected read was not denied: {}",
                    path.display()
                )),
                "{errors:?}"
            );
        }
        assert!(
            errors
                .iter()
                .any(|e| e.starts_with("protected policy:") || e.contains("root-owned")),
            "{errors:?}"
        );
    }
}
