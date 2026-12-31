//! Session-only bounded storage for the content of channel and Direct pages left
//! (`channel/visit.rs`). It never stores drafts, files being composed or pictures, and writes
//! nothing to disk.

use std::collections::VecDeque;
use std::mem::size_of;

use serde_json::{Map, Value};

use crate::client::files::File;
use crate::client::reactions::Reaction;
use crate::client::thread::{CardAnswer, PickedUp, Post, Question, QuestionOption};
use crate::client::topics::{DmThread, Row};

/// The shared budget for all pages left, on every device (16 MiB).
pub(super) const BUDGET: usize = 16 * 1024 * 1024;

/// The content of a page, ordered oldest first. The cursor is exclusive and is a root id.
#[derive(Default)]
pub(super) struct Page {
    pub rows: Vec<Row>,
    pub next_before: Option<i64>,
    pub messages: Vec<Post>,
    pub threads: Vec<DmThread>,
    pub unread_marks: Vec<u64>,
    pub standing: Option<u64>,
    pub unread_count: u32,
    pub unread_oldest: Option<u64>,
    /// The id at the top of a list scrolled up, and where its top was from the list's, or None
    /// for the foot.
    pub scroll: Option<(u64, f32)>,
    /// Legacy standing-topic messages were trimmed; reread that topic to recover them.
    pub messages_trimmed: bool,
}

impl Page {
    fn bytes(&self) -> usize {
        vec_bytes(&self.rows, row_bytes)
            + vec_bytes(&self.messages, post_bytes)
            + vec_bytes(&self.threads, dm_bytes)
            + self.unread_marks.capacity() * size_of::<u64>()
    }

    fn trim(&mut self, budget: usize) {
        // Lists own their allocation even after removal. Compact before accounting and after
        // each cut, so discarding a row actually returns its storage to the allocator.
        self.compact();
        while self.bytes() > budget && (!self.rows.is_empty() || !self.messages.is_empty()) {
            let remove_row = match (self.rows.first(), self.messages.first()) {
                (Some(row), Some(message)) => row.id < message.id,
                (Some(_), None) => true,
                _ => false,
            };
            if remove_row {
                let removed = self.rows.remove(0);
                if self.scroll.is_some_and(|(id, _)| id == removed.id) {
                    self.scroll = None;
                }
                // before is exclusive. With no surviving row, include the last removed root.
                self.next_before = self
                    .rows
                    .first()
                    .and_then(|r| i64::try_from(r.id).ok())
                    .or_else(|| {
                        i64::try_from(removed.id)
                            .ok()
                            .and_then(|id| id.checked_add(1))
                    });
            } else {
                let removed = self.messages.remove(0);
                if self.scroll.is_some_and(|(id, _)| id == removed.id) {
                    self.scroll = None;
                }
                self.messages_trimmed = true;
                self.threads.retain(|thread| thread.root != removed.id);
                self.unread_marks.retain(|id| *id != removed.id);
            }
            self.compact();
        }
        // Metadata without its message cannot be restored meaningfully.
        if self.bytes() > budget {
            self.threads.clear();
            self.unread_marks.clear();
            self.messages_trimmed = true;
            self.compact();
        }
    }

    fn compact(&mut self) {
        self.rows.shrink_to_fit();
        self.messages.shrink_to_fit();
        self.threads.shrink_to_fit();
        self.unread_marks.shrink_to_fit();
    }
}

/// A page is taken when opened and put back when left. This makes the oldest entry the
/// least recently visited, not the least recently refreshed.
#[derive(Default)]
pub(super) struct Cache {
    pages: VecDeque<(String, Page)>,
    bytes: usize,
}

impl Cache {
    pub fn take(&mut self, key: &str) -> Option<Page> {
        let index = self.pages.iter().position(|(k, _)| k == key)?;
        let (_, page) = self.pages.remove(index)?;
        self.bytes -= page.bytes();
        Some(page)
    }

    pub fn put(&mut self, key: String, mut page: Page) {
        self.put_with_budget(key, &mut page, BUDGET);
    }

    fn put_with_budget(&mut self, key: String, page: &mut Page, budget: usize) {
        self.take(&key);
        page.trim(budget);
        let size = page.bytes();
        while self.bytes + size > budget {
            let (_, old) = self.pages.pop_front().expect("a page exceeds the budget");
            self.bytes -= old.bytes();
        }
        self.bytes += size;
        self.pages.push_back((key, std::mem::take(page)));
    }

    pub fn clear(&mut self) {
        self.pages.clear();
        self.bytes = 0;
    }

    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

fn vec_bytes<T>(items: &Vec<T>, nested: impl Fn(&T) -> usize) -> usize {
    items.capacity() * size_of::<T>() + items.iter().map(nested).sum::<usize>()
}
fn strings(items: &Vec<String>) -> usize {
    vec_bytes(items, String::capacity)
}
fn opt(s: &Option<String>) -> usize {
    s.as_ref().map_or(0, String::capacity)
}
fn file_bytes(f: &File) -> usize {
    f.name.capacity() + f.kind.capacity()
}
fn reaction_bytes(r: &Reaction) -> usize {
    r.emoji.capacity() + strings(&r.by)
}
fn dm_bytes(d: &DmThread) -> usize {
    strings(&d.repliers)
}
fn row_bytes(r: &Row) -> usize {
    r.title.capacity()
        + r.state.capacity()
        + opt(&r.from)
        + strings(&r.owes)
        + r.root_text.capacity()
        + vec_bytes(&r.root_files, file_bytes)
        + strings(&r.subscribers)
        + vec_bytes(&r.reactions, reaction_bytes)
        + opt(&r.place)
        + opt(&r.ticket)
        + opt(&r.ticket_title)
        + r.standup.as_ref().map_or(0, |s| opt(&s.post_sender))
}
fn question_bytes(q: &Question) -> usize {
    strings(&q.context) + vec_bytes(&q.options, option_bytes) + opt(&q.recommendation)
}
fn option_bytes(o: &QuestionOption) -> usize {
    o.key.capacity()
        + o.label.capacity()
        + strings(&o.body)
        + strings(&o.pros)
        + strings(&o.against)
}
fn map_bytes(map: &Map<String, Value>) -> usize {
    // serde_json's default map is a B-tree. Include node space conservatively, in addition to
    // keys and nested values, because its allocation capacity is not exposed.
    map.iter()
        .map(|(k, v)| {
            k.capacity() + value_bytes(v) + 16 * (size_of::<String>() + size_of::<Value>())
        })
        .sum()
}
fn value_bytes(v: &Value) -> usize {
    match v {
        Value::String(s) => s.capacity(),
        Value::Array(a) => vec_bytes(a, value_bytes),
        Value::Object(o) => map_bytes(o),
        _ => 0,
    }
}
fn answer_bytes(a: &CardAnswer) -> usize {
    a.source.capacity() + map_bytes(&a.values)
}
fn picked_bytes(p: &PickedUp) -> usize {
    p.role.capacity()
}
fn post_bytes(p: &Post) -> usize {
    p.sender.capacity()
        + p.kind.capacity()
        + p.text.capacity()
        + opt(&p.headline)
        + opt(&p.page_text)
        + opt(&p.detail)
        + value_bytes(&p.card)
        + opt(&p.card_text)
        + p.card_answer.as_ref().map_or(0, answer_bytes)
        + p.question.as_ref().map_or(0, question_bytes)
        + opt(&p.to)
        + vec_bytes(&p.picked_up, picked_bytes)
        + vec_bytes(&p.files, file_bytes)
        + vec_bytes(&p.reactions, reaction_bytes)
        + opt(&p.repo)
        + opt(&p.ticket)
        + opt(&p.ticket_title)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(id: u64, text: &str) -> Row {
        serde_json::from_value(
            json!({"id":id,"title":"","state":"open","at":0,"last_at":0,"root_text":text}),
        )
        .unwrap()
    }
    fn post(id: u64, text: &str) -> Post {
        serde_json::from_value(json!({"id":id,"at":0,"sender":"x","kind":"note","text":text}))
            .unwrap()
    }
    fn page(ids: &[u64], text: &str) -> Page {
        Page {
            rows: ids.iter().map(|id| row(*id, text)).collect(),
            ..Page::default()
        }
    }
    fn put(cache: &mut Cache, key: &str, mut page: Page, budget: usize) {
        cache.put_with_budget(key.into(), &mut page, budget);
    }

    #[test]
    fn counts_rows_lists_messages_and_releases_on_clear() {
        let mut c = Cache::default();
        let mut p = page(&[1], "hello");
        p.rows[0].subscribers = vec!["owner".to_string()];
        p.messages.push(post(2, "direct"));
        let expected =
            size_of::<Row>() + 5 + 4 + size_of::<String>() + 5 + size_of::<Post>() + 1 + 4 + 6;
        put(&mut c, "role:a", p, BUDGET);
        assert_eq!(c.bytes(), expected);
        assert_eq!(c.take("role:a").unwrap().messages[0].text, "direct");
        assert_eq!(c.bytes(), 0);
        c.put("general".into(), page(&[3], "hi"));
        c.clear();
        assert!(c.take("general").is_none());
        assert_eq!(c.bytes(), 0);
    }

    #[test]
    fn evicts_longest_unvisited_across_channels_and_direct() {
        let mut c = Cache::default();
        let budget = page(&[1], "hello").bytes() * 2;
        put(&mut c, "work:a", page(&[1], "hello"), budget);
        put(&mut c, "role:b", page(&[2], "hello"), budget);
        let revisited = c.take("work:a").unwrap();
        put(&mut c, "work:a", revisited, budget);
        put(&mut c, "general", page(&[3], "hello"), budget);
        assert!(c.bytes() <= budget);
        assert!(c.take("role:b").is_none());
        assert!(c.take("work:a").is_some());
        assert!(c.take("general").is_some());
    }

    #[test]
    fn trims_oldest_and_sets_exclusive_boundary_without_gap_for_direct_and_channel() {
        for key in ["work:a", "role:b"] {
            let mut c = Cache::default();
            let budget = page(&[2, 3], "hello").bytes();
            let mut p = page(&[1, 2, 3], "hello");
            p.next_before = Some(1);
            p.scroll = Some((1, 0.0));
            put(&mut c, key, p, budget);
            assert!(c.bytes() <= budget);
            let p = c.take(key).unwrap();
            assert_eq!(p.rows.iter().map(|r| r.id).collect::<Vec<_>>(), [2, 3]);
            assert_eq!(p.next_before, Some(2));
            assert_eq!(p.scroll, None);
            let server = [1, 2, 3];
            let older: Vec<_> = server
                .into_iter()
                .filter(|id| *id < p.next_before.unwrap())
                .collect();
            assert_eq!(older, [1]);
        }
    }

    #[test]
    fn actual_budget_bounds_many_pages_and_an_oversized_page() {
        let mut c = Cache::default();
        let text = "x".repeat(1024 * 1024);
        for id in 1..=20 {
            c.put(format!("work:{id}"), page(&[id], &text));
            assert!(c.bytes() <= BUDGET);
        }
        assert!(c.take("work:1").is_none());
        assert!(c.take("work:20").is_some());
        let large = "z".repeat(9 * 1024 * 1024);
        c.put("role:large".into(), page(&[21, 22], &large));
        assert!(c.bytes() <= BUDGET);
        let p = c.take("role:large").unwrap();
        assert_eq!(p.rows.iter().map(|r| r.id).collect::<Vec<_>>(), [22]);
        assert_eq!(p.next_before, Some(22));
    }

    #[test]
    fn trims_legacy_direct_messages_and_marks_them_for_reread() {
        let mut c = Cache::default();
        let p = Page {
            messages: vec![post(1, "old"), post(2, "new")],
            scroll: Some((1, 0.0)),
            ..Page::default()
        };
        let budget = Page {
            messages: vec![post(2, "new")],
            ..Page::default()
        }
        .bytes();
        put(&mut c, "role:a", p, budget);
        let p = c.take("role:a").unwrap();
        assert_eq!(p.messages.iter().map(|m| m.id).collect::<Vec<_>>(), [2]);
        assert!(p.messages_trimmed);
        assert_eq!(p.scroll, None);
    }
}
