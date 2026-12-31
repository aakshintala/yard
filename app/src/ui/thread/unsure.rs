//! A thread's keeps (D-475-1, t-1166): where its draft, its reply that got no answer and its
//! question cards' open notes are kept with the app's settings, and [`Unsure`], the reply sent
//! and not yet known to have arrived.

use serde::{Deserialize, Serialize};

use crate::client::thread::Post;

/// A reply sent and not yet known to have arrived: on its way, or with no answer
/// (console-api.md, Amendment 2026-12-07 (17), "A send that got no answer").
///
/// It belongs to the thread, not to one screen of it (D-475-1): it is kept with the app's
/// settings, beside the draft, before the request goes out, so a screen of the thread opened
/// again, or after a restart, holds Send and reads back before a retry is offered.
#[derive(Serialize, Deserialize)]
pub(super) struct Unsure {
    /// The draft as it stood, and what was sent of it.
    pub(super) draft: String,
    pub(super) words: String,
    /// Ticket comment picks submitted with this send, settled only when it arrives.
    #[serde(default)]
    pub(super) picks: crate::ui::model_pick::Picked,
    /// The ids of the files it carried (D-319-1).
    #[serde(default)]
    pub(super) files: Vec<u64>,
    /// How many files it carried. Their ids are known only once the answer is lost, so until
    /// then a restarted app matches the post by this count.
    #[serde(default)]
    pub(super) attached: usize,
    /// When the send started, on the device's clock.
    pub(super) at: i64,
    /// The number of the send, so its answer settles this one and not a later one.
    #[serde(default)]
    pub(super) send: u64,
    #[serde(skip)]
    pub(super) check: Check,
    /// The read that checks it.
    #[serde(skip)]
    pub(super) read: Option<u64>,
}

#[derive(PartialEq, Default)]
pub(super) enum Check {
    /// Waiting for a read of the thread.
    #[default]
    Reading,
    /// The read failed: the next one checks again.
    Failed,
    /// The thread was read and holds no such post.
    Missing,
}

/// Where the draft of thread `id` of the console at `origin` is kept between visits and launches.
pub(super) fn draft_key(origin: &str, id: u64) -> String {
    if id > i64::MAX as u64 {
        format!("draft:ticket:{origin}:t-{}", u64::MAX - id)
    } else {
        format!("draft:thread:{origin}:{id}")
    }
}

/// Where the reply of thread `id` that got no answer is kept until a read says whether it went
/// through.
pub(super) fn unsure_key(origin: &str, id: u64) -> String {
    format!("unsure:thread:{origin}:{id}")
}

/// Where the open notes of thread `id`'s question cards are kept until a read shows each card
/// answered (t-1166).
pub(super) fn notes_key(origin: &str, id: u64) -> String {
    format!("card-notes:thread:{origin}:{id}")
}

impl Unsure {
    /// Whether `p` is the owner's post that the send made.
    pub(super) fn sent(&self, p: &Post) -> bool {
        let mut files: Vec<u64> = p.files.iter().map(|f| f.id).collect();
        let mut mine = self.files.clone();
        files.sort_unstable();
        mine.sort_unstable();
        // The ids are not kept yet (the app went away before the answer): the count stands in.
        let same = if mine.is_empty() && self.attached > 0 {
            files.len() == self.attached
        } else {
            files == mine
        };
        p.sender == "owner" && p.at >= self.at && p.text.trim() == self.words && same
    }
}
