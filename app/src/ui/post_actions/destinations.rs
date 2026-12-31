//! Forward destinations and opening the chosen place.

use super::*;

/// Opens Forward's picker on the post at `at`.
pub(super) fn ask_forward(st: &mut State, at: At, tx: &mut Tx) {
    st.acts.forwarding = Some(at);
    destination_picker::reset(st, Some(tx));
}

/// Forward's picker while it is open: the channels and roles; a pick opens a new thread there
/// with the post quoted and a line linking it in the box, unsent.
pub(in crate::ui) fn destinations(st: &State) -> Option<Picker> {
    let at = st.acts.forwarding?;
    let nav = home::nav_now(st);
    // A row's key names its destination, not its place in the list: the nav is read again while
    // the picker is open, and the marked row is kept by key.
    // A role is found by its display name or its id.
    let choice = |key: String, name: String, sign: Sign, place: Place| Choice {
        key,
        finds: match &place {
            Place::Role(role) => vec![name.clone(), role.clone()],
            _ => vec![name.clone()],
        },
        name,
        sign,
        pick: Rc::new(move |st: &mut State, tx: &mut Tx| forward(st, at, place.clone(), tx)),
    };
    let general = Place::Channel(topics::Channel::General, "General".to_owned());
    let mut channels = vec![choice(
        "forward-general".to_owned(),
        "General".to_owned(),
        Sign::Channel(&crate::ui::icons::HASH),
        general,
    )];
    let mut direct = Vec::new();
    if let Some(nav) = nav {
        for w in &nav.works {
            channels.push(choice(
                format!("forward-c-{}", w.slug),
                w.name.clone(),
                Sign::Channel(home::channel_sign()),
                Place::Channel(topics::Channel::Work(w.slug.clone()), w.name.clone()),
            ));
        }
        for role in nav.role_ids() {
            direct.push(choice(
                format!("forward-r-{role}"),
                home::name(role),
                Sign::Role(role.to_owned()),
                Place::Role(role.to_owned()),
            ));
        }
    }
    let mut groups = vec![("Channels", channels)];
    if !direct.is_empty() {
        groups.push(("Direct", direct));
    }
    Some(Picker {
        title: "Forward to",
        key: "forward-picker",
        list: "forward-list",
        field: "Filter destinations",
        groups,
    })
}

pub(super) fn forward(st: &mut State, at: At, place: Place, tx: &mut Tx) {
    st.acts.forwarding = None;
    with_words(st, at, tx, move |st, s, words, _| {
        let thread = st
            .open_conversations()
            .find_map(|screen| match screen {
                Screen::Thread(t) if t.id == at.thread => match &t.read {
                    crate::ui::thread::Read::Ready(r) => Some(r.id),
                    _ => None,
                },
                _ => None,
            })
            .unwrap_or(at.thread);
        let line = forwarded(
            &quote(&words),
            &s.forwarded[0],
            &s.forwarded[1],
            &link(&s.origin, thread, at.post),
        );
        if st.width.get() < crate::ui::WIDE && matches!(st.top(), Screen::Thread(_)) {
            crate::ui::back(st);
        }
        crate::ui::channel::open_bare(st, place);
        for (_, s) in st.conversation_screens_mut() {
            if let Screen::Channel(c) = s {
                c.draft.append(&line);
            }
        }
    });
}
