//! `GET /api/direct/{role}`: the threads between the owner and a role that have no piece of
//! work, open and done, in started order. A role's page draws them as a channel's entries.

use super::topics::Page;
use super::{Fetch, ReadError};

/// `GET <origin>/api/direct/<role>`, with `before` for the page of older threads.
pub(crate) fn get(
    fetch: &dyn Fetch,
    origin: &str,
    role: &str,
    before: Option<i64>,
) -> Result<Page, ReadError> {
    let role: String = role
        .bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    let mut url = format!("{origin}/api/direct/{role}");
    if let Some(before) = before {
        url += &format!("?before={before}");
    }
    super::read(fetch, &url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    const ORIGIN: &str = "https://yard.example.ts.net";

    #[test]
    fn a_role_page_reads_its_direct_threads() {
        let fake = Fake::console();
        let page = get(&fake, ORIGIN, "coordinator", None).unwrap();
        assert_eq!(fake.asked(), [format!("{ORIGIN}/api/direct/coordinator")]);
        assert_eq!(page.topics.len(), 1);
        assert_eq!(page.topics[0].id, 90);
        assert!(page.topics[0].new_replies());
        assert!(
            get(&fake, ORIGIN, "design", None)
                .unwrap()
                .topics
                .is_empty()
        );
    }
}
