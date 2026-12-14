//! The list of a compacted activation's writes on its alert
//! (`docs/design/roles.md`, section 10): a short list in the evidence line,
//! a longer one whole under the detail, one write to a line or grouped by
//! kind, and a grouped list still too long for the detail continued in
//! replies in the alert's topic, whole lines only (D-527-1).

use super::cards::{BODY_MAX_BYTES, Card, POST_MAX_BYTES, Part, cap, first_line, words};
use super::posts::{NewPost, Post, PostKind};
use super::{Store, StoreError};

/// The most of an activation's writes the evidence line of its alert lists;
/// a longer list is whole under the detail, since the card's text is cut
/// to fit its post.
const WRITES_LINE_MAX: usize = 1000;

/// The most bytes one grouped line holds: a kind with more writes than
/// that takes several lines, each naming the kind, so that every line fits
/// one post.
const GROUPED_LINE_MAX: usize = 4000;

/// What the detail keeps free of the room it is given: the key line
/// [`Card::stored_detail`] puts after it, so that the line naming the
/// continuations is never cut.
const KEY_SLACK: usize = 256;

/// The lines of a compacted activation's alert that list its writes
/// (`docs/design/roles.md`, section 10): what it wrote between the
/// compaction and the stop is among them. A list too long for the line has
/// its first writes there and all of them in [`writes_detail`].
pub fn writes_evidence(id: i64, writes: &[String]) -> String {
    let joined = writes.join(", ");
    match (writes.is_empty(), joined.len() <= WRITES_LINE_MAX) {
        (true, _) => format!("A-{id} wrote nothing to the store"),
        (false, true) => format!("A-{id} wrote: {joined}"),
        (false, false) => {
            let mut shown = 0;
            let mut size = 0;
            for write in writes {
                size += write.len() + 2;
                if size > WRITES_LINE_MAX {
                    break;
                }
                shown += 1;
            }
            format!(
                "A-{id} wrote (every write is listed under the detail): {}, and {} more",
                writes[..shown].join(", "),
                writes.len() - shown
            )
        }
    }
}

/// The writes of a list [`writes_evidence`] cut: the card's detail, and
/// the text of each reply that continues it in the alert's topic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WritesList {
    pub detail: String,
    /// Each starts "Part <k> of <n>."; empty when the detail holds all.
    pub more: Vec<String>,
}

/// Every write of a list [`writes_evidence`] cut, for the card's detail;
/// none for a list that line holds whole. `room` is what the detail may
/// take of the post: a list longer than it is grouped by what was written,
/// with runs of consecutive numbers as `P-5..P-9`, and a grouped list
/// still longer goes on in [`WritesList::more`], whole lines only, the
/// detail ending with how many follow. No write is cut.
pub fn writes_detail(id: i64, writes: &[String], room: usize) -> Option<WritesList> {
    if writes.join(", ").len() <= WRITES_LINE_MAX {
        return None;
    }
    let room = room.saturating_sub(KEY_SLACK);
    let lines = writes.join("\n");
    if lines.len() + 32 <= room {
        return Some(WritesList {
            detail: format!("A-{id} wrote:\n{lines}"),
            more: Vec::new(),
        });
    }
    let head = format!("A-{id} wrote, grouped:");
    let lines = grouped_lines(writes);
    let all = lines.join("\n");
    if head.len() + 1 + all.len() <= room {
        return Some(WritesList {
            detail: format!("{head}\n{all}"),
            more: Vec::new(),
        });
    }
    // The detail keeps room for its last line; each part for its first.
    const TAIL: usize = 64;
    let mut rest = lines.iter().map(String::as_str);
    let mut shown = vec![head.as_str()];
    let mut size = head.len();
    let mut next = None;
    for line in rest.by_ref() {
        if size + 1 + line.len() + TAIL > room {
            next = Some(line);
            break;
        }
        size += 1 + line.len();
        shown.push(line);
    }
    let parts = pack(next.into_iter().chain(rest), BODY_MAX_BYTES - TAIL);
    let n = parts.len();
    let follow = match n {
        1 => "Continued in 1 more post in this topic.".to_string(),
        _ => format!("Continued in {n} more posts in this topic."),
    };
    shown.push(&follow);
    Some(WritesList {
        detail: shown.join("\n"),
        more: parts
            .iter()
            .enumerate()
            .map(|(k, part)| format!("Part {} of {n}.\n{part}", k + 1))
            .collect(),
    })
}

/// `lines` joined into as few texts of at most `max` bytes as hold them in
/// order, never a line cut across two.
fn pack<'a>(lines: impl Iterator<Item = &'a str>, max: usize) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    for line in lines {
        match parts.last_mut() {
            Some(part) if part.len() + 1 + line.len() <= max => {
                part.push('\n');
                part.push_str(line);
            }
            _ => parts.push(line.to_string()),
        }
    }
    parts
}

/// The writes grouped by what was written, in the order each kind first
/// appears, each kind one line of at most [`GROUPED_LINE_MAX`] bytes or
/// several lines naming it.
fn grouped_lines(writes: &[String]) -> Vec<String> {
    let mut groups: Vec<(&str, Vec<&str>)> = Vec::new();
    for write in writes {
        let (what, ident) = write.rsplit_once(' ').unwrap_or(("", write));
        match groups.iter_mut().find(|(seen, _)| *seen == what) {
            Some((_, idents)) => idents.push(ident),
            None => groups.push((what, vec![ident])),
        }
    }
    let mut lines = Vec::new();
    for (what, idents) in &groups {
        let mut line = String::new();
        for token in runs(idents) {
            if !line.is_empty() && line.len() + 2 + token.len() > GROUPED_LINE_MAX {
                lines.push(format!("{what} {line}").trim().to_string());
                line.clear();
            }
            if !line.is_empty() {
                line.push_str(", ");
            }
            line.push_str(&token);
        }
        lines.push(format!("{what} {line}").trim().to_string());
    }
    lines
}

/// `idents`, each run of three or more consecutive numbers with one prefix
/// (`P-5`, `P-6`, `P-7`) as `P-5..P-7`.
fn runs(idents: &[&str]) -> Vec<String> {
    let split = |ident: &str| {
        let (prefix, number) = ident.rsplit_once('-')?;
        Some((prefix.to_string(), number.parse::<u64>().ok()?))
    };
    let mut out = Vec::new();
    let mut at = 0;
    while at < idents.len() {
        let mut end = at;
        if let Some((prefix, first)) = split(idents[at]) {
            while idents.get(end + 1).and_then(|next| split(next))
                == Some((prefix.clone(), first + (end - at) as u64 + 1))
            {
                end += 1;
            }
        }
        match end - at >= 2 {
            true => out.push(format!("{}..{}", idents[at], idents[end])),
            false => out.extend(idents[at..=end].iter().map(|ident| ident.to_string())),
        }
        at = end + 1;
    }
    out
}

/// An activation was stopped because its session was compacted without
/// its state put back, and was started again fresh. `doing` is what it was
/// doing in words; `writes` its writes. Returns the card and the texts of
/// the replies that continue its list ([`Store::continue_card`]).
pub fn compacted_card(
    role: &str,
    id: i64,
    doing: Vec<Part>,
    writes: &[String],
) -> (Card, Vec<String>) {
    let mut parts = vec![super::cards::fill(cap(role)), words(" was compacted on ")];
    parts.extend(doing);
    parts.push(words(" and was started again fresh"));
    let mut card = Card {
        first: first_line(&parts),
        means: "What it wrote after the compaction may rest on context it had lost.".to_string(),
        act: vec![format!("{} checks each write listed below.", cap(role))],
        evidence: vec![
            "The harness compacted its session and yard activation restore did not run".to_string(),
            writes_evidence(id, writes),
        ],
        detail: None,
        key: None,
    };
    let list = writes_detail(id, writes, POST_MAX_BYTES.saturating_sub(card.body().len()));
    let more = list
        .as_ref()
        .map(|list| list.more.clone())
        .unwrap_or_default();
    card.detail = list.map(|list| list.detail);
    (card, more)
}

impl Store {
    /// Write each of `more` as a reply from `yardd` to the card `post`, in
    /// its topic and to the same role, in the caller's transaction, so that
    /// the role the card wakes finds its list whole (D-527-1).
    pub(super) fn continue_card(&self, post: &Post, more: &[String]) -> Result<(), StoreError> {
        self.joined(|| {
            for text in more {
                self.new_post(&NewPost {
                    sender: super::commitments::YARDD.to_string(),
                    addressee: None,
                    kind: PostKind::Reply,
                    ticket: post.ticket,
                    reply_to: Some(post.id),
                    body: text.clone(),
                })?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// Every write named by `lines` of a grouped list: a kind, then its
    /// writes and runs.
    fn named(lines: &str) -> HashSet<String> {
        let mut out = HashSet::new();
        for line in lines.lines() {
            // The list's own lines: its head, its last line, a part's first.
            if ["A-", "Part ", "Continued ", "card: "]
                .iter()
                .any(|own| line.starts_with(own))
            {
                continue;
            }
            // A kind may hold spaces: it ends at the last space before the
            // first write.
            let first = line.split(", ").next().unwrap_or(line);
            let Some((what, _)) = first.rsplit_once(' ') else {
                continue;
            };
            for token in line[what.len() + 1..].split(", ") {
                match token.split_once("..") {
                    Some((from, to)) => {
                        let (prefix, a) = from.rsplit_once('-').unwrap();
                        let b: u64 = to.rsplit_once('-').unwrap().1.parse().unwrap();
                        for n in a.parse::<u64>().unwrap()..=b {
                            out.insert(format!("{what} {prefix}-{n}"));
                        }
                    }
                    None => {
                        out.insert(format!("{what} {token}"));
                    }
                }
            }
        }
        out
    }

    #[test]
    fn a_list_over_the_details_room_is_grouped_and_loses_no_write() {
        // 6000 writes at 12 bytes a line are 72 KB, over the post's room.
        let writes: Vec<String> = (0..6000)
            .map(|n| format!("post P-{}", 1000 + 2 * n))
            .collect();
        assert!(writes.join("\n").len() > POST_MAX_BYTES);
        let (card, more) = compacted_card("surveyor", 7, vec![words("t-1")], &writes);
        assert!(more.is_empty(), "{} continuations", more.len());
        let stored = card.stored_detail();
        assert!(card.body().len() + stored.len() <= POST_MAX_BYTES);
        assert!(!stored.contains('…'), "the detail was cut");
        let expected: HashSet<String> = writes.iter().cloned().collect();
        assert_eq!(named(&stored), expected);
    }

    #[test]
    fn consecutive_writes_are_a_range_in_a_grouped_detail() {
        let writes: Vec<String> = (1..=9000).map(|n| format!("post P-{n}")).collect();
        let list = writes_detail(1, &writes, 20_000).unwrap();
        assert_eq!(list.detail, "A-1 wrote, grouped:\npost P-1..P-9000");
        assert!(list.more.is_empty());
    }

    /// D-527-1: a grouped list over the post's room goes on in parts, each
    /// of whole lines, numbered, the detail saying how many follow.
    #[test]
    fn a_grouped_list_over_the_room_continues_in_numbered_parts_of_whole_lines() {
        // 20,000 writes of two kinds, none consecutive: well over a post.
        let writes: Vec<String> = (0..20_000)
            .map(|n| match n % 2 {
                0 => format!("post P-{}", 3 * n),
                _ => format!("journal line J-{}", 3 * n),
            })
            .collect();
        let (card, more) = compacted_card("surveyor", 7, vec![words("t-1")], &writes);
        let stored = card.stored_detail();
        assert!(card.body().len() + stored.len() <= POST_MAX_BYTES);
        assert!(!stored.contains('…'), "the detail was cut");
        let n = more.len();
        assert!(n >= 2, "{n} continuations");
        assert!(
            stored.ends_with(&format!("Continued in {n} more posts in this topic.")),
            "{}",
            &stored[stored.len().saturating_sub(100)..]
        );
        let mut all = stored.clone();
        for (k, part) in more.iter().enumerate() {
            assert!(
                part.len() <= BODY_MAX_BYTES,
                "part {k}: {} bytes",
                part.len()
            );
            let (first, rest) = part.split_once('\n').unwrap();
            assert_eq!(first, format!("Part {} of {n}.", k + 1));
            // Whole lines: each starts with its kind.
            for line in rest.lines() {
                assert!(
                    line.starts_with("post P-") || line.starts_with("journal line J-"),
                    "a cut line: {line:.60}"
                );
            }
            all.push('\n');
            all.push_str(rest);
        }
        let expected: HashSet<String> = writes.iter().cloned().collect();
        assert_eq!(named(&all), expected);
        // Kinds keep their grouped order: every post line before a journal line.
        let kinds: Vec<bool> = all
            .lines()
            .filter(|line| line.starts_with("post ") || line.starts_with("journal "))
            .map(|line| line.starts_with("journal "))
            .collect();
        assert!(kinds.windows(2).all(|pair| pair[0] <= pair[1]));
    }

    /// D-527-1: the role the alert wakes reads every write in its topic.
    #[test]
    fn every_write_of_a_long_list_is_in_the_alerts_topic() {
        let (store, _) = crate::store::testing::store();
        let writes: Vec<String> = (0..12_000).map(|n| format!("post P-{}", 2 * n)).collect();
        let (card, more) = compacted_card("surveyor", 7, vec![words("t-1")], &writes);
        assert!(!more.is_empty());
        let post = store
            .write_card(PostKind::Alert, "surveyor", None, None, &card)
            .unwrap();
        store.continue_card(&post, &more).unwrap();
        let topic = store.topic(post.id).unwrap();
        let mut all = String::new();
        all.push_str(topic.root.detail.as_deref().unwrap());
        for reply in &topic.replies {
            assert_eq!(reply.sender, "yardd");
            assert_eq!(reply.addressee, "surveyor");
            all.push('\n');
            all.push_str(&reply.body);
        }
        assert_eq!(topic.replies.len(), more.len());
        let expected: HashSet<String> = writes.iter().cloned().collect();
        assert_eq!(named(&all), expected);
    }
}
