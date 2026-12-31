//! The list of a compacted activation's writes on its alert
//! (`docs/design/roles.md`, section 10): a short list in the evidence line,
//! a longer one whole under the detail, one write to a line or grouped by
//! kind, and a grouped list still too long for the detail continued in
//! replies in the alert's topic, whole lines only (D-527-1).

use crate::store::cards::{BODY_MAX_BYTES, Card, POST_MAX_BYTES, Part, cap, first_line, words};
use crate::store::posts::{NewPost, Post, PostKind};
use crate::store::{Store, StoreError};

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
pub(crate) fn writes_evidence(id: i64, writes: &[String]) -> String {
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
pub(crate) struct WritesList {
    pub(crate) detail: String,
    /// Each starts "Part <k> of <n>."; empty when the detail holds all.
    pub(crate) more: Vec<String>,
}

/// Every write of a list [`writes_evidence`] cut, for the card's detail;
/// none for a list that line holds whole. `room` is what the detail may
/// take of the post: a list longer than it is grouped by what was written,
/// with runs of consecutive numbers as `P-5..P-9`, and a grouped list
/// still longer goes on in [`WritesList::more`], whole lines only, the
/// detail ending with how many follow. No write is cut.
pub(crate) fn writes_detail(id: i64, writes: &[String], room: usize) -> Option<WritesList> {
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
    let all: Vec<&str> = std::iter::once(head.as_str())
        .chain(lines.iter().map(String::as_str))
        .collect();
    Some(continued(&all, room))
}

/// `lines` as a detail of at most `room` bytes, ending with how many posts
/// follow, and the replies that hold the rest, whole lines only; the first
/// line stays in the detail. The detail keeps room for its last line, each
/// part for its first.
fn continued(lines: &[&str], room: usize) -> WritesList {
    const TAIL: usize = 64;
    if lines.join("\n").len() <= room {
        return WritesList {
            detail: lines.join("\n"),
            more: Vec::new(),
        };
    }
    let mut shown = vec![lines[0]];
    let mut size = lines[0].len();
    let mut split = lines.len();
    for (at, line) in lines.iter().enumerate().skip(1) {
        if size + 1 + line.len() + TAIL > room {
            split = at;
            break;
        }
        size += 1 + line.len();
        shown.push(line);
    }
    let parts = pack(lines[split..].iter().copied(), BODY_MAX_BYTES - TAIL);
    let n = parts.len();
    let follow = match n {
        0 => None,
        1 => Some("Continued in 1 more post in this topic.".to_string()),
        _ => Some(format!("Continued in {n} more posts in this topic.")),
    };
    shown.extend(follow.as_deref());
    WritesList {
        detail: shown.join("\n"),
        more: parts
            .iter()
            .enumerate()
            .map(|(k, part)| format!("Part {} of {n}.\n{part}", k + 1))
            .collect(),
    }
}

/// The list a card's `detail` and the replies `more` that continue it
/// hold, laid out again for a card whose text leaves the detail `room`:
/// the owner's copy of an alert, whose text its hand-off reason grew. Every
/// line stays, whole, and the count the detail ends with is the new one.
/// None for a detail that holds no list.
pub(crate) fn reflow(detail: &str, more: &[String], room: usize) -> Option<WritesList> {
    let mut lines: Vec<&str> = detail.lines().collect();
    let listed = lines.iter().any(|line| {
        line.starts_with("A-") && (line.ends_with(" wrote:") || line.ends_with(" wrote, grouped:"))
    });
    if !listed {
        return None;
    }
    if lines
        .last()
        .is_some_and(|line| line.starts_with("Continued in ") && line.ends_with(" in this topic."))
    {
        lines.pop();
    }
    for part in more {
        lines.extend(part.lines().skip(1));
    }
    Some(continued(&lines, room.saturating_sub(KEY_SLACK)))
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
pub(crate) fn compacted_card(
    role: &str,
    id: i64,
    doing: Vec<Part>,
    writes: &[String],
) -> (Card, Vec<String>) {
    let mut parts = vec![
        crate::store::cards::fill(cap(role)),
        words(" was compacted on "),
    ];
    parts.extend(doing);
    parts.push(words(", started again fresh"));
    let mut card = Card {
        first: first_line(&parts),
        means: "What it wrote after the compaction may rest on context it had lost.".to_string(),
        act: vec![format!("{} checks each write listed below.", cap(role))],
        evidence: vec![
            "The harness compacted its session and yard activation restore did not run".to_string(),
            writes_evidence(id, writes),
        ],
        controls: Vec::new(),
        detail: None,
        key: None,
    };
    let list = writes_detail(id, writes, POST_MAX_BYTES.saturating_sub(card.held_len()));
    let more = list
        .as_ref()
        .map(|list| list.more.clone())
        .unwrap_or_default();
    card.detail = list.map(|list| list.detail);
    (card, more)
}

impl Store {
    /// The texts of the replies that continue the card `root`'s list
    /// ([`Store::continue_card`]), in the order written: what a card copied
    /// to the owner carries over, so that its "Continued in n more posts"
    /// is true in its own topic (D-527-1).
    pub(in crate::store) fn continuations(&self, root: i64) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT body FROM posts
             WHERE topic = ?1 AND reply_to = ?1 AND kind = 'post' AND sender = ?2
               AND body GLOB 'Part [0-9]* of [0-9]*.*'
             ORDER BY id",
        )?;
        let bodies = statement.query_map(
            rusqlite::params![root, crate::store::commitments::YARDD],
            |row| row.get(0),
        )?;
        Ok(bodies.collect::<Result<_, _>>()?)
    }

    /// Write each of `more` as a reply from `yardd` to the card `post`, in
    /// its topic and to the same role, in the caller's transaction, so that
    /// the role the card wakes finds its list whole (D-527-1).
    pub(in crate::store) fn continue_card(
        &self,
        post: &Post,
        more: &[String],
    ) -> Result<(), StoreError> {
        self.joined(|| {
            for text in more {
                self.new_post(&NewPost {
                    sender: crate::store::commitments::YARDD.to_string(),
                    addressee: None,
                    kind: PostKind::Post,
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
            // The list's own lines: its head, its last line, a part's first;
            // and the card's controls, evidence and a hand-off reason too
            // long for its line, kept in the detail.
            if [
                "A-",
                "Part ",
                "Continued ",
                "card: ",
                "activation A-",
                "- ",
                "Ask ",
                "Switchyard: ",
            ]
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
            assert_eq!(reply.addressee, "all");
            all.push('\n');
            all.push_str(&reply.body);
        }
        assert_eq!(topic.replies.len(), more.len());
        let expected: HashSet<String> = writes.iter().cloned().collect();
        assert_eq!(named(&all), expected);
    }
    // The tests below end real activations, so that the lists come from
    // the store's own record of what each wrote.

    use crate::store::activations::{Activating, Ended};
    use crate::store::posts::PostFilter;
    use crate::store::{Exit, ParkRouting, Started};

    /// 9,000 writes, none next to another: a grouped list well over a post.
    fn long_list() -> Vec<String> {
        (0..9000)
            .map(|n| format!("post P-{}", 100 + 2 * n))
            .collect()
    }

    /// A store where surveyor activates and switchyard, which takes the
    /// alerts of a failed activation, is waiting.
    fn routed() -> (Store, std::sync::Arc<crate::values::clock::fake::FakeClock>) {
        routed_to(&["switchyard"])
    }

    /// [`routed`], with `[alerts] activation_failed` listing `takers`, each
    /// of them waiting.
    fn routed_to(
        takers: &[&str],
    ) -> (Store, std::sync::Arc<crate::values::clock::fake::FakeClock>) {
        let (store, clock) = crate::store::testing::store();
        let mut routing = ParkRouting {
            roles: ["surveyor"]
                .iter()
                .chain(takers)
                .map(|r| r.to_string())
                .collect(),
            ..crate::store::testing::team()
        };
        routing.alerts.activation_failed = crate::values::authority::RoleList::of(takers);
        routing.activating.insert(
            "surveyor".to_string(),
            Activating {
                wake_on: Vec::new(),
                max_parallel: 3,
                max_tokens_per_day: None,
                improve_every_hours: 0,
                always_max_bytes: 8000,
            },
        );
        let store = store.with_routing(routing);
        for taker in takers {
            store.waiter_opened(taker, None).unwrap();
        }
        (store, clock)
    }

    /// A running activation of surveyor on `subject`, a restart of `retry_of`
    /// when given, that wrote `writes`.
    fn wrote(store: &Store, writes: &[String], retry_of: Option<i64>) -> i64 {
        let id = match retry_of {
            // The note that opened the subject queued it already.
            None => {
                let queued = store.startable_activations().unwrap();
                queued.iter().find(|row| row.role == "surveyor").unwrap().id
            }
            Some(first) => {
                store
                    .startable_activations()
                    .unwrap()
                    .into_iter()
                    .find(|row| row.retry_of == Some(first))
                    .unwrap()
                    .id
            }
        };
        let row = store.activation(id).unwrap();
        let started = Started {
            key: row.job_key(),
            ..Started::default()
        };
        store.mark_running(id, &started).unwrap();
        for write in writes {
            let reference: i64 = write.rsplit('-').next().unwrap().parse().unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO writes (kind, ref, op, activation, at)
                     VALUES ('post', ?1, 'new', ?2, 0)",
                    rusqlite::params![reference, id],
                )
                .unwrap();
        }
        id
    }

    /// A note from the owner to surveyor: it queues an activation.
    fn subject(store: &Store) {
        store
            .new_post(&NewPost {
                sender: "owner".to_string(),
                addressee: Some("surveyor".to_string()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "Look at this.".to_string(),
            })
            .unwrap();
    }

    /// The alerts `yardd` wrote to `to`.
    fn alerts_to(store: &Store, to: &str) -> Vec<Post> {
        let filter = PostFilter {
            addressee: to,
            after: 0,
            kind: Some(PostKind::Alert),
            open_questions: false,
        };
        store
            .read_posts(&filter)
            .unwrap()
            .into_iter()
            .filter(|post| post.kind == PostKind::Alert && post.sender == "yardd")
            .collect()
    }

    /// Every write named by the topic of `root`, its detail and its
    /// replies, checked to be what the detail says follows it.
    fn topic_writes(store: &Store, root: i64) -> HashSet<String> {
        let topic = store.topic(root).unwrap();
        let detail = topic.root.detail.clone().unwrap();
        let mut all = detail.clone();
        for (k, reply) in topic.replies.iter().enumerate() {
            assert_eq!(reply.sender, "yardd");
            assert!(
                reply.body.starts_with(&format!("Part {} of ", k + 1)),
                "{:.40}",
                reply.body
            );
            all.push('\n');
            all.push_str(&reply.body);
        }
        let n = topic.replies.len();
        assert!(n >= 1, "the list fits the detail: make it longer");
        let follow = match n {
            1 => "Continued in 1 more post in this topic.".to_string(),
            _ => format!("Continued in {n} more posts in this topic."),
        };
        assert!(
            detail.contains(&follow),
            "{n} replies, detail ends {:?}",
            &detail[detail.len().saturating_sub(120)..]
        );
        named(&all)
    }

    fn ended(store: &Store, id: i64, exit: Exit) {
        store.end_activation(id, exit, &Ended::default()).unwrap();
    }

    /// D-527-1, through an activation's end: a compacted end of an
    /// activation with a long list writes the alert and its parts.
    #[test]
    fn a_compacted_end_writes_every_write_in_the_alerts_topic() {
        let (store, _) = routed();
        let writes = long_list();
        subject(&store);
        let id = wrote(&store, &writes, None);
        ended(&store, id, Exit::Compacted);
        let [alert] = alerts_to(&store, "surveyor").try_into().unwrap();
        let expected: HashSet<String> = writes.iter().cloned().collect();
        assert_eq!(topic_writes(&store, alert.id), expected);
    }

    /// The second compacted end of a chain: one alert for the failure and
    /// the writes, its list continued in the same way.
    fn failed_twice(store: &Store, writes: &[String]) -> Post {
        subject(store);
        let first = wrote(store, &[], None);
        ended(store, first, Exit::Compacted);
        let second = wrote(store, writes, Some(first));
        ended(store, second, Exit::Compacted);
        let [alert] = alerts_to(store, "switchyard").try_into().unwrap();
        alert
    }

    #[test]
    fn a_failed_twice_alert_writes_every_write_in_its_topic() {
        let (store, _) = routed();
        let writes = long_list();
        let alert = failed_twice(&store, &writes);
        let expected: HashSet<String> = writes.iter().cloned().collect();
        assert_eq!(topic_writes(&store, alert.id), expected);
    }

    /// F-3475: a list too long for the detail goes on in the topic of every
    /// copy, not the first role's alone.
    #[test]
    fn a_long_list_continues_in_each_copys_topic() {
        let (store, _) = routed_to(&["switchyard", "pace"]);
        let writes = long_list();
        let alert = failed_twice(&store, &writes);
        let [copy] = alerts_to(&store, "pace").try_into().unwrap();
        assert_ne!(copy.id, alert.id);
        let expected: HashSet<String> = writes.iter().cloned().collect();
        assert_eq!(topic_writes(&store, alert.id), expected);
        assert_eq!(topic_writes(&store, copy.id), expected);
    }

    /// F-3474: a failed activation's alert is resolved by a role, and the
    /// holder of a copy is one: its close ends the alert, closes the
    /// primary's topic and the owner's card, and lets a repeat raise anew.
    #[test]
    fn a_roles_close_of_its_copy_ends_the_failed_activation_alert() {
        let (store, _) = routed_to(&["switchyard", "pace"]);
        let alert = failed_twice(&store, &[]);
        let card = store
            .hand_alert(alert.id, "switchyard", "the box needs hands")
            .unwrap();
        let [copy] = alerts_to(&store, "pace").try_into().unwrap();
        let [key] = <[String; 1]>::try_from(
            store
                .open_alert_keys(crate::store::alerts::AlertKind::ActivationFailed)
                .unwrap(),
        )
        .unwrap();
        store.resolve_topic(copy.id, "pace", Some("fixed")).unwrap();
        assert!(store.open_alert(&key).unwrap().is_none());
        assert!(!store.topic(alert.id).unwrap().open);
        assert!(!store.topic(card.id).unwrap().open);
    }

    /// F-3304: the owner's card of a failed-twice alert, handed on, holds
    /// every write too.
    #[test]
    fn a_failed_twice_alert_handed_to_the_owner_carries_its_parts() {
        let (store, _) = routed();
        let writes = long_list();
        let alert = failed_twice(&store, &writes);
        let card = store
            .hand_alert(alert.id, "switchyard", "the box needs hands")
            .unwrap();
        assert_eq!(card.addressee, "owner");
        let expected: HashSet<String> = writes.iter().cloned().collect();
        assert_eq!(topic_writes(&store, card.id), expected);
        // The role's own topic is as it was.
        assert_eq!(topic_writes(&store, alert.id), expected);
    }

    /// F-3392, F-3403: a long hand-off reason leaves the owner's detail
    /// less room than the role's had, and its list is laid out again for
    /// it: every write, and a count that is true there.
    #[test]
    fn a_long_hand_off_reason_leaves_the_owners_list_whole() {
        let (store, _) = routed();
        let writes = long_list();
        let alert = failed_twice(&store, &writes);
        let card = store
            .hand_alert(alert.id, "switchyard", &"x".repeat(20_000))
            .unwrap();
        let expected: HashSet<String> = writes.iter().cloned().collect();
        assert_eq!(topic_writes(&store, card.id), expected);
        assert_eq!(topic_writes(&store, alert.id), expected);
    }

    /// F-3403: a list the role's detail held whole, and the owner's cannot.
    #[test]
    fn a_list_the_role_held_whole_continues_in_the_owners_topic() {
        let (store, _) = routed();
        let writes: Vec<String> = (0..5500)
            .map(|n| format!("post P-{}", 100 + 2 * n))
            .collect();
        let alert = failed_twice(&store, &writes);
        let expected: HashSet<String> = writes.iter().cloned().collect();
        let own = store.topic(alert.id).unwrap();
        assert!(own.replies.is_empty(), "the role's detail holds it whole");
        assert_eq!(named(own.root.detail.as_deref().unwrap()), expected);
        let card = store
            .hand_alert(alert.id, "switchyard", &"x".repeat(20_000))
            .unwrap();
        assert_eq!(topic_writes(&store, card.id), expected);
    }

    /// F-3310: the same when nobody answered and the owner gets the card.
    #[test]
    fn a_failed_twice_alert_nobody_answered_reaches_the_owner_with_its_parts() {
        let (store, clock) = routed();
        let writes = long_list();
        let alert = failed_twice(&store, &writes);
        let id = store.alert_of_post(alert.id).unwrap().unwrap().id;
        clock.advance(std::time::Duration::from_secs(61 * 60));
        let card = store.quiet_card(id, 60).unwrap().expect("due");
        assert_eq!(card.addressee, "owner");
        let expected: HashSet<String> = writes.iter().cloned().collect();
        assert_eq!(topic_writes(&store, card.id), expected);
    }
}
