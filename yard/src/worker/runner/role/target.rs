//! Opt-in target-machine account and protected policy checks (role-machines
//! section 4). The trusted service chooses a role and policy digest, never a
//! socket or policy path. Installation belongs to the administrator.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::ports::job_runner::JobKind;
use crate::ports::job_runner::live::{Order, PolicyFiles};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TargetAccount {
    pub(crate) name: String,
    pub(crate) account: String,
    pub(crate) home: PathBuf,
    pub(crate) policy: PathBuf,
    /// Owner homes, keys and other-role homes: actual reads must fail.
    pub(crate) protected: Vec<PathBuf>,
}

impl TargetAccount {
    /// This socket is not a lane runner. Non-launch calls carry only keys in
    /// this account's private job namespace, never a caller-chosen path.
    pub(crate) fn call(&self, message: &crate::worker::protocol::Message) -> Result<(), String> {
        use crate::worker::protocol::Message;
        let key = match message {
            Message::RoleLaunch { key, .. }
            | Message::Find { key, .. }
            | Message::Result { key, .. }
            | Message::Tokens { key, .. }
            | Message::Session { key, .. }
            | Message::HubAnswers { key, .. }
            | Message::StopSession { key, .. }
            | Message::Fetch { key, .. }
            | Message::Cancel { key, .. }
            | Message::Events { key, .. } => Some(key),
            Message::Build { .. } | Message::Tool { .. } | Message::Jobs { .. } => None,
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

    pub(crate) fn setup(
        &self,
        config: &crate::worker::WorkerConfig,
        file: &Path,
    ) -> Result<(), String> {
        protected(file, false)?;
        let (uid, _) = crate::accounts::user(&self.account).ok_or("missing target account")?;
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

    pub(crate) fn order(&self, role: &str, digest: &str, order: &Order) -> Result<Order, String> {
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
        protected(&dir, true)?;
        let settings = dir.join("settings.json");
        let system = dir.join("system.md");
        protected(&settings, false)?;
        protected(&system, false)?;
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

fn protected(path: &Path, directory: bool) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("target policy location must be absolute".into());
    }
    for (i, part) in path.ancestors().enumerate() {
        let meta = fs::symlink_metadata(part).map_err(|e| format!("protected policy: {e}"))?;
        if meta.uid() != 0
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
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_policy_digest_matches_the_provisioner_wire_example() {
        assert_eq!(
            policy_digest(b"{}", b"charter"),
            "c411e8024178806693adfbb904083d854ee6fdff1bd412919f6a6b24527781ab"
        );
        assert_ne!(
            policy_digest(b"{}", b"changed"),
            "c411e8024178806693adfbb904083d854ee6fdff1bd412919f6a6b24527781ab"
        );
    }
}
