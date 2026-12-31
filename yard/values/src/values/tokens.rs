//! Shared live token holdings and an opaque owner-specific cache attachment.
//!
//! No token fetching or configuration lives here. Clones share both the token
//! holdings and their owner's state; storage needs only `LiveTokens`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::ids::Timestamp;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum App {
    Agents,
    Reviewer,
}

impl App {
    /// Stable App role name used in adapter diagnostics.
    pub fn name(self) -> &'static str {
        match self {
            App::Agents => "agents",
            App::Reviewer => "reviewer",
        }
    }
}

pub struct Token {
    pub value: String,
    pub renew_at: Timestamp,
}

#[derive(Default)]
pub struct Holdings {
    /// Reusable installation tokens keyed by App and repo.
    pub tokens: HashMap<(App, String), Token>,
    /// Tokens handed out or replaced/dropped from `tokens`. Outbound text may
    /// still contain one, so keep it masked until its held-until timestamp.
    pub scoped: Vec<Token>,
}

/// A live view, never a snapshot, of tokens held by an adapter.
#[derive(Clone, Default)]
pub struct LiveTokens(Arc<Mutex<Holdings>>);

impl LiveTokens {
    pub fn lock(&self) -> MutexGuard<'_, Holdings> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every current token, and retired/scoped tokens not yet expired.
    pub fn held(&self, now: Timestamp) -> Vec<String> {
        let held = self.lock();
        held.tokens
            .values()
            .chain(held.scoped.iter().filter(|token| now < token.renew_at))
            .map(|token| token.value.clone())
            .collect()
    }

    pub fn hold(&self, value: &str, until: Timestamp) {
        self.lock().scoped.push(Token {
            value: value.to_string(),
            renew_at: until,
        });
    }
}

/// Shared token holdings plus state owned by the adapter, not by this leaf.
/// The default parameter keeps the primitive usable without an adapter.
pub struct TokenCache<S = ()> {
    pub state: Arc<S>,
    pub holdings: LiveTokens,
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
    pub fn held(&self, now: Timestamp) -> Vec<String> {
        self.holdings.held(now)
    }

    pub fn hold(&self, value: &str, until: Timestamp) {
        self.holdings.hold(value, until);
    }
}
