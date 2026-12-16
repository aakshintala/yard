use super::*;
use crate::store::testing::{store, ticket};
use crate::store::{NewTicket, TicketKind};
use crate::types::{TicketId, Tier};

fn ranks(store: &Store) -> Vec<(String, String, i64)> {
    store
        .milestone_list(None)
        .unwrap()
        .into_iter()
        .map(|row| (row.repo, row.name, row.rank))
        .collect()
}

fn owned(rows: &[(&str, &str, i64)]) -> Vec<(String, String, i64)> {
    rows.iter()
        .map(|(repo, name, rank)| (repo.to_string(), name.to_string(), *rank))
        .collect()
}

fn in_repo(store: &Store, repo: &str, title: &str, milestone: &str) -> TicketId {
    let new = NewTicket {
        github_issue: None,
        repo: repo.to_string(),
        title: title.to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let id = store.new_ticket(&new).unwrap().id;
    store.set_milestone(id, Some(milestone)).unwrap();
    id
}

const W: &str = "example/widgets";

#[test]
fn a_series_word_gives_its_area_label() {
    let cases = [
        ("Console 62: a page", Some("area:console")),
        ("Worker W9: a fix", Some("area:worker")),
        ("Review rounds 3: a cap", Some("area:review-rounds")),
        ("RR11: a diagnosis", Some("area:rr")),
        ("docs: a typo", None),
        ("Host fails test: on the Mac", None),
        ("No colon 4 here", None),
        ("12: only a number", None),
    ];
    for (title, label) in cases {
        assert_eq!(series_label(title).as_deref(), label, "{title}");
    }
}

#[test]
fn the_config_list_seeds_the_order_once_then_first_use_follows() {
    let (store, _) = store();
    in_repo(&store, W, "a", "v3");
    in_repo(&store, W, "b", "v1");
    in_repo(&store, W, "c", "v2");
    let config = Milestones::from([(W.to_string(), vec!["v2".to_string(), "v9".to_string()])]);
    store.seed_milestones(&config).unwrap();
    assert_eq!(
        ranks(&store),
        owned(&[(W, "v2", 1), (W, "v9", 2), (W, "v3", 3), (W, "v1", 4)])
    );
    // Read once: a later list changes nothing.
    let later = Milestones::from([(W.to_string(), vec!["v1".to_string()])]);
    store.seed_milestones(&later).unwrap();
    assert_eq!(ranks(&store)[0], (W.to_string(), "v2".to_string(), 1));
}

/// Two opens both see the mark; the first seeds, and a rank command lands
/// before the second takes the lock. The second must not seed again.
#[test]
fn an_open_that_waited_for_the_lock_does_not_seed_again() {
    use crate::ports::clock::SystemClock;
    use std::sync::Arc;
    let dir = crate::testing::TempDir::new("milestones", "seed");
    let path = dir.path().join("yard.db");
    let first = Store::open(&path, Arc::new(SystemClock)).unwrap();
    in_repo(&first, W, "a", "v1");
    in_repo(&first, W, "b", "v2");
    let second = Store::open(&path, Arc::new(SystemClock)).unwrap();
    // The second has read the mark; the first then seeds and commits before
    // the second takes the lock.
    assert!(second.milestones_pending().unwrap());
    first.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    first
        .conn
        .execute("DELETE FROM milestones_config_pending", [])
        .unwrap();
    first.conn.execute_batch("COMMIT").unwrap();
    let config = Milestones::from([(W.to_string(), vec!["v2".to_string(), "v1".to_string()])]);
    second.seed_milestones_locked(&config).unwrap();
    assert_eq!(ranks(&second), owned(&[(W, "v1", 1), (W, "v2", 2)]));
}

#[test]
fn a_milestone_named_later_is_ranked_last() {
    let (store, _) = store();
    let first = ticket(&store, "first", &[]).id;
    let second = ticket(&store, "second", &[]).id;
    store.set_milestone(first, Some("v2")).unwrap();
    store.set_milestone(second, Some("v1")).unwrap();
    store.set_milestone(first, Some("v2")).unwrap();
    assert_eq!(ranks(&store), owned(&[(W, "v2", 1), (W, "v1", 2)]));
}

#[test]
fn ranking_moves_a_milestone_and_shifts_those_between() {
    let (store, _) = store();
    for name in ["a", "b", "c", "d"] {
        in_repo(&store, W, name, name);
    }
    // Up: d to 2.
    let up = store
        .rank_milestone(None, "d", 2, "surveyor", "d unblocks b")
        .unwrap();
    assert_eq!((up.from, up.to), (4, 2));
    assert_eq!(
        ranks(&store),
        owned(&[(W, "a", 1), (W, "d", 2), (W, "b", 3), (W, "c", 4)])
    );
    // Down, past the end: a to the end.
    let down = store
        .rank_milestone(None, "a", 9, "admin", "a can wait")
        .unwrap();
    assert_eq!((down.from, down.to), (1, 4));
    assert_eq!(
        ranks(&store),
        owned(&[(W, "d", 1), (W, "b", 2), (W, "c", 3), (W, "a", 4)])
    );
    assert_eq!(
        store.milestone_events().unwrap(),
        vec![
            serde_json::json!({"repo": W, "name": "d", "from": 4, "to": 2,
                "by": "surveyor", "why": "d unblocks b"}),
            serde_json::json!({"repo": W, "name": "a", "from": 1, "to": 4,
                "by": "admin", "why": "a can wait"}),
        ]
    );
}

#[test]
fn a_lane_an_unknown_name_and_a_missing_why_are_refused() {
    let (store, _) = store();
    in_repo(&store, W, "a", "v1");
    in_repo(&store, W, "b", "v2");
    let refused = |by: &str, name: &str, to: i64, why: &str| {
        store
            .rank_milestone(None, name, to, by, why)
            .unwrap_err()
            .to_string()
    };
    assert!(refused("lane:t-1", "v2", 1, "w").contains("may not rank"));
    assert!(refused("surveyor", "v7", 1, "w").contains("no milestone \"v7\""));
    assert!(refused("surveyor", "v2", 1, " ").contains("--why"));
    assert!(refused("surveyor", "v2", 0, "w").contains("count from 1"));
    assert_eq!(ranks(&store), owned(&[(W, "v1", 1), (W, "v2", 2)]));
    assert!(store.milestone_events().unwrap().is_empty());
}

#[test]
fn two_repos_sharing_a_name_keep_their_own_ranks_and_need_the_repo() {
    let (store, _) = store();
    const G: &str = "example/gadgets";
    in_repo(&store, W, "a", "v1");
    in_repo(&store, W, "b", "v2");
    in_repo(&store, G, "c", "v2");
    in_repo(&store, G, "d", "v1");
    let refused = store
        .rank_milestone(None, "v2", 1, "surveyor", "w")
        .unwrap_err()
        .to_string();
    assert!(refused.contains("--repo"), "{refused}");
    store
        .rank_milestone(Some(W), "v2", 1, "surveyor", "w")
        .unwrap();
    assert_eq!(
        ranks(&store),
        owned(&[(G, "v2", 1), (G, "v1", 2), (W, "v2", 1), (W, "v1", 2)])
    );
    assert_eq!(store.milestone_events().unwrap()[0]["repo"], W);
}

#[test]
fn the_list_counts_open_and_done_and_takes_a_repo() {
    let (store, _) = store();
    const G: &str = "example/gadgets";
    let done = in_repo(&store, W, "a", "v1");
    in_repo(&store, W, "b", "v1");
    in_repo(&store, W, "c", "v2");
    in_repo(&store, G, "d", "v1");
    store.close_ticket(done).unwrap();
    let row = |repo: &str, name: &str, rank, open, done| MilestoneRow {
        repo: repo.to_string(),
        name: name.to_string(),
        rank,
        open,
        done,
    };
    assert_eq!(
        store.milestone_list(None).unwrap(),
        vec![
            row(G, "v1", 1, 1, 0),
            row(W, "v1", 1, 1, 1),
            row(W, "v2", 2, 1, 0)
        ]
    );
    assert_eq!(
        store.milestone_list(Some(G)).unwrap(),
        vec![row(G, "v1", 1, 1, 0)]
    );
}

#[test]
fn a_channel_of_kind_design_is_refused() {
    let (store, _) = store();
    let design = store.conn.execute(
        "INSERT INTO works (slug, name, kind, scope, opened_by, at, last_at)
         VALUES ('d', 'D', 'design', 's', 'surveyor', 1, 1)",
        [],
    );
    assert!(design.is_err());
}

/// Every file under `dir`, recursively.
fn files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            // Third-party files: fonts, vendored code.
            if path.file_name().is_some_and(|name| {
                ["node_modules", "fonts", "vendor"].contains(&name.to_str().unwrap_or(""))
            }) {
                continue;
            }
            out.extend(files(&path));
        } else {
            out.push(path);
        }
    }
    out
}

/// The files under `dirs` (relative to the crate) whose text holds `word`
/// as a whole word, any case.
fn naming(dirs: &[&str], word: &str) -> Vec<std::path::PathBuf> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let word = word.to_lowercase();
    dirs.iter()
        .flat_map(|dir| files(&root.join(dir)))
        .filter(|path| {
            let Ok(text) = std::fs::read_to_string(path) else {
                return false;
            };
            text.to_lowercase()
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .any(|token| token == word)
        })
        .collect()
}

#[test]
fn no_code_or_page_names_a_goal() {
    // Spelt in two halves so this file does not name it.
    let word = ["go", "al"].concat();
    assert_eq!(
        naming(&["src", "console"], &word),
        Vec::<std::path::PathBuf>::new()
    );
    let plural = ["go", "als"].concat();
    assert_eq!(
        naming(&["src", "console"], &plural),
        Vec::<std::path::PathBuf>::new()
    );
}

/// Whether `text` holds `word` as a whole word, any case.
fn names(text: &str, word: &str) -> bool {
    let word = word.to_lowercase();
    text.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .any(|token| token == word)
}

/// The production code in a dispatcher file at `relative` (to the crate):
/// none for a file under a `tests` directory, and the rest without its
/// `#[cfg(test)]` items. Tests' fixtures may name what production must not,
/// such as a GitHub job's runner labels.
fn production_text(relative: &std::path::Path, text: &str) -> Option<String> {
    if relative
        .components()
        .any(|part| part.as_os_str() == "tests")
    {
        return None;
    }
    let mut kept = Vec::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        if line.trim() != "#[cfg(test)]" {
            kept.push(line);
            continue;
        }
        // The item the attribute gates, rustfmt'd: more attributes, then
        // lines up to one that closes it. A one-line item ends in `;` or
        // `}`; otherwise the close is a line at the attribute's indent that
        // starts with `}`, or with `)` or `]` and ends in `;`.
        let indent = &line[..line.len() - line.trim_start().len()];
        let mut first = true;
        for inner in lines.by_ref() {
            let trimmed = inner.trim_end();
            if first && inner.trim_start().starts_with("#[") {
                continue;
            }
            let at_indent = trimmed.strip_prefix(indent).filter(|r| !r.starts_with(' '));
            let closes = at_indent.is_some_and(|rest| {
                rest.starts_with('}')
                    || ((rest.starts_with(')') || rest.starts_with(']')) && rest.ends_with(';'))
            });
            if closes || (first && (trimmed.ends_with(';') || trimmed.ends_with('}'))) {
                break;
            }
            first = false;
        }
    }
    Some(kept.join("\n"))
}

#[test]
fn no_dispatcher_path_reads_a_label() {
    // The dispatcher never reads a ticket's labels: milestones decide. The
    // one exception is placement by a repo's `host_for_label` (worker.md
    // section 6), which picks a host, not an order, and is kept to
    // `dispatcher/kinds.rs`.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let placement_by_label = root.join("src/dispatcher/kinds.rs");
    let mut paths = files(&root.join("src/dispatcher"));
    paths.retain(|path| *path != placement_by_label);
    paths.push(root.join("src/dispatcher.rs"));
    let found: Vec<_> = paths
        .into_iter()
        .filter(|path| {
            let text = std::fs::read_to_string(path).unwrap_or_default();
            let relative = path.strip_prefix(root).unwrap();
            // dispatcher.rs is held to any `labels` in its text, as before.
            let strict = relative == std::path::Path::new("src/dispatcher.rs");
            production_text(relative, &text).is_some_and(|code| {
                names(&code, "labels") || (strict && code.to_lowercase().contains("labels"))
            })
        })
        .collect();
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn the_label_scan_skips_test_fixtures_but_not_production_code() {
    let fixture = r#"{"labels": ["ubuntu-latest"]}"#;
    let under_tests = std::path::Path::new("src/dispatcher/tests/main_read.rs");
    assert_eq!(production_text(under_tests, fixture), None);

    let file = std::path::Path::new("src/dispatcher/builds.rs");
    let gated = "fn run() {}\n\n#[cfg(test)]\nmod tests {\n    fn f() {\n        let labels = 1;\n    }\n}\n\nfn after() {}\n";
    let code = production_text(file, gated).unwrap();
    assert!(!names(&code, "labels"), "{code}");
    assert!(code.contains("fn after()"), "{code}");

    let one_line = "#[cfg(test)]\nuse labels;\nfn run() {}\n";
    assert!(!names(&production_text(file, one_line).unwrap(), "labels"));

    // Multiline gated items end where they close, not at the next bare `}`.
    let tail = "fn read(t: &Ticket) -> usize {\n    t.labels.len()\n}\n";
    for gated in [
        "#[cfg(test)]\nuse crate::{\n    Foo,\n};\n",
        "#[cfg(test)]\nconst F: Foo = Foo {\n    labels: 1,\n};\n",
        "#[cfg(test)]\n#[allow(dead_code)]\nmod fixtures {\n    fn f() { let labels = 1; }\n}\n",
        "#[cfg(test)]\nfn f(\n    labels: u8,\n) -> u8 {\n    labels\n}\n",
        "#[cfg(test)]\nconst G: Foo = make(\n    labels,\n);\n",
    ] {
        let code = production_text(file, &format!("{gated}{tail}")).unwrap();
        assert!(code.contains("t.labels"), "{gated}: {code}");
        assert_eq!(code.matches("labels").count(), 1, "{gated}: {code}");
    }

    let production = "fn read(ticket: &Ticket) -> usize {\n    ticket.labels.len()\n}\n";
    assert!(names(&production_text(file, production).unwrap(), "labels"));
    let top = std::path::Path::new("src/dispatcher.rs");
    assert!(names(&production_text(top, production).unwrap(), "labels"));
}
