//! The skills pack index, `GET /api/skills` (console-api.md, GET /api/skills).

use serde::Deserialize;

use super::{Fetch, ReadError};

/// Reads the latest pack index, including whether a pack is configured or has been read yet.
pub(crate) fn get(fetch: &dyn Fetch, origin: &str) -> Result<Pack, ReadError> {
    super::read(fetch, &format!("{origin}/api/skills"))
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Pack {
    pub(crate) configured: bool,
    pub(crate) version: Option<String>,
    pub(crate) read_at: Option<i64>,
    pub(crate) skills: Vec<Skill>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Skill {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) bytes: u64,
}

impl Pack {
    /// Matches the picker query, putting name prefixes ahead of other name or description hits.
    /// A stable partition preserves the pack's order within each group.
    pub(crate) fn choices(&self, query: &str) -> Vec<&Skill> {
        if !self.configured {
            return Vec::new();
        }
        let query = query.to_lowercase();
        let (first, rest): (Vec<_>, Vec<_>) = self
            .skills
            .iter()
            .partition(|skill| skill.name.to_lowercase().starts_with(&query));
        first
            .into_iter()
            .chain(rest.into_iter().filter(|skill| {
                skill.name.to_lowercase().contains(&query)
                    || skill.description.to_lowercase().contains(&query)
            }))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    #[test]
    fn choices_put_name_prefixes_before_other_matches_and_ignore_case() {
        let pack: Pack = serde_json::from_str(
            r#"{"configured":true,"version":"v1","read_at":1,"skills":[
                {"name":"code-review","description":"Review code","bytes":1},
                {"name":"reviewer","description":"Inspect","bytes":1},
                {"name":"plan","description":"Prepare a REVIEW","bytes":1},
                {"name":"review","description":"Check","bytes":1},
                {"name":"write","description":"Draft","bytes":1}
            ]}"#,
        )
        .unwrap();
        let names = |q| {
            pack.choices(q)
                .into_iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names("ReViEw"),
            ["reviewer", "review", "code-review", "plan"]
        );
        assert!(names("missing").is_empty());
        assert_eq!(names("").len(), 5);
        let mut unconfigured = pack.clone();
        unconfigured.configured = false;
        assert!(unconfigured.choices("").is_empty());
    }

    #[test]
    fn reads_the_pack_index_and_distinguishes_an_unconfigured_pack() {
        let fake = Fake::console();
        let pack = get(&fake, "https://yard.example").unwrap();
        assert_eq!(fake.asked(), ["https://yard.example/api/skills"]);
        assert!(pack.configured);
        assert_eq!(pack.read_at, Some(1796200000000));
        assert_eq!(pack.skills[0].name, "code-review");
        assert_eq!(
            pack.skills[0].description,
            "Review a change against the repo's standards and its ticket."
        );
        let empty: Pack = serde_json::from_str(
            r#"{"configured":false,"version":null,"read_at":null,"skills":[]}"#,
        )
        .unwrap();
        assert!(!empty.configured);
        assert!(empty.skills.is_empty());
    }
}
