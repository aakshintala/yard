//! `GET /api/roles/{name}`: a role's status sheet, which a role's Direct page opens (console-api.md,
//! "A role's sheet"); and the threads it has with the owner, `GET /api/topics?state=any&role=<name>`.

use serde::Deserialize;

use super::topics::{Page, escape};
use super::{Fetch, ReadError};

/// `GET <origin>/api/roles`: the names of the console's roles, which `@` lists when no nav has
/// been read (t-1155).
pub fn names(fetch: &dyn Fetch, origin: &str) -> Result<Vec<String>, ReadError> {
    #[derive(Deserialize)]
    struct List {
        roles: Vec<Named>,
    }
    #[derive(Deserialize)]
    struct Named {
        name: String,
    }
    let list: List = super::read(fetch, &format!("{origin}/api/roles"))?;
    Ok(list.roles.into_iter().map(|r| r.name).collect())
}

/// `GET <origin>/api/roles/<name>`.
pub fn get(fetch: &dyn Fetch, origin: &str, name: &str) -> Result<Role, ReadError> {
    super::read(fetch, &format!("{origin}/api/roles/{}", escape(name)))
}

/// `GET <origin>/api/topics?state=any&role=<name>`: every thread the role has with the owner,
/// newest last post first, 20 to a page, with their `total`; `before` is the page before's
/// `next_before`.
pub fn threads(
    fetch: &dyn Fetch,
    origin: &str,
    name: &str,
    before: Option<i64>,
) -> Result<Page, ReadError> {
    let mut url = format!("{origin}/api/topics?state=any&role={}", escape(name));
    if let Some(before) = before {
        url += &format!("&before={before}");
    }
    super::read(fetch, &url)
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Role {
    pub name: String,
    #[serde(default)]
    pub doing: Option<String>,
    #[serde(default)]
    pub since: Option<i64>,
    #[serde(default)]
    pub waiting: Vec<String>,
    /// `working`, `idle` or `stuck`; none for a role yard does not run as jobs.
    #[serde(default)]
    pub state: Option<String>,
    /// Why it is stuck: `failed`, `timeout` or `waited`.
    #[serde(default)]
    pub cause: Option<String>,
    /// When an idle role's newest job ended.
    #[serde(default)]
    pub idle_since: Option<i64>,
    #[serde(default)]
    pub running: Vec<Running>,
    /// Its queued jobs, counted apart from the running ones.
    #[serde(default)]
    pub queued: u32,
    /// Today's posts the role sent.
    #[serde(default)]
    pub posts: Vec<Post>,
    #[serde(default)]
    pub lessons: Vec<Lesson>,
    #[serde(default)]
    pub lessons_changed_7d: u32,
    #[serde(default)]
    pub commitments: Vec<Commitment>,
    #[serde(default)]
    pub repo_decisions: Vec<RepoDecision>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Running {
    pub subject: String,
    pub started_at: i64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Post {
    pub id: u64,
    pub at: i64,
    /// `decision` or `alert`.
    pub kind: String,
    #[serde(default)]
    pub lines: Vec<String>,
    #[serde(default)]
    pub decision: Option<Decision>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Decision {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub ratified_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Lesson {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub scope: Vec<String>,
    pub text: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Commitment {
    pub id: String,
    pub trigger: String,
    pub text: String,
    #[serde(default)]
    pub fired_at: Option<i64>,
    #[serde(default)]
    pub repeat: bool,
    #[serde(default)]
    pub fires: u64,
    #[serde(default)]
    pub tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RepoDecision {
    pub id: String,
    pub repo: String,
    pub doc: String,
    /// `pending` or `lapsed`.
    pub state: String,
    pub text: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    const ORIGIN: &str = "https://yard.example.ts.net";

    #[test]
    fn a_role_sheet_reads_every_list() {
        let fake = Fake::console();
        let role = get(&fake, ORIGIN, "flywheel").unwrap();
        assert_eq!(fake.asked(), [format!("{ORIGIN}/api/roles/flywheel")]);
        assert_eq!(role.doing.as_deref(), Some("holding t-56 until t-38 lands"));
        assert_eq!(role.waiting.len(), 3);
        assert_eq!(role.lessons.len(), 3);
        assert_eq!(role.lessons_changed_7d, 4);
        assert_eq!(role.commitments.len(), 3);
        assert_eq!(role.repo_decisions[0].state, "lapsed");
        let d = role.posts.iter().find(|p| p.id == 20).unwrap();
        assert_eq!(
            d.decision.as_ref().unwrap().ratified_by.as_deref(),
            Some("surveyor")
        );
    }

    #[test]
    fn a_role_threads_with_the_owner_are_newest_first() {
        let fake = Fake::console();
        let page = threads(&fake, ORIGIN, "flywheel", None).unwrap();
        assert_eq!(
            fake.asked(),
            [format!("{ORIGIN}/api/topics?state=any&role=flywheel")]
        );
        let ids: Vec<u64> = page.topics.iter().map(|t| t.id).collect();
        assert_eq!(ids, [215, 100, 102]);
        assert!(get(&fake, ORIGIN, "nobody").is_err());
    }
}
