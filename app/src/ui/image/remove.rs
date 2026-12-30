//! Removing a file from a sent post (app.md, Files on a post; console-api.md, Files on a post,
//! "Removing"): the "Remove file…" row of a post's menu for the file pressed, the question that
//! asks first, and the `DELETE /api/files/{id}` that takes the file off. The post changes only
//! once the console has taken it: a refused or failed write leaves the file and shows why.

use rune::{El, Key, KeyEvent, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, Kit, MenuItem};

use crate::client::files::{self, File, RemoveError};
use crate::client::picture::WriteError;
use crate::ui::post_actions::At;
use crate::ui::thread::Read;
use crate::ui::{Screen, State, attach, nav};

/// A file the owner has pressed and asked to remove: the post's origin and thread, and the file
/// and its name, which the question names.
#[derive(Clone)]
pub(crate) struct Removing {
    pub(crate) origin: String,
    pub(crate) thread: u64,
    pub(crate) file: u64,
    pub(crate) name: String,
}

/// The file whose press, or whose menu key with it focused, opened a post's menu: the tile or the
/// file's row records it. A press records the point the menu opened at, and the menu offers
/// "Remove file…" only at that point. A menu key records no point: the post's row opens its menu
/// where it always does, so the menu at `at` is the one for the file. The More tool and a press on
/// the post's text record nothing, so their menus have no row.
#[derive(Clone)]
pub(crate) struct Pressed {
    pub(crate) at: At,
    pub(crate) point: Option<[f32; 2]>,
    pub(crate) removing: Removing,
}

/// The keys that open a context menu: the Menu key, and Shift+F10.
pub(crate) fn is_menu_key(ev: &KeyEvent) -> bool {
    let m = ev.mods;
    let plain = !m.cmd && !m.ctrl && !m.alt && !m.logo;
    match ev.key {
        Key::ContextMenu => plain,
        Key::Function(10) => plain && m.shift,
        _ => false,
    }
}

/// A press on a file, or the menu key with it focused: records the file and opens the post's
/// menu at `point`.
pub(crate) fn press(st: &mut State, at: At, removing: Removing, [x, y]: [f32; 2]) {
    st.acts.file_press = Some(Pressed {
        at,
        point: Some([x, y]),
        removing,
    });
    drop(st.acts.swipe.open_context_menu(at, [x, y]));
}

/// The menu key with the file focused: records the file for the menu that the key opens at
/// `at`. It opens nothing itself, so the post's row opens its menu as it does for any key.
pub(crate) fn focused(st: &mut State, at: At, removing: Removing) {
    st.acts.file_press = Some(Pressed {
        at,
        point: None,
        removing,
    });
}

/// The file the menu at `at` and `point` was opened for, while it is still a file that can be
/// removed (`files`: the post's files as they are now).
pub(crate) fn pressed(st: &State, at: At, point: [f32; 2], files: &[File]) -> Option<Removing> {
    let p = st.acts.file_press.as_ref()?;
    if p.at != at || p.point.is_some_and(|q| q != point) {
        return None;
    }
    files
        .iter()
        .any(|f| f.id == p.removing.file && !f.removed && !f.missing)
        .then(|| p.removing.clone())
}

/// VoiceOver's "Remove file" on a file: the question, as the menu's row asks.
pub(crate) fn ask(st: &mut State, r: Removing) {
    st.acts.removing = Some(r);
}

/// The menu's "Remove file…" row, in the destructive style: it closes the menu and asks first.
pub(crate) fn item(r: Removing) -> MenuItem {
    MenuItem::new("Remove file…")
        .key("menu-remove-file")
        .danger(true)
        .on_select_tx(move |st: &mut State, _: &mut Tx| {
            drop(st.acts.swipe.close_context_menu());
            ask(st, r.clone());
        })
}

/// The question: "Remove <name>? It can't be put back." with Remove and Cancel.
pub(crate) fn dialog(st: &State, k: &Kit, layer: &mut Vec<El>) {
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
            // Removed elsewhere: it is gone, so it shows as removed wherever it is drawn, as on
            // success. The console's reason stays in the notice.
            Err(RemoveError::Gone(why)) => {
                mark(st, &r);
                attach::notice(st, WriteError::Refused(why).line(), tx);
            }
            Err(RemoveError::Failed(WriteError::SignIn)) => crate::ui::signin::refused(
                st,
                Box::new(move |st, ok| {
                    if ok {
                        send(st, r);
                    }
                }),
            ),
            Err(RemoveError::Failed(e)) => {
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
    for (_, s) in st.conversation_screens_mut() {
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
                for p in &mut c.messages {
                    gone(&mut p.files, r.file);
                }
            }
            _ => {}
        }
    }
    if matches!(st.top(), Screen::Image(i) if i.face.is_none() && i.id == r.file) {
        nav::back(st);
    }
    crate::ui::image::drop_full_of(&r.origin, r.file);
    crate::ui::thread::refresh(st, r.thread);
}

fn gone(files: &mut [File], id: u64) {
    for f in files.iter_mut().filter(|f| f.id == id) {
        f.removed = true;
    }
}

#[cfg(test)]
mod tests;
