//! The confirm card (app.md, Cards; console-api.md, "Confirm what you said"): each answer a role
//! recorded in the owner's name, drawn in Settings under "The record", "Answers recorded for
//! you", and not on System. Needs you opens it there when one waits (D-300-1 (3)). Its state is
//! the Answers section's (`section.rs`), read with the rest of Settings and again on Home's
//! schedule while it is open.

use std::sync::Arc;

use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::markdown::MissingImage;
use rune_kit::{Button, ButtonVariant, Kit, Markdown, TextInput};

use super::section::{Kind, Section};
use super::{Screen, State, home, settings};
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

/// What the owner is doing with the cards.
#[derive(Default)]
pub struct Cards {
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
    /// Opened from Needs you: scroll to the card that waits once the read is drawn.
    to_pending: bool,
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
        let Some(sys) = sys else { return };
        let checking = self.checking.take();
        // A card still waits for the action while its state takes it.
        let waits = |d: &str, act: Act| {
            sys.recorded_answers
                .iter()
                .any(|a| a.decision == d && act.takes(&a.state))
        };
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

/// Needs you's line: Settings opened at "Answers recorded for you", scrolled to the card that
/// waits.
pub(super) fn open(st: &mut State) {
    settings::open(st);
    super::section::open(st, Kind::Answers);
    if let Screen::Section(s) = st.top_mut() {
        s.cards.to_pending = true;
    }
}

/// Runs each frame: scrolls an Answers section opened from Needs you to the card that waits,
/// once the read is drawn.
pub(super) fn reveal(st: &mut State, tx: &mut Tx) -> bool {
    let Screen::Section(s) = st.top_mut() else {
        return false;
    };
    if s.kind != Kind::Answers || !s.cards.to_pending {
        return false;
    }
    let Some(sys) = s.system() else { return false };
    let to = sys
        .recorded_answers
        .iter()
        .find(|a| a.state == "pending")
        .map(|a| format!("confirm-{}", a.decision));
    s.cards.to_pending = false;
    if let Some(to) = to {
        tx.scroll_center_in_instant("section-list", to);
    }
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

fn ask(decision: String, act: Act) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| {
        if let Some(s) = find(st) {
            s.cards.asking = Some((decision.clone(), act));
            s.cards.why = TextEdit::default();
            s.cards.error = None;
        }
    }
}

/// End's "Why" box, or a spare while no Answers section is open.
fn why(st: &mut State) -> &mut TextEdit {
    if find(st).is_none() {
        return &mut st.spare;
    }
    &mut find(st).expect("answers is open").cards.why
}

fn cancel(st: &mut State) {
    if let Some(s) = find(st) {
        s.cards.asking = None;
    }
}

/// Sends the write asked for: Confirm, "Not what I said" or End, with End's why.
fn send(st: &mut State) {
    let Some(s) = find(st) else { return };
    let Some((decision, act)) = s.cards.asking.clone() else {
        return;
    };
    let why = s.cards.why.text.trim().to_owned();
    submit(st, decision, act, why, false);
}

/// Sends the write of `decision`; `again` when it is the one sent by itself after sign-in,
/// which is not sent a third time.
fn submit(st: &mut State, decision: String, act: Act, why: String, again: bool) {
    let Some(origin) = st.kept() else { return };
    let Some(s) = find(st) else { return };
    if s.cards.sending {
        return;
    }
    s.cards.sending = true;
    s.cards.acting = act;
    s.cards.error = None;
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
        sent(st, named, act, kept, answer, again)
    });
    if !started {
        sent(st, decision, act, why, Err(WriteError::NoAnswer), again);
    }
}

fn sent(
    st: &mut State,
    decision: String,
    act: Act,
    why: String,
    answer: Result<(), WriteError>,
    again: bool,
) {
    let Some(s) = find(st) else { return };
    s.cards.sending = false;
    match answer {
        Ok(()) => {
            s.cards.asking = None;
            settings::load(st);
            home::refresh(st);
        }
        // Nothing answered: the console may have it. The read that follows says.
        Err(WriteError::NoAnswer) => {
            s.cards.error = Some((
                decision.clone(),
                "Yard did not answer. Checking whether it took this".into(),
            ));
            s.cards.checking = Some((decision, act));
            settings::load(st);
        }
        Err(WriteError::SignIn) if !again => {
            let then: super::signin::Again = Box::new(move |st, signed| {
                if signed {
                    submit(st, decision, act, why, true);
                } else if let Some(s) = find(st) {
                    s.cards.error = Some((decision, WriteError::SignIn.line()));
                }
            });
            super::signin::refused(st, then);
        }
        Err(e) => s.cards.error = Some((decision, e.line())),
    }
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
fn asked(c: &Cards, a: &Recorded, act: Act, k: &Kit) -> El {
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
                .on_edit(why)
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
                    .disabled(c.sending)
                    .on_press(send)
                    .build(k)
                    .key(format!("confirm-send-{d}")),
            )
            .child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_press(cancel)
                    .build(k)
                    .key(format!("confirm-cancel-{d}")),
            ),
    )
}

/// The confirm card: what was asked leads; then the owner's words as recorded, what it covers,
/// how long it lasts and the role that recorded it. Pending, Confirm and "Not what I said"; one
/// that holds, its tag, "Not what I said" and End (console-api.md, `recorded_answers[].state`;
/// D-1099-1); any other, its tag and no button.
pub(super) fn card(c: &Cards, a: &Recorded, k: &Kit) -> El {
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
    let said = Markdown::new(&a.text)
        .html_as_text(true)
        .wrap_anywhere(true)
        .missing_image(MissingImage::AltText)
        .selectable(true)
        .on_link_tx(|_: &mut State, url: &str, tx: &mut Tx| {
            let _ = tx.open_url(url);
        })
        .build(k);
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
        Some((on, act)) if on == d => out = out.child(asked(c, a, *act, k)),
        _ => {
            // The second button goes under the first when the two do not fit side by side.
            let mut pair = row().flex_wrap().gap(8.0);
            if pending {
                pair = pair.child(
                    Button::new("Confirm")
                        .on_press(ask(d.clone(), Act::Confirm))
                        .build(k)
                        .key(format!("confirm-{d}-yes"))
                        .label(format!("Confirm: {}", a.text)),
                );
            }
            pair = pair.child(
                Button::new("Not what I said")
                    .variant(ButtonVariant::Outline)
                    .on_press(ask(d.clone(), Act::Retract))
                    .build(k)
                    .key(format!("confirm-{d}-no"))
                    .label(format!("Not what I said: {}", a.text)),
            );
            if holds {
                pair = pair.child(
                    Button::new("End")
                        .variant(ButtonVariant::Outline)
                        .on_press(ask(d.clone(), Act::End))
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
        out = out.child(card(c, a, k));
    }
    out
}

#[cfg(test)]
#[path = "answers_tests.rs"]
mod tests;
