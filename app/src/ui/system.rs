//! System (app.md, ticket 7, D-300-1 (3)): for now only "Answers recorded for you", each answer
//! a role recorded in the owner's name drawn as the confirm card (console-api.md, Amendment 8,
//! D-284-1). Needs you opens it when one waits. The rest of the page's System is ticket 12.

use std::sync::Arc;

use rune::{El, ScrollSpec, Tx, col, row, text};
use rune_kit::markdown::MissingImage;
use rune_kit::{Button, ButtonVariant, Kit, Markdown};

use super::{Device, Screen, State, home};
use crate::client::picture::WriteError;
use crate::client::system::{self as client, Recorded, Running};

pub struct System {
    origin: String,
    read: Read,
    /// A Confirm or "Not what I said" pressed and waiting for its second press, as the page's
    /// sheet does: the decision, and whether it confirms.
    asking: Option<(String, bool)>,
    sending: bool,
    /// Why a write was not taken, with the decision it was for.
    error: Option<(String, String)>,
    /// A write that got no reply: the console may have it, and the next read says.
    checking: Option<String>,
    /// Counts the reads; only the newest one lands.
    seq: u64,
    /// The newest read has not landed.
    reading: bool,
    /// The tickets in flight, each row opening its page.
    running: Vec<Running>,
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
            checking: None,
            seq: 0,
            reading: false,
            running: Vec::new(),
        }),
    );
    refresh(st);
}

pub fn refresh(st: &mut State) {
    let Some(s) = find(st) else { return };
    s.seq += 1;
    s.reading = true;
    let (origin, seq) = (s.origin.clone(), s.seq);
    let work = move |fetch: &dyn crate::client::Fetch| client::get(fetch, &origin);
    let started = super::run(st, work, move |st, answer, _| landed(st, seq, answer.ok()));
    if !started {
        landed(st, seq, None);
    }
}

/// The read on the page's schedule while System is open (console-api.md, Refresh): what Home
/// reads each time it is due. It waits while the last read has not landed. Returns whether a
/// read started.
pub(super) fn tick(st: &mut State) -> bool {
    match find(st) {
        Some(s) if !s.reading => {
            refresh(st);
            true
        }
        _ => false,
    }
}

/// Read `seq` came back, or `None` for none. A read that fails after one that landed keeps
/// what is drawn. What it shows settles what the owner had open: a card that is no longer
/// pending loses its second press and its error, and a write that got no reply is known not to
/// have been taken only when its card still waits.
fn landed(st: &mut State, seq: u64, answer: Option<client::System>) {
    let Some(s) = find(st) else { return };
    if s.seq != seq {
        return;
    }
    s.reading = false;
    let checking = s.checking.take();
    match answer {
        Some(sys) => {
            let pending = |d: &str| {
                sys.recorded_answers
                    .iter()
                    .any(|a| a.decision == d && a.state == "pending")
            };
            if s.asking.as_ref().is_some_and(|(d, _)| !pending(d)) {
                s.asking = None;
            }
            if s.error.as_ref().is_some_and(|(d, _)| !pending(d)) {
                s.error = None;
            }
            if let Some(d) = checking.filter(|d| pending(d)) {
                s.error = Some((d, WriteError::NoAnswer.line()));
            }
            s.running = sys.running;
            s.read = Read::Ready(sys.recorded_answers);
        }
        None => {
            // The read that was to say whether the write was taken failed: it is still not
            // known, so it keeps checking with the next read and says "Not sent" only when a
            // read shows its card still waits.
            s.checking = checking;
            if !matches!(s.read, Read::Ready(_)) {
                s.read = Read::Failed;
            }
        }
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
    submit(st, decision, confirm, false);
}

/// Sends the write of `decision`; `again` when it is the one sent by itself after sign-in,
/// which is not sent a third time.
fn submit(st: &mut State, decision: String, confirm: bool, again: bool) {
    let Some(s) = find(st) else { return };
    if s.sending {
        return;
    }
    s.sending = true;
    s.error = None;
    let origin = s.origin.clone();
    let passkey = Arc::clone(&st.passkey);
    let on = decision.clone();
    let work = move |fetch: &dyn crate::client::Fetch| match confirm {
        true => client::confirm(fetch, &*passkey, &origin, &on),
        false => client::retract(fetch, &*passkey, &origin, &on),
    };
    let named = decision.clone();
    let started = super::run(st, work, move |st, answer, _: &mut Tx| {
        sent(st, named, confirm, answer, again)
    });
    if !started {
        sent(st, decision, confirm, Err(WriteError::NoAnswer), again);
    }
}

fn sent(st: &mut State, decision: String, confirm: bool, answer: Result<(), WriteError>, again: bool) {
    let Some(s) = find(st) else { return };
    s.sending = false;
    match answer {
        Ok(()) => {
            s.asking = None;
            refresh(st);
            home::refresh(st);
        }
        // Nothing answered: the console may have it. The read that follows says.
        Err(WriteError::NoAnswer) => {
            s.error = Some((
                decision.clone(),
                "Yard did not answer. Checking whether it took this".into(),
            ));
            s.checking = Some(decision);
            refresh(st);
        }
        Err(WriteError::SignIn) if !again => {
            let then: super::signin::Again = Box::new(move |st, signed| {
                if signed {
                    submit(st, decision, confirm, true);
                } else if let Some(s) = find(st) {
                    s.error = Some((decision, WriteError::SignIn.line()));
                }
            });
            super::signin::refused(st, then);
        }
        Err(e) => s.error = Some((decision, e.line())),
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
    let name = text(name.to_owned()).font(k.ty.small).color(k.c.text_muted);
    let value = text(value).font(k.ty.ui).color(k.c.text_base).wrap();
    // At the largest text sizes the name goes above its value, which keeps the width to read.
    if k.text_scale() > 1.5 {
        return col().w_full().child(name.wrap()).child(value);
    }
    row()
        .w_full()
        .gap(12.0)
        .child(name.w(k.text_size(96.0)))
        .child(value.grow(1.0).min_w(0.0))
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
        .wrap_anywhere(true)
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
            // Stacked at large text: two buttons side by side run past a phone's width.
            let pair = if k.text_scale() > 1.0 { col().items_start() } else { row() };
            out = out.child(
                pair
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
    if let Some((_, e)) = s.error.as_ref().filter(|(d_, _)| d_ == d) {
        out = out.child(text(e.clone()).font(k.ty.small).color(k.c.danger.fg).wrap().key("confirm-error"));
    }
    out
}

pub fn view(s: &System, k: &Kit, back: bool, _device: &Device) -> El {
    let mut bar = row().w_full().min_h(48.0).px(16.0).gap(8.0).center_y();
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
        .child(text("Answers recorded for you").font(k.ty.body_medium).color(k.c.text_base).wrap());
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
    if !s.running.is_empty() {
        body = body.child(text("Running").font(k.ty.body_medium).color(k.c.text_base).pt(8.0));
    }
    for r in &s.running {
        let on = r.host.as_deref().map(|h| format!(" on {h}")).unwrap_or_default();
        let id = r.ticket.clone();
        body = body.child(
            col()
                .key(format!("running-{}", r.ticket))
                .w_full()
                .gap(2.0)
                .role("button")
                .label(format!("{} {}", r.ticket, r.title))
                .on_press(move |st: &mut State| super::ticket::open(st, id.clone()))
                .child(text(format!("{} {}", r.ticket, r.title)).font(k.ty.ui).color(k.c.text_base).wrap())
                .child(text(format!("{}{on}", r.step)).font(k.ty.small).color(k.c.text_muted).wrap()),
        );
    }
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
    use crate::fixtures::system::SYSTEM;
    use crate::fixtures::{Fake, Passkeys};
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

    fn system_with(state: &str) -> String {
        let mut system: Value = serde_json::from_str(SYSTEM).unwrap();
        system["recorded_answers"][0]["state"] = json!(state);
        system.to_string()
    }

    fn opened(fake: &Arc<Fake>) -> Runtime<State> {
        let mut rt = home(fake, WIDE);
        rt.update(|st, _| open(st));
        until(&mut rt, settled);
        rt
    }

    fn error_under(rt: &Runtime<State>) -> Option<String> {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("confirm-error"))
            .and_then(|e| e.text)
    }

    fn state_of(st: &State, decision: &str) -> Option<String> {
        match st.top() {
            Screen::System(System { read: Read::Ready(a), .. }) => {
                a.iter().find(|a| a.decision == decision).map(|a| a.state.clone())
            }
            _ => None,
        }
    }

    /// The device's passkey (the one sign-in uses) signs a confirm's challenge when the console
    /// asks for an assertion, and the write carries the credential it gave.
    #[test]
    fn a_confirm_is_signed_by_the_devices_passkey_when_the_console_asks_for_an_assertion() {
        let fake = Arc::new(Fake::console());
        fake.answer_challenges(
            200,
            r#"{"id":"c-9","assertion":true,"publicKey":{"challenge":"abc","rpId":"yard.example.ts.net"}}"#,
        );
        let mut rt = opened(&fake);
        let passkey = Arc::new(Passkeys::signing());
        let shared = Arc::clone(&passkey);
        rt.update(move |st, _| st.passkey = shared);
        click(&mut rt, "confirm-D-131-1-yes");
        click(&mut rt, "confirm-send-D-131-1");
        assert_eq!(passkey.asked(), ["abc"]);
        assert!(fake.headers()[0].1.starts_with("X-Yard-Assertion: "), "{:?}", fake.headers());
        assert_eq!(sent(&fake, "/api/decisions/D-131-1/confirm"), [json!({})]);
        assert!(error_under(&rt).is_none());
        // Closed on the device's prompt: nothing is sent, and the card says why.
        let fake = Arc::new(Fake::console());
        fake.answer_challenges(
            200,
            r#"{"id":"c-9","assertion":true,"publicKey":{"challenge":"abc"}}"#,
        );
        let mut rt = opened(&fake);
        rt.update(|st, _| st.passkey = Arc::new(Passkeys::cancelling()));
        click(&mut rt, "confirm-D-131-1-yes");
        click(&mut rt, "confirm-send-D-131-1");
        assert!(error_under(&rt).unwrap().starts_with("Not sent: "));
        assert!(sent(&fake, "/api/decisions/D-131-1/confirm").is_empty());
    }

    fn needs_sign_in(fake: &Fake, rt: &mut Runtime<State>) {
        fake.answer_auth(
            "/auth/login/options",
            200,
            r#"{"publicKey":{"challenge":"c-login","rpId":"yard.example.ts.net"}}"#,
        );
        fake.answer_auth(
            "/auth/login",
            200,
            r#"{"ok":true,"text":"Signed in","token":"tok-1","expires_at":1}"#,
        );
        fake.require_session("tok-1");
        rt.update(|st, _| st.passkey = Arc::new(Passkeys::signing()));
    }

    #[test]
    fn a_confirm_or_retraction_refused_for_want_of_a_session_opens_the_sheet_and_goes_once_after_sign_in()
    {
        for (button, what) in [("yes", "confirm"), ("no", "retract")] {
            let fake = Arc::new(Fake::console());
            let mut rt = opened(&fake);
            needs_sign_in(&fake, &mut rt);
            rt.click(&format!("confirm-D-131-1-{button}"));
            rt.frame(1.0 / 60.0);
            rt.click("confirm-send-D-131-1");
            until(&mut rt, |st| st.signin.open);
            assert!(error_under(&rt).is_none(), "the sheet answers it, not a line");
            rt.click("signin-go");
            until(&mut rt, |st| !st.signin.open && settled(st));
            let path = format!("/api/decisions/D-131-1/{what}");
            assert_eq!(sent(&fake, &path), [json!({}), json!({})], "{what}");
            let last = fake.heads().last().cloned().unwrap();
            assert!(last.contains(&("Authorization".into(), "Bearer tok-1".into())));
            assert!(error_under(&rt).is_none());
            assert!(read(&mut rt, |st| matches!(st.top(), Screen::System(s) if s.asking.is_none())));
        }
        // Cancelled: the card says so and nothing more is sent.
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake);
        needs_sign_in(&fake, &mut rt);
        rt.click("confirm-D-131-1-no");
        rt.frame(1.0 / 60.0);
        rt.click("confirm-send-D-131-1");
        until(&mut rt, |st| st.signin.open);
        rt.click("signin-cancel");
        until(&mut rt, |st| !st.signin.open && settled(st));
        assert_eq!(error_under(&rt).as_deref(), Some("Not sent: sign in to Yard first"));
        assert_eq!(sent(&fake, "/api/decisions/D-131-1/retract").len(), 1);
    }

    #[test]
    fn a_confirm_that_was_taken_but_whose_reply_was_lost_shows_its_state_and_not_not_sent() {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(true);
        fake.after_write("/api/system", system_with("used"));
        let mut rt = opened(&fake);
        click(&mut rt, "confirm-D-131-1-yes");
        click(&mut rt, "confirm-send-D-131-1");
        until(&mut rt, |st| state_of(st, "D-131-1").as_deref() == Some("used") && settled(st));
        assert!(error_under(&rt).is_none(), "{:?}", texts(&rt));
        assert!(shows(&rt, "Confirmed") && !has(&rt, "confirm-D-131-1-yes"));
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::System(s) if s.asking.is_none())));
        // The same for a retraction.
        let fake = Arc::new(Fake::console());
        fake.lose_writes(true);
        fake.after_write("/api/system", system_with("retracted"));
        let mut rt = opened(&fake);
        click(&mut rt, "confirm-D-131-1-no");
        click(&mut rt, "confirm-send-D-131-1");
        until(&mut rt, |st| state_of(st, "D-131-1").as_deref() == Some("retracted") && settled(st));
        assert!(error_under(&rt).is_none());
    }

    #[test]
    fn a_confirm_that_never_arrived_says_not_sent_once_the_read_shows_it_still_pending() {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(false);
        let mut rt = opened(&fake);
        click(&mut rt, "confirm-D-131-1-yes");
        click(&mut rt, "confirm-send-D-131-1");
        until(&mut rt, |st| {
            matches!(st.top(), Screen::System(s) if s.checking.is_none() && !s.reading && s.error.is_some())
        });
        assert_eq!(error_under(&rt).as_deref(), Some("Not sent: Yard did not answer"));
        assert!(has(&rt, "confirm-D-131-1-yes") || has(&rt, "confirm-send-D-131-1"), "still pending");
    }

    #[test]
    fn a_confirm_with_no_reply_stays_uncertain_while_the_read_that_checks_it_fails() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake);
        click(&mut rt, "confirm-D-131-1-yes");
        // The write got no reply and the read that checks it fails as well.
        fake.fall_silent();
        rt.update(|st, _| super::sent(st, "D-131-1".into(), true, Err(WriteError::NoAnswer), false));
        until(&mut rt, |st| matches!(st.top(), Screen::System(s) if !s.reading));
        let line = error_under(&rt).unwrap_or_default();
        assert!(!line.contains("Not sent"), "not known not to have been taken: {line}");
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::System(s) if s.checking.is_some())));
        // The console had taken it: the next read shows it.
        fake.come_back();
        fake.serve("/api/system", system_with("used"));
        rt.update(|st, _| st.due = Some(0.0));
        until(&mut rt, |st| state_of(st, "D-131-1").as_deref() == Some("used") && settled(st));
        assert!(error_under(&rt).is_none(), "{:?}", texts(&rt));
        assert!(shows(&rt, "Confirmed"));
    }

    #[test]
    fn an_open_system_reads_again_and_a_card_answered_elsewhere_loses_its_buttons_and_its_error() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake);
        click(&mut rt, "confirm-D-131-1-yes");
        assert!(has(&rt, "confirm-send-D-131-1"));
        rt.update(|st, _| {
            if let Some(s) = find(st) {
                s.error = Some(("D-131-1".into(), "Not sent: Yard did not answer".into()));
            }
        });
        // Another client confirms it. Nothing here asks again: the page's schedule does.
        fake.serve("/api/system", system_with("used"));
        rt.update(|st, _| st.due = Some(0.0));
        until(&mut rt, |st| state_of(st, "D-131-1").as_deref() == Some("used"));
        assert!(shows(&rt, "Confirmed"));
        assert!(!has(&rt, "confirm-send-D-131-1") && !has(&rt, "confirm-D-131-1-yes"));
        assert!(read(&mut rt, |st| {
            matches!(st.top(), Screen::System(s) if s.asking.is_none() && s.error.is_none())
        }));
        // A card that is new since the screen opened appears.
        let mut system: Value = serde_json::from_str(SYSTEM).unwrap();
        let mut fresh = system["recorded_answers"][0].clone();
        fresh["decision"] = json!("D-500-1");
        system["recorded_answers"].as_array_mut().unwrap().push(fresh);
        fake.serve("/api/system", system.to_string());
        rt.update(|st, _| st.due = Some(0.0));
        until(&mut rt, |st| state_of(st, "D-500-1").is_some());
        assert!(has(&rt, "confirm-D-500-1-yes"));
    }
}
