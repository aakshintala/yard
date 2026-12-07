//! `GET /api/needs-you`: the threads the owner owes, oldest first by `last_at`.

use serde::Deserialize;

use super::{Fetch, ReadError};

/// `GET <origin>/api/needs-you`.
pub fn get(fetch: &dyn Fetch, origin: &str) -> Result<NeedsYou, ReadError> {
    super::read(fetch, &format!("{origin}/api/needs-you"))
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct NeedsYou {
    pub topics: Vec<Owed>,
}

/// One thread the owner owes.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Owed {
    pub id: u64,
    pub title: String,
    /// The role whose post the owner owes.
    pub asked_by: String,
    pub last_at: i64,
    /// Its piece of work or stream; none for General.
    #[serde(default)]
    pub work: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    #[test]
    fn needs_you_reads_the_fixture() {
        let fake = Fake::console();
        let n = get(&fake, "https://yard.example.ts.net").unwrap();
        assert_eq!(fake.asked(), ["https://yard.example.ts.net/api/needs-you"]);
        assert_eq!(n.topics.len(), 3);
        assert_eq!(n.topics[0].id, 2);
        assert_eq!(n.topics[0].asked_by, "switchyard");
        assert_eq!(n.topics[0].work, None);
    }
}
