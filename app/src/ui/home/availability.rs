//! Home's owner availability switch and its independent polling and write.

use super::find;
use crate::client::availability;
use crate::ui::State;
use rune::El;
use rune_kit::{Kit, Switch};

pub(super) fn control(on: bool, busy: bool, k: &Kit) -> El {
    let word = if on { "Available" } else { "Away" };
    Switch::new(on)
        .label(word)
        .disabled(busy)
        .on_toggle(toggle)
        .build(k)
        .min_h(44.0)
        .key("owner-availability")
}

pub(super) fn poll(st: &mut State) {
    let Some(home) = find(st) else { return };
    if home.availability_busy {
        return;
    }
    home.availability_epoch += 1;
    home.availability_reading = true;
    let origin = home.origin.clone();
    let epoch = home.availability_epoch;
    let started = super::super::run(
        st,
        move |fetch| availability::get(fetch, &origin),
        move |st, result, _| {
            if let Some(home) = find(st)
                && home.availability_epoch == epoch
            {
                home.availability_reading = false;
                if !home.availability_busy
                    && let Ok(value) = result
                {
                    home.availability = Some(value.available);
                }
            }
        },
    );
    if !started && let Some(home) = find(st) {
        home.availability_reading = false;
    }
}

fn toggle(st: &mut State) {
    let Some(home) = find(st) else { return };
    let Some(old) = home.availability else { return };
    if home.availability_busy {
        return;
    }
    home.availability_busy = true;
    home.availability_epoch += 1;
    home.availability_reading = false;
    home.availability_error = None;
    let origin = home.origin.clone();
    let started = super::super::run(
        st,
        move |fetch| availability::set(fetch, &origin, !old),
        move |st, answer, _| {
            if let Some(home) = find(st) {
                home.availability_busy = false;
                match answer {
                    Ok(value) => home.availability = Some(value),
                    Err(error) => home.availability_error = Some(error.line()),
                }
            }
        },
    );
    if !started && let Some(home) = find(st) {
        home.availability_busy = false;
        home.availability_error = Some("Could not send availability".into());
    }
}

#[cfg(test)]
mod tests {
    use crate::fixtures::Fake;
    use crate::ui::{self, Screen};
    use crate::ui_tests::*;
    use std::sync::Arc;

    #[test]
    fn both_sizes_draw_both_states_and_a_refused_flip_keeps_the_old_state() {
        for size in [PHONE, MAC] {
            for available in [true, false] {
                let fake = Arc::new(Fake::console());
                fake.serve(
                    "/api/owner-availability",
                    format!("{{\"available\":{available}}}"),
                );
                fake.answer_writes(403, r#"{"ok":false,"error":"denied"}"#);
                let mut rt = runtime(&fake, kept(KEPT), size);
                rt.update(|st, _| ui::home::refresh(st));
                until(&mut rt, home_and_beside_settled(size.0));
                assert!(has(&rt, "owner-availability"));
                let word = if available { "Available" } else { "Away" };
                assert!(
                    texts(&rt).iter().any(|text| text == word),
                    "{:?}",
                    texts(&rt)
                );
                tap(&mut rt, "owner-availability");
                until(&mut rt, |st| {
                    st.screens.iter().any(|(_, screen)| matches!(screen, Screen::Home(home) if home.availability_error.is_some()))
                });
                assert!(has(&rt, "availability-error"));
                assert!(texts(&rt).iter().any(|text| text == word));
            }
        }
    }
}
