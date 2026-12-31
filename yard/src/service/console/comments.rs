//! `POST /api/tickets/{id}/comments` (console-api.md, Comments on a ticket):
//! the owner's comment, to the role of the ticket's repo, in the ticket's
//! one thread. Edited for that write.

use serde::Deserialize;
use serde_json::{Value, json};

use super::picks::Pick;
use super::writes::{self, By, Refusal};
use crate::store::{NewPost, OWNER, PostKind, Store};
use crate::types::TicketId;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Comment {
    text: String,
    #[serde(default)]
    seen: Option<i64>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    effort: Option<String>,
    #[serde(default)]
    files: Vec<i64>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    skills: Vec<String>,
}

pub(super) fn write(
    store: &Store,
    id: &str,
    body: &[u8],
    by: By<'_>,
) -> Result<(Value, Option<i64>), Refusal> {
    let Comment {
        text,
        seen,
        model,
        effort,
        files,
        tags,
        skills,
    } = writes::parse(body)?;
    let pick = Pick { model, effort };
    pick.check()?;
    let skills = writes::skills_of(store, &skills)?;
    let ticket: TicketId = writes::ticket_id(id)?;
    // One transaction, so two first comments make one thread.
    let written = || {
        store.joined(|| -> Result<_, Refusal> {
            let repo = store.ticket(ticket)?.repo;
            let Some(role) = store.comment_role(&repo) else {
                return Err(Refusal::coded(
                    409,
                    "no_role",
                    &format!("{repo} has no role to take a comment"),
                ));
            };
            let mut new = NewPost {
                sender: OWNER.to_string(),
                addressee: None,
                kind: PostKind::Post,
                ticket: Some(ticket),
                reply_to: None,
                body: text,
            };
            match store.comment_thread(ticket)? {
                Some(root) => {
                    store.address_comment_thread(root, role)?;
                    new.reply_to = Some(root);
                    // A thread the owner moved to a channel is no longer
                    // Direct, so the role is tagged to be sent the post.
                    let mut tags = tags;
                    if store.split_direct_role(root)?.is_none() && !tags.iter().any(|t| t == role) {
                        tags.push(role.to_string());
                    }
                    let (post, answered) =
                        writes::send_reply(store, by, root, new, &tags, &files, seen, None, &pick)?;
                    Ok((root, post, answered))
                }
                None => {
                    new.addressee = Some(role.to_string());
                    let post = store.new_post_files(&new, &tags, &files, OWNER, seen)?;
                    store.open_comment_thread(ticket, post.id, role)?;
                    pick.set(store, post.id)?;
                    Ok((post.id, post, None))
                }
            }
        })
    };
    let (root, post, answered) = store.with_skills(OWNER, skills, written)?;
    let reply = json!({
        "ok": true,
        "text": writes::reply_text(&post, answered.as_ref()),
        "topic": root,
        "post": post.id,
    });
    Ok((reply, Some(post.id)))
}
