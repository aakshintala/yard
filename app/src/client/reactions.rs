//! Reactions on a post (console-api.md, Screens, "Reactions"): read with each post and each
//! entry's root, added with `POST /api/posts/{id}/reactions` and removed with `DELETE` and the
//! same body.

use serde::Deserialize;
use serde_json::json;

use super::picture::{WriteError, write};
use super::{Fetch, Method};

/// One emoji on a post, with who used it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Reaction {
    pub(crate) emoji: String,
    #[serde(default)]
    pub(crate) by: Vec<String>,
}

/// Adds the owner's `emoji` to `post`, or takes it away.
pub(crate) fn react(
    fetch: &dyn Fetch,
    origin: &str,
    post: u64,
    emoji: &str,
    add: bool,
) -> Result<(), WriteError> {
    let url = format!("{origin}/api/posts/{post}/reactions");
    let method = if add { Method::Json } else { Method::Delete };
    let body = json!({ "emoji": emoji }).to_string();
    write(fetch, method, &url, body.as_bytes()).map(|_| ())
}

/// `reactions` with the owner's `emoji` added or taken away, as the console will hold them.
pub(crate) fn toggled(reactions: &[Reaction], emoji: &str, add: bool) -> Vec<Reaction> {
    let mut out = reactions.to_vec();
    match out.iter_mut().position(|r| r.emoji == emoji) {
        Some(i) => {
            out[i].by.retain(|b| b != "owner");
            if add {
                out[i].by.push("owner".into());
            } else if out[i].by.is_empty() {
                out.remove(i);
            }
        }
        None if add => out.push(Reaction {
            emoji: emoji.into(),
            by: vec!["owner".into()],
        }),
        None => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    #[test]
    fn a_reaction_is_added_with_post_and_removed_with_delete_and_the_same_body() {
        let fake = Fake::console();
        react(&fake, "http://yard", 91, "👀", true).unwrap();
        react(&fake, "http://yard", 91, "👀", false).unwrap();
        let written = fake.written();
        assert_eq!(written.len(), 2);
        assert!(matches!(written[0].0, Method::Json));
        assert!(matches!(written[1].0, Method::Delete));
        for (_, url, body) in &written {
            assert_eq!(url, "http://yard/api/posts/91/reactions");
            assert_eq!(body.as_slice(), r#"{"emoji":"👀"}"#.as_bytes());
        }
    }

    #[test]
    fn toggling_keeps_first_use_order_and_drops_an_emoji_no_one_holds() {
        let held = vec![
            Reaction {
                emoji: "+1".into(),
                by: vec!["owner".into()],
            },
            Reaction {
                emoji: "👀".into(),
                by: vec!["design".into()],
            },
        ];
        let off = toggled(&held, "+1", false);
        assert_eq!(off, vec![held[1].clone()]);
        let on = toggled(&held, "👀", true);
        assert_eq!(on[1].by, vec!["design".to_owned(), "owner".into()]);
        let new = toggled(&held, "👍", true);
        assert_eq!(new[2].emoji, "👍");
    }
}
