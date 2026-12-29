//! The releases a `release:` wait reads.

use super::*;

fn page(list: &str, page: u32, entries: &[String]) -> Reply {
    reply(
        &format!("GET /repos/example/widgets/{list}?per_page=100&page={page}"),
        200,
        &format!("[{}]", entries.join(",")),
    )
}

#[test]
fn releases_past_the_first_ten_pages_are_listed_with_their_tags_commits() {
    let mut script = vec![installation(), token(1)];
    for (list, of) in [("releases", 0), ("tags", 1)] {
        let entry = |n: u32| match of {
            0 => format!(r#"{{"tag_name": "v{n}", "draft": false, "prerelease": false}}"#),
            _ => format!(r#"{{"name": "v{n}", "commit": {{"sha": "c{n}"}}}}"#),
        };
        for number in 0..10 {
            let entries: Vec<String> = (0..100).map(|n| entry(number * 100 + n)).collect();
            script.push(page(list, number + 1, &entries));
        }
        script.push(page(list, 11, &[entry(1000)]));
    }
    let stub = Stub::start(script);
    let releases = harness(&stub, "releases-pages")
        .code_host
        .releases(REPO)
        .unwrap();
    assert_eq!(releases.len(), 1001);
    assert_eq!(releases[1000].tag, "v1000");
    assert_eq!(releases[1000].sha, "c1000");
}
