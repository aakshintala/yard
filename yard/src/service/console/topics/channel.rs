//! A channel's or a role's page as a whole: the unread count its read
//! carries and Mark all read, `POST /api/seen?in=` (console-api.md, A
//! channel and a role's page, New replies).

use serde_json::{Value, json};

#[cfg(test)]
use super::visit_threads;
use super::{Thread, live_threads};
use crate::store::{OWNER, Store, StoreError};

/// The page a read or `POST /api/seen?in=` names.
pub enum Channel {
    /// A channel, by its slug.
    Work(String),
    /// General: no channel, not Direct and not a yardd notice that needs
    /// nothing (t-1194).
    General,
    /// A role's page: its Direct threads with the owner and its standing
    /// topic.
    Role(String),
}

impl Channel {
    /// The page `in=` names: a work slug, `general` or `role:<name>`.
    pub fn of(name: &str) -> Channel {
        match (name, name.strip_prefix("role:")) {
            (_, Some(role)) => Channel::Role(role.to_string()),
            ("general", None) => Channel::General,
            _ => Channel::Work(name.to_string()),
        }
    }
}

/// Which threads are on a page: `None` when the channel or role does not
/// exist.
struct On {
    roles: Vec<String>,
    channel: Channel,
}

impl On {
    fn of(store: &Store, roles: &[&str], channel: Channel) -> Result<Option<On>, StoreError> {
        match &channel {
            Channel::Work(slug) => match store.work(slug) {
                Ok(_) => {}
                Err(StoreError::Board(_)) => return Ok(None),
                Err(error) => return Err(error),
            },
            Channel::General => {}
            Channel::Role(role) if roles.contains(&role.as_str()) => {}
            Channel::Role(_) => return Ok(None),
        }
        Ok(Some(On {
            roles: roles.iter().map(|role| role.to_string()).collect(),
            channel,
        }))
    }

    /// Whether `thread` is on the page, as its read lists it.
    fn holds(&self, thread: &Thread) -> bool {
        match &self.channel {
            Channel::Work(slug) => thread.work.as_ref().is_some_and(|work| work.slug == *slug),
            Channel::General => {
                let roles: Vec<&str> = self.roles.iter().map(String::as_str).collect();
                thread.general(&roles)
            }
            // Its standing topic is Direct with it by what it is (t-1257).
            Channel::Role(role) => thread.direct_with(role),
        }
    }
}

/// Unread counters accumulated while streaming a page's topics. No topic
/// or post payload survives `add`.
pub(super) struct Unread {
    on: Option<On>,
    count: usize,
    oldest: Option<i64>,
}

impl Unread {
    pub(super) fn new(
        store: &Store,
        roles: &[&str],
        channel: Option<Channel>,
    ) -> Result<Self, StoreError> {
        Ok(Self {
            on: match channel {
                Some(channel) => On::of(store, roles, channel)?,
                None => None,
            },
            count: 0,
            oldest: None,
        })
    }

    pub(super) fn add(&mut self, thread: &Thread) {
        if self.on.as_ref().is_some_and(|on| on.holds(thread)) {
            for root in thread.unread_roots() {
                self.count += 1;
                self.oldest = Some(self.oldest.map_or(root, |held| held.min(root)));
            }
        }
    }

    pub(super) fn json(&self) -> Value {
        json!({"count": self.count, "oldest": self.oldest})
    }
}

/// `POST /api/seen?in=`: move the `reads` row of every thread on the page
/// the owner is subscribed to, or marked unread, to its newest post,
/// clearing its mark. The number marked is the threads whose row moved or
/// that were marked: those unread, or whose row was behind their newest
/// post; so a repeat marks none. A Direct conversation counts one for each
/// marked thread inside it, and one for the rest of it. `None` for no such channel or role.
pub fn mark(store: &Store, roles: &[&str], channel: Channel) -> Result<Option<usize>, StoreError> {
    store.joined(|| {
        let Some(on) = On::of(store, roles, channel)? else {
            return Ok(None);
        };
        let mut threads: std::collections::BTreeMap<_, _> = live_threads(store)?
            .into_iter()
            .map(|thread| (thread.topic.root.id, thread))
            .collect();
        for root in store.behind_topic_roots()? {
            if let std::collections::btree_map::Entry::Vacant(entry) = threads.entry(root) {
                entry.insert(Thread::read(store, store.topic(root)?)?);
            }
        }
        let mut marked = 0;
        for thread in threads.into_values() {
            if !on.holds(&thread) || !(thread.subscribed(OWNER) || thread.marked()) {
                continue;
            }
            let newest = thread.last().id;
            let behind = thread.read.is_none_or(|(post, _)| post < newest);
            if behind || thread.unread() {
                store.mark_read(thread.topic.root.id, newest)?;
                // Behind with nothing unread, its row moves all the same.
                marked += thread.unread_count().max(1);
            }
            // Each thread inside a standing topic is read too (D-998-1).
            let tops = thread.threads_inside();
            for top in tops {
                store.mark_read(top, newest)?;
            }
        }
        Ok(Some(marked))
    })
}

#[cfg(test)]
pub fn mark_legacy(
    store: &Store,
    roles: &[&str],
    channel: Channel,
) -> Result<Option<usize>, StoreError> {
    let Some(on) = On::of(store, roles, channel)? else {
        return Ok(None);
    };
    store.joined(|| {
        let mut marked = 0;
        visit_threads(store, |thread| {
            if !on.holds(&thread) || !(thread.subscribed(OWNER) || thread.marked()) {
                return Ok(());
            }
            let newest = thread.last().id;
            let behind = thread.read.is_none_or(|(post, _)| post < newest);
            if behind || thread.unread() {
                store.mark_read(thread.topic.root.id, newest)?;
                // Behind with nothing unread, its row moves all the same.
                marked += thread.unread_count().max(1);
            }
            // Each thread inside a standing topic is read too (D-998-1).
            let tops = thread.threads_inside();
            for top in tops {
                store.mark_read(top, newest)?;
            }
            Ok(())
        })?;
        Ok(Some(marked))
    })
}
