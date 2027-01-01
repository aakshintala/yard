//! Post action menus and the phone sheet.

use super::*;

/// The menu, the emoji picker and the Forward picker, over the window.
pub(in crate::ui) fn layer(st: &State, k: &Kit, cx: &Cx<State>, layer: &mut Vec<El>) {
    if let Some(at) = st.acts.selecting {
        select_view(st, at, k, cx, layer);
    }
    quote_float(st, k, cx, layer);
    if let Some(open) = st.acts.swipe.context_menu() {
        let pressed = pressed_file(st, open.id, open.point);
        match st.device.phone {
            true => lifted(st, open.id, pressed, k, cx, layer),
            false => menu(st, open.id, open.point, pressed, k, layer),
        }
    }
    if let Some(at) = st.acts.picking {
        picker(st, at, k, layer);
    }
    image::remove::dialog(st, k, layer);
}

/// The file the menu at `point` was opened for, when a press on it (or the menu key with it
/// focused) opened the menu. The menu of the More tool (at `more_at`) names no file.
pub(super) fn pressed_file(st: &State, at: At, point: [f32; 2]) -> Option<image::remove::Removing> {
    if point == st.acts.more_at {
        return None;
    }
    let s = said(st, at)?;
    image::remove::pressed(st, at, point, &s.files)
}

/// The one menu on the Mac: Quote (with a selection in the post), Reply, Edit (on a post that
/// offers it), Copy text, Copy link, Put on shelf and Share….
/// What a channel entry's or a Direct message's menu knows of its thread: the thread, whether it
/// is unread, and its newest post where the page says.
pub(super) fn listed(st: &State, at: At) -> Option<(u64, bool, Option<u64>)> {
    if !(at.entry || at.direct) {
        return None;
    }
    st.open_conversations().find_map(|s| {
        let Screen::Channel(c) = s else {
            return None;
        };
        if at.direct {
            // A message with no thread: it is its own newest post.
            return (c.standing == Some(at.thread))
                .then(|| (at.post, c.unread_marks.contains(&at.post), Some(at.post)));
        }
        match c.rows.iter().find(|r| r.id == at.post) {
            Some(r) => Some((r.id, r.unread || r.marked, r.last_id)),
            None => c
                .threads
                .iter()
                .find(|t| t.root == at.post)
                .map(|t| (t.root, t.unread > 0 || t.marked, None)),
        }
    })
}

/// Mark unread, or Mark read using the list row's or open thread's mark rule.
pub(super) fn read_item(st: &State, at: At) -> Option<MenuItem> {
    let (id, unread, post) = if at.entry || at.direct {
        listed(st, at)?
    } else {
        let post = crate::ui::thread::menu::post_unread(st, at.thread)?;
        (at.thread, post.is_some(), post)
    };
    Some(match unread {
        true => MenuItem::new("Mark read")
            .key("menu-read")
            .on_select(move |st: &mut State| {
                close(st);
                crate::ui::thread::menu::mark_read_listed(st, id, post);
            }),
        false => {
            MenuItem::new("Mark unread")
                .key("menu-unread")
                .on_select(move |st: &mut State| {
                    close(st);
                    crate::ui::thread::menu::mark_unread(st, id);
                })
        }
    })
}

pub(super) fn menu(
    st: &State,
    at: At,
    [x, y]: [f32; 2],
    pressed: Option<image::remove::Removing>,
    k: &Kit,
    layer: &mut Vec<El>,
) {
    let mut m = Menu::new("post-menu")
        .open(true)
        .at(x, y)
        .min_width(200.0)
        .on_close(close);
    if st.acts.selected.as_ref().is_some_and(|(on, _)| *on == at) {
        m = m.item(
            MenuItem::new("Quote")
                .key("menu-quote")
                .shortcut("Q")
                .on_select_tx(|st: &mut State, tx: &mut Tx| quote_selected(st, tx)),
        );
    }
    if !at.root {
        m = m.item(
            MenuItem::new("Reply")
                .key("menu-reply")
                .shortcut("R")
                .on_select_tx(move |st: &mut State, tx: &mut Tx| reply(st, at, tx)),
        );
    }
    if offers_edit(st, at) {
        m = m.item(
            MenuItem::new("Edit")
                .key("menu-edit")
                .on_select_tx(move |st: &mut State, tx: &mut Tx| edit(st, at, tx)),
        );
    }
    if let Some(item) = read_item(st, at) {
        m = m.item(item);
    }
    m = m
        .item(MenuItem::new("Forward").key("menu-forward").on_select_tx(
            move |st: &mut State, tx: &mut Tx| {
                close(st);
                ask_forward(st, at, tx);
            },
        ))
        .item(
            MenuItem::new("Copy text")
                .key("menu-copy")
                .shortcut("⌘C")
                .on_select_tx(move |st: &mut State, tx: &mut Tx| copy_text(st, at, tx)),
        )
        .item(
            MenuItem::new("Copy link")
                .key("menu-link")
                .on_select_tx(move |st: &mut State, tx: &mut Tx| copy_link(st, at, tx)),
        );
    if offers_shelf(st, at) {
        m = m.item(
            MenuItem::new("Put on shelf")
                .key("menu-shelf")
                .on_select_tx(move |st: &mut State, tx: &mut Tx| put_on_shelf(st, at, tx)),
        );
    }
    m = m.separator().item(
        MenuItem::new("Share…")
            .key("menu-share")
            .on_select_tx(move |st: &mut State, tx: &mut Tx| share(st, at, tx)),
    );
    if let Some(r) = pressed {
        m = m.separator().item(image::remove::item(r));
    }
    m.build_overlay(k, layer);
}

/// Whether the post offers "Put on shelf": it has a web link, or it is an entry's root cut short
/// (`Said::cut`), whose whole text may hold one past the cut.
pub(super) fn offers_shelf(st: &State, at: At) -> bool {
    said(st, at).is_some_and(|s| s.cut || !crate::ui::shelf::links(&s.words).is_empty())
}

pub(super) fn offers_edit(st: &State, at: At) -> bool {
    said(st, at).is_some_and(|s| s.editable)
}

/// "Put on shelf": the post's whole text is read (`with_words`), and each web link in it is put.
pub(super) fn put_on_shelf(st: &mut State, at: At, tx: &mut Tx) {
    with_words(st, at, tx, |st, _, words, tx| {
        let puts: Vec<_> = crate::ui::shelf::links(&words)
            .into_iter()
            .map(|(url, title)| crate::client::shelf::Put::Link { url, title })
            .collect();
        if puts.is_empty() {
            attach::notice(st, "No link in this post", tx);
        } else {
            crate::ui::shelf::ask_links(st, puts, tx);
        }
    });
}

/// A line of a sheet: pressing it runs `press`.
pub(in crate::ui) fn sheet_row(
    key: &str,
    label: &str,
    k: &Kit,
    press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .w_full()
        .min_h(44.0)
        .px(16.0)
        .center_y()
        .role("button")
        .label(label)
        .on_press(press)
        .child(text(label).font(k.ty.ui).color(k.c.text_base))
}

/// The one menu on the iPhone, as iMessage's tapback (app.md, Thread and post controls): the post
/// stays lit while the window around it dims, the reaction pill sits just above it and Rune's
/// menu just under it, with Reply, Forward, Copy text, Select text, Copy link and Share…. A tap
/// outside closes both.
pub(super) fn lifted(
    st: &State,
    at: At,
    pressed: Option<image::remove::Removing>,
    k: &Kit,
    cx: &Cx<State>,
    layer: &mut Vec<El>,
) {
    let Some([x, y, w, h]) = cx.window_layout(&format!("{}-row", at.key())) else {
        return;
    };
    let (ww, wh) = cx.window_size();
    // The dim, in four pieces around the post, so the post shows lifted out of it.
    let dim = k.c.scrim;
    let piece = |key: &str, l: f32, t: f32, pw: f32, ph: f32| {
        el().key(key)
            .w(pw.max(0.0))
            .h(ph.max(0.0))
            .fill(dim)
            .pin(Some(l), Some(t), None, None)
    };
    layer.push(piece("post-dim-top", 0.0, 0.0, ww, y));
    layer.push(piece("post-dim-foot", 0.0, y + h, ww, wh - y - h));
    layer.push(piece("post-dim-left", 0.0, y, x, h));
    layer.push(piece("post-dim-right", x + w, y, ww - x - w, h));
    // The menu goes under the post; above the pill when the post sits too low for it; else, on a
    // post that leaves room for neither, at the window's foot over the post, and the pill rises
    // to sit just above it so the menu never covers the pill. Its height is last frame's, or its
    // rows' on the frame it opens. The anchor is always a place the menu fits under, so Rune
    // never flips it onto the pill.
    let (menu, rows) = menu_items(
        st,
        at,
        pressed,
        Menu::new("post-menu").standard().padding(MENU_PAD),
    );
    let menu_h = cx
        .window_layout("post-menu-menu")
        .map_or(rows as f32 * PILL_H + 2.0 * MENU_PAD, |r| r[3]);
    let mut pill_top = (y - PILL_GAP - PILL_H).max(PILL_GAP);
    let above = pill_top - PILL_GAP - menu_h;
    let menu_top = if y + h + PILL_GAP + menu_h <= wh - PILL_GAP {
        y + h + PILL_GAP
    } else if above >= PILL_GAP {
        above
    } else {
        let top = (wh - PILL_GAP - menu_h).max(PILL_GAP);
        pill_top = pill_top.min(top - PILL_GAP - PILL_H).max(PILL_GAP);
        top
    };
    menu.open(true)
        .modal(false)
        .at(x + 12.0, menu_top)
        .min_width(220.0)
        .label("Post actions")
        .on_close(close)
        .build_overlay(&k.with_touch_controls(true), layer);
    // Last, so it sits over the menu's dismiss layer and takes its own taps.
    let mut quick = pill("post-menu-reactions".into(), PILL_H, k);
    for (emoji, name) in QUICK {
        quick = quick.child(
            pill_button(
                Button::new(emoji).on_press(move |st: &mut State, tx: &mut Tx| {
                    close(st);
                    react(st, at, emoji.to_owned(), tx)
                }),
                PILL_H,
                k,
            )
            .key(format!("menu-react-{name}"))
            .label(format!("React with {name}")),
        );
    }
    quick = quick.child(
        IconButton::from_el_with(|ink| {
            crate::ui::icons::mark(&crate::ui::icons::REACT, crate::ui::icons::GLYPH, ink)
        })
        .variant(IconButtonVariant::Ghost)
        .side(PILL_H)
        .build(k)
        .radius(PILL_H / 2.0)
        .on_press(move |st: &mut State| open_picker(st, at))
        .key("menu-react-add")
        .label("Add reaction"),
    );
    layer.push(quick.pin(Some(x + 12.0), Some(pill_top), None, None));
}

/// The iPhone menu's items: Quote (with a selection in the post), Reply, Edit, Forward, Copy text,
/// Select text (on a Direct message), Copy link, Put on shelf and Share…, and how many rows that is.
pub(super) fn menu_items(
    st: &State,
    at: At,
    pressed: Option<image::remove::Removing>,
    m: Menu,
) -> (Menu, usize) {
    let mut rows = 0;
    let mut m = m;
    let mut add = |m: Menu, i: MenuItem| {
        rows += 1;
        m.item(i)
    };
    if st.acts.selected.as_ref().is_some_and(|(on, _)| *on == at) {
        m = add(
            m,
            MenuItem::new("Quote")
                .key("menu-quote")
                .on_select_tx(|st: &mut State, tx: &mut Tx| quote_selected(st, tx)),
        );
    }
    if !at.root {
        m = add(
            m,
            MenuItem::new("Reply")
                .key("menu-reply")
                .on_select_tx(move |st: &mut State, tx: &mut Tx| reply(st, at, tx)),
        );
    }
    if offers_edit(st, at) {
        m = add(
            m,
            MenuItem::new("Edit")
                .key("menu-edit")
                .on_select_tx(move |st: &mut State, tx: &mut Tx| edit(st, at, tx)),
        );
    }
    if let Some(item) = read_item(st, at) {
        m = add(m, item);
    }
    m = add(
        m,
        MenuItem::new("Forward").key("menu-forward").on_select_tx(
            move |st: &mut State, tx: &mut Tx| {
                close(st);
                ask_forward(st, at, tx);
            },
        ),
    );
    m = add(
        m,
        MenuItem::new("Copy text")
            .key("menu-copy")
            .on_select_tx(move |st: &mut State, tx: &mut Tx| copy_text(st, at, tx)),
    );
    if at.direct {
        m = add(
            m,
            MenuItem::new("Select text")
                .key("menu-select")
                .on_select(move |st: &mut State| {
                    close(st);
                    st.acts.selecting = Some(at);
                }),
        );
    }
    m = add(
        m,
        MenuItem::new("Copy link")
            .key("menu-link")
            .on_select_tx(move |st: &mut State, tx: &mut Tx| copy_link(st, at, tx)),
    );
    if offers_shelf(st, at) {
        m = add(
            m,
            MenuItem::new("Put on shelf")
                .key("menu-shelf")
                .on_select_tx(move |st: &mut State, tx: &mut Tx| put_on_shelf(st, at, tx)),
        );
    }
    m = add(
        m,
        MenuItem::new("Share…")
            .key("menu-share")
            .on_select_tx(move |st: &mut State, tx: &mut Tx| share(st, at, tx)),
    );
    if let Some(r) = pressed {
        rows += 1;
        m = m.separator().item(image::remove::item(r));
    }
    (m, rows)
}

/// Select text, on the iPhone's Direct message: the message's Markdown as selectable text, with
/// the system's handles and Quote under it in the dialog. Done or a tap outside returns to the
/// conversation.
pub(super) fn select_view(st: &State, at: At, k: &Kit, cx: &Cx<State>, layer: &mut Vec<El>) {
    let Some(s) = said(st, at) else { return };
    // Only the text scrolls, so Done and Quote stay on the screen however long the message is.
    let mut body = col()
        .w_full()
        .shrink()
        .min_h(0.0)
        .gap(12.0)
        .child(
            Button::new("Done")
                .on_press(done_selecting)
                .build(k)
                .key("select-done"),
        )
        .child(
            col()
                .key("select-scroll")
                .w_full()
                .shrink()
                .min_h(0.0)
                .scroll(rune::ScrollSpec::default())
                .child(
                    el().key(format!("select-body-{}", at.post))
                        .w_full()
                        .min_w(0.0)
                        .on_selection_change(selected(at))
                        .child(crate::ui::theme::select_tree(
                            crate::ui::tables::build(
                                Markdown::new(&s.words)
                                    .html_as_text(true)
                                    .wrap_anywhere(true)
                                    .selectable(true),
                                &s.words,
                                crate::ui::code::Doc::new(format!("select-{}", at.post)),
                                k,
                            ),
                            k,
                        )),
                ),
        );
    // Quote sits in the dialog, under the text: the dialog is modal, so the floating Quote
    // would not take a press.
    if st.acts.selected.as_ref().is_some_and(|(on, _)| *on == at) {
        body = body.child(
            Button::new("Quote")
                .variant(ButtonVariant::Outline)
                .help("Quote the selection in the reply")
                .on_press(|st: &mut State, tx: &mut Tx| quote_selected(st, tx))
                .build(k)
                .key(format!("quote-{}", at.post))
                .keeps_text_selection(),
        );
    }
    Dialog::new("select-text", "Select text")
        .open(true)
        .width(360.0)
        .fit()
        .child(body)
        .on_close(done_selecting)
        .build(k, layer);
    crate::ui::dialog_surface::keep_clear(cx, crate::ui::dialog_surface::MARGIN, layer);
}

/// Leaves Select text: the selection goes and the conversation shows again.
pub(super) fn done_selecting(st: &mut State) {
    st.acts.selecting = None;
    st.acts.selected = None;
}

/// Quote, floating beside the selection (`Cx::selection_rects`, in window points): just below its
/// last line on the iPhone, above its first on the Mac. A press leaves the selection as it is.
fn quote_float(st: &State, k: &Kit, cx: &Cx<State>, layer: &mut Vec<El>) {
    if st.acts.selecting.is_some() {
        return;
    }
    let Some((at, _)) = &st.acts.selected else {
        return;
    };
    let rects = cx.selection_rects();
    let (Some(first), Some(last)) = (rects.first(), rects.last()) else {
        return;
    };
    // The boxes are not clipped to the scroll: a selection scrolled out of sight offers none.
    let high = cx.window_size().1;
    if last[1] + last[3] < 0.0 || first[1] > high {
        return;
    }
    let (x, y) = match st.device.phone {
        true => (last[0], last[1] + last[3] + QUOTE_GAP),
        false => (first[0], (first[1] - QUOTE_H - QUOTE_GAP).max(0.0)),
    };
    // It floats over the post's text, so its fill is opaque and its hover and press tints are
    // laid over that fill. It has no hint: one would open over the selected lines.
    let fill = k.c.layer_01;
    let skin = ButtonSkin::for_variant(k, ButtonVariant::Outline);
    let skin = skin
        .fill(fill)
        .hover(over(k.c.hover, fill))
        .pressed(over(k.c.pressed, fill));
    layer.push(
        Button::new("Quote")
            .skin(skin)
            .on_press(|st: &mut State, tx: &mut Tx| quote_selected(st, tx))
            .build(k)
            .description("Quote the selection in the reply")
            .key(format!("quote-{}", at.post))
            .keeps_text_selection()
            .pin(Some(x), Some(y), None, None),
    );
}

/// Closes the menu.
pub(super) fn close(st: &mut State) {
    drop(st.acts.swipe.close_context_menu());
    st.acts.file_press = None;
}

pub(super) fn open_picker(st: &mut State, at: At) {
    close(st);
    st.acts.search = TextEdit::default();
    st.acts.picking = Some(at);
}

/// Add reaction: every emoji, found by its name.
fn picker(st: &State, at: At, k: &Kit, layer: &mut Vec<El>) {
    let found = crate::ui::emoji::find(&st.acts.search.text);
    let mut grid = row().key("emoji-grid").w_full().gap(2.0).wrap();
    for (emoji, name) in found {
        grid = grid.child(
            Button::new(emoji)
                .variant(ButtonVariant::Ghost)
                .help(name)
                .on_press(move |st: &mut State, tx: &mut Tx| {
                    st.acts.picking = None;
                    react(st, at, emoji.to_owned(), tx)
                })
                .build(k)
                .key(format!("emoji-{name}"))
                .label(name),
        );
    }
    let body = rune::col()
        .w_full()
        .gap(8.0)
        .child(
            TextField::new("Search emoji", &st.acts.search)
                .selection_color(crate::ui::theme::selection(k))
                .placeholder("Search")
                .hide_label()
                .on_edit(|st: &mut State| &mut st.acts.search)
                .build(k)
                .key("emoji-search"),
        )
        .child(
            col()
                .child(grid)
                .scroll(rune::ScrollSpec::default())
                .key("emoji-scroll")
                .w_full()
                .max_h(280.0),
        );
    Dialog::new("emoji-picker", "Add reaction")
        .open(true)
        .width(360.0)
        .fit()
        .child(body)
        .on_close(|st: &mut State| st.acts.picking = None)
        .build(k, layer);
}
