//! System (app.md, ticket 7, D-300-1 (3)): for now only "Answers recorded for you", each answer
//! a role recorded in the owner's name drawn as the confirm card (console-api.md, Amendment 8,
//! D-284-1). Needs you opens it when one waits. The rest of the page's System is ticket 12.

use rune::{El, ScrollSpec, Tx, col, row, text};
use rune_kit::markdown::MissingImage;
use rune_kit::{Button, ButtonVariant, Kit, Markdown};

use super::{Device, Screen, State, home};
use crate::client::picture::WriteError;
use crate::client::system::{self as client, Recorded};

pub struct System {
    origin: String,
    read: Read,
    /// A Confirm or "Not what I said" pressed and waiting for its second press, as the page's
    /// sheet does: the decision, and whether it confirms.
    asking: Option<(String, bool)>,
    sending: bool,
    error: Option<String>,
}

pub enum Read {
    Loading,
    Ready(Vec<Recorded>),
    Failed,
}

fn find(st: &mut State) -> Option<&mut System> {
    let open = st.nav.entries().to_vec();
    st.screens
        .iter_mut()
        .filter(|(i, _)| open.contains(i))
        .find_map(|(_, s)| match s {
            Screen::System(s) => Some(s),
            _ => None,
        })
}

/// Opens System as a place picked on Home, and reads it.
pub fn open(st: &mut State) {
    let Some(origin) = st.kept() else { return };
    super::open_place(
        st,
        Screen::System(System {
            origin,
            read: Read::Loading,
            asking: None,
            sending: false,
            error: None,
        }),
    );
    refresh(st);
}

pub fn refresh(st: &mut State) {
    let Some(s) = find(st) else { return };
    let origin = s.origin.clone();
    let work = move |fetch: &dyn crate::client::Fetch| client::get(fetch, &origin);
    let started = super::run(st, work, |st, answer, _| landed(st, answer.ok()));
    if !started {
        landed(st, None);
    }
}

fn landed(st: &mut State, answer: Option<client::System>) {
    let Some(s) = find(st) else { return };
    match answer {
        Some(sys) => s.read = Read::Ready(sys.recorded_answers),
        None if matches!(s.read, Read::Ready(_)) => {}
        None => s.read = Read::Failed,
    }
}

fn ask(decision: String, confirm: bool) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| {
        if let Some(s) = find(st) {
            s.asking = Some((decision.clone(), confirm));
            s.error = None;
        }
    }
}

fn cancel(st: &mut State) {
    if let Some(s) = find(st) {
        s.asking = None;
    }
}

/// Sends the write asked for: Confirm, or "Not what I said".
fn send(st: &mut State) {
    let Some(s) = find(st) else { return };
    let Some((decision, confirm)) = s.asking.clone() else { return };
    if s.sending {
        return;
    }
    s.sending = true;
    let origin = s.origin.clone();
    let work = move |fetch: &dyn crate::client::Fetch| match confirm {
        true => client::confirm(fetch, &origin, &decision),
        false => client::retract(fetch, &origin, &decision),
    };
    let started = super::run(st, work, |st, answer, _: &mut Tx| sent(st, answer));
    if !started {
        sent(st, Err(WriteError::NoAnswer));
    }
}

fn sent(st: &mut State, answer: Result<(), WriteError>) {
    let Some(s) = find(st) else { return };
    s.sending = false;
    match answer {
        Ok(()) => {
            s.asking = None;
            refresh(st);
            home::refresh(st);
        }
        Err(e) => s.error = Some(e.line()),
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

/// The line a card that does not wait for the owner shows in place of its buttons (D-300-1 (2)).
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

fn fact(name: &str, value: String, k: &Kit) -> El {
    row()
        .w_full()
        .gap(12.0)
        .child(text(name.to_owned()).font(k.ty.small).color(k.c.text_muted).w(96.0))
        .child(text(value).font(k.ty.ui).color(k.c.text_base).wrap().grow(1.0).min_w(0.0))
}

/// The confirm card: what was asked leads; then the owner's words as recorded, what it covers,
/// how long it lasts and the role that recorded it. Pending, Confirm and "Not what I said";
/// otherwise no buttons and the line for its state.
fn card(s: &System, a: &Recorded, k: &Kit) -> El {
    let d = &a.decision;
    let pending = a.state == "pending";
    let mut out = col()
        .key(format!("confirm-{d}"))
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .padding(12.0)
        .radius(8.0)
        .border(1.0, if pending { k.c.warning.fg } else { k.c.border_muted });
    if let Some(asked) = &a.asked {
        out = out.child(text(asked.clone()).font(k.ty.ui_medium).color(k.c.text_base).wrap().w_full());
    }
    let said = Markdown::new(&a.text)
        .html_as_text(true)
        .missing_image(MissingImage::AltText)
        .selectable(true)
        .on_link_tx(|_: &mut State, url: &str, tx: &mut Tx| {
            let _ = tx.open_url(url);
        })
        .build(k);
    out = out.child(rune::el().w_full().min_w(0.0).child(said));
    let covers = [
        a.covers.as_ref().map(|c| format!("{}.", c.trim().trim_end_matches('.'))),
        a.keep_list.as_ref().map(|item| format!("Keep list: {item}.")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ");
    let covers = if covers.is_empty() { "What was asked.".into() } else { covers };
    out = out
        .child(fact("Covers", covers, k))
        .child(fact("Lasts", lasts(a), k))
        .child(fact("Recorded by", format!("{}, said {}", home::name(&a.role), super::when(a.said_at)), k));
    if !pending {
        return out.child(
            text(state_line(a))
                .font(k.ty.ui_medium)
                .color(k.c.text_muted)
                .key(format!("confirm-state-{d}")),
        );
    }
    match &s.asking {
        Some((asked, confirm)) if asked == d => {
            let (q, line, label) = if *confirm {
                let names: Vec<String> = a.roles.iter().map(|r| home::name(r)).collect();
                let for_whom = match names.split_last() {
                    None => "the roles it is for".to_owned(),
                    Some((last, [])) => last.clone(),
                    Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
                };
                let item = a.keep_list.as_ref().map_or(String::new(), |i| format!(", the keep-list item {i} included"));
                ("Is this what you said?", format!("Once confirmed it counts as your answer{item}, and {for_whom} can act on it."), "Confirm")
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
            out = out
                .child(text(q).font(k.ty.ui_medium).color(k.c.text_base))
                .child(text(line).font(k.ty.small).color(k.c.text_muted).wrap().w_full())
                .child(
                    row()
                        .gap(8.0)
                        .child(
                            Button::new(label)
                                .variant(if *confirm { ButtonVariant::Neutral } else { ButtonVariant::Danger })
                                .disabled(s.sending)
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
                );
        }
        _ => {
            out = out.child(
                row()
                    .gap(8.0)
                    .child(
                        Button::new("Confirm")
                            .on_press(ask(d.clone(), true))
                            .build(k)
                            .key(format!("confirm-{d}-yes"))
                            .label(format!("Confirm: {}", a.text)),
                    )
                    .child(
                        Button::new("Not what I said")
                            .variant(ButtonVariant::Outline)
                            .on_press(ask(d.clone(), false))
                            .build(k)
                            .key(format!("confirm-{d}-no"))
                            .label(format!("Not what I said: {}", a.text)),
                    ),
            );
        }
    }
    if let Some(e) = &s.error {
        out = out.child(text(e.clone()).font(k.ty.small).color(k.c.danger.fg).wrap().key("confirm-error"));
    }
    out
}

pub fn view(s: &System, k: &Kit, back: bool, _device: &Device) -> El {
    let mut bar = row().w_full().h(48.0).px(16.0).gap(8.0).center_y();
    if back {
        bar = bar.child(
            Button::new("Back")
                .variant(ButtonVariant::Ghost)
                .on_press(super::back)
                .build(k)
                .key("back"),
        );
    }
    bar = bar.child(text("System").font(k.ty.body_medium).color(k.c.text_base).grow(1.0));
    let mut body = col()
        .w_full()
        .px(16.0)
        .pb(16.0)
        .gap(12.0)
        .child(text("Answers recorded for you").font(k.ty.body_medium).color(k.c.text_base));
    body = match &s.read {
        Read::Loading => body.child(text("Loading").font(k.ty.ui).color(k.c.text_muted)),
        Read::Failed => body.child(
            col()
                .gap(8.0)
                .child(text("Could not read System").font(k.ty.ui).color(k.c.text_base).key("system-error"))
                .child(row().child(Button::new("Try again").on_press(refresh).build(k).key("system-try-again"))),
        ),
        Read::Ready(answers) => {
            let waiting = answers.iter().filter(|a| a.state == "pending").count();
            let lead = match waiting {
                0 => "Nothing here needs you.".to_owned(),
                1 => "One waits for you to confirm what was recorded.".to_owned(),
                n => format!("{n} wait for you to confirm what was recorded."),
            };
            body = body.child(
                text(format!(
                    "What roles recorded in your name: each that still holds or waits for you, whatever its age, and the rest from the last 30 days. {lead} Press \"Not what I said\" if one is wrong."
                ))
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap()
                .w_full(),
            );
            if answers.is_empty() {
                body = body.child(text("None.").font(k.ty.ui).color(k.c.text_muted));
            }
            for a in answers {
                body = body.child(card(s, a, k));
            }
            body
        }
    };
    col().key("system").w_full().h_full().child(bar).child(
        col()
            .key("system-list")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(body),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::Runtime;
    use serde_json::{Value, json};

    use super::*;
    use crate::fixtures::Fake;
    use crate::fixtures::system::SYSTEM;
    use crate::ui_tests::{KEPT, PHONE, WIDE, compare, has, home_settled, kept, read, runtime, texts, until};

    fn settled(st: &State) -> bool {
        match st.top() {
            Screen::System(s) => !matches!(s.read, Read::Loading) && !s.sending,
            _ => false,
        }
    }

    fn home(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), size);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt
    }

    fn click(rt: &mut Runtime<State>, key: &str) {
        assert!(has(rt, key), "no {key}");
        rt.click(key);
        rt.frame(1.0 / 60.0);
        until(rt, |st| !matches!(st.top(), Screen::System(_)) || settled(st));
    }

    fn shows(rt: &Runtime<State>, words: &str) -> bool {
        texts(rt).iter().any(|t| t == words)
    }

    fn sent(fake: &Fake, tail: &str) -> Vec<Value> {
        fake.written()
            .into_iter()
            .filter(|(_, url, _)| url.ends_with(tail))
            .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
            .collect()
    }

    #[test]
    fn needs_you_says_an_answer_waits_and_opens_system_at_its_confirm_card() {
        for (size, name) in [(WIDE, "system-1200"), (PHONE, "system-phone")] {
            let fake = Arc::new(Fake::console());
            let mut rt = home(&fake, size);
            assert!(shows(&rt, "An answer a role recorded in your name waits for you to confirm."), "{name}: {:?}", texts(&rt));
            click(&mut rt, "needs-recorded");
            assert!(has(&rt, "system") && has(&rt, "confirm-D-131-1"));
            assert!(has(&rt, "confirm-D-131-1-yes") && has(&rt, "confirm-D-131-1-no"));
            assert!(shows(&rt, "May I rotate the deploy key for the docs repo?"));
            assert!(shows(&rt, "rotating the docs repo's deploy key, once. Keep list: credentials."));
            assert!(shows(&rt, "Once"));
            // Not pending: no buttons, one line for its state.
            assert!(has(&rt, "confirm-state-D-118-2") && !has(&rt, "confirm-D-118-2-yes"));
            assert!(has(&rt, "confirm-state-D-P412-1") && shows(&rt, "Not what I said"));
            compare(&mut rt, name);
        }
    }

    #[test]
    fn confirm_and_not_what_i_said_ask_again_then_send_and_read_again() {
        for (button, what) in [("yes", "confirm"), ("no", "retract")] {
            let fake = Arc::new(Fake::console());
            let mut rt = home(&fake, WIDE);
            rt.update(|st, _| open(st));
            until(&mut rt, settled);
            click(&mut rt, &format!("confirm-D-131-1-{button}"));
            let asked = if what == "confirm" { "Is this what you said?" } else { "Not what you said?" };
            assert!(shows(&rt, asked));
            if what == "confirm" {
                assert!(shows(
                    &rt,
                    "Once confirmed it counts as your answer, the keep-list item credentials included, and Coordinator can act on it."
                ));
            }
            assert!(sent(&fake, "/api/decisions/D-131-1/confirm").is_empty());
            click(&mut rt, "confirm-cancel-D-131-1");
            assert!(!shows(&rt, asked));
            click(&mut rt, &format!("confirm-D-131-1-{button}"));
            click(&mut rt, "confirm-send-D-131-1");
            assert_eq!(sent(&fake, &format!("/api/decisions/D-131-1/{what}")), [json!({})]);
            assert!(read(&mut rt, |st| matches!(st.top(), Screen::System(s) if s.asking.is_none())));
        }
    }

    #[test]
    fn confirm_asks_for_a_challenge_over_its_own_request_and_retract_does_not() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, WIDE);
        rt.update(|st, _| open(st));
        until(&mut rt, settled);
        click(&mut rt, "confirm-D-131-1-yes");
        click(&mut rt, "confirm-send-D-131-1");
        let asked: Value = serde_json::from_str(&fake.challenges()[0]).unwrap();
        assert_eq!(asked["path"], "/api/decisions/D-131-1/confirm");
        assert_eq!(asked["body"], "{}");
        assert_eq!(fake.headers()[0].1, "X-Yard-Challenge: c-1");
        assert!(!has(&rt, "confirm-error"));
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, WIDE);
        rt.update(|st, _| open(st));
        until(&mut rt, settled);
        click(&mut rt, "confirm-D-131-1-no");
        click(&mut rt, "confirm-send-D-131-1");
        assert!(fake.challenges().is_empty());
    }

    #[test]
    fn a_refused_confirm_says_why() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(409, r#"{"error":"it is no longer pending"}"#);
        let mut rt = home(&fake, WIDE);
        rt.update(|st, _| open(st));
        until(&mut rt, settled);
        click(&mut rt, "confirm-D-131-1-yes");
        click(&mut rt, "confirm-send-D-131-1");
        assert!(has(&rt, "confirm-error"));
    }

    #[test]
    fn each_state_but_pending_has_its_line_and_no_buttons() {
        let fake = Arc::new(Fake::console());
        let mut system: Value = serde_json::from_str(SYSTEM).unwrap();
        let first = system["recorded_answers"][0].clone();
        let states = [
            ("used", "Confirmed"),
            ("retracted", "Not what I said"),
            ("expired", "Expired 2 Dec 12:10"),
            ("ended", "Ended"),
            ("replaced", "Replaced by a later answer"),
            ("holds", "Holds"),
        ];
        system["recorded_answers"] = states
            .iter()
            .enumerate()
            .map(|(i, (state, _))| {
                let mut a = first.clone();
                a["decision"] = json!(format!("D-1-{i}"));
                a["state"] = json!(state);
                a["life"] = json!("until");
                a["until"] = json!(1796213400000_i64);
                a
            })
            .collect();
        fake.serve("/api/system", system.to_string());
        let mut rt = home(&fake, WIDE);
        rt.update(|st, _| open(st));
        until(&mut rt, settled);
        for (i, (state, words)) in states.iter().enumerate() {
            let key = format!("confirm-state-D-1-{i}");
            let line = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key.as_str())).and_then(|e| e.text);
            assert_eq!(line.as_deref(), Some(*words), "{state}");
            assert!(!has(&rt, &format!("confirm-D-1-{i}-yes")), "{state}");
        }
    }
}
