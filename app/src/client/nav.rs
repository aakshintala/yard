//! `GET /api/nav`: the left column.

use serde::Deserialize;

use super::{Fetch, ReadError};

/// `GET <origin>/api/nav`.
pub fn get(fetch: &dyn Fetch, origin: &str) -> Result<Nav, ReadError> {
    super::read(fetch, &format!("{origin}/api/nav"))
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Nav {
    pub needs_you: u32,
    pub merged_today: u32,
    pub works: Vec<Work>,
    pub general: Counts,
    pub direct: Vec<Direct>,
    pub system: System,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Work {
    pub slug: String,
    pub name: String,
    pub kind: String,
    pub open: u32,
    pub needs_you: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Counts {
    pub open: u32,
    pub needs_you: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Direct {
    pub role: String,
    pub needs_you: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct System {
    pub state: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    #[test]
    fn nav_reads_the_fixture() {
        let fake = Fake::console();
        let nav = get(&fake, "https://yard.example.ts.net").unwrap();
        assert_eq!(fake.asked(), ["https://yard.example.ts.net/api/nav"]);
        assert_eq!((nav.needs_you, nav.merged_today), (3, 31));
        assert_eq!(nav.works[0].slug, "eval");
        assert_eq!(
            nav.general,
            Counts {
                open: 2,
                needs_you: 1
            }
        );
        assert_eq!(nav.direct[0].role, "surveyor");
        assert_eq!(nav.system.state, "running");
    }
}
