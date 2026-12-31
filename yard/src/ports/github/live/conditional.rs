//! Byte-bounded conditional REST answers shared across passes. No read skips
//! the network; a validator only lets GitHub confirm the saved answer.

use super::*;
use std::collections::LinkedList;

// Small against yardd's memory budget; includes keys and per-entry overhead.
// One repo's page of 100 runs is about 1.3 MB, so the limit must hold several.
pub(super) const LIMIT: usize = 16 * 1024 * 1024;

struct Entry {
    token: String,
    url: String,
    etag: String,
    answer: Answer,
}

impl Entry {
    fn bytes(&self) -> usize {
        self.token.len()
            + self.url.len()
            + self.etag.len()
            + self.answer.body.len()
            + std::mem::size_of::<Self>()
            + 2 * std::mem::size_of::<usize>()
    }
}

#[derive(Default)]
pub(super) struct Responses {
    entries: LinkedList<Entry>,
    bytes: usize,
}

impl Responses {
    fn remove_where(&mut self, remove: impl Fn(&Entry) -> bool) {
        let mut kept = LinkedList::new();
        while let Some(entry) = self.entries.front() {
            let discard = remove(entry);
            let bytes = entry.bytes();
            let rest = self.entries.split_off(1);
            if discard {
                self.bytes -= bytes;
                self.entries.clear();
            } else {
                kept.append(&mut self.entries);
            }
            self.entries = rest;
        }
        self.entries = kept;
    }
    pub(super) fn get(&mut self, token: &str, url: &str) -> Option<(String, Answer)> {
        let at = self
            .entries
            .iter()
            .position(|e| e.token == token && e.url == url)?;
        let mut tail = self.entries.split_off(at);
        let entry = tail.pop_front()?;
        self.entries.append(&mut tail);
        let found = (entry.etag.clone(), entry.answer.clone());
        self.entries.push_back(entry);
        Some(found)
    }

    pub(super) fn drop_token(&mut self, token: &str) {
        self.remove_where(|e| e.token == token);
    }

    pub(super) fn put(&mut self, token: &str, url: &str, etag: Option<String>, answer: &Answer) {
        self.remove_where(|e| e.token == token && e.url == url);
        let Some(etag) = etag else { return };
        if answer.status != 200 {
            return;
        }
        // Mergeability is computed asynchronously; its validator is not known
        // to change when null becomes a decision. Lists are excluded too.
        fn unknown_mergeability(value: &Value) -> bool {
            match value {
                Value::Object(fields) => {
                    fields.get("mergeable").is_some_and(Value::is_null)
                        || fields.values().any(unknown_mergeability)
                }
                Value::Array(values) => values.iter().any(unknown_mergeability),
                _ => false,
            }
        }
        if serde_json::from_str::<Value>(&answer.body).is_ok_and(|v| unknown_mergeability(&v)) {
            return;
        }
        let entry = Entry {
            token: token.into(),
            url: url.into(),
            etag,
            answer: answer.clone(),
        };
        let size = entry.bytes();
        if size > LIMIT {
            return;
        }
        while self.bytes + size > LIMIT {
            if let Some(old) = self.entries.pop_front() {
                self.bytes -= old.bytes();
            }
        }
        self.bytes += size;
        self.entries.push_back(entry);
    }
}
