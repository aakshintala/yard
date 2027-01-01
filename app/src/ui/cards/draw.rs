//! How a thread's cards look: a question's card with a block for each option and Send answer at
//! its foot, and a form card with its fields and buttons. Edit it when what a card shows or how
//! it is laid out changes;
//! what the owner has done to a card and sending its answer are in `cards.rs`, and a form's
//! values in `form.rs`.

use rune::{El, TextEdit, TextStyle, Tx, col, el, row, text};
use rune_kit::markdown::{MarkdownStyle, MissingImage};
use rune_kit::{
    Button, ButtonVariant, Checkbox, DateFieldState, DateTimeFieldState, Kit, Markdown, RadioGroup,
    RadioItem, Slider, TextArea, TextInput,
};
use serde_json::Value;

use super::{
    Answer, Form, answer_of, cancel_note, cards, date_field, edits, flip, moment_field, note_edits,
    number, open_note, press_button, set_value, value_of, waits_on_owner,
};
use crate::client::thread::{self as client, Field, FormCard, Post, Question, QuestionOption};
use crate::ui::icons::TARGET;
use crate::ui::thread::{Thread, pages};
use crate::ui::{State, home};

/// A card's prose. A list the role wrote has its markers in the text's colour, outside its
/// text, at the card's text edge. The indent is what Rune's dot and its gap take: the dot
/// grows with the text, the gap does not. Numbers that need more widen it themselves.
fn md(words: &str, key: String, k: &Kit) -> El {
    let style = MarkdownStyle::from_kit(k)
        .list(k.text_size(9.0) + 3.5, 4.0)
        .list_markers_outside(true)
        .muted(k.c.text_base);
    let m = crate::ui::tables::build_styled(
        Markdown::new(words)
            .html_as_text(true)
            .wrap_anywhere(true)
            .missing_image(MissingImage::AltText)
            .selectable(true)
            .on_link_tx(|st: &mut State, url: &str, tx: &mut Tx| {
                crate::platform::open_url(st, tx, url);
            }),
        words,
        style,
        crate::ui::code::Doc::new(key.clone()),
        k,
    );
    let m = crate::ui::theme::select_tree(m, k);
    el().key(key).w_full().min_w(0.0).child(m)
}

fn line(words: impl Into<String>, k: &Kit) -> El {
    text(words.into())
        .font(k.ty.ui)
        .color(k.c.text_base)
        .wrap()
        .w_full()
}

fn small(words: impl Into<String>, k: &Kit) -> El {
    text(words.into())
        .font(k.ty.small)
        .color(k.c.text_muted)
        .wrap()
        .w_full()
}

fn ghost(label: &str, key: String, k: &Kit, f: impl Fn(&mut State) + 'static) -> El {
    Button::new(label)
        .variant(ButtonVariant::Ghost)
        .on_press(f)
        .build(k)
        .key(key)
}

/// The frame a card sits in: edged, and in yellow while it waits for the owner.
fn frame(key: String, waits: bool, k: &Kit) -> El {
    col()
        .key(key)
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .padding(12.0)
        .radius(8.0)
        .border(
            1.0,
            if waits {
                k.c.warning.fg
            } else {
                k.c.border_muted
            },
        )
}

fn error_line(t: &Thread, post: u64, k: &Kit) -> Option<El> {
    t.cards.errors.get(&post).map(|e| {
        text(e.clone())
            .font(k.ty.small)
            .color(k.c.danger.fg)
            .wrap()
            .key(format!("card-error-{post}"))
    })
}

/// The answer's writer, as the card names them.
fn whose(p: &Post) -> String {
    if p.sender == "owner" {
        "Your answer".into()
    } else {
        format!("{}'s answer", home::name(&p.sender))
    }
}

/// The key the card draws for an option: a key of one character. A longer one, a word, is
/// only sent and stored (console-api.md, The question card).
fn drawn_key(o: &QuestionOption) -> Option<&str> {
    (o.key.chars().count() == 1).then_some(o.key.as_str())
}

/// An option named in one line: its drawn key, `mark` and its label, else the label alone.
fn named(o: &QuestionOption, mark: char) -> String {
    match drawn_key(o) {
        Some(key) => format!("{key}{mark} {}", o.label),
        None => o.label.clone(),
    }
}

/// A round choice mark, centred on a first line `line` high.
fn choice_mark(on: bool, line: f32, k: &Kit) -> El {
    let ring = el().w(18.0).h(18.0).radius(9.0);
    let ring = if on {
        let dot = el().w(6.0).h(6.0).radius(3.0).fill(k.c.bg_base);
        ring.fill(k.c.text_base).center().child(dot)
    } else {
        ring.border(1.5, k.c.text_faint)
    };
    el().w(20.0).h(line).shrink_by(0.0).center_y().child(ring)
}

/// How a card's options are drawn.
#[derive(Clone, Copy)]
struct Look {
    /// The owner can pick one: each name is a control.
    live: bool,
    /// A form card's buttons answer the question, so an option has no choice mark.
    form: bool,
    /// The card's side padding.
    pad: f32,
    phone: bool,
}

/// One option as a block: its choice mark, its drawn key and name, and the Recommended tag;
/// under them, on one inset, the recommendation when it is the recommended one, then its prose.
/// Only the mark and the name take a press, so the prose can be selected.
fn option(
    t: &Thread,
    p: &Post,
    q: &Question,
    o: &QuestionOption,
    a: Option<&Answer>,
    look: Look,
    k: &Kit,
) -> El {
    let chosen = a.and_then(|a| a.opt).is_some_and(|c| c.key == o.key);
    let on = look.live
        && t.cards
            .pick
            .as_ref()
            .is_some_and(|(post, key)| *post == p.id && *key == o.key);
    let marked = !look.form && (on || chosen);
    let font = k.text(TextStyle::new(16.0, 600.0).lh(22.0));
    // The mark and the gap after it.
    let inset = if look.form { 0.0 } else { 28.0 };
    let mut name = row().min_w(0.0).shrink().items_start().gap(8.0);
    if !look.form {
        let mark = choice_mark(marked, k.text_size(22.0), k);
        name = name.child(mark.key(format!("mark-{}-{}", p.id, o.key)));
    }
    let key = drawn_key(o).map(|key| text(key.to_owned()).font(font).color(k.c.text_muted));
    let label = text(o.label.clone())
        .font(font)
        .color(k.c.text_base)
        .wrap()
        .shrink()
        .min_w(0.0);
    // With no mark the name itself starts at the text edge, so its key follows it.
    name = if look.form {
        name.child(label).children(key)
    } else {
        name.children(key).child(label)
    };
    // The mark sits left of the inset, so a tag that wraps under the name starts on it.
    let mut press = row().min_w(0.0).shrink().ml(-inset).child(name);
    if look.live {
        let (id, post, key) = (t.id, p.id, o.key.clone());
        let spoken = format!("{}{}", o.label, if on { ", chosen" } else { "" });
        if look.phone {
            // Room above a name of several lines too, which the least height alone leaves bare.
            press = press.min_h(TARGET).center_y().pt(10.0).pb(2.0);
        }
        press = press
            .role("button")
            .on_press(move |st: &mut State| {
                if let Some(c) = cards(st, id) {
                    c.pick = match &c.pick {
                        Some((p, k)) if *p == post && *k == key => None,
                        _ => Some((post, key.clone())),
                    };
                }
            })
            .key(format!("pick-{}-{}", p.id, o.key))
            .label(spoken);
    }
    let mut head = row()
        .w_full()
        .min_w(0.0)
        .pl(inset)
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(press);
    if o.recommended {
        head = head.child(
            el().px(8.0)
                .py(2.0)
                .radius(10.0)
                .min_w(0.0)
                .fill(k.c.bg_accent.alpha(0.14))
                .child(
                    text("Recommended")
                        .font(k.ty.small_medium)
                        .color(k.c.text_accent)
                        .wrap(),
                )
                .role("image")
                .key(format!("recommended-{}", p.id))
                .label(format!("{} recommends this", home::name(&p.sender))),
        );
    }
    if let (true, Some(a)) = (chosen, a) {
        head = head.child(
            text(whose(a.post))
                .font(k.ty.small)
                .color(k.c.success.fg)
                .key(format!("answered-{}", p.id)),
        );
    }
    let mut body = col().w_full().min_w(0.0).pl(inset).gap(8.0);
    if o.recommended {
        let rec = q.recommendation.as_deref().unwrap_or("").trim_start();
        let rec = rec
            .strip_prefix(o.key.as_str())
            .and_then(|rest| rest.strip_prefix(['.', ':', ')']))
            .unwrap_or(rec)
            .trim_start();
        if !rec.is_empty() {
            body = body.child(md(rec, format!("rec-{}", p.id), k));
        }
    }
    let paras = if o.body.is_empty() {
        o.pros.iter().chain(&o.against).collect::<Vec<_>>()
    } else {
        o.body.iter().collect()
    };
    for (i, para) in paras.into_iter().enumerate() {
        body = body.child(md(para, format!("opt-{}-{}-{i}", p.id, o.key), k));
    }
    let mut block = col()
        .key(format!("option-{}-{}", p.id, o.key))
        .w_full()
        .min_w(0.0)
        .px(look.pad)
        // A pressed name is taller on iPhone, and brings its own room above.
        .pt(if look.live && look.phone { 2.0 } else { 12.0 })
        .pb(12.0)
        .gap(4.0)
        .child(head)
        .child(body);
    if marked {
        block = block.fill(k.c.layer_01);
    }
    block
}

/// Files on an option answer belong to the answer, even while its post is folded into a card.
fn answer_files(t: &Thread, a: Option<&Answer<'_>>, k: &Kit) -> Option<El> {
    let answer = a.filter(|a| a.opt.is_some())?.post;
    let at = crate::ui::thread::at(t, answer);
    let files = crate::ui::image::on_post(&t.origin, at, &answer.files, k)?;
    let label = format!(
        "{}: {}",
        home::name(&answer.sender),
        answer.text.lines().next().unwrap_or_default()
    );
    Some(crate::ui::post_actions::wrap(at, label, files, k))
}

/// A question's card, in place of its post's text: who asks, the question, the context, a block
/// for each option, and a foot with Add a note and, once an option is picked, Send answer.
/// Hairlines part them. Answered, it folds to one row: a tick (the owner's answer's receipt
/// tick), the question, the option chosen, and Show. A form card on it draws under it.
pub(crate) fn question(
    t: &Thread,
    thread: &client::Thread,
    p: &Post,
    q: &Question,
    k: &Kit,
    phone: bool,
    now: i64,
) -> El {
    let id = t.id;
    let a = answer_of(p, q, &thread.posts);
    let answered = p.answered.is_some();
    let form = p.form();
    let to_owner = p.to.as_deref() == Some("owner");
    let note = a
        .as_ref()
        .filter(|a| !a.note.is_empty())
        .map(|a| md(&a.note, format!("qnote-{}", p.id), k));
    let folded = !t.cards.unfolded.contains(&p.id) && !t.cards.held.contains(&p.id);
    if answered && form.is_none() && folded {
        // The owner's own answer is folded into the card, so its receipt tick stands here in
        // place of the plain check (app.md, How the app draws cards).
        let tick = match a.as_ref().map(|a| a.post) {
            Some(x) if x.sender == "owner" => crate::ui::thread::tick_mark(t, x, k),
            _ => rune::icon(&crate::ui::icons::CHECK, crate::ui::icons::GLYPH)
                .color(k.c.success.fg)
                .role("image")
                .label("Answered"),
        };
        let mut head = row().w_full().gap(8.0).center_y().child(tick).child(
            text(p.text.clone())
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .wrap()
                .grow(1.0)
                .min_w(0.0),
        );
        if let Some(o) = a.as_ref().and_then(|a| a.opt) {
            head = head.child(
                el().px(8.0)
                    .py(2.0)
                    .radius(10.0)
                    .fill(k.c.success.bg)
                    .min_w(0.0)
                    .shrink()
                    .child(
                        text(named(o, '.'))
                            .font(k.ty.small)
                            .color(k.c.success.fg)
                            .wrap()
                            .min_w(0.0),
                    )
                    .key(format!("chip-{}", p.id)),
            );
        }
        head = head.child(ghost(
            "Show",
            format!("unfold-{}", p.id),
            k,
            flip(|c| &mut c.unfolded, id, p.id),
        ));
        let mut out = frame(format!("question-{}", p.id), false, k).child(head);
        if let Some(note) = note {
            out = out.child(note);
        }
        if let Some(files) = answer_files(t, a.as_ref(), k) {
            out = out.child(files);
        }
        return out;
    }
    let ans = a.as_ref().map(|a| a.post);
    // A withdrawal or dismissal settled the thread with no answer: its clearing line is on the
    // thread, so the card shows it though the event is outside the loaded posts.
    let withdrawn = thread
        .resolution
        .as_deref()
        .filter(|_| !answered && thread.state != "open");
    let label = match ans {
        Some(x) if x.sender == "owner" => format!(
            "You answered {}",
            crate::time::row(x.at, now, crate::ui::local)
        ),
        Some(x) => format!(
            "{} answered {}",
            home::name(&x.sender),
            crate::time::row(x.at, now, crate::ui::local)
        ),
        None if answered => "Answered".into(),
        None if to_owner && withdrawn.is_some() => {
            format!("{} asked you", home::name(&p.sender))
        }
        None if to_owner => format!("{} asks you", home::name(&p.sender)),
        None => format!(
            "Asked {}",
            p.to.as_deref().map_or("a role".into(), home::name)
        ),
    };
    let mut top = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(small(label, k).grow(1.0));
    if answered && form.is_none() {
        top = top.child(ghost(
            "Hide",
            format!("unfold-{}", p.id),
            k,
            flip(|c| &mut c.unfolded, id, p.id),
        ));
    }
    // Each question that waits is answered on its own card, however many the thread holds.
    let waits = waits_on_owner(thread, p);
    let look = Look {
        live: waits && form.is_none(),
        form: form.is_some(),
        pad: if phone { 16.0 } else { 20.0 },
        phone,
    };
    let section = || col().w_full().min_w(0.0).px(look.pad).py(12.0).gap(12.0);
    let mut head = section().pt(look.pad).child(
        col().w_full().min_w(0.0).gap(4.0).child(top).child(
            text(p.text.clone())
                .font(k.text(TextStyle::new(20.0, 600.0).lh(26.0)))
                .color(k.c.text_base)
                .wrap()
                .w_full(),
        ),
    );
    let page = pages::take(p);
    for (i, c) in q.context.iter().enumerate() {
        // The page's plain form is the last entry, left out while the page itself is drawn.
        let plain = i + 1 == q.context.len() && p.page_text.as_ref() == Some(c);
        if page.is_none() || !plain {
            head = head.child(md(c, format!("ctx-{}-{i}", p.id), k));
        }
    }
    head = head.children(page);
    let mut parts = vec![head];
    for o in &q.options {
        parts.push(option(t, p, q, o, a.as_ref(), look, k));
    }
    // What follows the last option.
    let mut tail = Vec::new();
    let rec = q.recommendation.as_deref().unwrap_or("").trim();
    if !q.options.iter().any(|o| o.recommended) && !rec.is_empty() {
        tail.push(md(rec, format!("recw-{}", p.id), k));
    }
    if look.live {
        // The note is the card's own field, opened by Add a note under the options and sent
        // with the option (`answer_of`); once open, Add a note is gone (t-1166). With an option
        // picked, the card's own Send answer sends it; the box's Send never does
        // (console-api.md, The question card).
        let field = note_field(t, p, true, k);
        let mut foot = row().w_full().gap(8.0).center_y().flex_wrap();
        let mut bare = true;
        if field.is_none() {
            bare = false;
            let post = p.id;
            let mut add = crate::ui::wrapping("Add a note".into(), k, |button| {
                button
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |st: &mut State, tx: &mut Tx| open_note(st, tx, id, post))
            })
            // Its words start at the card's text edge.
            .px(0.0)
            .key(format!("add-note-{post}"));
            if phone {
                add = add.min_h(TARGET);
            }
            foot = foot.child(add);
        }
        if t.cards.pick.as_ref().is_some_and(|(post, _)| *post == p.id) {
            bare = false;
            let off = t.sending || t.checking();
            let mut send = crate::ui::wrapping("Send answer".into(), k, |button| {
                button
                    .variant(ButtonVariant::Contrast)
                    .disabled(off)
                    .on_press(move |st: &mut State, tx: &mut Tx| {
                        crate::ui::thread::send_answer(st, id, tx)
                    })
            })
            .key(format!("send-answer-{}", p.id));
            if phone {
                send = send.min_h(TARGET);
            }
            foot = foot.child(el().grow(1.0)).child(send);
        } else if !t.cards.note(p.id).is_empty() {
            bare = false;
            foot = foot.child(el().grow(1.0)).child(close_button(t, p.id, k));
        }
        tail.extend(field);
        if !bare {
            tail.push(foot);
        }
    } else if a.as_ref().is_some_and(|a| a.opt.is_some()) {
        tail.extend(note);
        tail.extend(answer_files(t, a.as_ref(), k));
    }
    if !answered && to_owner && thread.state != "open" {
        tail.push(match withdrawn {
            Some(line) => small(line, k).key(format!("withdrawn-{}", p.id)),
            None => small("Not answered", k).key(format!("not-answered-{}", p.id)),
        });
    }
    // A withdrawn or dismissed card shows its resolution line in place of its form and buttons
    // (console-cards.md, a card's ending); an answered card keeps its read-only form.
    if let Some(card) = form.filter(|_| withdrawn.is_none()) {
        tail.push(form_card(t, thread, p, card, k, phone));
    }
    // A close `yardd` refused on a question already settled: the note stays to be read, with no
    // controls.
    if t.cards.held.contains(&p.id) && (answered || thread.state != "open") {
        tail.extend(note_field(t, p, false, k));
    }
    tail.extend(error_line(t, p.id, k));
    if !tail.is_empty() {
        let mut last = section().gap(8.0).children(tail);
        if form.is_some() {
            // A form's fields need the width: a date's parts at the largest text do not fit
            // a narrow window inside the card's wider padding.
            last = last.px(16.0);
        }
        parts.push(last);
    }
    let edge = if waits {
        k.c.warning.fg
    } else {
        k.c.border_muted
    };
    let mut out = frame(format!("question-{}", p.id), waits, k)
        .padding(0.0)
        .gap(0.0)
        .clip_rounded(8.0);
    for (i, part) in parts.into_iter().enumerate() {
        if i > 0 {
            out = out.child(el().w_full().h(1.0).shrink_by(0.0).fill(k.c.border_muted));
        }
        out = out.child(part);
    }
    // Draw the edge over the full-width children; clip a last option to the corners.
    out.child(
        el().absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .radius(8.0)
            .border(1.0, edge)
            .a11y_hidden(),
    )
}

/// The card's own note field, when it is open; read-only unless `live`.
fn note_field(t: &Thread, p: &Post, live: bool, k: &Kit) -> Option<El> {
    let (id, post) = (t.id, p.id);
    let edit = t.cards.notes.get(&post)?;
    let field = TextArea::new(edit)
        .selection_color(crate::ui::theme::selection(k))
        .label(format!("Note for {}", home::name(&p.sender)))
        .placeholder("Note")
        .auto_grow(1, 5)
        .width(None)
        .read_only(!live || out_for(t, post))
        .return_inserts_newline(true)
        .on_edit(note_edits(id, post))
        .on_change(move |st: &mut State, _: &mut Tx| crate::ui::thread::keep_notes(st, id));
    Some(field.build(k).key(format!("note-{post}")))
}

/// Whether a write of the card on `post` is out, or not yet known to have failed.
fn out_for(t: &Thread, post: u64) -> bool {
    t.sending || t.cards.sending || t.checking() || t.cards.unsure.contains_key(&post)
}

/// Close with note: sends the card's note alone and closes the question, choosing nothing.
fn close_button(t: &Thread, post: u64, k: &Kit) -> El {
    let id = t.id;
    let off = out_for(t, post) || t.cards.note(post).is_empty();
    crate::ui::wrapping("Close with note".into(), k, |button| {
        button
            .disabled(off)
            .on_press(move |st: &mut State, tx: &mut Tx| {
                crate::ui::thread::send_close(st, id, post, tx)
            })
    })
    .key(format!("close-note-{post}"))
}

/// A form card's way out while its note is open: the field, Cancel and Close with note.
fn closing(t: &Thread, p: &Post, k: &Kit, phone: bool) -> El {
    let (id, post) = (t.id, p.id);
    let off = out_for(t, post);
    let cancel = crate::ui::wrapping("Cancel".into(), k, |button| {
        button
            .variant(ButtonVariant::Ghost)
            .disabled(off)
            .on_press(move |st: &mut State| cancel_note(st, id, post))
    })
    .min_h(k.text_size(24.0).max(if phone { 44.0 } else { 0.0 }))
    .key(format!("cancel-note-{post}"));
    col()
        .w_full()
        .gap(8.0)
        .children(note_field(t, p, true, k))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .flex_wrap()
                .child(cancel)
                .child(el().grow(1.0))
                .child(
                    close_button(t, post, k).min_h(k.text_size(24.0).max(if phone {
                        44.0
                    } else {
                        0.0
                    })),
                ),
        )
}

/// The quiet "Close with a note" of a form card.
fn close_opener(t: &Thread, post: u64, k: &Kit, phone: bool) -> El {
    let id = t.id;
    crate::ui::wrapping("Close with a note".into(), k, |button| {
        button
            .variant(ButtonVariant::Ghost)
            .on_press(move |st: &mut State, tx: &mut Tx| open_note(st, tx, id, post))
    })
    .min_h(k.text_size(24.0).max(if phone { 44.0 } else { 0.0 }))
    .key(format!("close-with-{post}"))
}

/// A form card: its fields top to bottom and its buttons. Answered, or in a closed thread, it
/// is read-only with the values sent and the button pressed named; one the app does not draw
/// shows its text form. One that waits for the owner can be closed with a note instead.
fn form_card(
    t: &Thread,
    thread: &client::Thread,
    p: &Post,
    card: &Value,
    k: &Kit,
    phone: bool,
) -> El {
    let closable =
        p.answered.is_none() && thread.state == "open" && p.to.as_deref() == Some("owner");
    let noting = closable && t.cards.noting.contains(&p.id);
    let Some(card) = FormCard::of(card) else {
        let mut out = col().key(format!("form-{}", p.id)).w_full().gap(6.0);
        if let Some(words) = &p.card_text {
            out = out.child(
                text(words.clone())
                    .font(k.ty.mono)
                    .color(k.c.text_base)
                    .wrap()
                    .w_full()
                    .key(format!("card-text-{}", p.id)),
            );
        }
        out = out.child(
            small(
                "This card needs a newer Yard to draw it. Answer it in a reply.",
                k,
            )
            .key(format!("card-newer-{}", p.id)),
        );
        return match (noting, closable) {
            (true, _) => out.child(closing(t, p, k, phone)),
            (false, true) => out.child(row().w_full().child(close_opener(t, p.id, k, phone))),
            (false, false) => out,
        };
    };
    let sent = p
        .answered
        .and_then(|a| thread.posts.iter().find(|x| x.id == a))
        .and_then(|a| a.card_answer.as_ref());
    let live = t
        .cards
        .forms
        .get(&p.id)
        .filter(|_| p.answered.is_none() && thread.state == "open");
    let shown;
    let form = match live {
        Some(f) => f,
        None => {
            shown = Form::start(&card, sent.map_or(&card.values, |s| &s.values));
            &shown
        }
    };
    let on = live.is_some() && !t.cards.sending;
    let (id, post) = (t.id, p.id);
    let mut out = col().key(format!("form-{post}")).w_full().gap(10.0);
    for f in &card.fields {
        if !form.visible(&card, f) {
            continue;
        }
        let touch_kit;
        let field_kit = if phone && matches!(f, Field::Date { .. }) {
            touch_kit = k.with_touch_controls(true);
            &touch_kit
        } else {
            k
        };
        out = out.child(field(f, form, on, id, post, field_kit));
        if on && let Some(error) = form.rule_error(f) {
            out = out
                .child(line(error, k).key(format!("field-error-{post}-{}", f.named().unwrap().0)));
        }
    }
    let mut buttons = row().w_full().gap(8.0).flex_wrap();
    for b in &card.buttons {
        let source = b.id.clone();
        let button = crate::ui::wrapping(b.label.clone(), k, |button| {
            let button = button.variant(if b.primary {
                ButtonVariant::Neutral
            } else {
                ButtonVariant::Outline
            });
            match on {
                true => button
                    .on_press(move |st: &mut State| press_button(st, id, post, source.clone())),
                false => button.disabled(true),
            }
        });
        buttons = buttons.child(
            button
                .min_h(k.text_size(24.0).max(if phone { 44.0 } else { 0.0 }))
                .key(format!("button-{post}-{}", b.id)),
        );
    }
    if closable {
        buttons = buttons.child(close_opener(t, post, k, phone));
    }
    out = out.child(if noting {
        closing(t, p, k, phone)
    } else {
        buttons
    });
    if let Some(b) = sent.and_then(|s| card.buttons.iter().find(|b| b.id == s.source)) {
        out =
            out.child(line(format!("You pressed {}.", b.label), k).key(format!("pressed-{post}")));
    }
    out
}

/// One field of a form card, with the control its kind draws.
fn field(f: &Field, form: &Form, on: bool, id: u64, post: u64, k: &Kit) -> El {
    let Some((key, label)) = f.named() else {
        let Field::Note { text: words } = f else {
            unreachable!()
        };
        return line(words.clone(), k);
    };
    let fkey = format!("field-{post}-{key}");
    let boxed = |edit: &TextEdit, placeholder: &str| {
        TextInput::new(edit)
            .selection_color(crate::ui::theme::selection(k))
            .label(label)
            .placeholder(placeholder)
            .read_only(!on)
            .width(None)
            .on_edit(edits(id, post, key.to_owned()))
            .build(k)
    };
    let control = match f {
        Field::Note { .. } => unreachable!(),
        Field::Text { lines, .. } => {
            let edit = form.edits.get(key).cloned().unwrap_or_default();
            if lines.as_deref() == Some("many") {
                TextArea::new(&edit)
                    .selection_color(crate::ui::theme::selection(k))
                    .label(label)
                    .auto_grow(2, 8)
                    .width(None)
                    .read_only(!on)
                    .on_edit(edits(id, post, key.to_owned()))
                    .build(k)
            } else {
                boxed(&edit, "")
            }
        }
        Field::Number {
            min: Some(min),
            max: Some(max),
            step,
            ..
        } => {
            let v = form.value(key).as_f64().unwrap_or(*min);
            let key = key.to_owned();
            let mut s = Slider::new(fkey.clone(), v as f32)
                .range(*min as f32..=*max as f32)
                .label(label)
                .value_text(number(v).to_string())
                .fill();
            if let Some(step) = step {
                s = s.step(*step as f32);
            }
            if on {
                let (min, max, step) = (*min, *max, *step);
                s = s.on_change(move |st: &mut State, v: f32, _| {
                    // Rune draws in f32; recover the chosen grid point using the card's f64
                    // bounds and step, rather than sending f32's decimal approximation.
                    let v = f64::from(v);
                    let v = step.map_or(v, |step| min + ((v - min) / step).round() * step);
                    set_value(st, id, post, &key, number(v.clamp(min, max)))
                });
            }
            s.build(k)
        }
        Field::Number { .. } => boxed(&form.edits.get(key).cloned().unwrap_or_default(), ""),
        Field::Date { time: false, .. } => {
            let d = form
                .dates
                .get(key)
                .cloned()
                .unwrap_or_else(DateFieldState::empty);
            // The calendar opens over the window, drawn by `layer`; the card draws the field.
            date_field(&d, label, on, id, post, key).build(k, &mut Vec::new())
        }
        Field::Date { .. } => {
            let d = form
                .moments
                .get(key)
                .cloned()
                .unwrap_or_else(DateTimeFieldState::empty);
            moment_field(&d, label, on, id, post, key).build_with_picker(k, &mut Vec::new())
        }
        Field::Check { .. } => {
            let key = key.to_owned();
            let mut c = Checkbox::new(form.value(&key) == Value::Bool(true)).disabled(!on);
            if on {
                c = c.on_toggle(move |st: &mut State| {
                    let now = value_of(st, id, post, &key) == Value::Bool(true);
                    set_value(st, id, post, &key, Value::Bool(!now));
                });
            }
            crate::ui::check(c, label.to_owned(), k)
        }
        Field::Pick {
            options,
            many: false,
            ..
        } => {
            let now = form.value(key);
            let mut g = RadioGroup::new().label(label).disabled(!on);
            for o in options {
                let (key, v) = (key.to_owned(), o.value.clone());
                g = g.item(
                    RadioItem::new(o.label.clone(), now == o.value)
                        .on_select(move |st: &mut State| set_value(st, id, post, &key, v.clone())),
                );
            }
            g.build(k)
        }
        Field::Pick { options, .. } => {
            let now = form.value(key);
            let mut list = col().w_full().min_w(0.0).gap(6.0).child(small(label, k));
            for o in options {
                let ticked = now.as_array().is_some_and(|a| a.contains(&o.value));
                let (key, v) = (key.to_owned(), o.value.clone());
                let mut c = Checkbox::new(ticked).disabled(!on);
                if on {
                    c = c.on_toggle(move |st: &mut State| {
                        let mut list = value_of(st, id, post, &key)
                            .as_array()
                            .cloned()
                            .unwrap_or_default();
                        match list.iter().position(|x| *x == v) {
                            Some(i) => drop(list.remove(i)),
                            None => list.push(v.clone()),
                        }
                        set_value(st, id, post, &key, Value::Array(list));
                    });
                }
                list = list.child(crate::ui::check(c, o.label.clone(), k));
            }
            list
        }
    };
    // These four controls take the label as their accessible name only and draw nothing of it.
    let unlabelled = match f {
        Field::Text { .. } | Field::Date { .. } => true,
        Field::Number { min, max, .. } => min.is_none() || max.is_none(),
        _ => false,
    };
    let control = if unlabelled {
        col()
            .w_full()
            .min_w(0.0)
            .gap(6.0)
            .child(small(label, k))
            .child(control)
    } else {
        control
    };
    el().key(fkey).w_full().min_w(0.0).child(control)
}
