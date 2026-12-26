//! A thread read's `refs[]` (console-api.md, `GET /api/topics/{id}`, the
//! `refs[]` row): each ticket the thread names or filed, once, for the app's
//! rail.

use serde_json::{Value, json};

use crate::store::{OWNER, PostKind, Store, StoreError, TicketState, Topic};
use crate::types::{IssueNumber, TicketId};

/// The tickets the thread's posts name, in the order first named, then those
/// filed from it that no post names, by id. A ticket is filed from the thread
/// when the activation that filed it was started by the thread: its subject
/// is a post in it, or, in a park thread, the park.
pub(super) fn of(
    store: &Store,
    topic: &Topic,
    ready: &mut super::tickets::ReadyList,
) -> Result<Vec<Value>, StoreError> {
    let posts: Vec<_> = std::iter::once(&topic.root)
        .chain(&topic.replies)
        .filter(|post| post.kind != PostKind::Event && !post.turn)
        .collect();
    let ids: Vec<i64> = posts.iter().map(|post| post.id).collect();
    let parked = topic
        .root
        .ticket
        .filter(|_| topic.root.kind == PostKind::Park);
    let mut made = Vec::new();
    for (ticket, park) in store.tickets_filed_from(&ids, parked)? {
        let here = match park {
            Some(seq) => super::topics::park_root(store, seq)? == Some(topic.root.id),
            None => true,
        };
        if here && !made.contains(&ticket) {
            made.push(ticket);
        }
    }
    let mut named: Vec<TicketId> = Vec::new();
    for post in &posts {
        for name in names(&post.body) {
            let ticket = match name {
                Name::Ticket(id) => match store.ticket(id) {
                    Ok(ticket) => Some(ticket.id),
                    Err(StoreError::NoTicket(_)) => None,
                    Err(e) => return Err(e),
                },
                Name::Issue(repo, issue) => store.ticket_for_issue(&repo, issue)?,
            };
            if let Some(ticket) = ticket.filter(|t| !named.contains(t)) {
                named.push(ticket);
            }
        }
    }
    let rest: Vec<TicketId> = made
        .iter()
        .filter(|ticket| !named.contains(ticket))
        .copied()
        .collect();
    named
        .into_iter()
        .chain(rest)
        .map(|id| {
            let ticket = store.ticket(id)?;
            let waits = ticket.state == TicketState::Open
                && store
                    .open_park(id)?
                    .is_some_and(|park| park.addressee == OWNER);
            Ok(json!({
                "id": id.to_string(),
                "title": ticket.title,
                "state": super::tickets::state_with_ready(store, ticket.clone(), ready)?,
                "made_here": made.contains(&id),
                "waits_on_owner": waits,
                "ref": ticket.github_issue.map_or(id.to_string(), |n| format!("#{}", n.0)),
            }))
        })
        .collect()
}

/// A ticket's name in a post.
#[derive(Debug, PartialEq, Eq)]
enum Name {
    /// `t-<n>`.
    Ticket(TicketId),
    /// The address of an issue: `https://github.com/<owner>/<repo>/issues/<n>`.
    Issue(String, IssueNumber),
}

/// The ticket names in `body`, in order. `t-45` is not read out of `t-451`,
/// `at-45` or `t-45x`.
fn names(body: &str) -> Vec<Name> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut found = Vec::new();
    for (at, _) in body.match_indices("t-") {
        if body[..at]
            .chars()
            .next_back()
            .is_some_and(|c| word(c) || c == '-')
        {
            continue;
        }
        let digits: String = body[at + 2..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        let after = body[at + 2 + digits.len()..].chars().next();
        if digits.is_empty() || after.is_some_and(word) {
            continue;
        }
        if let Ok(n) = digits.parse() {
            found.push((at, Name::Ticket(TicketId(n))));
        }
    }
    // ASCII lowercasing keeps every byte offset, so `at` indexes `body`.
    let lower = body.to_ascii_lowercase();
    for (colon, _) in lower.match_indices("://") {
        let before = &lower[..colon];
        let Some(scheme) = ["https", "http"].into_iter().find(|s| before.ends_with(s)) else {
            continue;
        };
        let at = colon - scheme.len();
        if body[..at].chars().next_back().is_some_and(word) {
            continue;
        }
        let from = colon + 3;
        let Some(slash) = body[from..].find('/') else {
            continue;
        };
        let host = &body[from..from + slash];
        if !(host.eq_ignore_ascii_case("github.com") || host.eq_ignore_ascii_case("www.github.com"))
        {
            continue;
        }
        let rest = &body[from + slash + 1..];
        let parts: Vec<&str> = rest.splitn(4, '/').collect();
        let [owner, repo, "issues", tail] = parts[..] else {
            continue;
        };
        let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
        let after = tail[digits.len()..].chars().next();
        if owner.is_empty() || repo.is_empty() || after.is_some_and(word) {
            continue;
        }
        if let Ok(n) = digits.parse() {
            found.push((at, Name::Issue(format!("{owner}/{repo}"), IssueNumber(n))));
        }
    }
    found.sort_by_key(|(at, _)| *at);
    found.into_iter().map(|(_, name)| name).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_reads_ticket_names_and_issue_addresses_in_order() {
        let body = "See https://github.com/example/yard/issues/12, then t-4 and (t-9).";
        assert_eq!(
            names(body),
            vec![
                Name::Issue("example/yard".into(), IssueNumber(12)),
                Name::Ticket(TicketId(4)),
                Name::Ticket(TicketId(9)),
            ]
        );
    }

    #[test]
    fn names_skips_a_name_inside_a_word_or_number() {
        assert_eq!(names("at-4 t-45x t-4_"), vec![]);
        assert_eq!(
            names("https://github.com/a/b/issues/3a https://github.com/a/b/pull/3"),
            vec![]
        );
        assert_eq!(names("t-"), vec![]);
    }

    #[test]
    fn names_reads_the_github_host_not_a_longer_one_and_in_any_case() {
        let issue = |s: &str| names(s) == vec![Name::Issue("a/b".into(), IssueNumber(3))];
        assert!(issue("https://GITHUB.COM/a/b/issues/3"));
        assert!(issue("see http://github.com/a/b/issues/3."));
        assert!(issue("https://www.github.com/a/b/issues/3"));
        assert!(!issue("https://notgithub.com/a/b/issues/3"));
        assert!(!issue("https://x.github.com/a/b/issues/3"));
        assert!(!issue("https://evil.test/github.com/a/b/issues/3"));
        assert!(!issue("https://evil.test/?github.com/a/b/issues/3"));
        assert!(!issue(
            "https://evil.test/?u=https://github.com.evil.test/a/b/issues/3"
        ));
        assert!(!issue("github.com/a/b/issues/3"));
    }
}
