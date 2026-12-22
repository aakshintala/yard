//! The reply box and the new-thread box on iPhone (app.md, The box on iPhone): one capsule row
//! while not focused, a card the width of the screen with its controls under the text while
//! focused, and the + menu that holds Photo and File. The Mac keeps its own box.
//!
//! The tab bar is hidden while the box is focused.

use rune::{El, KeyEvent, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit, Menu, MenuItem, Placement, TextArea};

use super::attach::{self, Target};
use super::channel::Channel;
use super::compose;
use super::thread::Thread;
use super::{Device, State};
use crate::platform::From;

/// An icon's size, in points.
pub const ICON: f32 = 22.0;
/// The least width and height of a control in the box, in points.
pub const TARGET: f32 = 44.0;
/// The height of the capsule at rest, in points.
const RESTING: f32 = 51.0;
/// The share of the screen's height the focused text field grows to.
const TALLEST: f32 = 0.4;
/// The key of the + menu, its trigger and its surface (`attach-menu-menu`).
pub const MENU: &str = "attach-menu";

/// The box's state as the screens draw it (`Device::boxed`).
#[derive(Clone, Copy, Default)]
pub struct Focus {
    /// The box that is focused: drawn as the card.
    pub on: Option<Target>,
    /// The box whose + menu is open.
    pub menu: Option<Target>,
    /// The window's height, in points.
    pub tall: f32,
}

/// What the screen hands the box.
pub struct Parts {
    pub to: Target,
    /// The text field, sized by [`area`] and keyed `field_key`.
    pub field: El,
    pub field_key: &'static str,
    /// The field's name, read for the line that stands for it while the box is not focused.
    pub label: &'static str,
    /// The draft's text.
    pub text: String,
    /// The draft holds text or a file.
    pub full: bool,
    /// Send would send now.
    pub ready: bool,
    /// Send's key, and its name.
    pub send_key: &'static str,
    pub send_label: &'static str,
    /// The draft is being sent: nothing is attached meanwhile.
    pub sending: bool,
    pub chips: Option<El>,
    /// The box holds an edit of a post: + is off, and Send is the word Save.
    pub editing: bool,
}

/// The text field as the box's state wants it: one line while not focused; while focused,
/// growing with its text up to 40% of the screen's height. The box draws its own border.
///
/// The keyboard's Return makes a new line and Send sends (app.md, Lists and quotes), so the
/// field asks for a plain Return: Rune then shows the keyboard's default return key, not "send"
/// (t-1141).
pub fn area(field: TextArea, to: Target, device: &Device) -> TextArea {
    let field = field
        .plain()
        .width(None)
        .return_inserts_newline(true)
        .on_key_preview(move |st: &mut State, ev: &KeyEvent, tx: &mut Tx| {
            super::mac_box::key(st, to, ev, tx)
        });
    if device.boxed.on == Some(to) {
        field
            .auto_grow(1, 64)
            // The cap is on the text inside the field's padding of 8 points a side.
            .max_height(device.boxed.tall * TALLEST - 16.0)
    } else {
        field.auto_grow(1, 1)
    }
}

/// The box: the capsule row, or the card while focused.
pub fn view(p: Parts, device: &Device, k: &Kit) -> El {
    let to = p.to;
    let focused = device.boxed.on == Some(to);
    let plus = plus(to, device.boxed.menu == Some(to), p.sending || p.editing, k);
    let send = send(&p, focused, k);
    let field = if focused || !p.full {
        p.field
    } else {
        preview(&p, k)
    };
    // The field keeps one keyed path in both states, so its focus survives the change of shape.
    let field = el()
        .key("phone-field")
        .grow(1.0)
        .min_w(0.0)
        .w_full()
        .on_focus_within_change(move |st: &mut State, on: bool, _: &mut Tx| {
            if on {
                st.boxed = Some(to);
            }
        })
        .child(field);
    let out = col()
        .key("phone-box")
        .w_full()
        .gap(6.0)
        .on_focus_within_change(move |st: &mut State, on: bool, _: &mut Tx| within(st, to, on));
    // Chips show above the box in both states: above the row, and in the card above the text.
    let (out, chips) = if focused {
        (out, p.chips)
    } else {
        match p.chips {
            Some(chips) => (out.child(chips), None),
            None => (out, None),
        }
    };
    let shell = |b: El| super::bar::panel(b.key("phone-shell").w_full(), k);
    if focused {
        let controls = row()
            .key("phone-controls")
            .w_full()
            .center_y()
            .gap(4.0)
            .child(plus)
            .child(el().grow(1.0))
            .child(send);
        out.child(
            shell(col())
                .px(12.0)
                .pt(10.0)
                .pb(4.0)
                .gap(4.0)
                .radius(20.0)
                .children(chips)
                .child(field)
                .child(controls),
        )
    } else {
        // Send at the right once the box holds text or a file; nothing there while it is empty.
        let send = p.full.then_some(send);
        out.child(
            shell(row())
                // 51 points, as the box was before the capsule: the screens above keep their size.
                .min_h(RESTING)
                .px(4.0)
                .py((RESTING - TARGET) / 2.0)
                .gap(4.0)
                .center_y()
                .radius(RESTING / 2.0)
                .child(plus)
                .child(field)
                .children(send),
        )
    }
}

/// A glyph drawn as an icon, 22 points.
fn glyph(icon: &'static str, k: &Kit, ink: rune::Color) -> El {
    let font = rune::TextStyle {
        size: ICON,
        line_height: ICON,
        ..k.ty.body_medium
    };
    text(icon).font(font).color(ink).a11y_hidden()
}

/// A round icon button with a 44 point target.
fn icon(button: Button, icon: &'static str, k: &Kit) -> El {
    let k2 = k.clone();
    button
        .label_with(move |_, ink| glyph(icon, &k2, ink))
        .build(k)
        .w(TARGET)
        .h(TARGET)
        .min_w(TARGET)
        .radius(TARGET / 2.0)
}

/// +, in a filled grey circle: it opens the menu of Photo and File.
fn plus(to: Target, open: bool, sending: bool, k: &Kit) -> El {
    let button = icon(
        Button::new("Attach")
            .variant(ButtonVariant::Neutral)
            .disabled(sending)
            .on_press(move |st: &mut State| st.plus = Some(to)),
        "+",
        k,
    )
    .key("attach-plus");
    Menu::new(MENU).trigger(button).open(open).build_trigger(k)
}

/// Send as an arrow, dimmed while there is nothing to send.
fn send(p: &Parts, focused: bool, k: &Kit) -> El {
    let to = p.to;
    let variant = if p.ready || !focused {
        ButtonVariant::Contrast
    } else {
        ButtonVariant::Ghost
    };
    let button = Button::new(p.send_label)
        .variant(variant)
        .disabled(!p.ready)
        .on_press(move |st: &mut State| attach::send(st, to));
    if p.editing {
        return button
            .build(k)
            .h(TARGET)
            .min_w(TARGET)
            .radius(TARGET / 2.0)
            .key(p.send_key);
    }
    icon(button, "↑", k).label(p.send_label).key(p.send_key)
}

/// The draft's first line, cut with "…", standing for the field while the box is not focused:
/// a press focuses the field.
fn preview(p: &Parts, k: &Kit) -> El {
    let to = p.to;
    let key = p.field_key;
    let first = p.text.trim().lines().next().unwrap_or("").to_owned();
    let shown = if first.is_empty() {
        p.label.to_owned()
    } else {
        first
    };
    el().key(key)
        .w_full()
        .min_h(TARGET)
        .px(8.0)
        .center_y()
        .role("button")
        .label(format!("{}, {shown}", p.label))
        .on_press(move |st: &mut State, tx: &mut Tx| {
            st.boxed = Some(to);
            tx.focus(key, false);
        })
        .child(
            text(shown)
                .font(k.ty.ui)
                .color(k.c.text_base)
                .truncate()
                .min_w(0.0),
        )
}

/// Focus leaving the box ends the card (a tap outside it, a scroll of the list, the keyboard's
/// dismissal), unless it went to the + menu, which hands it back as it closes. Focus on + alone
/// does not make the card: the text field's focus does.
fn within(st: &mut State, to: Target, on: bool) {
    if !on && st.plus != Some(to) && st.boxed == Some(to) {
        st.boxed = None;
    }
}

/// The + menu, over everything, while open: Photo and File reach the pickers.
pub fn menu(st: &State, k: &Kit, layer: &mut Vec<El>) {
    let Some(to) = st.plus else {
        return;
    };
    Menu::new(MENU)
        .open(true)
        .placement(Placement::TopStart)
        .on_close(|st: &mut State| st.plus = None)
        .item(MenuItem::new("Photo").key("attach-photo").on_select_tx(
            move |st: &mut State, tx: &mut Tx| {
                st.plus = None;
                attach::pick(st, to, From::Photos, tx)
            },
        ))
        .item(MenuItem::new("File").key("attach-file").on_select_tx(
            move |st: &mut State, tx: &mut Tx| {
                st.plus = None;
                attach::pick(st, to, From::Files, tx)
            },
        ))
        .build_overlay(k, layer);
}

/// A thread's reply box. `ready` is whether Send would send now. Send sends the reply only: a
/// picked option is answered by its card's own Send answer.
pub fn reply(
    t: &Thread,
    field: El,
    chips: Option<El>,
    ready: bool,
    device: &Device,
    k: &Kit,
) -> El {
    let editing = t.editing();
    let parts = Parts {
        to: Target::Reply(t.id),
        field,
        field_key: "reply",
        label: if editing { "Edit your post" } else { "Reply" },
        text: t.draft.text.clone(),
        // An edit shows its text and Save, whatever the box holds.
        full: editing || !t.draft.text.trim().is_empty() || !t.files.is_empty(),
        ready,
        send_key: "send",
        send_label: if editing { "Save" } else { "Send" },
        sending: t.sending,
        chips,
        editing,
    };
    view(parts, device, k)
}

/// The channel's new-thread box. A thread needs its first line, so files alone do not make
/// Send ready, though they show it.
pub fn channel(
    c: &Channel,
    chips: Option<El>,
    hooks: compose::Hooks<State>,
    device: &Device,
    k: &Kit,
) -> El {
    let to = Target::NewThread;
    // The new-thread box keeps its empty text, which names where the thread starts.
    let field = compose::area(&c.draft, c.sending, &c.draft.placeholder(&c.files), hooks)
        .selection_color(crate::ui::theme::selection(k));
    let field = area(field, to, device).build(k).key("compose-text");
    let full = !c.draft.edit.text.trim().is_empty() || !c.files.is_empty();
    let parts = Parts {
        to,
        field,
        field_key: "compose-text",
        label: "New thread",
        text: c.draft.edit.text.clone(),
        full,
        ready: !c.sending && !c.checking() && !c.draft.blank(),
        send_key: "compose-send",
        send_label: "Send",
        sending: c.sending,
        chips,
        editing: false,
    };
    view(parts, device, k)
}

/// The box whose focus hides the tab bar: the focused one, while it is the one on screen.
pub fn hides_bar(st: &State) -> bool {
    st.device.phone && st.boxed.is_some() && st.boxed == super::narrow_target(st)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;

    use rune::{ElementInfo, Key, Runtime};

    use super::super::Screen;
    use super::super::attach::Attached;
    use super::super::mac_box::tests::{direct, drawn, placeholder_ink, sent};
    use super::super::thread::tests::opened;
    use super::*;
    use crate::fixtures::Fake;
    use crate::ui_tests::{
        KEPT, MAC, PHONE, has, home_settled, kept, placeholder, press, rect, runtime, until,
    };

    fn frame(rt: &mut Runtime<State>) {
        rt.frame(1.0 / 60.0);
    }

    fn info(rt: &Runtime<State>, key: &str) -> ElementInfo {
        crate::ui_tests::on_screen(rt)
            .into_iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("no {key}"))
    }

    /// Whether the focused element is the one keyed `key` or inside it.
    fn focused_in(rt: &Runtime<State>, key: &str) -> bool {
        let Some(at) = crate::ui_tests::on_screen(rt)
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
        else {
            return false;
        };
        crate::ui_tests::on_screen(rt)
            .iter()
            .any(|e| e.focused && e.path.starts_with(&at.path))
    }

    /// + opened, then File from its menu: the files picker.
    pub(crate) fn pick_file(rt: &mut Runtime<State>) {
        crate::ui_tests::tap(rt, "attach-plus");
        frame(rt);
        crate::ui_tests::tap(rt, "attach-file");
        frame(rt);
    }

    fn focus(rt: &mut Runtime<State>) {
        crate::ui_tests::tap(rt, "reply");
        frame(rt);
        frame(rt);
    }

    fn paste(rt: &mut Runtime<State>, words: &str) {
        rt.paste_content(rune::ClipboardContent::new(words));
        frame(rt);
    }

    /// Ends focus as the keyboard's dismissal does. The headless runtime cannot simulate iOS's
    /// keyboard dismissal, so this blurs directly: the tap-outside and scroll tests below drive
    /// the real gestures, and `focus_leaving_the_box_runs_within` asserts the handler all three
    /// paths reach.
    fn blur(rt: &mut Runtime<State>) {
        rt.update(|_, tx| tx.blur());
        frame(rt);
        frame(rt);
    }

    #[test]
    fn unfocused_the_empty_box_is_a_capsule_of_plus_and_field_with_nothing_at_the_right() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        frame(&mut rt);
        assert!(has(&rt, "phone-shell") && !has(&rt, "phone-controls"));
        assert!(!has(&rt, "send"), "no Send while empty");
        let (capsule, plus, field) = (
            rect(&rt, "phone-shell"),
            rect(&rt, "attach-plus"),
            rect(&rt, "reply"),
        );
        assert!(
            capsule[2] >= PHONE.0 - 32.0,
            "the screen's width: {capsule:?}"
        );
        assert!(plus[0] < field[0]);
        assert!(
            field[0] + field[2] >= capsule[0] + capsule[2] - 8.0,
            "the field runs to the capsule's right end: {field:?} {capsule:?}"
        );
        let bar = rect(&rt, "home-bar");
        assert!(capsule[1] + capsule[3] <= bar[1] + 0.5, "above the bar");
        assert_eq!(info(&rt, "attach-plus").label.as_deref(), Some("Attach"));
        assert_eq!((plus[2], plus[3]), (TARGET, TARGET));
        assert!(
            !has(&rt, "attach-photo") && !has(&rt, "attach"),
            "no text buttons"
        );
    }

    #[test]
    fn unfocused_a_draft_puts_send_in_the_slot_and_shows_its_first_line() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        focus(&mut rt);
        paste(&mut rt, "First line\nsecond");
        blur(&mut rt);
        assert!(!has(&rt, "phone-controls"), "focus ended");
        assert!(has(&rt, "send"));
        let send = info(&rt, "send");
        assert_eq!(send.label.as_deref(), Some("Send"));
        assert!(!send.disabled);
        assert_eq!((send.rect[2], send.rect[3]), (TARGET, TARGET));
        let line = info(&rt, "reply");
        assert_eq!(line.label.as_deref(), Some("Reply, First line"));
        let draft = crate::ui_tests::read(&mut rt, |st| match st.top() {
            Screen::Thread(t) => t.draft.text.clone(),
            _ => String::new(),
        });
        assert!(draft.contains("second"), "the draft stays: {draft:?}");
    }

    /// Return makes a new line in the iPhone box and sends nothing (t-1141): the field asks for a
    /// plain Return, which is also what gives the keyboard its default return key, not "send".
    #[test]
    fn return_inserts_newline_in_the_reply_box_and_sends_nothing() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        focus(&mut rt);
        for c in "Hi".chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
        press(&mut rt, Key::Enter);
        frame(&mut rt);
        let draft = crate::ui_tests::read(&mut rt, |st| match st.top() {
            Screen::Thread(t) => t.draft.text.clone(),
            _ => String::new(),
        });
        assert_eq!(draft, "Hi\n", "Return made a new line and sent nothing");
        assert!(has(&rt, "phone-controls"), "the box keeps its focus");
    }

    #[test]
    fn focused_the_box_is_a_card_with_the_field_above_plus_and_a_dim_send() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        focus(&mut rt);
        assert!(has(&rt, "phone-controls"));
        assert!(
            focused_in(&rt, "reply"),
            "the field keeps its focus in the card"
        );
        let (card, field, plus, send) = (
            rect(&rt, "phone-shell"),
            rect(&rt, "reply"),
            rect(&rt, "attach-plus"),
            rect(&rt, "send"),
        );
        assert!(card[2] >= PHONE.0 - 32.0, "full width: {card:?}");
        assert!(field[1] + field[3] <= plus[1] + 0.5, "the text is on top");
        assert!(plus[0] < card[0] + 20.0, "+ at the left: {plus:?}");
        assert!(send[0] > PHONE.0 / 2.0, "Send at the right");
        assert_eq!(info(&rt, "attach-plus").label.as_deref(), Some("Attach"));
        assert_eq!(info(&rt, "send").label.as_deref(), Some("Send"));
        assert!(info(&rt, "send").disabled, "dimmed with nothing to send");
        for c in "Hi".chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
        assert!(!info(&rt, "send").disabled);
    }

    #[test]
    fn the_focused_field_grows_to_no_more_than_40_percent_of_the_screen() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        focus(&mut rt);
        paste(&mut rt, &"line\n".repeat(40));
        // The height springs to its new size: wait until it stops changing.
        let mut last = -1.0;
        let mut settled = false;
        for _ in 0..600 {
            frame(&mut rt);
            let now = rect(&rt, "reply")[3];
            if (now - last).abs() < 0.01 {
                settled = true;
                break;
            }
            last = now;
        }
        assert!(settled, "the field's height never settled: {last}");
        let field = rect(&rt, "reply");
        assert!(field[3] > 100.0, "it grew: {field:?}");
        assert!(
            field[3] <= PHONE.1 * TALLEST + 0.5,
            "no taller than 40%: {field:?}"
        );
    }

    #[test]
    fn plus_opens_a_menu_of_photo_and_file_and_file_reaches_the_picker() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        crate::ui_tests::tap(&mut rt, "attach-plus");
        frame(&mut rt);
        assert!(has(&rt, "attach-photo") && has(&rt, "attach-file"));
        let names: Vec<String> = ["attach-photo", "attach-file"]
            .map(|k| info(&rt, k).accessible_name.unwrap_or_default())
            .to_vec();
        assert_eq!(names, ["Photo", "File"]);
        assert!(!has(&rt, "attach-menu-paste"), "paste is never in the menu");
        crate::ui_tests::tap(&mut rt, "attach-file");
        frame(&mut rt);
        assert!(rt.file_dialog().is_some(), "the files picker");
        assert_eq!(last_pick(), Some(From::Files));
        rt.resolve_file_dialog_files(None).unwrap();
        frame(&mut rt);
        assert!(!has(&rt, "attach-file"), "the menu closed");
    }

    fn last_pick() -> Option<From> {
        crate::platform::LAST_PICK.with(|l| l.get())
    }

    #[test]
    fn photo_in_the_menu_reaches_the_photo_picker() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        assert_eq!(last_pick(), None);
        crate::ui_tests::tap(&mut rt, "attach-plus");
        frame(&mut rt);
        crate::ui_tests::tap(&mut rt, "attach-photo");
        frame(&mut rt);
        assert_eq!(last_pick(), Some(From::Photos), "the photo library");
        assert!(rt.file_dialog().is_some());
        rt.resolve_file_dialog_files(None).unwrap();
        frame(&mut rt);
        assert!(!has(&rt, "attach-photo"), "the menu closed");
    }

    #[test]
    fn focus_leaving_the_box_runs_within() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        let to = Target::Reply(10);
        let ended = |rt: &mut Runtime<State>, plus: bool| {
            rt.update(move |st, _| {
                st.boxed = Some(to);
                st.plus = plus.then_some(to);
                within(st, to, false);
            });
            crate::ui_tests::read(rt, |st| st.boxed)
        };
        assert_eq!(ended(&mut rt, false), None, "focus left: the card ends");
        assert_eq!(ended(&mut rt, true), Some(to), "to the + menu: it stays");
    }

    #[test]
    fn a_tap_outside_the_card_ends_focus_and_brings_the_bar_back() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        focus(&mut rt);
        assert!(!has(&rt, "home-bar"));
        let [x, y, w, h] = rect(&rt, "thread-posts");
        rt.pointer_down(x + w / 2.0, y + h / 4.0);
        rt.pointer_up(x + w / 2.0, y + h / 4.0);
        frame(&mut rt);
        frame(&mut rt);
        assert!(!has(&rt, "phone-controls"), "the card ended");
        assert!(has(&rt, "home-bar"));
    }

    #[test]
    fn a_scroll_of_the_posts_ends_focus_and_brings_the_bar_back() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        focus(&mut rt);
        assert!(!has(&rt, "home-bar"));
        let [x, y, w, h] = rect(&rt, "thread-posts");
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        rt.pointer_down(cx, cy);
        for step in 1..=6 {
            rt.pointer_move(cx, cy - 12.0 * step as f32);
            frame(&mut rt);
        }
        rt.pointer_up(cx, cy - 72.0);
        frame(&mut rt);
        frame(&mut rt);
        assert!(!has(&rt, "phone-controls"), "the card ended");
        assert!(has(&rt, "home-bar"));
    }

    #[test]
    fn a_chip_sits_inside_the_focused_card_above_the_field() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        pick_file(&mut rt);
        let path = std::env::temp_dir().join(format!("phone-chip-{}.txt", std::process::id()));
        std::fs::write(&path, "x").unwrap();
        rt.resolve_file_dialog_files(Some(vec![path.clone()]))
            .unwrap();
        frame(&mut rt);
        focus(&mut rt);
        assert!(has(&rt, "phone-controls"), "focused");
        for _ in 0..60 {
            frame(&mut rt);
        }
        let (card, chip, field) = (
            rect(&rt, "phone-shell"),
            rect(&rt, "chip-0"),
            rect(&rt, "reply"),
        );
        let _ = std::fs::remove_file(path);
        assert!(
            chip[1] >= card[1] && chip[1] + chip[3] <= card[1] + card[3],
            "{chip:?} in {card:?}"
        );
        assert!(
            chip[1] + chip[3] <= field[1] + 0.5,
            "above the text: {chip:?} {field:?}"
        );
    }

    #[test]
    fn a_picked_option_puts_no_send_in_the_unfocused_row_with_no_note() {
        // The answer is the card's own Send answer: a pick alone gives the box nothing to send.
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        rt.update(|st, _| {
            if let Screen::Thread(t) = st.top_mut() {
                t.cards.pick = Some((1, "Yes".into()));
            }
        });
        frame(&mut rt);
        assert!(!has(&rt, "phone-controls"));
        assert!(!has(&rt, "send"));
    }

    #[test]
    fn the_tab_bar_hides_only_while_the_box_is_focused() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        frame(&mut rt);
        assert!(has(&rt, "home-bar"));
        focus(&mut rt);
        assert!(!has(&rt, "home-bar"), "hidden while focused");
        blur(&mut rt);
        assert!(has(&rt, "home-bar"), "back once focus ends");
        crate::ui_tests::tap(&mut rt, "bar-search");
        frame(&mut rt);
        crate::ui_tests::tap(&mut rt, "search-field");
        frame(&mut rt);
        assert!(focused_in(&rt, "search-field"));
        assert!(has(&rt, "home-bar"), "Search's keyboard leaves it shown");
    }

    #[test]
    fn the_new_thread_box_is_the_same_capsule_and_card() {
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| super::super::home::refresh(st));
        until(&mut rt, home_settled);
        crate::ui_tests::tap(&mut rt, "channel-general");
        frame(&mut rt);
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Channel(c) if !c.checking()),
        );
        frame(&mut rt);
        assert!(!has(&rt, "phone-controls") && has(&rt, "attach-plus"));
        assert!(!has(&rt, "compose-send"), "no Send while empty");
        crate::ui_tests::tap(&mut rt, "compose-text");
        frame(&mut rt);
        frame(&mut rt);
        assert!(has(&rt, "phone-controls") && !has(&rt, "home-bar"));
        assert!(info(&rt, "compose-send").disabled);
    }

    #[test]
    fn the_reply_placeholder_shows_only_while_the_box_holds_nothing() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        frame(&mut rt);
        let ink = placeholder_ink(&mut rt, "reply");
        let shown = |rt: &mut Runtime<State>| drawn(rt, "reply", &ink);
        assert!(shown(&mut rt), "empty box shows it");
        focus(&mut rt);
        press(&mut rt, Key::Text("x".into()));
        frame(&mut rt);
        assert!(!shown(&mut rt), "a typed character");
        press(&mut rt, Key::Backspace);
        frame(&mut rt);
        assert!(shown(&mut rt), "back once emptied");
        paste(&mut rt, "pasted");
        assert!(!shown(&mut rt), "a pasted text");
        rt.update(|st, _| *super::super::thread::draft(st, 10) = rune::TextEdit::new(""));
        frame(&mut rt);
        assert!(shown(&mut rt), "back once emptied");
        let held = || Attached::held("a.txt");
        rt.update(move |st, _| super::super::thread::files(st, 10).unwrap().1.push(held()));
        frame(&mut rt);
        assert!(!shown(&mut rt), "a file");
        rt.update(|st, _| super::super::thread::files(st, 10).unwrap().1.clear());
        frame(&mut rt);
        assert!(shown(&mut rt), "back once the file is removed");
        focus(&mut rt);
        press(&mut rt, Key::Text("x".into()));
        frame(&mut rt);
        assert!(has(&rt, "send"), "x is in the box");
        fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, sent);
        frame(&mut rt);
        assert!(shown(&mut rt), "back after a send");
    }

    #[test]
    fn the_new_thread_placeholder_shows_only_while_its_box_holds_nothing() {
        let fake = Arc::new(Fake::console());
        let mut rt = crate::ui::channel::tests::opened(&fake, PHONE, "channel-identities");
        let ink = placeholder_ink(&mut rt, "compose-text");
        let shown = |rt: &mut Runtime<State>| drawn(rt, "compose-text", &ink);
        assert!(shown(&mut rt), "empty box shows it");
        crate::ui_tests::tap(&mut rt, "compose-text");
        frame(&mut rt);
        frame(&mut rt);
        // Focused, the card paints the empty box in its own colours.
        let ink = placeholder_ink(&mut rt, "compose-text");
        let shown = |rt: &mut Runtime<State>| drawn(rt, "compose-text", &ink);
        assert!(shown(&mut rt), "empty and focused shows it");
        paste(&mut rt, "pasted");
        assert!(!shown(&mut rt), "a pasted text");
        rt.update(|st, _| *super::super::channel::draft(st).unwrap() = rune::TextEdit::new(""));
        frame(&mut rt);
        assert!(shown(&mut rt), "back once emptied");
        let held = || Attached::held("a.txt");
        rt.update(move |st, _| super::super::channel::files(st).unwrap().1.push(held()));
        frame(&mut rt);
        assert!(!shown(&mut rt), "a file");
        rt.update(|st, _| super::super::channel::files(st).unwrap().1.clear());
        frame(&mut rt);
        assert!(shown(&mut rt), "back once the file is removed");
        crate::ui_tests::tap(&mut rt, "compose-text");
        frame(&mut rt);
        frame(&mut rt);
        press(&mut rt, Key::Text("x".into()));
        assert!(!shown(&mut rt), "a typed character");
        crate::ui_tests::tap(&mut rt, "compose-send");
        until(
            &mut rt,
            |st| matches!(st.top(), crate::ui::Screen::Channel(c) if !c.sending && c.draft.blank()),
        );
        frame(&mut rt);
        assert!(shown(&mut rt), "back after a send");
    }

    #[test]
    fn a_direct_reply_box_says_message_design_only_while_it_holds_nothing() {
        let fake = Arc::new(Fake::console());
        let mut rt = direct(&fake, PHONE);
        frame(&mut rt);
        assert_eq!(placeholder(&rt, "reply").as_deref(), Some("Message Design"));
        let ink = placeholder_ink(&mut rt, "reply");
        let shown = |rt: &mut Runtime<State>| drawn(rt, "reply", &ink);
        assert!(shown(&mut rt), "empty box shows it");
        focus(&mut rt);
        press(&mut rt, Key::Text("x".into()));
        frame(&mut rt);
        assert!(!shown(&mut rt), "a typed character");
        assert_eq!(placeholder(&rt, "reply").unwrap_or_default(), "");
        press(&mut rt, Key::Backspace);
        frame(&mut rt);
        assert!(shown(&mut rt), "back once emptied");
        paste(&mut rt, "pasted");
        assert!(!shown(&mut rt), "a pasted text");
        rt.update(|st, _| *super::super::thread::draft(st, 500) = rune::TextEdit::new(""));
        frame(&mut rt);
        assert!(shown(&mut rt), "back once emptied");
        let held = || Attached::held("a.txt");
        rt.update(move |st, _| super::super::thread::files(st, 500).unwrap().1.push(held()));
        frame(&mut rt);
        assert!(!shown(&mut rt), "a file");
        assert_eq!(placeholder(&rt, "reply").unwrap_or_default(), "");
    }

    /// Starts a list and a quote mark in the focused box keyed `key` with no text, then a pill
    /// by `pill`: the placeholder is not painted with each, and is back once the box is emptied.
    fn marks_and_pill(
        rt: &mut Runtime<State>,
        key: &str,
        edit: fn(&mut State) -> &mut rune::TextEdit,
        pill: fn(&mut Runtime<State>),
    ) {
        use super::super::rich::Format;
        crate::ui_tests::tap(rt, key);
        frame(rt);
        frame(rt);
        let ink = placeholder_ink(rt, key);
        // The focused caret blinks over the field and is the furthest ink for half a period, so
        // the placeholder is painted when it shows in any frame of one.
        let shown = |rt: &mut Runtime<State>| {
            (0..40).any(|_| {
                frame(rt);
                drawn(rt, key, &ink)
            })
        };
        for format in [Format::Bulleted, Format::Quote] {
            rt.update(move |st, _| format.apply(edit(st)));
            frame(rt);
            assert!(!shown(rt), "{format:?} mark with no text");
            rt.update(move |st, _| format.apply(edit(st)));
            frame(rt);
            assert!(shown(rt), "back with {format:?} taken off");
        }
        pill(rt);
        assert!(!edit(&mut rt.state).text.is_empty(), "a pill is in the box");
        assert!(!shown(rt), "an inserted pill");
        rt.update(|st, _| {
            let e = edit(st);
            let end = e.text.len();
            e.set_selection(0, end);
        });
        press(rt, Key::Backspace);
        frame(rt);
        assert!(shown(rt), "back once emptied");
    }

    /// The iPhone reply box keeps no pills (`rich::restore_pills`): a role named in it is text.
    fn reply_pill(rt: &mut Runtime<State>) {
        for c in "@surveyor ".chars() {
            press(rt, Key::Text(c.to_string()));
        }
    }

    fn new_thread_pill(rt: &mut Runtime<State>) {
        for c in "@sur".chars() {
            press(rt, Key::Text(c.to_string()));
        }
        crate::ui_tests::tap(rt, "choice-surveyor");
        frame(rt);
    }

    #[test]
    fn the_iphone_reply_box_hides_its_placeholder_with_a_list_a_quote_or_a_pill() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        frame(&mut rt);
        fn reply(st: &mut State) -> &mut rune::TextEdit {
            super::super::thread::draft(st, 10)
        }
        marks_and_pill(&mut rt, "reply", reply, reply_pill);
    }

    #[test]
    fn the_iphone_new_thread_box_hides_its_placeholder_with_a_list_a_quote_or_a_pill() {
        let fake = Arc::new(Fake::console());
        let mut rt = crate::ui::channel::tests::opened(&fake, PHONE, "channel-identities");
        fn draft(st: &mut State) -> &mut rune::TextEdit {
            super::super::channel::draft(st).unwrap()
        }
        marks_and_pill(&mut rt, "compose-text", draft, new_thread_pill);
    }

    #[test]
    fn a_direct_iphone_reply_box_hides_its_placeholder_with_marks_a_pill_and_a_send() {
        let fake = Arc::new(Fake::console());
        let mut rt = direct(&fake, PHONE);
        frame(&mut rt);
        fn reply(st: &mut State) -> &mut rune::TextEdit {
            super::super::thread::draft(st, 500)
        }
        marks_and_pill(&mut rt, "reply", reply, reply_pill);
        let ink = placeholder_ink(&mut rt, "reply");
        press(&mut rt, Key::Text("x".into()));
        frame(&mut rt);
        assert!(!drawn(&mut rt, "reply", &ink), "a typed character");
        fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, sent);
        frame(&mut rt);
        assert!(drawn(&mut rt, "reply", &ink), "back after a send");
    }

    #[test]
    fn the_mac_keeps_its_box() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        frame(&mut rt);
        assert!(has(&rt, "attach") && has(&rt, "send"));
        assert!(!has(&rt, "attach-plus") && !has(&rt, "phone-shell"));
        crate::ui_tests::tap(&mut rt, "reply");
        frame(&mut rt);
        assert!(!has(&rt, "phone-controls"));
    }
}
