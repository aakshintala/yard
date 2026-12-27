//! `GET /api/recent`: the owner's threads in latest-activity order (console-api.md).

use serde::Deserialize;

use super::{Fetch, ReadError, inbox::Unread};

/// A missing endpoint means the server predates Recent; other failures are retriable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecentError {
    Unsupported,
    Read(ReadError),
}

/// Read the first page, or the page before a previous page's cursor.
pub fn get(fetch: &dyn Fetch, origin: &str, before: Option<u64>) -> Result<Recent, RecentError> {
    let url = match before {
        Some(before) => format!("{origin}/api/recent?before={before}"),
        None => format!("{origin}/api/recent"),
    };
    let answer = fetch
        .get(&url)
        .map_err(|_| RecentError::Read(ReadError::NoAnswer))?;
    if answer.status == 404 {
        return Err(RecentError::Unsupported);
    }
    super::read_with(Ok(answer), &url).map_err(RecentError::Read)
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Recent {
    pub topics: Vec<Row>,
    pub next_before: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Row {
    #[serde(flatten)]
    pub thread: Unread,
    pub unread: bool,
    pub marked: bool,
    pub replies: u64,
    #[serde(default)]
    pub owes: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    #[test]
    fn cursor_is_sent_and_old_servers_are_distinguished() {
        let fake = Fake::answering(404, "");
        assert_eq!(
            get(&fake, "https://yard.example.ts.net", Some(42)),
            Err(RecentError::Unsupported)
        );
        assert_eq!(
            fake.asked(),
            ["https://yard.example.ts.net/api/recent?before=42"]
        );
        let fake = Fake::answering(503, "");
        assert_eq!(
            get(&fake, "https://yard.example.ts.net", None),
            Err(RecentError::Read(ReadError::NotYard))
        );
    }

    #[test]
    fn reads_the_server_order_and_read_state() {
        let fake = Fake::console();
        let page = get(&fake, "https://yard.example.ts.net", None).unwrap();
        assert_eq!(fake.asked(), ["https://yard.example.ts.net/api/recent"]);
        assert_eq!(
            page.topics.iter().map(|r| r.thread.id).collect::<Vec<_>>(),
            [14, 13, 12, 11]
        );
        assert!(!page.topics[0].unread);
        assert!(page.topics[1].unread);
        assert_eq!(page.next_before, None);
    }
}
