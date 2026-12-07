//! `GET /api/topics/{id}`: one thread.

use serde::Deserialize;

use super::{Fetch, ReadError};

/// `GET <origin>/api/topics/<id>`.
pub fn get(fetch: &dyn Fetch, origin: &str, id: u64) -> Result<Thread, ReadError> {
    super::read(fetch, &format!("{origin}/api/topics/{id}"))
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Thread {
    pub id: u64,
    pub title: String,
    pub state: String,
    pub posts: Vec<Post>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Post {
    pub id: u64,
    /// Milliseconds since 1970 UTC; drawn with [`crate::time::stamp`].
    pub at: i64,
    pub sender: String,
    pub kind: String,
    pub text: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{Fake, thread::THREADS};

    const ORIGIN: &str = "https://yard.example.ts.net";

    #[test]
    fn every_thread_fixture_reads() {
        for (id, _) in THREADS {
            let fake = Fake::console();
            let t = get(&fake, ORIGIN, *id).unwrap();
            assert_eq!(t.id, *id);
            assert!(!t.posts.is_empty(), "thread {id} has posts");
        }
    }

    #[test]
    fn a_thread_reads_its_posts() {
        let t = get(&Fake::console(), ORIGIN, 1).unwrap();
        assert_eq!(t.posts[0].sender, "coordinator");
        assert_eq!(t.posts[0].at, 1_796_213_400_000);
        assert_eq!(t.posts[0].kind, "question");
    }
}
