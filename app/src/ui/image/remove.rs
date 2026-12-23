//! Removing a file from a sent post (app.md, Files on a post; console-api.md, Files on a post,
//! "Removing"): the "Remove file…" row of a post's menu for the file pressed, the question that
//! asks first, and the `DELETE /api/files/{id}` that takes the file off. The post changes only
//! once the console has taken it: a refused or failed write leaves the file and shows why.

use rune::{Cx, El, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, Kit, MenuItem};

use crate::client::files::{self, File};
use crate::client::picture::WriteError;
use crate::ui::thread::Read;
use crate::ui::{Screen, State, attach, nav};

/// A file the owner has pressed and asked to remove: the post's origin and thread, and the file
/// and its name, which the question names.
#[derive(Clone)]
pub struct Removing {
    pub origin: String,
    pub thread: u64,
    pub file: u64,
    pub name: String,
}

/// The file drawn under `point` (window coordinates) among a post's `files`, if the owner can
/// remove it: a file that is removed or missing has no action. `cx` lays each file out under
/// the key `file-<id>`.
pub fn pressed(
    cx: &Cx<State>,
    origin: &str,
    thread: u64,
    files: &[File],
    [px, py]: [f32; 2],
) -> Option<Removing> {
    files
        .iter()
        .filter(|f| !f.removed && !f.missing)
        .find(|f| {
            cx.window_layout(&format!("file-{}", f.id))
                .is_some_and(|[x, y, w, h]| px >= x && px < x + w && py >= y && py < y + h)
        })
        .map(|f| Removing {
            origin: origin.to_owned(),
            thread,
            file: f.id,
            name: f.name.clone(),
        })
}

/// The menu's "Remove file…" row, in the destructive style: it closes the menu and asks first.
pub fn item(r: Removing) -> MenuItem {
    MenuItem::new("Remove file…")
        .key("menu-remove-file")
        .danger(true)
        .on_select_tx(move |st: &mut State, _: &mut Tx| {
            drop(st.acts.swipe.close_context_menu());
            st.acts.removing = Some(r.clone());
        })
}

/// The question: "Remove <name>? It can't be put back." with Remove and Cancel.
pub fn dialog(st: &State, k: &Kit, layer: &mut Vec<El>) {
    let Some(r) = st.acts.removing.as_ref() else {
        return;
    };
    let body = col()
        .w_full()
        .gap(12.0)
        .child(
            text(format!("Remove {}? It can't be put back.", r.name))
                .font(k.ty.ui)
                .color(k.c.text_base)
                .wrap(),
        )
        .child(
            row()
                .gap(8.0)
                .child(
                    Button::new("Cancel")
                        .on_press(|st: &mut State| st.acts.removing = None)
                        .build(k)
                        .key("file-remove-cancel"),
                )
                .child(
                    Button::new("Remove")
                        .variant(ButtonVariant::Danger)
                        .on_press(|st: &mut State| {
                            if let Some(r) = st.acts.removing.take() {
                                send(st, r);
                            }
                        })
                        .build(k)
                        .key("file-remove-confirm"),
                ),
        );
    Dialog::new("file-remove-dialog", "Remove file")
        .open(true)
        .width(360.0)
        .fit()
        .child(body)
        .on_close(|st: &mut State| st.acts.removing = None)
        .build(k, layer);
}

/// Sends the delete. With no handle (a `--snap` run) nothing is sent.
fn send(st: &mut State, r: Removing) {
    let (origin, file) = (r.origin.clone(), r.file);
    let _ = crate::ui::run(
        st,
        move |fetch| files::remove(fetch, &origin, file),
        move |st, answer, tx| match answer {
            Ok(done) => {
                mark(st, &r);
                attach::notice(st, done.text, tx);
            }
            Err(WriteError::SignIn) => crate::ui::signin::refused(
                st,
                Box::new(move |st, ok| {
                    if ok {
                        send(st, r);
                    }
                }),
            ),
            Err(e) => {
                // A file already removed elsewhere is refused as gone: the post is read again,
                // so it shows as removed.
                if matches!(e, WriteError::Refused(_)) {
                    crate::ui::thread::refresh(st, r.thread);
                }
                attach::notice(st, e.line(), tx);
            }
        },
    );
}

/// Once the console has taken the file: every open thread and channel that holds it shows it as
/// removed, and an open full-size view of it closes.
fn mark(st: &mut State, r: &Removing) {
    for (_, s) in &mut st.screens {
        match s {
            Screen::Thread(t) if t.id == r.thread => {
                if let Read::Ready(thread) = &mut t.read {
                    for p in &mut thread.posts {
                        gone(&mut p.files, r.file);
                    }
                }
            }
            Screen::Channel(c) => {
                for row in &mut c.rows {
                    gone(&mut row.root_files, r.file);
                }
            }
            _ => {}
        }
    }
    if matches!(st.top(), Screen::Image(i) if i.id == r.file) {
        nav::back(st);
    }
    crate::ui::image::drop_full();
    crate::ui::thread::refresh(st, r.thread);
}

fn gone(files: &mut [File], id: u64) {
    for f in files.iter_mut().filter(|f| f.id == id) {
        f.removed = true;
    }
}

#[cfg(test)]
mod tests;
