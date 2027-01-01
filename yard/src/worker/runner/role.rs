//! A role's own runner (identities.md section 3): the `[role]` table of its
//! config, who it takes a connection from, and what it must not reach.

use std::fs;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer};

use super::peer_uid;

mod sign_in;
mod target;
pub(super) use sign_in::{SignIn, TOKEN as SIGN_IN_NAME};
pub(crate) use target::TargetAccount;

/// `[role]` in a role runner's config. Every key is required.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RoleRunner {
    /// The one user the runner takes a connection from, and its jobs'
    /// supervisors a `send` from: `yardd`'s, by name or uid.
    #[serde(rename = "user", deserialize_with = "uid")]
    pub(crate) uid: u32,
    /// `yardd`'s database, the App private keys and this host's worker token
    /// files: the runner does not start while it can read one.
    pub(crate) store: PathBuf,
    pub(crate) app_keys: Vec<PathBuf>,
    pub(crate) worker_tokens: Vec<PathBuf>,
    /// Opt-in boundary for a newly provisioned machine. Absent on legacy
    /// local runners, whose account and launch protocol stay unchanged.
    #[serde(default)]
    pub(crate) target: Option<TargetAccount>,
}

fn uid<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let user = String::deserialize(deserializer)?;
    user.parse()
        .ok()
        .or_else(|| crate::accounts::user(&user).map(|(uid, _)| uid))
        .ok_or_else(|| serde::de::Error::custom(format!("role.user: no user {user:?}")))
}

impl RoleRunner {
    /// Read relative paths against `base`.
    pub(crate) fn rebase(&mut self, base: &Path) {
        if let Some(target) = &mut self.target {
            target.rebase(base);
        }
        let lists = self.app_keys.iter_mut().chain(&mut self.worker_tokens);
        for path in lists.chain([&mut self.store]) {
            *path = base.join(&*path);
        }
    }

    /// Why this role's runner will not start, beyond the token file every
    /// confined runner checks.
    pub(super) fn unconfined(&self) -> Vec<String> {
        let mut found = Vec::new();
        // SAFETY: geteuid cannot fail.
        if self.uid == unsafe { libc::geteuid() } {
            found.push("its config names its own user as `role.user`".to_string());
        }
        let store = [("the store", &self.store)];
        let keys = self.app_keys.iter().map(|path| ("the App key", path));
        let tokens = self.worker_tokens.iter();
        let tokens = tokens.map(|path| ("the worker token file", path));
        for (what, path) in store.into_iter().chain(keys).chain(tokens) {
            if fs::File::open(path).is_ok() {
                found.push(format!("it can read {what} {}", path.display()));
            }
        }
        if let Some(target) = &self.target {
            found.extend(target.unconfined());
        }
        found
    }
}

/// Why the runner closes `stream` unread, if it does.
pub(super) fn refusal(
    role: Option<&RoleRunner>,
    confined: bool,
    stream: &UnixStream,
) -> Option<&'static str> {
    // SAFETY: geteuid cannot fail.
    let own = unsafe { libc::geteuid() };
    refusal_of(role, confined, peer_uid(stream.as_raw_fd()), own)
}

/// [`refusal`] for a runner running as `own` and the user `peer`, `None`
/// where the kernel will not name one. A role runner takes its named user
/// alone; any other confined one, any user but its own.
fn refusal_of(
    role: Option<&RoleRunner>,
    confined: bool,
    peer: Option<u32>,
    own: u32,
) -> Option<&'static str> {
    match role {
        Some(role) => {
            (peer != Some(role.uid)).then_some("a user other than the one its config names")
        }
        None => {
            let another = peer.is_some_and(|peer| peer != own);
            (confined && !another).then_some("the runner's own user")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three users: the runner's own, the named one and another role's.
    #[test]
    fn a_role_runner_takes_the_named_user_and_neither_its_own_nor_a_third() {
        let (own, named, third) = (1001, 1002, 1003);
        let role = RoleRunner {
            uid: named,
            store: PathBuf::new(),
            app_keys: Vec::new(),
            worker_tokens: Vec::new(),
            target: None,
        };
        let refused = |peer| refusal_of(Some(&role), true, peer, own).is_some();
        assert!(!refused(Some(named)));
        assert!(refused(Some(own)));
        assert!(refused(Some(third)));
        assert!(refused(None));
        // With no role, a confined runner takes any user but its own.
        assert!(refusal_of(None, true, Some(third), own).is_none());
        assert!(refusal_of(None, true, Some(own), own).is_some());
        assert!(refusal_of(None, true, None, own).is_some());
    }
}
