//! The repo-wide list of issue comments, and the import that reads it.

use std::collections::BTreeSet;
use std::sync::Mutex;

use super::*;

/// A comment the stub's repo holds.
#[derive(Clone, Copy)]
struct Held {
    id: u64,
    issue: i64,
    /// Seconds into 2026-12-01 at which it was last updated.
    updated: u32,
}

fn stamp(second: u32) -> String {
    let (hour, minute) = (second / 3600, second / 60 % 60);
    format!("2026-12-01T{hour:02}:{minute:02}:{:02}Z", second % 60)
}

fn parameter(line: &str, name: &str) -> Option<String> {
    let (_, query) = line.split_once('?')?;
    query.split(['&', ' ']).find_map(|pair| {
        let value = pair.strip_prefix(name)?.strip_prefix('=')?;
        Some(value.replace("%3A", ":"))
    })
}

fn json(comment: &Held) -> String {
    let Held { id, issue, updated } = *comment;
    let body = match id {
        1 => "D-1-1 Keep it.".to_string(),
        2 => "## Plan\\nDo it.".to_string(),
        id => format!("note {id}"),
    };
    format!(
        r#"{{"id": {id}, "body": "{body}", "user": {{"login": "member"}},
            "issue_url": "https://api.github.com/repos/example/widgets/issues/{issue}",
            "html_url": "https://github.com/example/widgets/issues/{issue}#issuecomment-{id}",
            "created_at": "{}", "updated_at": "{}"}}"#,
        stamp(u32::try_from(id % 80_000).unwrap()),
        stamp(updated),
    )
}

/// A page of `held` as GitHub lists it: by update then id, from `since`,
/// and no page past the 300th.
fn page(held: &[Held], line: &str) -> Reply {
    let number: usize = parameter(line, "page").unwrap().parse().unwrap();
    if number > 300 {
        return reply("", 422, r#"{"message": "pagination is limited"}"#);
    }
    let since = parameter(line, "since").unwrap_or_default();
    let mut listed: Vec<&Held> = held.iter().filter(|c| stamp(c.updated) > since).collect();
    listed.sort_by_key(|c| (c.updated, c.id));
    let items: Vec<String> = listed
        .into_iter()
        .skip((number - 1) * 100)
        .take(100)
        .map(json)
        .collect();
    reply("", 200, &format!("[{}]", items.join(",")))
}

/// A stub of the repo-wide list that changes `held` as `change` says before
/// answering the request of that number, counted from 1.
fn listing(held: Vec<Held>, change: impl Fn(usize, &mut Vec<Held>) + Send + 'static) -> Stub {
    let state = Mutex::new((0, held));
    Stub::serve(move |line| {
        if line.ends_with("/installation") {
            return installation();
        }
        if line.ends_with("/access_tokens") {
            return token(1);
        }
        let mut state = state.lock().unwrap();
        let (asked, held) = &mut *state;
        *asked += 1;
        change(*asked, held);
        page(held, line)
    })
}

/// `count` comments on issue 1, the one of id `n` updated at `second(n)`.
fn held(count: u64, second: impl Fn(u64) -> u32) -> Vec<Held> {
    (1..=count)
        .map(|id| Held {
            id,
            issue: 1,
            updated: second(id),
        })
        .collect()
}

/// The id of each comment the adapter read, in the order it gave them.
fn ids(h: &Harness) -> Vec<u64> {
    h.code_host
        .repo_comments(REPO, 1)
        .unwrap()
        .unwrap()
        .iter()
        .map(|(_, c)| c.url.rsplit('-').next().unwrap().parse().unwrap())
        .collect()
}

fn seconds(n: u64) -> u32 {
    u32::try_from(n).unwrap()
}

#[test]
fn more_pages_than_githubs_limit_are_all_read_by_since() {
    const COUNT: u64 = 30_250;
    let stub = listing(held(COUNT, seconds), |_, _| {});
    let h = harness(&stub, "comments-limit");

    assert_eq!(ids(&h), (1..=COUNT).collect::<Vec<_>>());
    let asked = stub.lines();
    assert!(asked.len() < 320, "{}", asked.len());
}

#[test]
fn a_comment_edited_or_deleted_while_reading_gives_no_duplicate_and_no_gap() {
    // After the first page, one read comment is edited, so it moves to the
    // end, and another is deleted: every later one moves two places up.
    let stub = listing(held(250, seconds), |asked, held| {
        if asked == 2 {
            held.retain(|c| c.id != 6);
            held.iter_mut().find(|c| c.id == 5).unwrap().updated = 9_000;
        }
    });
    let h = harness(&stub, "comments-moved");

    assert_eq!(ids(&h), (1..=250).collect::<Vec<_>>());
}

#[test]
fn comments_of_one_second_past_a_page_are_read_again_when_one_moves() {
    // All of one second, so only page numbers reach them. One already read
    // goes while the second page is asked for, and comment 101 moves to the
    // first page.
    let stub = listing(held(250, |_| 50), |asked, held| {
        if asked == 3 {
            held.retain(|c| c.id != 6);
        }
    });
    let h = harness(&stub, "comments-one-second");

    let read = ids(&h);
    let unique: BTreeSet<u64> = read.iter().copied().collect();
    assert_eq!(unique.len(), read.len(), "a duplicate");
    assert_eq!(unique, (1..=250).collect::<BTreeSet<_>>());
}

#[test]
fn one_second_filling_every_page_github_gives_is_left_to_the_issues() {
    // `since` cannot move past the second, and page 301 is refused.
    let stub = listing(held(30_001, |_| 50), |_, _| {});
    let h = harness(&stub, "comments-one-second-limit");

    let read = h.code_host.repo_comments(REPO, 1_000).unwrap();

    assert!(read.is_none(), "{:?}", read.map(|read| read.len()));
    let asked = stub.lines();
    let last = asked.last().unwrap();
    assert_eq!(parameter(last, "page").as_deref(), Some("300"), "{last}");
}

const IMPORT: &str = r#"
[repos."example/widgets".import]
skip_labels = ["security"]
ruling_pattern = '(?m)^(D-\d+-\d+)\b'
plan_pattern = '(?m)^## Plan'
"#;

/// Open issues 1 to 3 and closed 4 to 403, two comments each; issue 403 is
/// skipped, and 900 is a pull request. With `long_list`, the comment list
/// says it has more pages than there are issues.
fn repo(long_list: bool) -> Stub {
    let comments: Vec<Held> = (1..=2 * 404_u64)
        .map(|id| Held {
            id,
            issue: match i64::try_from(id.div_ceil(2)).unwrap() {
                404 => 900,
                issue => issue,
            },
            updated: seconds(id),
        })
        .collect();
    Stub::serve(move |line| {
        if line.ends_with("/installation") {
            return installation();
        }
        if line.ends_with("/access_tokens") {
            return token(1);
        }
        if line.contains("/issues/comments?") {
            let answer = page(&comments, line);
            return match long_list {
                true => answer.header(
                    "link",
                    "<https://api.github.com/x?per_page=100&page=2>; rel=\"next\", \
                     <https://api.github.com/x?per_page=100&page=5000>; rel=\"last\"",
                ),
                false => answer,
            };
        }
        if let Some((_, rest)) = line.split_once("/issues/") {
            let issue: i64 = rest.split('/').next().unwrap().parse().unwrap();
            let items: Vec<String> = comments
                .iter()
                .filter(|c| c.issue == issue)
                .map(json)
                .collect();
            return reply("", 200, &format!("[{}]", items.join(",")));
        }
        let numbers: Vec<i64> = match parameter(line, "state").as_deref() {
            Some("open") => (1..=3).collect(),
            _ => (4..=403).collect(),
        };
        let number: usize = parameter(line, "page").unwrap().parse().unwrap();
        let items: Vec<String> = numbers
            .into_iter()
            .skip((number - 1) * 100)
            .take(100)
            .map(|n| {
                let label = if n == 403 { "security" } else { "bug" };
                format!(
                    r#"{{"number": {n}, "title": "Issue {n}", "body": "Text.",
                        "labels": [{{"name": "{label}"}}], "milestone": null,
                        "user": {{"login": "member"}}, "state": "open"}}"#
                )
            })
            .collect();
        reply("", 200, &format!("[{}]", items.join(",")))
    })
}

#[test]
fn an_import_reads_the_same_from_the_list_in_far_fewer_requests() {
    let config = crate::config::Config::parse(
        &(crate::config::testing::full("yard.db") + IMPORT),
        Path::new("etc"),
    )
    .unwrap();
    let import = |long_list, test| {
        let stub = repo(long_list);
        let h = harness(&stub, test);
        let plan = crate::import::plan(
            &h.store,
            &config,
            &h.code_host,
            REPO,
            &Default::default(),
            "surveyor",
        )
        .unwrap();
        (plan, stub.lines())
    };

    let (listed, asked) = import(false, "import-listed");
    let (one_by_one, asked_one_by_one) = import(true, "import-one-by-one");

    assert_eq!(listed, one_by_one);
    // 402 issues taken, each with its two comments; the closed ones' bodies.
    assert_eq!(
        listed.archive.iter().map(Vec::len).sum::<usize>(),
        2 * 402 + 399
    );
    assert!(asked.len() < 25, "{}: {asked:?}", asked.len());
    assert!(asked_one_by_one.len() > 402, "{}", asked_one_by_one.len());
}
