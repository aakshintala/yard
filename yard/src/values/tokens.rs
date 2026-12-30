//! Shared live token holdings and an opaque owner-specific cache attachment.
//!
//! No token fetching or configuration lives here. Clones share both the token
//! holdings and their owner's state; storage needs only `LiveTokens`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::ids::Timestamp;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum App {
    Agents,
    Reviewer,
}

pub(crate) struct Token {
    pub(crate) value: String,
    pub(crate) renew_at: Timestamp,
}

#[derive(Default)]
pub(crate) struct Holdings {
    /// Reusable installation tokens keyed by App and repo.
    pub(crate) tokens: HashMap<(App, String), Token>,
    /// Tokens handed out or replaced/dropped from `tokens`. Outbound text may
    /// still contain one, so keep it masked until its held-until timestamp.
    pub(crate) scoped: Vec<Token>,
}

/// A live view, never a snapshot, of tokens held by an adapter.
#[derive(Clone, Default)]
pub struct LiveTokens(Arc<Mutex<Holdings>>);

impl LiveTokens {
    pub(crate) fn lock(&self) -> MutexGuard<'_, Holdings> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every current token, and retired/scoped tokens not yet expired.
    pub(crate) fn held(&self, now: Timestamp) -> Vec<String> {
        let held = self.lock();
        held.tokens
            .values()
            .chain(held.scoped.iter().filter(|token| now < token.renew_at))
            .map(|token| token.value.clone())
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn hold(&self, value: &str, until: Timestamp) {
        self.lock().scoped.push(Token {
            value: value.to_string(),
            renew_at: until,
        });
    }
}

/// Shared token holdings plus state owned by the adapter, not by this leaf.
/// The default parameter keeps the primitive usable without an adapter.
pub struct TokenCache<S = ()> {
    pub(crate) state: Arc<S>,
    pub(crate) holdings: LiveTokens,
}

impl<S> Clone for TokenCache<S> {
    fn clone(&self) -> Self {
        Self {
            state: self.state.clone(),
            holdings: self.holdings.clone(),
        }
    }
}

impl<S: Default> Default for TokenCache<S> {
    fn default() -> Self {
        Self {
            state: Arc::new(S::default()),
            holdings: LiveTokens::default(),
        }
    }
}

impl<S> TokenCache<S> {
    pub(crate) fn held(&self, now: Timestamp) -> Vec<String> {
        self.holdings.held(now)
    }

    #[cfg(test)]
    pub(crate) fn hold(&self, value: &str, until: Timestamp) {
        self.holdings.hold(value, until);
    }
}
