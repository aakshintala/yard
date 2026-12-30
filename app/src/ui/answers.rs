//! The confirm card (app.md, Cards; console-api.md, "Confirm what you said"): each answer a role
//! recorded in the owner's name, drawn in Settings under "The record", "Answers recorded for
//! you", and in Needs you while it waits to be confirmed (t-1450), and not on System. In
//! Settings its state is the Answers section's (`section.rs`), read with the rest of Settings
//! and again on Home's schedule while it is open; in Needs you it is `State`'s, whose records
//! come with Home's read of Needs you (`needs.rs`).

use std::sync::Arc;

use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::markdown::MissingImage;
use rune_kit::{Button, ButtonVariant, Kit, Markdown, TextInput};

use super::section::{Kind, Section};
use super::{Screen, State, home, recent, settings};
use crate::client::picture::WriteError;
use crate::client::system::{self as client, Recorded, System};

/// A write a card sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Act {
    /// Confirm: a pending record is what the owner said.
    #[default]
    Confirm,
    /// "Not what I said": it never was.
    Retract,
    /// End: a record that holds is over (D-1099-1).
    End,
}

impl Act {
    /// Whether a card in `state` still takes this write.
    fn takes(self, state: &str) -> bool {
        match self {
            Act::Confirm => state == "pending",
            Act::Retract => state == "pending" || state == "holds",
            Act::End => state == "holds",
        }
    }
}

/// Where a card is drawn, which is where its state is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum At {
    Settings,
    Needs,
}

/// What the owner is doing with the cards.
#[derive(Default, Clone, PartialEq)]
pub(crate) struct Cards {
    /// A Confirm, "Not what I said" or End pressed and waiting for its second press: the
    /// decision, and the write.
    asking: Option<(String, Act)>,
    /// End's "Why" box, sent as `why` when it holds words.
    why: TextEdit,
    sending: bool,
    /// Why a write was not taken, with the decision it was for.
    error: Option<(String, String)>,
    /// A write that got no reply: the console may have it, and the next read says.
    checking: Option<(String, Act)>,
    /// The write last sent: which action `error` belongs to.
    acting: Act,
    /// The card a press on a notification asked for: scrolled to once Needs you draws it.
    reveal: Option<String>,
}

impl Cards {
    /// A write is under way.
    #[cfg(test)]
    pub(super) fn sending(&self) -> bool {
        self.sending
    }

    /// A read of the system landed, or failed (`None`). What it shows settles what the owner had
    /// open: a card that is no longer pending loses its second press and its error, and a write
    /// that got no reply is known not to have been taken only when its card still waits. A read
    /// that fails leaves it unknown, so it keeps checking with the next.
    pub(super) fn landed(&mut self, sys: Option<&System>) {
        if let Some(sys) = sys {
            self.landed_on(&sys.recorded_answers);
        }
    }

    /// [`Cards::landed`], on the records a read holds.
    pub(super) fn landed_on(&mut self, records: &[Recorded]) {
        let checking = self.checking.take();
        // A card still waits for the action while its state takes it.
        let waits = |d: &str, act: Act| {
            records
                .iter()
                .any(|a| a.decision == d && act.takes(&a.state))
        };
        // A card asked for that no longer waits is never drawn.
        if self
            .reveal
            .as_ref()
            .is_some_and(|d| !waits(d, Act::Confirm))
        {
            self.reveal = None;
        }
        if self.asking.as_ref().is_some_and(|(d, c)| !waits(d, *c)) {
            self.asking = None;
        }
        // An error stays while the card can still take the action it was for.
        if self
            .error
            .as_ref()
            .is_some_and(|(d, _)| !waits(d, self.acting))
        {
            self.error = None;
        }
        if let Some((d, _)) = checking.filter(|(d, c)| waits(d, *c)) {
            self.error = Some((d, WriteError::NoAnswer.line()));
        }
    }
}

/// The open Answers section, drawn or under another screen.
fn find(st: &mut State) -> Option<&mut Section> {
    let open = st.nav.entries().to_vec();
    st.screens
        .iter_mut()
        .filter(|(i, _)| open.contains(i))
        .find_map(|(_, s)| match s {
            Screen::Section(s) if s.kind == Kind::Answers => Some(s),
            _ => None,
        })
}

/// A press on a notification of a record that waits: its card is scrolled to once drawn.
pub(super) fn show(st: &mut State, decision: String) {
    st.confirms.reveal = Some(decision);
}

/// The owner went somewhere else before the card asked for was drawn.
pub(super) fn forget(st: &mut State) {
    st.confirms.reveal = None;
}

/// Whether a notification's card is still to be shown: Recent then opens with no thread over
/// it (`places.rs`).
pub(super) fn wanted(st: &State) -> bool {
    st.confirms.reveal.is_some()
}

/// Runs each frame: scrolls Recent's Needs you to the card a notification asked for, once it is drawn.
/// Another screen the owner opened before that ends the wait.
pub(super) fn reveal(st: &mut State, tx: &mut Tx) -> bool {
    let Some(decision) = st.confirms.reveal.clone() else {
        return false;
    };
    let Screen::Recent(r) = st.top() else {
        forget(st);
        return false;
    };
    if r.filter != recent::Filter::NeedsYou {
        forget(st);
        return false;
    }
    if !r.recorded.iter().any(|a| a.decision == decision) {
        return false;
    }
    st.confirms.reveal = None;
    tx.scroll_center_in_instant("recent-needs-list", format!("confirm-{decision}"));
    true
}

/// The read on Home's schedule while the Answers section is open, so a card answered elsewhere
/// and a write that got no reply are settled (app.md, Cards). Returns whether a read started.
pub(super) fn tick(st: &mut State) -> bool {
    if find(st).is_none() {
        return false;
    }
    settings::load(st);
    true
}

/// The state of the cards drawn `at`, or `None` once no Answers section is open.
fn cards(st: &mut State, at: At) -> Option<&mut Cards> {
    match at {
        At::Settings => find(st).map(|s| &mut s.cards),
        At::Needs => Some(&mut st.confirms),
    }
}

/// Changes the cards drawn `at`, and hands Needs you's to the screens that draw them.
fn change(st: &mut State, at: At, f: impl FnOnce(&mut Cards)) {
    if let Some(c) = cards(st, at) {
        f(c);
    }
    super::needs::sync(st);
}

fn ask(at: At, decision: String, act: Act) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| {
        change(st, at, |c| {
            c.asking = Some((decision.clone(), act));
            c.why = TextEdit::default();
            c.error = None;
        })
    }
}

/// End's "Why" box, or `None` once no Answers section is open. Only Settings draws End.
fn why(st: &mut State) -> Option<&mut TextEdit> {
    find(st).map(|s| &mut s.cards.why)
}

fn cancel(at: At) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| change(st, at, |c| c.asking = None)
}

/// Sends the write asked for: Confirm, "Not what I said" or End, with End's why.
fn send(at: At) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| {
        let Some(c) = cards(st, at) else { return };
        let Some((decision, act)) = c.asking.clone() else {
            return;
        };
        let why = c.why.text.trim().to_owned();
        submit(st, at, decision, act, why, false);
    }
}

/// Sends the write of `decision`; `again` when it is the one sent by itself after sign-in,
/// which is not sent a third time.
fn submit(st: &mut State, at: At, decision: String, act: Act, why: String, again: bool) {
    let Some(origin) = st.kept() else { return };
    let Some(c) = cards(st, at) else { return };
    if c.sending {
        return;
    }
    c.sending = true;
    c.acting = act;
    c.error = None;
    super::needs::sync(st);
    let passkey = Arc::clone(&st.passkey);
    let on = decision.clone();
    let said = why.clone();
    let work = move |fetch: &dyn crate::client::Fetch| match act {
        Act::Confirm => client::confirm(fetch, &*passkey, &origin, &on),
        Act::Retract => client::retract(fetch, &*passkey, &origin, &on),
        Act::End => client::end(fetch, &*passkey, &origin, &on, Some(&said)),
    };
    let named = decision.clone();
    let kept = why.clone();
    let started = super::run(st, work, move |st, answer, _: &mut Tx| {
        sent(st, at, named, act, kept, answer, again)
    });
    if !started {
        sent(st, at, decision, act, why, Err(WriteError::NoAnswer), again);
    }
}

fn sent(
    st: &mut State,
    at: At,
    decision: String,
    act: Act,
    why: String,
    answer: Result<(), WriteError>,
    again: bool,
) {
    let Some(c) = cards(st, at) else { return };
    c.sending = false;
    match answer {
        Ok(()) => {
            c.asking = None;
            match at {
                At::Settings => settings::load(st),
                At::Needs => super::needs::answered(st, &decision),
            }
            home::refresh(st);
        }
        // Nothing answered: the console may have it. The read that follows says.
        Err(WriteError::NoAnswer) => {
            c.error = Some((
                decision.clone(),
                "Yard did not answer. Checking whether it took this".into(),
            ));
            c.checking = Some((decision, act));
            match at {
                At::Settings => settings::load(st),
                At::Needs => home::refresh(st),
            }
        }
        Err(WriteError::SignIn) if !again => {
            let then: super::signin::Again = Box::new(move |st, signed| {
                if signed {
                    submit(st, at, decision, act, why, true);
                } else {
                    change(st, at, |c| {
                        c.error = Some((decision, WriteError::SignIn.line()));
                    });
                }
            });
            super::signin::refused(st, then);
        }
        Err(e) => c.error = Some((decision, e.line())),
    }
    super::needs::sync(st);
}

/// How long it lasts, in the page's words.
fn lasts(a: &Recorded) -> String {
    match a.life.as_str() {
        "until" => format!("Until {}", a.until.map_or(String::new(), super::when)),
        "standing" => match &a.ends_when {
            Some(e) => format!("Standing, until {e}"),
            None => "Standing, until it is ended".into(),
        },
        _ => "Once".into(),
    }
}

/// The words of a card's state when it does not wait for the owner (D-300-1 (2)).
fn state_line(a: &Recorded) -> String {
    match a.state.as_str() {
        "holds" => "Holds".into(),
        "used" => "Confirmed".into(),
        "retracted" => "Not what I said".into(),
        "expired" => match a.until {
            Some(at) => format!("Expired {}", super::when(at)),
            None => "Expired".into(),
        },
        "ended" => "Ended".into(),
        "replaced" => "Replaced by a later answer".into(),
        other => other.to_owned(),
    }
}

/// A card's state drawn as a status tag: a tinted label that is plainly not a button. One that
/// holds is green, one taken back red, the rest quiet.
fn tag(a: &Recorded, k: &Kit) -> El {
    let (fill, ink) = match a.state.as_str() {
        "holds" => (k.c.success.bg, k.c.success.fg),
        "retracted" => (k.c.danger.bg, k.c.danger.fg),
        _ => (k.c.bg_deep, k.c.text_muted),
    };
    row().child(
        text(state_line(a))
            .font(k.ty.small_medium)
            .color(ink)
            .wrap()
            .px(8.0)
            .py(2.0)
            .radius(4.0)
            .fill(fill)
            .key(format!("confirm-state-{}", a.decision)),
    )
}

fn fact(name: &str, value: String, k: &Kit) -> El {
    let name = text(name.to_owned()).font(k.ty.small).color(k.c.text_muted);
    let value = text(value).font(k.ty.ui).color(k.c.text_base).wrap();
    // The value goes under its name when beside it would leave it less than a short line's width.
    row()
        .w_full()
        .flex_wrap()
        .gap(12.0)
        .child(name.w(k.text_size(96.0)).wrap())
        .child(value.grow(1.0).min_w(0.0).flex_basis(k.text_size(120.0)))
}

/// The second press: what the write does, and the button that sends it. End has an optional
/// "Why" box, and its button reads "Ending…" while the write is out.
fn asked(c: &Cards, a: &Recorded, at: At, act: Act, inert: bool, k: &Kit) -> El {
    let d = &a.decision;
    let (q, line, label) = if act == Act::Confirm {
        let names: Vec<String> = a.roles.iter().map(|r| home::name(r)).collect();
        let for_whom = match names.split_last() {
            None => "the roles it is for".to_owned(),
            Some((last, [])) => last.clone(),
            Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        };
        let item = a.keep_list.as_ref().map_or(String::new(), |i| {
            format!(", the keep-list item {i} included")
        });
        (
            "Is this what you said?",
            format!("Once confirmed it counts as your answer{item}, and {for_whom} can act on it."),
            "Confirm",
        )
    } else if act == Act::End {
        (
            "End this answer?",
            "The record stops holding; nothing is parked or undone.".to_owned(),
            if c.sending { "Ending…" } else { "End" },
        )
    } else {
        (
            "Not what you said?",
            format!(
                "The answer stops counting. A ticket it let go on that has not merged waits on you again, and {} is told.",
                home::name(&a.role)
            ),
            "Not what I said",
        )
    };
    let mut out = col()
        .w_full()
        .gap(8.0)
        .child(
            text(q)
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .wrap()
                .w_full(),
        )
        .child(
            text(line)
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap()
                .w_full(),
        );
    if act == Act::End {
        out = out.child(
            TextInput::new(&c.why)
                .selection_color(crate::ui::theme::selection(k))
                .label("Why (optional)")
                .width(None)
                .read_only(c.sending)
                .on_edit_opt(why)
                .build(k)
                .key(format!("confirm-why-{d}")),
        );
    }
    out.child(
        // The second button goes under the first when the two do not fit side by side.
        row()
            .flex_wrap()
            .gap(8.0)
            .child(
                Button::new(label)
                    .variant(if act == Act::Confirm {
                        ButtonVariant::Neutral
                    } else {
                        ButtonVariant::Danger
                    })
                    .disabled(c.sending || inert)
                    .on_press(send(at))
                    .build(k)
                    .key(format!("confirm-send-{d}")),
            )
            .child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .disabled(inert)
                    .on_press(cancel(at))
                    .build(k)
                    .key(format!("confirm-cancel-{d}")),
            ),
    )
}

/// The confirm card: what was asked leads; then the owner's words as recorded, what it covers,
/// how long it lasts and the role that recorded it. Pending, Confirm and "Not what I said"; one
/// that holds, its tag, "Not what I said" and End (console-api.md, `recorded_answers[].state`;
/// D-1099-1); any other, its tag and no button. Its buttons do nothing while `inert`, as in
/// Needs you's Select.
pub(super) fn card(c: &Cards, a: &Recorded, at: At, inert: bool, k: &Kit) -> El {
    let d = &a.decision;
    let pending = a.state == "pending";
    let mut out = col()
        .key(format!("confirm-{d}"))
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .padding(12.0)
        .radius(8.0)
        .border(
            1.0,
            if pending {
                k.c.warning.fg
            } else {
                k.c.border_muted
            },
        );
    if !pending {
        out = out.child(tag(a, k));
    }
    if let Some(asked) = &a.asked {
        out = out.child(
            text(asked.clone())
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .wrap()
                .w_full(),
        );
    }
    let said = crate::ui::tables::build(
        Markdown::new(&a.text)
            .html_as_text(true)
            .wrap_anywhere(true)
            .missing_image(MissingImage::AltText)
            .selectable(true)
            .on_link_tx(|st: &mut State, url: &str, tx: &mut Tx| {
                crate::platform::open_url(st, tx, url);
            }),
        &a.text,
        crate::ui::code::Doc::new(format!("answer-{}-{}", a.decision, a.recorded_at)),
        k,
    );
    let said = crate::ui::theme::select_tree(said, k);
    out = out.child(rune::el().w_full().min_w(0.0).child(said));
    let covers = [
        a.covers
            .as_ref()
            .map(|c| format!("{}.", c.trim().trim_end_matches('.'))),
        a.keep_list
            .as_ref()
            .map(|item| format!("Keep list: {item}.")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ");
    let covers = if covers.is_empty() {
        "What was asked.".into()
    } else {
        covers
    };
    out = out
        .child(fact("Covers", covers, k))
        .child(fact("Lasts", lasts(a), k))
        .child(fact(
            "Recorded by",
            format!("{}, said {}", home::name(&a.role), super::when(a.said_at)),
            k,
        ));
    let holds = a.state == "holds";
    if !pending && !holds {
        return out;
    }
    match &c.asking {
        Some((on, act)) if on == d => out = out.child(asked(c, a, at, *act, inert, k)),
        _ => {
            // The second button goes under the first when the two do not fit side by side.
            let mut pair = row().flex_wrap().gap(8.0);
            if pending {
                pair = pair.child(
                    Button::new("Confirm")
                        .disabled(inert)
                        .on_press(ask(at, d.clone(), Act::Confirm))
                        .build(k)
                        .key(format!("confirm-{d}-yes"))
                        .label(format!("Confirm: {}", a.text)),
                );
            }
            // Its label wraps: on the narrowest phone at the largest text it is wider than the card.
            pair = pair.child(
                super::wrapping("Not what I said".into(), k, |b| {
                    b.variant(ButtonVariant::Outline)
                        .disabled(inert)
                        .on_press(ask(at, d.clone(), Act::Retract))
                })
                .key(format!("confirm-{d}-no"))
                .label(format!("Not what I said: {}", a.text)),
            );
            if holds {
                pair = pair.child(
                    Button::new("End")
                        .variant(ButtonVariant::Outline)
                        .on_press(ask(at, d.clone(), Act::End))
                        .build(k)
                        .key(format!("confirm-{d}-end"))
                        .label(format!("End: {}", a.text)),
                );
            }
            out = out.child(pair);
        }
    }
    if let Some((_, e)) = c.error.as_ref().filter(|(on, _)| on == d) {
        out = out.child(
            text(e.clone())
                .font(k.ty.small)
                .color(k.c.danger.fg)
                .wrap()
                .key("confirm-error"),
        );
    }
    out
}

/// Needs you's cards, one for each record that waits, the longest waiting first (t-1450).
pub(super) fn waiting(c: &Cards, records: &[Recorded], inert: bool, k: &Kit) -> El {
    col()
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(12.0)
        .children(records.iter().map(|a| card(c, a, At::Needs, inert, k)))
}

/// The section's body: what it holds and how many wait, then a card for each.
pub(super) fn list(c: &Cards, sys: &System, k: &Kit) -> El {
    let answers = &sys.recorded_answers;
    let waiting = answers.iter().filter(|a| a.state == "pending").count();
    let lead = match waiting {
        0 => "Nothing here needs you.".to_owned(),
        1 => "One waits for you to confirm what was recorded.".to_owned(),
        n => format!("{n} wait for you to confirm what was recorded."),
    };
    let mut out = col().key("answers").w_full().px(16.0).gap(16.0).child(
        text(format!(
            "What roles recorded in your name: each that still holds or waits for you, whatever its age, and the rest from the last 30 days. {lead} Press \"Not what I said\" if one is wrong."
        ))
        .font(k.ty.small)
        .color(k.c.text_muted)
        .wrap()
        .w_full(),
    );
    if answers.is_empty() {
        out = out.child(text("None in 30 days").font(k.ty.ui).color(k.c.text_muted));
    }
    for a in answers {
        out = out.child(card(c, a, At::Settings, false, k));
    }
    out
}

#[cfg(test)]
#[path = "answers_tests.rs"]
mod tests;
