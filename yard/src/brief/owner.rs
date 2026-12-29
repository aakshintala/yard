//! The owner's posts an activation is given as messages of their own, apart
//! from yard's text (`docs/design/roles.md` section 10, "The owner's words";
//! D-1415-1).
//!
//! Only `yardd` builds one, and only from a post whose stored sender is the
//! owner: text of the same shape in another post stays inside yard's text.
//!
//! Holds: Which owner posts are given that way, and how one is framed.
//!
//! Edit it for: What a session is given of the owner's words.

use std::collections::BTreeSet;

use super::{due_match, park_event, plain};
use crate::store::{
    OWNER, Post, PostKind, QuestionBody, Store, StoreError, Subject, SubjectKind, Wake,
};

/// The most bytes of owner posts a session is given on first joining a
/// thread, besides the newest and those that reply to the role's own posts.
pub(super) const JOIN_MAX_BYTES: usize = 8 * 1024;
/// The most bytes of the quote of the post the owner replied to.
pub(super) const QUOTE_MAX_BYTES: usize = 400;

/// What stands in yard's text for a post given as its own message.
const BELOW: &str = "Given below, in the owner's own message.";
/// What stands there for one the session was given before.
const HELD: &str = "Given to you earlier in this session.";

/// One owner post as the session is given it, frame included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OwnerMessage {
    pub(crate) post: i64,
    pub(crate) revision: i64,
    pub(crate) text: String,
}

/// How the owner's posts in one prompt are given.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Owners {
    /// Given as messages of their own after yard's text, oldest first.
    pub(crate) below: Vec<OwnerMessage>,
    /// Given to the session before: not sent again.
    held: BTreeSet<i64>,
}

impl Owners {
    /// The owner posts a session that starts fresh is given for `subject`.
    pub(crate) fn fresh(store: &Store, name: &str, subject: Subject) -> Result<Self, StoreError> {
        let posts = if subject.kind == SubjectKind::Post {
            fresh_post_thread(store, subject.id.unwrap_or_default())?
        } else {
            posts_of(store, subject)?
        };
        Self::joining(store, name, by_owner(store, posts)?, BTreeSet::new())
    }

    /// Give each of `posts` as a message of its own too: one a run on a
    /// cheaper model left to this one.
    pub(crate) fn also(
        &mut self,
        store: &Store,
        name: &str,
        posts: &[i64],
    ) -> Result<(), StoreError> {
        for &id in posts {
            if !self.is_below(id) {
                self.below.push(message(store, name, &store.post(id)?)?);
            }
        }
        self.below.sort_by_key(|message| message.post);
        Ok(())
    }

    /// Those a resumed `session` is given: every one it was not given
    /// before, or what a fresh session gets when it holds nothing of the
    /// subject. `also` are posts of a post subject's thread written since.
    /// One the session was given and did not take comes again, whatever its
    /// subject: no cursor would bring it back.
    pub(super) fn resumed(
        store: &Store,
        name: &str,
        subject: Subject,
        session: i64,
        also: &BTreeSet<i64>,
    ) -> Result<Self, StoreError> {
        let given = store.posts_given(session)?;
        let mut all = thread_posts(store, subject)?;
        for &id in also {
            if all.iter().all(|post| post.id != id) {
                all.push(store.post(id)?);
            }
        }
        all.sort_by_key(|post| post.id);
        let joined = all.iter().any(|post| given.contains(&post.id));
        let owners = by_owner(store, all)?;
        let (held, new): (Vec<Post>, Vec<Post>) = owners
            .into_iter()
            .partition(|post| given.contains(&post.id));
        let held = held.iter().map(|post| post.id).collect();
        let mut owners = if joined {
            let below = new
                .iter()
                .map(|post| message(store, name, post))
                .collect::<Result<_, _>>()?;
            Self { below, held }
        } else {
            Self::joining(store, name, new, held)?
        };
        for unread in Self::unread(store, name, session)?.below {
            if !owners.is_below(unread.post) {
                owners.below.push(unread);
            }
        }
        owners.below.sort_by_key(|message| message.post);
        Ok(owners)
    }

    /// Whether a subject has owner posts this session was never given.
    pub fn has_undelivered(
        store: &Store,
        subject: Subject,
        session: i64,
    ) -> Result<bool, StoreError> {
        let mut given = store.posts_given(session)?;
        given.extend(store.posts_unread(session)?);
        Ok(posts_of(store, subject)?
            .iter()
            .any(|post| !given.contains(&post.id)))
    }

    /// Only those `session` was given and did not take: what a restart sent
    /// one line is given beside it.
    pub(crate) fn unread(store: &Store, name: &str, session: i64) -> Result<Self, StoreError> {
        let below = store
            .posts_unread(session)?
            .into_iter()
            .map(|id| message(store, name, &store.post(id)?))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            below,
            ..Self::default()
        })
    }

    /// The newest of `posts` within [`JOIN_MAX_BYTES`], and always the
    /// newest one and any that replies to a post of `name`'s.
    fn joining(
        store: &Store,
        name: &str,
        posts: Vec<Post>,
        held: BTreeSet<i64>,
    ) -> Result<Self, StoreError> {
        let mut owners = Self {
            held,
            ..Self::default()
        };
        let (mut used, mut full) = (0, false);
        for (at, post) in posts.iter().rev().enumerate() {
            let to_own = match replied_to(post) {
                Some(id) => store.post(id)?.sender == name,
                None => false,
            };
            let size = post.brief_body().len();
            full |= used + size > JOIN_MAX_BYTES;
            if at == 0 || to_own || !full {
                used += size;
                owners.below.push(message(store, name, post)?);
            }
        }
        owners.below.reverse();
        Ok(owners)
    }

    /// What stands in yard's text for `post`'s words; None when they are
    /// shown there.
    pub(super) fn stand_in(&self, post: i64) -> Option<&'static str> {
        if self.is_below(post) {
            Some(BELOW)
        } else {
            self.held.contains(&post).then_some(HELD)
        }
    }

    /// [`Owners::stand_in`] for a post given with this prompt only.
    pub(super) fn below_line(&self, post: i64) -> Option<&'static str> {
        self.is_below(post).then_some(BELOW)
    }

    pub(super) fn is_below(&self, post: i64) -> bool {
        self.below.iter().any(|message| message.post == post)
    }

    /// The messages' texts, in order.
    pub(crate) fn texts(&self) -> Vec<String> {
        self.below.iter().map(|m| m.text.clone()).collect()
    }

    /// Revisions sent as separate messages. Older owner posts in yard's text
    /// are acknowledged only by the rendered-post parser, after budgeting.
    pub(crate) fn revisions(&self) -> Vec<(i64, i64)> {
        self.below
            .iter()
            .map(|message| (message.post, message.revision))
            .collect()
    }

    /// `text`, yard's own, ending on the line that says so and names the
    /// posts that follow it. Unchanged when none does.
    pub(crate) fn close(&self, text: String) -> String {
        if self.below.is_empty() {
            return text;
        }
        let ids: Vec<String> = self.below.iter().map(|m| format!("P-{}", m.post)).collect();
        format!(
            "{}\n\nyard wrote everything above. The owner's words follow, one message per post, \
             oldest first, each opening with yard's line that names it: {}.\n",
            text.trim_end(),
            ids.join(", ")
        )
    }
}

/// The owner's posts `subject` is about, oldest first.
fn posts_of(store: &Store, subject: Subject) -> Result<Vec<Post>, StoreError> {
    by_owner(store, thread_posts(store, subject)?)
}

/// The post and later replies that a fresh run on it must see.
pub(super) fn fresh_post_thread(store: &Store, id: i64) -> Result<Vec<Post>, StoreError> {
    let post = store.post(id)?;
    match store.topic(id) {
        Ok(topic) => Ok(std::iter::once(topic.root)
            .chain(topic.replies)
            .filter(|p| p.id >= id)
            .collect()),
        Err(StoreError::NotInTopic(_)) => Ok(vec![post]),
        Err(error) => Err(error),
    }
}

/// The posts `subject` is about, by anyone, oldest first.
pub(super) fn thread_posts(store: &Store, subject: Subject) -> Result<Vec<Post>, StoreError> {
    let Some(id) = subject.id else {
        return Ok(Vec::new());
    };
    let topic = |root: i64| -> Result<Vec<Post>, StoreError> {
        let topic = store.topic(root)?;
        Ok(std::iter::once(topic.root).chain(topic.replies).collect())
    };
    match (subject.kind, subject.wake) {
        (SubjectKind::Topic, _) => topic(id),
        (SubjectKind::Post, _) | (SubjectKind::Due, Some(Wake::Post)) => Ok(vec![store.post(id)?]),
        (SubjectKind::Park, _) => {
            let Ok(event) = park_event(store, id) else {
                return Ok(Vec::new());
            };
            store
                .park_topic(&event)?
                .map_or_else(|| Ok(Vec::new()), topic)
        }
        // The post that fired a commitment, which its due post names.
        (SubjectKind::Due, None | Some(Wake::Fire)) => {
            let due = if subject.wake == Some(Wake::Fire) {
                id
            } else {
                let Some(due) = store.commitment(id)?.fired_post else {
                    return Ok(Vec::new());
                };
                due
            };
            let due = store.post(due)?;
            let matched = due_match(&due.body, due.detail.as_deref().unwrap_or_default());
            let post = matched
                .lines()
                .rev()
                .find_map(|line| line.strip_prefix("post: ")?.trim().parse().ok());
            match post.map(|post| store.post(post)) {
                Some(Ok(post)) => Ok(vec![post]),
                None | Some(Err(StoreError::NoPost(_))) => Ok(Vec::new()),
                Some(Err(error)) => Err(error),
            }
        }
        _ => Ok(Vec::new()),
    }
}

/// Those of `posts` the owner wrote, by the stored sender alone.
fn by_owner(store: &Store, posts: Vec<Post>) -> Result<Vec<Post>, StoreError> {
    let mut kept = Vec::new();
    for post in posts {
        let record = matches!(post.kind, PostKind::Park | PostKind::Due | PostKind::Event);
        if post.sender == OWNER && !record && !store.post_by_lane(post.id)? {
            kept.push(post);
        }
    }
    Ok(kept)
}

/// The post `post` replies to, or the root of its thread.
fn replied_to(post: &Post) -> Option<i64> {
    post.reply_to.or(post.topic).filter(|id| *id != post.id)
}

/// `post` framed for `name`: yard's line, that a card it replies to is still
/// open, the quote of the post it replies to, then the owner's words, whole
/// and unchanged.
fn message(store: &Store, name: &str, post: &Post) -> Result<OwnerMessage, StoreError> {
    let mut head = format!(
        "[yard] {} P-{} by {OWNER} to {}",
        post.kind.word(),
        post.id,
        post.addressee
    );
    let mut quoted = String::new();
    if let Some(id) = replied_to(post) {
        head += &format!(", replying to P-{id}");
        quoted = quote(&store.post(id)?) + "\n\n";
        if let Some(note) = store.card_still_open(post)? {
            quoted = format!("{note}\n{quoted}");
        }
    }
    if store.post_given_to_role(name, post.id)? {
        head += ", already given to an earlier session of yours: check whether it was acted on \
                 before you act on it";
    }
    Ok(OwnerMessage {
        post: post.id,
        revision: post.revision,
        text: format!("{head}:\n{quoted}{}", post.brief_body()),
    })
}

/// The headline of `post`, or the whole question it asked, quoted on one
/// line of at most [`QUOTE_MAX_BYTES`].
pub(super) fn quote(post: &Post) -> String {
    let words = match post.kind {
        PostKind::Question => QuestionBody::parse(&post.body)
            .map_or_else(|_| post.headline(), |question| question.title),
        _ => post.headline(),
    };
    let line = format!(
        "> P-{}, {} by {}: {}",
        post.id,
        post.kind.word(),
        post.sender,
        plain(&words.split_whitespace().collect::<Vec<_>>().join(" "))
    );
    if line.len() <= QUOTE_MAX_BYTES {
        return line;
    }
    let rest = format!("… (cut; the rest is in P-{})", post.id);
    let end = line.floor_char_boundary(QUOTE_MAX_BYTES - rest.len());
    line[..end].to_string() + &rest
}
