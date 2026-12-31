//! Ordered keyed continuation operations for event-derived collections.
//!
//! Holds the small read/insert/update/remove contract needed by a stored
//! continuation. A backend supplies point lookups and preserves an explicit
//! insertion order; reducers do not have to read or rewrite the other members.
//! No database, migration or live reader uses this contract yet. The vector
//! adapter keeps the current full-fold representation and its exact ordering.

/// A collection with one value per key, in first-insertion order. Updating a
/// key keeps its position; removing and reinserting it puts it at the end.
/// Implementations must not interpret an absent key as a default value.
///
/// A stored implementation can use a child row's key and ordinal. `insert`
/// requires an absent key and `replace` requires a present key. A caller may
/// implement both with an upsert, provided replacement retains the ordinal.
pub trait Members<K, V> {
    fn get(&self, key: &K) -> Option<V>;
    fn contains(&self, key: &K) -> bool;
    fn insert(&mut self, key: K, value: V);
    fn replace(&mut self, key: K, value: V);
    fn remove(&mut self, key: &K);
    /// Remove this collection's members, not other continuation collections.
    fn clear(&mut self);
}

/// Insert only on the first occurrence. In particular, a later review cannot
/// change the node under which a finding was originally raised.
pub fn insert_once<K, V>(members: &mut impl Members<K, V>, key: K, value: V) {
    if !members.contains(&key) {
        members.insert(key, value);
    }
}

/// Keep the latest value while retaining the first occurrence's position.
pub fn set<K, V>(members: &mut impl Members<K, V>, key: K, value: V) {
    if members.contains(&key) {
        members.replace(key, value);
    } else {
        members.insert(key, value);
    }
}

/// Increment just one counter. Missing and zero are distinct stored values.
pub fn increment<K>(members: &mut impl Members<K, u32>, key: K) {
    let current = members.get(&key).unwrap_or(0);
    assert!(current < u32::MAX, "continuation counter exhausted");
    set(members, key, current + 1);
}

/// Current full-fold storage for a keyed collection. The key and value
/// projections also support tuples whose key is not their first component.
pub struct VectorMembers<'a, T, K, V> {
    rows: &'a mut Vec<T>,
    key: fn(&T) -> K,
    value: fn(&T) -> V,
    row: fn(K, V) -> T,
}

impl<'a, T, K, V> VectorMembers<'a, T, K, V> {
    pub fn new(
        rows: &'a mut Vec<T>,
        key: fn(&T) -> K,
        value: fn(&T) -> V,
        row: fn(K, V) -> T,
    ) -> Self {
        Self {
            rows,
            key,
            value,
            row,
        }
    }
}

impl<T, K: PartialEq, V> Members<K, V> for VectorMembers<'_, T, K, V> {
    fn get(&self, key: &K) -> Option<V> {
        self.rows
            .iter()
            .find(|row| (self.key)(row) == *key)
            .map(self.value)
    }

    fn contains(&self, key: &K) -> bool {
        self.rows.iter().any(|row| (self.key)(row) == *key)
    }

    fn insert(&mut self, key: K, value: V) {
        assert!(
            !self.contains(&key),
            "insert requires an absent continuation member"
        );
        self.rows.push((self.row)(key, value));
    }

    fn replace(&mut self, key: K, value: V) {
        let Some(row) = self.rows.iter_mut().find(|row| (self.key)(row) == key) else {
            unreachable!("replace requires an existing continuation member");
        };
        *row = (self.row)(key, value);
    }

    fn remove(&mut self, key: &K) {
        self.rows.retain(|row| (self.key)(row) != *key);
    }

    fn clear(&mut self) {
        self.rows.clear();
    }
}

/// Append-only collections use their next ordinal as the key, rather than
/// deduplicating by value: repeated pushes and command passes are meaningful.
/// Keep `next` with scalar continuation state and restore it with the members.
pub fn append<V>(members: &mut impl Members<u64, V>, next: &mut u64, value: V) {
    assert!(*next < u64::MAX, "continuation ordinal exhausted");
    let following = *next + 1;
    members.insert(*next, value);
    *next = following;
}

/// An event's affected child rows. Replacement never rewrites the ordinal.
/// Applying these edits in order, in the event's transaction, is sufficient;
/// no edit contains the whole collection. Clear is scoped to one collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change<K, V> {
    Insert { ordinal: u64, key: K, value: V },
    Replace { key: K, value: V },
    Remove { key: K },
    Clear,
}

/// In-memory keyed continuation with a drainable row-edit buffer. Unlike the
/// compatibility vector adapter, point changes do not scan other members.
/// Materializing insertion order is an explicit compatibility/read operation.
#[derive(Debug, Clone)]
pub struct KeyedMembers<K, V> {
    rows: std::collections::BTreeMap<K, (u64, V)>,
    next: u64,
    changes: Vec<Change<K, V>>,
}

impl<K, V> Default for KeyedMembers<K, V> {
    fn default() -> Self {
        Self {
            rows: Default::default(),
            next: 0,
            changes: Vec::new(),
        }
    }
}

impl<K: Ord + Clone, V: Clone> KeyedMembers<K, V> {
    /// Restore a collection without generating edits. Ordinals may have gaps
    /// after removals, but keys and ordinals must be unique and below `next`.
    /// A corrupt checkpoint must not silently discard a member.
    pub fn restore(
        next: u64,
        rows: impl IntoIterator<Item = (u64, K, V)>,
    ) -> Result<Self, &'static str> {
        let mut restored = Self {
            next,
            ..Self::default()
        };
        let mut ordinals = std::collections::BTreeSet::new();
        for (ordinal, key, value) in rows {
            if ordinal >= next {
                return Err("member ordinal is not below the next ordinal");
            }
            if !ordinals.insert(ordinal) {
                return Err("duplicate member ordinal");
            }
            if restored.rows.insert(key, (ordinal, value)).is_some() {
                return Err("duplicate member key");
            }
        }
        Ok(restored)
    }

    pub fn next_ordinal(&self) -> u64 {
        self.next
    }

    /// Explicit checkpoint/read path, not part of applying an event.
    pub fn rows(&self) -> impl Iterator<Item = (u64, &K, &V)> {
        self.rows
            .iter()
            .map(|(key, (ordinal, value))| (*ordinal, key, value))
    }

    /// Read members in original insertion order. Not used to apply an edit.
    pub fn ordered(&self) -> Vec<(K, V)> {
        let mut rows: Vec<_> = self.rows.iter().collect();
        rows.sort_unstable_by_key(|(_, (ordinal, _))| *ordinal);
        rows.into_iter()
            .map(|(key, (_, value))| (key.clone(), value.clone()))
            .collect()
    }

    /// Take only edits since the preceding drain. Draining does not reset the
    /// continuation or its next ordinal.
    pub fn drain_changes(&mut self) -> Vec<Change<K, V>> {
        std::mem::take(&mut self.changes)
    }
}

impl<K: Ord + Clone, V: Clone> Members<K, V> for KeyedMembers<K, V> {
    fn get(&self, key: &K) -> Option<V> {
        self.rows.get(key).map(|(_, value)| value.clone())
    }

    fn contains(&self, key: &K) -> bool {
        self.rows.contains_key(key)
    }

    fn insert(&mut self, key: K, value: V) {
        assert!(
            !self.contains(&key),
            "insert requires an absent continuation member"
        );
        let ordinal = self.next;
        assert!(ordinal < u64::MAX, "continuation ordinal exhausted");
        self.next = ordinal + 1;
        self.rows.insert(key.clone(), (ordinal, value.clone()));
        self.changes.push(Change::Insert {
            ordinal,
            key,
            value,
        });
    }

    fn replace(&mut self, key: K, value: V) {
        let Some((_, current)) = self.rows.get_mut(&key) else {
            unreachable!("replace requires an existing continuation member");
        };
        *current = value.clone();
        self.changes.push(Change::Replace { key, value });
    }

    fn remove(&mut self, key: &K) {
        if self.rows.remove(key).is_some() {
            self.changes.push(Change::Remove { key: key.clone() });
        }
    }

    fn clear(&mut self) {
        self.rows.clear();
        self.changes.push(Change::Clear);
    }
}

#[cfg(test)]
mod tests;
