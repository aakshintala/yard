//! Invented showcase reads and their tests, shared by the web sample and tests.

#[cfg(test)]
use crate::client;
use crate::client::{Answer, Fetch, Method, NoAnswer};
use serde_json::Value;
use std::collections::BTreeMap;

macro_rules! data {
    ($name:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/showcase/",
            $name,
            ".json"
        ))
    };
}

const READS: &[(&str, &str)] = &[
    ("/api/nav", data!("nav")),
    ("/api/needs-you", data!("needs-you")),
    ("/api/inbox", data!("inbox")),
    ("/api/recent", data!("recent")),
    ("/api/search", data!("search")),
    ("/api/settings", data!("settings")),
    ("/api/push", data!("push")),
    ("/api/system", data!("system")),
    ("/api/rounds", data!("rounds")),
    ("/api/reports?range=week", data!("reports/week")),
    ("/api/reports?range=30d", data!("reports/30d")),
    ("/api/reports?range=90d", data!("reports/90d")),
    ("/api/reports/standing", data!("reports/standing")),
    ("/api/works/orchard/shelf", data!("channels/orchard-shelf")),
    ("/api/works/lantern/shelf", data!("channels/lantern-shelf")),
    ("/api/works/meadow/shelf", data!("channels/meadow-shelf")),
    ("/api/direct/harbor/shelf", data!("direct/harbor-shelf")),
    ("/api/direct/mosaic/shelf", data!("direct/mosaic-shelf")),
    ("/api/direct/thimble/shelf", data!("direct/thimble-shelf")),
    ("/api/general/shelf", data!("shelf")),
    ("/api/topics?general=1", data!("channels/general")),
    ("/api/topics?work=orchard", data!("channels/orchard")),
    ("/api/topics?work=lantern", data!("channels/lantern")),
    ("/api/topics?work=meadow", data!("channels/meadow")),
    ("/api/roles", data!("roles/list")),
    ("/api/roles/harbor", data!("roles/harbor")),
    ("/api/roles/mosaic", data!("roles/mosaic")),
    ("/api/roles/thimble", data!("roles/thimble")),
    ("/api/direct/harbor", data!("direct/harbor")),
    ("/api/direct/mosaic", data!("direct/mosaic")),
    ("/api/direct/thimble", data!("direct/thimble")),
    ("/api/topics/1", data!("topics/1")),
    ("/api/topics/2", data!("topics/2")),
    ("/api/topics/3", data!("topics/3")),
    ("/api/topics/4", data!("topics/4")),
    ("/api/topics/5", data!("topics/5")),
    ("/api/topics/6", data!("topics/6")),
    ("/api/topics/7", data!("topics/7")),
    ("/api/topics/8", data!("topics/8")),
    ("/api/topics/9", data!("topics/9")),
    ("/api/topics/10", data!("topics/10")),
    ("/api/topics/11", data!("topics/11")),
    ("/api/tickets", data!("tickets/list")),
    ("/api/tickets?state=closed", data!("tickets/closed")),
    (
        "/api/tickets/t-101/sessions",
        data!("tickets/t-101-sessions"),
    ),
    (
        "/api/tickets/t-102/sessions",
        data!("tickets/t-102-sessions"),
    ),
    (
        "/api/tickets/t-103/sessions",
        data!("tickets/t-103-sessions"),
    ),
    (
        "/api/tickets/t-104/sessions",
        data!("tickets/t-104-sessions"),
    ),
    (
        "/api/tickets/t-105/sessions",
        data!("tickets/t-105-sessions"),
    ),
    (
        "/api/tickets/t-106/sessions",
        data!("tickets/t-106-sessions"),
    ),
    (
        "/api/tickets/t-107/sessions",
        data!("tickets/t-107-sessions"),
    ),
    (
        "/api/tickets/t-108/sessions",
        data!("tickets/t-108-sessions"),
    ),
    (
        "/api/tickets/t-109/sessions",
        data!("tickets/t-109-sessions"),
    ),
    (
        "/api/tickets/t-110/sessions",
        data!("tickets/t-110-sessions"),
    ),
    ("/api/tickets/t-101", data!("tickets/t-101")),
    ("/api/tickets/t-102", data!("tickets/t-102")),
    ("/api/tickets/t-103", data!("tickets/t-103")),
    ("/api/tickets/t-104", data!("tickets/t-104")),
    ("/api/tickets/t-105", data!("tickets/t-105")),
    ("/api/tickets/t-106", data!("tickets/t-106")),
    ("/api/tickets/t-107", data!("tickets/t-107")),
    ("/api/tickets/t-108", data!("tickets/t-108")),
    ("/api/tickets/t-109", data!("tickets/t-109")),
    ("/api/tickets/t-110", data!("tickets/t-110")),
];

fn times(value: &mut Value, delta: i64, newest: &mut i64) {
    match value {
        Value::Number(n)
            if n.as_i64()
                .is_some_and(|n| (1_000_000_000_000..10_000_000_000_000).contains(&n)) =>
        {
            let time = n.as_i64().unwrap();
            *newest = (*newest).max(time);
            *n = (time + delta).into();
        }
        Value::Array(values) => values.iter_mut().for_each(|v| times(v, delta, newest)),
        Value::Object(values) => values.values_mut().for_each(|v| times(v, delta, newest)),
        _ => {}
    }
}

pub(crate) struct Showcase(BTreeMap<&'static str, String>);
impl Showcase {
    pub(crate) fn new(now: i64) -> Self {
        let mut reads: Vec<_> = READS
            .iter()
            .map(|(p, s)| (*p, serde_json::from_str::<Value>(s).unwrap()))
            .collect();
        let mut newest = 0;
        for (_, value) in &mut reads {
            times(value, 0, &mut newest);
        }
        let delta = now - 120_000 - newest;
        for (_, value) in &mut reads {
            times(value, delta, &mut 0);
        }
        Self(reads.into_iter().map(|(p, v)| (p, v.to_string())).collect())
    }
    fn body(&self, path: &str) -> Option<&str> {
        self.0.get(path).map(String::as_str)
    }
}

impl Fetch for Showcase {
    fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
        let path = url
            .splitn(4, '/')
            .nth(3)
            .map(|p| format!("/{p}"))
            .unwrap_or_default();
        let (base, query) = path.split_once('?').unwrap_or((&path, ""));
        let params: BTreeMap<_, _> = query.split('&').filter_map(|p| p.split_once('=')).collect();
        let key = match base {
            "/api/search" => "/api/search".to_string(),
            "/api/topics" if params.contains_key("general") => "/api/topics?general=1".to_string(),
            "/api/topics" if params.contains_key("work") => {
                format!("/api/topics?work={}", params["work"])
            }
            "/api/topics" if params.contains_key("role") => {
                format!("/api/direct/{}", params["role"])
            }
            "/api/tickets" if params.get("state") == Some(&"closed") => {
                "/api/tickets?state=closed".to_string()
            }
            "/api/reports" => format!(
                "/api/reports?range={}",
                params.get("range").unwrap_or(&"week")
            ),
            _ => base.to_string(),
        };
        Ok(match self.body(&key) {
            Some(body) => Answer {
                status: 200,
                body: body.to_string(),
            },
            None => Answer {
                status: 501,
                body: r#"{"ok":false,"detail":"This isn't part of the demo."}"#.to_string(),
            },
        })
    }
    fn send_with(
        &self,
        _: Method,
        _: &str,
        _: &[u8],
        _: &[(&str, &str)],
    ) -> Result<Answer, NoAnswer> {
        Ok(Answer {
            status: 501,
            body: r#"{"ok":false,"detail":"This is a demo, so nothing is sent."}"#.to_string(),
        })
    }
}

#[cfg(test)]
const ORIGIN: &str = crate::sample::ORIGIN;

#[test]
fn showcase_reads_and_links_match_screens() {
    use client::{reports, shelf, topics};
    let s = Showcase::new(1_900_000_000_000);
    for (path, _) in READS {
        assert_eq!(
            s.get(&format!("{ORIGIN}{path}")).unwrap().status,
            200,
            "{path}"
        );
    }
    let nav = client::nav::get(&s, ORIGIN).unwrap();
    assert_eq!(nav.works.len(), 3);
    let mut count = 0;
    for work in &nav.works {
        let channel = topics::Channel::Work(work.slug.clone());
        let page = topics::get(&s, ORIGIN, &channel, None).unwrap();
        assert_eq!(page.next_before, None);
        shelf::get(&s, ORIGIN, &shelf::Of::Channel(channel)).unwrap();
        for row in page.topics {
            let thread = client::thread::get(&s, ORIGIN, row.id).unwrap();
            assert_eq!(thread.id, row.id);
            assert_eq!(thread.work.as_deref(), Some(work.slug.as_str()));
            for role in thread
                .members
                .iter()
                .chain(thread.posts.iter().map(|p| &p.sender))
            {
                if role != "owner" {
                    client::roles::get(&s, ORIGIN, role).unwrap();
                }
            }
            for id in thread
                .ticket
                .iter()
                .chain(thread.posts.iter().filter_map(|p| p.ticket.as_ref()))
            {
                assert!(client::ticket::get(&s, ORIGIN, id).unwrap().is_some());
            }
            for post in &thread.posts {
                assert!(post.files.is_empty());
            }
            count += 1;
        }
    }
    // General's threads are on the first screen: each is placed in no channel.
    let general_page = topics::get(&s, ORIGIN, &topics::Channel::General, None).unwrap();
    assert_eq!(general_page.topics.len(), 3);
    for row in general_page.topics {
        let thread = client::thread::get(&s, ORIGIN, row.id).unwrap();
        assert_eq!(thread.id, row.id);
        assert_eq!(thread.work, None);
        assert_eq!(thread.title, row.title);
        count += 1;
    }
    assert_eq!(count, 11);
    let waiting = client::thread::get(&s, ORIGIN, 1).unwrap();
    assert_eq!(waiting.owes, ["owner"]);
    assert!(waiting.posts[0].question.is_some());
    assert_eq!(
        client::thread::get(&s, ORIGIN, 2).unwrap().posts[0].kind,
        "decision"
    );
    let history = client::ticket::get(&s, ORIGIN, "t-103").unwrap().unwrap();
    assert_eq!(
        history
            .phases
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        ["Build", "Check", "Fix", "Review", "Merged"]
    );
    assert_eq!(
        history.phases[1].steps[0].stands_out.as_ref().unwrap(),
        "failure"
    );
    assert!(
        history.phases[2].steps.iter().any(|step| step
            .text
            .as_deref()
            .unwrap_or("")
            .contains("retried"))
    );
    let general = topics::Channel::General;
    assert!(
        topics::get(&s, ORIGIN, &general, None)
            .unwrap()
            .next_before
            .is_none()
    );
    shelf::get(&s, ORIGIN, &shelf::Of::Channel(general)).unwrap();
    for role in client::roles::names(&s, ORIGIN).unwrap() {
        client::roles::get(&s, ORIGIN, &role).unwrap();
        assert!(
            client::direct::get(&s, ORIGIN, &role, None)
                .unwrap()
                .next_before
                .is_none()
        );
        assert!(
            client::roles::threads(&s, ORIGIN, &role, None)
                .unwrap()
                .next_before
                .is_none()
        );
        shelf::get(&s, ORIGIN, &shelf::Of::Direct(role)).unwrap();
    }
    let mut tickets = client::tickets::get(&s, ORIGIN).unwrap();
    let (closed, next) = client::tickets::closed(&s, ORIGIN, None, None).unwrap();
    assert!(next.is_none());
    tickets.extend(closed);
    assert_eq!(tickets.len(), 10);
    for row in tickets {
        assert!(client::ticket::get(&s, ORIGIN, &row.id).unwrap().is_some());
        client::ticket::sessions(&s, ORIGIN, &row.id).unwrap();
    }
    let needs = client::needs_you::get(&s, ORIGIN).unwrap();
    for row in needs.topics {
        client::thread::get(&s, ORIGIN, row.id).unwrap();
    }
    client::inbox::get(&s, ORIGIN).unwrap();
    let recent = client::recent::get(&s, ORIGIN, None).unwrap();
    assert!(recent.next_before.is_none());
    for row in recent.topics {
        client::thread::get(&s, ORIGIN, row.thread.id).unwrap();
    }
    let query = |words: &str| client::search::Query {
        words: words.into(),
        ..Default::default()
    };
    let first = client::search::get(&s, ORIGIN, &query("one"), None).unwrap();
    assert_eq!(
        first,
        client::search::get(&s, ORIGIN, &query("another"), None).unwrap()
    );
    assert!(first.next_before.is_none());
    for result in first.results {
        match result {
            client::search::Found::Topic(t) => {
                client::thread::get(&s, ORIGIN, t.id).unwrap();
            }
            client::search::Found::Ticket(t) => {
                client::ticket::get(&s, ORIGIN, &t.id).unwrap().unwrap();
            }
            client::search::Found::Session(_) => panic!("no sessions in showcase search"),
        }
    }
    client::settings::get(&s, ORIGIN).unwrap();
    client::push::get(&s, ORIGIN).unwrap();
    client::system::get(&s, ORIGIN).unwrap();
    client::rounds::get(&s, ORIGIN).unwrap();
    for range in reports::Range::ALL {
        reports::week(&s, ORIGIN, range, None).unwrap();
    }
    reports::standing(&s, ORIGIN).unwrap();
    let refused = s.get(&format!("{ORIGIN}/api/missing")).unwrap();
    assert_eq!(refused.status, 501);
    assert_eq!(
        serde_json::from_str::<Value>(&refused.body).unwrap()["detail"],
        "This isn't part of the demo."
    );
    let refused = s
        .send(Method::Post, &format!("{ORIGIN}/api/topics"), b"{}")
        .unwrap();
    assert_eq!(refused.status, 501);
    assert_eq!(
        serde_json::from_str::<Value>(&refused.body).unwrap()["detail"],
        "This is a demo, so nothing is sent."
    );
}

#[test]
fn showcase_times_and_private_words() {
    fn collect(value: &Value, out: &mut Vec<i64>) {
        match value {
            Value::Number(n) => {
                if let Some(n) = n
                    .as_i64()
                    .filter(|n| (1_000_000_000_000..10_000_000_000_000).contains(n))
                {
                    out.push(n);
                }
            }
            Value::Array(v) => {
                for x in v {
                    collect(x, out);
                }
            }
            Value::Object(v) => {
                for x in v.values() {
                    collect(x, out);
                }
            }
            _ => {}
        }
    }
    let now = 1_900_000_000_000;
    let s = Showcase::new(now);
    let mut original = Vec::new();
    let mut shifted = Vec::new();
    for (path, body) in READS {
        collect(&serde_json::from_str(body).unwrap(), &mut original);
        collect(
            &serde_json::from_str(s.body(path).unwrap()).unwrap(),
            &mut shifted,
        );
    }
    assert_eq!(original.len(), shifted.len());
    assert_eq!(original.iter().max(), Some(&1_767_226_080_000));
    assert_eq!(shifted.iter().max(), Some(&(now - 120_000)));
    let delta = now - 120_000 - 1_767_226_080_000;
    for (before, after) in original.iter().zip(&shifted) {
        assert_eq!(*after - *before, delta);
    }

    fn scan(dir: &std::path::Path) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                scan(&path);
                continue;
            }
            assert_eq!(path.extension().and_then(|s| s.to_str()), Some("json"));
            let content = std::fs::read_to_string(&path).unwrap();
            assert!(
                READS.iter().any(|(_, body)| *body == content),
                "unregistered read: {}",
                path.display()
            );
            let text = content.to_ascii_lowercase();
            for forbidden in [
                "github", "/home/", "/users/", "/var/", ".ts.net", "@", "http",
            ] {
                assert!(
                    !text.contains(forbidden),
                    "{} contains {forbidden}",
                    path.display()
                );
            }
            for word in text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
                assert!(
                    ![
                        "fiber",
                        "flywheel",
                        "surveyor",
                        "switchyard",
                        "coordinator",
                        "design",
                        "chief",
                        "forge",
                        "box",
                        "mac",
                        "claude",
                        "codex",
                        "muse",
                        "rune"
                    ]
                    .contains(&word),
                    "{} contains {word}",
                    path.display()
                );
            }
        }
    }
    scan(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("showcase"));
}
