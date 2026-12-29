//! An edited post's mark and its history (docs/design/app.md, Editing a post): the "edited" line
//! under the post's text, and the dialog it opens with the texts the post has held, newest first.

use rune::{El, ScrollSpec, col, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, Kit};

use crate::client::edits::{self, Version};
use crate::client::{ReadError, thread as client};
use crate::ui::{State, when};

/// The press area of the mark on iPhone.
const TARGET: f32 = 44.0;

/// The most of the window's height the versions take before they scroll.
const HEIGHT: f32 = 0.6;

/// The history the dialog shows.
pub(in crate::ui) struct History {
    thread: u64,
    post: u64,
    /// Which opening this is: an answer to an earlier one is dropped.
    open: u64,
    read: Read,
}

enum Read {
    Loading,
    Ready(Vec<Held>),
    Failed,
}

/// A text the post has held, and when it was written.
#[derive(Debug, PartialEq, Eq)]
struct Held {
    at: i64,
    text: String,
}

/// What the post has held, newest first: its text now, then each earlier one. `versions` is
/// oldest first, each with the time it was replaced, so a version was written when the one
/// before it was replaced, and the first when the post was made.
fn held(post: &client::Post, versions: Vec<Version>) -> Vec<Held> {
    let mut written = post.at;
    let mut out = Vec::new();
    // An edit after the post was read is not part of what is shown as its text now.
    for v in versions.into_iter().filter(|v| v.revision < post.revision) {
        out.push(Held {
            at: written,
            text: v.text,
        });
        written = v.at;
    }
    out.push(Held {
        at: written,
        text: post.text.clone(),
    });
    out.reverse();
    out
}

/// Opens the history of post `post`, which the topic read of `thread` holds.
pub(in crate::ui) fn open(st: &mut State, thread: u64, post: u64) {
    let Some(origin) = st.kept() else { return };
    st.opened += 1;
    let number = st.opened;
    st.history = Some(History {
        thread,
        post,
        open: number,
        read: Read::Loading,
    });
    let work = move |fetch: &dyn crate::client::Fetch| {
        let now = client::get(fetch, &origin, thread)?;
        let Some(p) = now.posts.iter().find(|p| p.id == post) else {
            return Err(ReadError::NotYard);
        };
        Ok(held(p, edits::history(fetch, &origin, post)?))
    };
    let done = move |st: &mut State, answer: Result<Vec<Held>, ReadError>, _: &mut rune::Tx| {
        if let Some(h) = st.history.as_mut().filter(|h| h.open == number) {
            h.read = match answer {
                Ok(list) => Read::Ready(list),
                Err(_) => Read::Failed,
            };
        }
    };
    if !crate::ui::run(st, work, done)
        && let Some(h) = &mut st.history
    {
        h.read = Read::Failed;
    }
}

/// The "edited" line under the text of post `post`.
pub(in crate::ui) fn mark(thread: u64, post: u64, k: &Kit, phone: bool) -> El {
    let press = row()
        .key(format!("edited-{post}"))
        .role("button")
        .label("Edited, show history")
        .focusable(true)
        .on_press(move |st: &mut State| open(st, thread, post))
        .child(text("edited").font(k.ty.small).color(k.c.text_muted));
    // The word stays at the top of the taller press area, directly under the post's text.
    let press = match phone {
        true => press.items_start().min_h(TARGET).min_w(TARGET),
        false => press,
    };
    row().child(press)
}

pub(in crate::ui) fn layer(st: &State, k: &Kit, height: f32, layer: &mut Vec<El>) {
    let Some(h) = &st.history else { return };
    let said = |words: &str| text(words.to_owned()).color(k.c.text_muted).wrap();
    let body = match &h.read {
        Read::Loading => col().child(said("Loading")),
        Read::Failed => {
            let (thread, post) = (h.thread, h.post);
            col()
                .gap(8.0)
                .child(said("Couldn't load the history"))
                .child(
                    row().child(
                        Button::new("Retry")
                            .variant(ButtonVariant::Ghost)
                            .on_press(move |st: &mut State| open(st, thread, post))
                            .build(k)
                            .key("history-retry"),
                    ),
                )
        }
        Read::Ready(list) => col()
            .gap(12.0)
            .children(list.iter().enumerate().map(|(i, v)| {
                let time = match i {
                    0 => format!("Current · {}", when(v.at)),
                    _ => when(v.at),
                };
                col()
                    .key(format!("version-{i}"))
                    .w_full()
                    .gap(2.0)
                    .child(text(time).font(k.ty.small).color(k.c.text_muted).wrap())
                    .child(text(v.text.clone()).w_full().color(k.c.text_base).wrap())
            })),
    };
    Dialog::new("post-history", "History")
        .open(true)
        .width(420.0)
        .fit()
        .child(
            body.key("history-list")
                .px(16.0)
                .pb(16.0)
                .w_full()
                .scroll(ScrollSpec::default())
                .max_h(height * HEIGHT),
        )
        .on_close(|st: &mut State| st.history = None)
        .build(k, layer);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_is_labelled_with_when_it_was_written_newest_first() {
        let post: client::Post = serde_json::from_value(serde_json::json!({
            "id": 7, "at": 1000, "sender": "owner", "kind": "message", "text": "third",
            "revision": 3, "edited": true,
        }))
        .unwrap();
        let version = |revision, text: &str, at| Version {
            revision,
            text: text.into(),
            by: "owner".into(),
            at,
        };
        let got = held(
            &post,
            vec![version(1, "first", 2000), version(2, "second", 3000)],
        );
        let got: Vec<(i64, &str)> = got.iter().map(|h| (h.at, h.text.as_str())).collect();
        assert_eq!(got, [(3000, "third"), (2000, "second"), (1000, "first")]);
    }
}
