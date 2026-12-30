//! Kept rows in memory: the check that the partial step gives the whole fold.

use std::collections::BTreeMap;
use std::convert::Infallible;

use super::*;
use crate::ticket_state::{Shape, place};
use crate::values::ticket::TicketKind;

#[derive(Default)]
pub(crate) struct Memory(BTreeMap<String, BTreeMap<i64, Row>>);

impl Memory {
    fn rows(&self, collection: &str) -> impl DoubleEndedIterator<Item = &Row> {
        self.0
            .get(collection)
            .into_iter()
            .flat_map(BTreeMap::values)
    }
}

impl Rows for Memory {
    type Error = Infallible;
    fn all(&self, collection: &str) -> Result<Vec<Row>, Infallible> {
        Ok(self.rows(collection).cloned().collect())
    }
    fn keyed(&self, collection: &str, keys: &[String]) -> Result<Vec<Row>, Infallible> {
        let found = self.rows(collection).filter(|row| keys.contains(&row.key));
        Ok(found.cloned().collect())
    }
    fn tail(&self, collection: &str) -> Result<Option<Row>, Infallible> {
        Ok(self.rows(collection).next_back().cloned())
    }
    fn count(&self, collection: &str) -> Result<usize, Infallible> {
        Ok(self.rows(collection).count())
    }
    fn put(&mut self, collection: &str, row: &Row) -> Result<(), Infallible> {
        let rows = self.0.entry(collection.to_string()).or_default();
        rows.insert(row.ordinal, row.clone());
        Ok(())
    }
    fn remove(&mut self, collection: &str, ordinal: i64) -> Result<(), Infallible> {
        if let Some(rows) = self.0.get_mut(collection) {
            rows.remove(&ordinal);
        }
        Ok(())
    }
    fn clear(&mut self, collection: &str) -> Result<(), Infallible> {
        self.0.remove(collection);
        Ok(())
    }
}

/// A ticket kept beside a full fold, one event at a time.
pub(crate) struct Beside {
    scalar: Value,
    rows: Memory,
}

thread_local! {
    static OFF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `work` with no kept rows beside its folds: for a test that folds so
/// many histories that it checks a sample of them itself.
pub(crate) fn without<T>(work: impl FnOnce() -> T) -> T {
    let before = OFF.replace(true);
    let done = work();
    OFF.set(before);
    done
}

impl Beside {
    /// The rows beside one `Facts::fold`, unless [`without`] turned them off.
    pub(crate) fn if_on() -> Option<Self> {
        (!OFF.get()).then(Beside::new)
    }

    pub(crate) fn new() -> Self {
        Beside {
            scalar: empty().unwrap(),
            rows: Memory::default(),
        }
    }

    pub(crate) fn step(&mut self, event: &Event, whole: &EventState) {
        self.scalar = advance(&self.scalar, &mut self.rows, event)
            .unwrap_or_else(|error| panic!("the kept step reads back: {error:?}"));
        let rows = self.rows.0.iter();
        let rows =
            rows.flat_map(|(name, rows)| rows.values().map(|row| (name.clone(), row.clone())));
        let kept = restore(&self.scalar, rows.clone()).unwrap();
        assert_eq!(&kept, whole, "the kept step differs after {event:?}");
        let read = rows.filter(|(name, _)| ROUNDS_READ.contains(&name.as_str()));
        let read = restore(&self.scalar, read).unwrap();
        for kind in [TicketKind::Task, TicketKind::Bug] {
            let rounds = |facts| place(Shape::from(kind), facts, None).rounds;
            assert_eq!(
                rounds(&read.facts),
                rounds(&whole.facts),
                "a {kind:?} ticket's rounds read another collection, after {event:?}"
            );
        }
    }
}
