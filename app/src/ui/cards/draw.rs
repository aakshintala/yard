//! How a thread's cards look: a question's card with its options and answer buttons, and a form
//! card with its fields and buttons. Edit it when what a card shows or how it is laid out changes;
//! what the owner has done to a card and sending its answer are in `cards.rs`, and a form's
//! values in `form.rs`.

use rune::{El, TextEdit, TextStyle, Tx, col, el, row, text};
use rune_kit::markdown::MissingImage;
use rune_kit::{
    Button, ButtonVariant, Checkbox, DateFieldState, DateTimeFieldState, Kit, Markdown,
    MarkdownStyle, RadioGroup, RadioItem, Slider, TextArea, TextInput,
};
use serde_json::Value;

use super::{
    Answer, Form, answer_of, cancel_note, cards, date_field, edits, flip, moment_field, note_edits,
    number, open_note, owed, press_button, set_value, value_of,
};
use crate::client::thread::{self as client, Field, FormCard, Post, Question, QuestionOption};
use crate::ui::thread::Thread;
use crate::ui::{State, home};

fn md(words: &str, key: String, k: &Kit) -> El {
    md_in(words, key, MarkdownStyle::from_kit(k), k)
}

/// The font of a context entry's words, which its dot is measured by. Rune keeps its Markdown
/// style's body font to itself, so the card sets it, to Rune's own.
fn context_font(k: &Kit) -> TextStyle {
    TextStyle {
        line_height: k.text_size(22.4),
        ..k.ty.body
    }
}

/// `md`, in `style`.
fn md_in(words: &str, key: String, style: MarkdownStyle, k: &Kit) -> El {
    let m = Markdown::new(words)
        .style(style)
        .html_as_text(true)
        .wrap_anywhere(true)
        .missing_image(MissingImage::AltText)
        .selectable(true)
        .on_link_tx(|_: &mut State, url: &str, tx: &mut Tx| {
            let _ = tx.open_url(url);
        })
        .build(k);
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

/// One option: its drawn key in a small filled square and its label as a heading; under it,
/// inset past the square, the recommendation when it is the recommended one, then its prose.
fn option(p: &Post, q: &Question, o: &QuestionOption, a: Option<&Answer>, k: &Kit) -> El {
    let chosen = a.and_then(|a| a.opt).is_some_and(|c| c.key == o.key);
    let square = drawn_key(o).map(|key| {
        el().w(20.0)
            .h(20.0)
            .radius(4.0)
            .fill(k.c.text_base)
            .center()
            .child(
                text(key.to_owned())
                    .font(k.ty.small_medium)
                    .color(k.c.bg_base),
            )
    });
    // The square and the gap after it.
    let inset = if square.is_some() { 28.0 } else { 0.0 };
    let mut head = row().w_full().gap(8.0).center_y().children(square).child(
        text(o.label.clone())
            .font(k.ty.ui_medium)
            .color(k.c.text_base)
            .wrap()
            .grow(1.0)
            .min_w(0.0),
    );
    if let (true, Some(a)) = (chosen, a) {
        head = head.child(text(whose(a.post)).font(k.ty.small).color(k.c.success.fg));
    }
    let mut body = col().w_full().min_w(0.0).pl(inset).gap(4.0);
    if o.recommended {
        let rec = q.recommendation.as_deref().unwrap_or("").trim_start();
        let rec = rec
            .strip_prefix(&format!("{}.", o.key))
            .unwrap_or(rec)
            .trim_start();
        body = body.child(
            text(format!("{} recommends this.", home::name(&p.sender)))
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .wrap(),
        );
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
    col()
        .key(format!("option-{}-{}", p.id, o.key))
        .w_full()
        .gap(4.0)
        .child(head)
        .child(body)
}

/// A question's card, in place of its post's text: the question in bold, the context, each
/// option, then the answer buttons while the owner owes it. Answered, it folds to one row: a
/// tick (the owner's answer's receipt tick), the question, the option chosen, and Show. A form
/// card on it draws under it.
pub fn question(t: &Thread, thread: &client::Thread, p: &Post, q: &Question, k: &Kit) -> El {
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
        Some(x) if x.sender == "owner" => format!("You answered {}", crate::ui::when(x.at)),
        Some(x) => format!(
            "{} answered {}",
            home::name(&x.sender),
            crate::ui::when(x.at)
        ),
        None if answered => "Answered".into(),
        None if to_owner && withdrawn.is_some() => "Asked you".into(),
        None if to_owner => "Asks you".into(),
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
    let latest = owed(thread) == Some(p.id);
    let mut out = frame(format!("question-{}", p.id), latest, k)
        .child(top)
        .child(
            text(p.text.clone())
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .wrap()
                .w_full(),
        );
    if !q.context.is_empty() {
        // A wider gap ends the context than parts its entries (console-api.md, The question card).
        let below = if q.options.is_empty() { 0.0 } else { 8.0 };
        let mut context = col().w_full().min_w(0.0).gap(8.0).pb(below);
        let font = context_font(k);
        for (i, c) in q.context.iter().enumerate() {
            let style = MarkdownStyle::from_kit(k).body_font(font);
            // The dot stands in a line of the entry's own font, so it centres on its first line.
            let dot = crate::ui::icons::bullet(font, k.c.text_muted);
            context = context.child(
                row()
                    .w_full()
                    .gap(6.0)
                    .child(dot)
                    .child(md_in(c, format!("ctx-{}-{i}", p.id), style, k).grow(1.0)),
            );
        }
        out = out.child(context);
    }
    for o in &q.options {
        out = out.child(option(p, q, o, a.as_ref(), k));
    }
    let rec = q.recommendation.as_deref().unwrap_or("").trim();
    if !q.options.iter().any(|o| o.recommended) && !rec.is_empty() {
        out = out.child(md(rec, format!("recw-{}", p.id), k));
    }
    if latest && form.is_none() {
        let mut picks = col().w_full().gap(6.0).role("group").label("Your answer");
        for o in &q.options {
            let on = t
                .cards
                .pick
                .as_ref()
                .is_some_and(|(post, key)| *post == p.id && *key == o.key);
            let (post, key) = (p.id, o.key.clone());
            // A row, not a Button: a long label wraps inside the column instead of running out of it.
            let words = named(o, ',');
            let spoken = format!("{words}{}", if on { ", chosen" } else { "" });
            picks = picks.child(
                row()
                    .w_full()
                    .min_w(0.0)
                    .px(12.0)
                    .py(8.0)
                    .radius(6.0)
                    .fill(if on { k.c.text_base } else { k.c.bg_base })
                    .border(1.0, if on { k.c.text_base } else { k.c.border_muted })
                    .child(
                        text(words)
                            .font(k.ty.ui_medium)
                            .color(if on { k.c.bg_base } else { k.c.text_base })
                            .wrap()
                            .grow(1.0)
                            .min_w(0.0),
                    )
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
                    .label(spoken),
            );
        }
        // The note is the card's own field, opened by Add a note under the choices and sent
        // with the option (`answer_of`); once open, Add a note is gone (t-1166). With an option
        // picked, the card's own Send answer sends it; the box's Send never does
        // (console-api.md, The question card).
        let field = note_field(t, p, true, k);
        let mut foot = row().w_full().gap(8.0).center_y().flex_wrap();
        let mut bare = true;
        if field.is_none() {
            bare = false;
            let post = p.id;
            foot = foot.child(
                Button::new("Add a note")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |st: &mut State, tx: &mut Tx| open_note(st, tx, id, post))
                    .build(k)
                    .key(format!("add-note-{post}")),
            );
        }
        if t.cards.pick.as_ref().is_some_and(|(post, _)| *post == p.id) {
            bare = false;
            foot = foot.child(el().grow(1.0)).child(
                Button::new("Send answer")
                    .disabled(t.sending || t.checking())
                    .on_press(move |st: &mut State, tx: &mut Tx| {
                        crate::ui::thread::send_answer(st, id, tx)
                    })
                    .build(k)
                    .key(format!("send-answer-{}", p.id)),
            );
        } else if !t.cards.note(p.id).is_empty() {
            bare = false;
            foot = foot.child(el().grow(1.0)).child(close_button(t, p.id, k));
        }
        out = out.child(picks);
        if let Some(field) = field {
            out = out.child(field);
        }
        if !bare {
            out = out.child(foot);
        }
    } else if let Some((a, o)) = a.as_ref().and_then(|a| Some((a, a.opt?))) {
        out = out.child(
            line(format!("{}: {}", whose(a.post), named(o, ',')), k)
                .key(format!("answered-{}", p.id)),
        );
        if let Some(note) = note {
            out = out.child(note);
        }
    }
    if !answered && to_owner && thread.state != "open" {
        out = match withdrawn {
            Some(line) => out.child(small(line, k).key(format!("withdrawn-{}", p.id))),
            None => out.child(small("Not answered", k).key(format!("not-answered-{}", p.id))),
        };
    }
    // A withdrawn or dismissed card shows its resolution line in place of its form and buttons
    // (console-cards.md, a card's ending); an answered card keeps its read-only form.
    if let Some(card) = form.filter(|_| withdrawn.is_none()) {
        out = out.child(form_card(t, thread, p, card, k));
    }
    // A close `yardd` refused on a question already settled: the note stays to be read, with no
    // controls.
    if t.cards.held.contains(&p.id) && (answered || thread.state != "open") {
        out = out.children(note_field(t, p, false, k));
    }
    if let Some(e) = error_line(t, p.id, k) {
        out = out.child(e);
    }
    out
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
        .read_only(!live)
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
fn closing(t: &Thread, p: &Post, k: &Kit) -> El {
    let (id, post) = (t.id, p.id);
    let off = out_for(t, post);
    let cancel = crate::ui::wrapping("Cancel".into(), k, |button| {
        button
            .variant(ButtonVariant::Ghost)
            .disabled(off)
            .on_press(move |st: &mut State| cancel_note(st, id, post))
    })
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
                .child(close_button(t, post, k)),
        )
}

/// The quiet "Close with a note" of a form card.
fn close_opener(t: &Thread, post: u64, k: &Kit) -> El {
    let id = t.id;
    crate::ui::wrapping("Close with a note".into(), k, |button| {
        button
            .variant(ButtonVariant::Ghost)
            .on_press(move |st: &mut State, tx: &mut Tx| open_note(st, tx, id, post))
    })
    .key(format!("close-with-{post}"))
}

/// A form card: its fields top to bottom and its buttons. Answered, or in a closed thread, it
/// is read-only with the values sent and the button pressed named; one the app does not draw
/// shows its text form. One that waits for the owner can be closed with a note instead.
fn form_card(t: &Thread, thread: &client::Thread, p: &Post, card: &Value, k: &Kit) -> El {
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
            (true, _) => out.child(closing(t, p, k)),
            (false, true) => out.child(row().w_full().child(close_opener(t, p.id, k))),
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
        out = out.child(field(f, form, on, id, post, k));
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
        buttons = buttons.child(button.key(format!("button-{post}-{}", b.id)));
    }
    if closable {
        buttons = buttons.child(close_opener(t, post, k));
    }
    out = out.child(if noting { closing(t, p, k) } else { buttons });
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
                s = s.on_change(move |st: &mut State, v: f32, _| {
                    set_value(st, id, post, &key, number(v as f64))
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
