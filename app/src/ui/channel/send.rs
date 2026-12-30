//! Sending the box of a channel or a role's page: the upload and the new thread, what its answer
//! does whether or not the channel is still open, and [`Unsure`], the send that got no answer,
//! with the check that the read after it makes (D-298-1).

use serde::{Deserialize, Serialize};

use super::{Place, direct, find, keep, load, names_of};
use crate::client::ReadError;
use crate::client::picture::WriteError;
use crate::client::thread::Post;
use crate::client::topics::{self, Page, Row};
use crate::ui::attach::{self, Target};
use crate::ui::compose::{Draft, Saved};
use crate::ui::{State, home, model_pick, signin};

/// Whether a send that got no answer went through, as the read after it says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Check {
    /// No read has ended yet.
    #[default]
    Reading,
    /// The last read failed; the next refresh reads again.
    Failed,
    /// A read found no such thread: the draft may be sent again.
    Missing,
}

/// A send that got no answer: what was sent, when it started, and what the read after it found
/// (D-298-1). It is kept with the app's settings too, so that leaving the channel while a send
/// is out does not turn it back into a draft that Send offers again before a read has said
/// whether it went through.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Unsure {
    pub(super) text: String,
    /// Work slug, empty for General, `role:<id>` for Direct, or `owner:*` for an
    /// unaddressed send that may appear in General or triage's Direct list. Absent on older sends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) destination: Option<String>,
    /// The files the send carried: they leave the draft if it went.
    #[serde(default)]
    pub(super) files: Vec<u64>,
    /// When the send started, in milliseconds since 1970 UTC.
    pub(super) since: i64,
    /// The read of the list that is out to check it.
    #[serde(skip)]
    pub(super) read: Option<u64>,
    #[serde(skip)]
    pub(super) check: Check,
}

impl Unsure {
    /// `r` may be the thread this send started: the owner's, at or after the send.
    fn mine(&self, r: &Row) -> bool {
        r.from.as_deref().is_none_or(|f| f == "owner") && r.at >= self.since
    }

    /// The standing topic holds this send: a post of the owner's, at or after it, with its text.
    pub(super) fn said(&self, posts: &Result<Vec<Post>, ReadError>) -> bool {
        posts.as_ref().is_ok_and(|posts| {
            posts
                .iter()
                .any(|p| p.sender == "owner" && p.at >= self.since && p.text == self.text)
        })
    }

    /// `r` is the thread this send started: the owner's, at or after the send, with its text. A
    /// row whose text was cut holds only the first 600 bytes, so it counts once `full` has read
    /// its thread and found the whole text equal.
    pub(super) fn sent(&self, r: &Row, full: &[u64]) -> bool {
        self.mine(r)
            && if r.root_more {
                full.contains(&r.id)
            } else {
                r.root_text == self.text
            }
    }
}

/// What reading the threads of a cut row found: the ids whose whole root text is the draft's, and
/// whether some such read failed.
#[derive(Default)]
pub(super) struct Proof {
    /// The session generation the reads were made in.
    pub session: u64,
    /// The older pages read again after a return.
    pub caught: Option<super::visit::Caught>,
    pub(super) full: Vec<u64>,
    pub(super) failed: bool,
    /// On a role's page, its standing topic as read with the newest page.
    pub(super) standing: Option<direct::Standing>,
    /// A separate destination read when the send went to another work channel.
    pub(super) destination: Option<(Result<Page, ReadError>, Vec<u64>, bool)>,
}

/// Reads the thread of each row of `page` that may be the send `u` and whose text was cut.
pub(super) fn prove(
    fetch: &dyn crate::client::Fetch,
    origin: &str,
    page: &Page,
    u: &Unsure,
) -> Proof {
    let mut proof = Proof::default();
    for r in page
        .topics
        .iter()
        .filter(|r| r.root_more && u.mine(r) && u.text.starts_with(&r.root_text))
    {
        match crate::client::thread::get(fetch, origin, r.id) {
            Ok(t) if t.posts.first().is_some_and(|p| p.text == u.text) => proof.full.push(r.id),
            Ok(_) => {}
            Err(_) => proof.failed = true,
        }
    }
    proof
}

/// Now, in milliseconds since 1970 UTC.
pub(super) fn now_ms() -> i64 {
    crate::profile::now_ms()
}

/// The list to read back, derived from the request actually sent, not the open page.
pub(super) fn destination(new: &topics::NewThread) -> String {
    if let Some(work) = &new.work {
        work.clone()
    } else if let Some(topics::To::One(role)) = &new.to {
        format!("role:{role}")
    } else if new.to.is_none() && new.tags.is_empty() {
        "owner:*".into()
    } else {
        String::new()
    }
}

/// Sends the box: uploads each file attached, then starts the thread its picks give with them
/// once every upload has gone, then reads the list again. A failed upload leaves it unsent.
pub(in crate::ui) fn send(st: &mut State) {
    send_as(st, false);
}

/// Sends the box; `again` when it is the one sent by itself after sign-in, which is not sent a
/// third time.
fn send_as(st: &mut State, again: bool) {
    let (Some(handle), Some(origin)) = (st.handle.clone(), st.kept()) else {
        return;
    };
    let wake = attach::waker(Some(handle.clone()));
    let dir = st.attached.clone();
    super::rename(st);
    let key = find(st).map(|c| (origin.clone(), c.place.key()));
    if key.as_ref().is_some_and(|key| st.posting.contains(key)) {
        return;
    }
    let Some(c) = find(st) else {
        return;
    };
    c.draft.finish(&c.names);
    // With nothing written but the names picked, there is no message; after a send with no
    // answer, Send waits for a read to say whether it went through.
    if c.sending || c.draft.blank() || c.checking() {
        return;
    }
    let mut new = c.draft.sending(&c.names);
    // A pick the box no longer offers, such as after another role is named, is not sent.
    if c.nav.is_some() {
        let offer = model_pick::offer_new(&new, c.nav.as_ref());
        let picked = offer.fit(&c.draft.picked);
        (new.model, new.effort) = (picked.model, picked.effort);
    }
    let destination = Some(destination(&new));
    c.sending = true;
    c.line = None;
    c.unsure = None;
    c.draft.panel = None;
    let place = c.place.clone();
    let files = c.files.clone();
    let pending = (origin.clone(), place.key());
    st.posting.insert(pending.clone());
    let finished = pending.clone();
    let _ = st.prefs.remove(&place.unsure_key());
    let since = now_ms();
    let text = new.text.clone();
    let fallback_destination = destination.clone();
    let started = crate::ui::run(
        st,
        move |fetch| {
            let up = attach::upload(fetch, &origin, dir.as_deref(), &files, since, &wake);
            let sent = match &up.failed {
                None => {
                    new.files = up.all();
                    Some(topics::start(fetch, &origin, &new))
                }
                Some((_, WriteError::SignIn)) => Some(Err(WriteError::SignIn)),
                Some(_) => None,
            };
            (up, sent)
        },
        move |st, (up, sent), _| {
            st.posting.remove(&finished);
            sent_landed(st, &place, (text, destination), since, up, sent, again);
        },
    );
    if !started {
        st.posting.remove(&pending);
        // The box is read-only while it sends, so it still holds what was to be sent.
        let held = find(st).map(|c| (c.place.clone(), c.draft.sending(&c.names)));
        if let Some((place, new)) = held {
            let none = attach::Uploads {
                at: since,
                ids: Vec::new(),
                failed: None,
            };
            let no = Some(Err(WriteError::NoAnswer));
            sent_landed(
                st,
                &place,
                (new.text, fallback_destination),
                since,
                none,
                no,
                again,
            );
        }
    }
}

fn sent_landed(
    st: &mut State,
    place: &Place,
    (text, destination): (String, Option<String>),
    since: i64,
    up: attach::Uploads,
    sent: Option<Result<(), WriteError>>,
    again: bool,
) {
    if find(st).is_none_or(|c| c.place.key() != place.key()) {
        let retained = st.nav.entries().iter().rev().copied().find(|id| {
            matches!(st.conversation_at(*id), crate::ui::Screen::Channel(c) if c.sending && c.place.key() == place.key())
        });
        let success = matches!(sent, Some(Ok(())));
        left(
            st,
            place,
            text.clone(),
            destination.clone(),
            since,
            up,
            sent,
        );
        if let Some(id) = retained {
            let files = attach::restored(st, &place.key());
            let unsure = crate::prefs::get::<Unsure>(&st.prefs, &place.unsure_key());
            if let Some((_, crate::ui::Screen::Channel(c))) =
                st.conversation_screens_mut().find(|(i, _)| *i == id)
            {
                c.sending = false;
                c.files = files;
                c.unsure = unsure;
                if success && c.draft.sending(&c.names).text == text {
                    c.draft = c.blank();
                }
            }
        }
        return;
    }
    let Some(c) = find(st) else { return };
    c.sending = false;
    attach::uploaded(st, Target::NewThread, &up);
    let Some(c) = find(st) else {
        return;
    };
    match sent {
        // An upload failed: its chip says why and offers Retry.
        None => {}
        Some(Ok(())) => {
            if c.draft.sending(&c.names).text == text {
                c.draft = c.blank();
                keep(st);
            }
            attach::sent(st, Target::NewThread, &up.all());
            load(st, None);
        }
        // Nothing answered: the thread may be stored. Read the list to see (D-298-1).
        Some(Err(WriteError::NoAnswer)) => {
            let unsure = Unsure {
                text,
                destination,
                files: up.all(),
                since,
                read: None,
                check: Check::Reading,
            };
            c.unsure = Some(unsure.clone());
            // A line put there while the send was out is replaced by what is said of the send.
            c.line = None;
            let _ = crate::prefs::set(&mut st.prefs, &place.unsure_key(), &unsure);
            load(st, None);
        }
        // The write was refused for want of a session: sign in, then send it once more. What was
        // uploaded stays, so the second send uploads nothing twice.
        Some(Err(WriteError::SignIn)) if !again => {
            let place = place.clone();
            signin::refused(
                st,
                Box::new(move |st, signed| {
                    if signed {
                        send_as(st, true);
                    } else if let Some(c) = find(st).filter(|c| c.place == place) {
                        c.line = Some(WriteError::SignIn.line());
                    }
                }),
            );
        }
        Some(Err(e)) => {
            c.line = Some(e.line());
            attach::forget_ids(st, Target::NewThread);
        }
    }
}

/// A send landed after its channel was left: what it gave is recorded against the draft kept for
/// the box, so that opening the channel again neither sends it twice nor loses what an unanswered
/// send must read back.
fn left(
    st: &mut State,
    place: &Place,
    text: String,
    destination: Option<String>,
    since: i64,
    up: attach::Uploads,
    sent: Option<Result<(), WriteError>>,
) {
    let draft = place.key();
    attach::uploaded_closed(st, &draft, &up);
    match sent {
        None => {}
        Some(Ok(())) => {
            // The draft is done with, unless it was edited since.
            let names = names_of(place, home::nav_now(st));
            let same = crate::prefs::get::<Saved>(&st.prefs, &draft)
                .is_none_or(|saved| Draft::restored(saved).sending(&names).text == text);
            if same {
                let _ = st.prefs.remove(&draft);
            }
            attach::sent_closed(st, &draft, &up.all());
        }
        Some(Err(WriteError::NoAnswer)) => {
            let unsure = Unsure {
                text,
                destination,
                files: up.all(),
                since,
                read: None,
                check: Check::Reading,
            };
            let _ = crate::prefs::set(&mut st.prefs, &place.unsure_key(), &unsure);
        }
        Some(Err(_)) => attach::forget_ids_closed(st, &draft),
    }
}
