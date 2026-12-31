//! Shared UI poll implementation.

use super::*;

/// Expand and Collapse thread: the top screen, if it is the thread `id`, covers its channel or
/// goes back beside it.
pub(super) fn expand(st: &mut State, id: u64, on: bool) {
    if let Screen::Thread(t) = st.top()
        && t.id == id
    {
        st.solo = on.then_some(*st.nav.top());
    }
}

/// The window went off screen or came back.
pub(crate) fn shown(st: &mut State, visible: bool, tx: &mut Tx) {
    if cfg!(target_os = "macos") {
        mac::shown(st, visible, tx);
    }
    st.hidden = !visible;
    crate::ended::front(visible);
    if visible {
        signin::forward(st);
        notify::refresh(st);
        home::foreground(st);
        daily_speed::send(st);
    } else {
        daily_speed::hidden(st);
    }
    channel::gate(st);
    channel::direct::check(st);
}

/// The app went behind another, or came to the front. On the iPhone it is also inactive when the
/// app switcher or Control Center is open, which `ended` is told too (t-1704).
pub(super) fn front(st: &mut State, focused: bool, _: &mut Tx) {
    crate::ended::focus(focused);
    st.behind = !focused;
    if focused {
        signin::forward(st);
        notify::refresh(st);
        home::foreground(st);
        daily_speed::send(st);
    } else {
        daily_speed::save(st);
    }
    channel::direct::check(st);
}

/// Runs at the start of each frame: ends a slide that is over, and starts Home's reads when
/// they are due or pulled for.
pub(super) fn poll(st: &mut State, now: f64, tx: &mut Tx) -> bool {
    st.clock = now;
    daily_speed::frame(st);
    let mut changed = st.nav.poll(now);
    if let Some((_, due)) = st.nav.phase().due() {
        tx.wake_at(due);
    }
    let held = st.screens.len();
    st.prune();
    changed |= st.screens.len() != held;
    changed |= thread::reveal(st, tx);
    changed |= places::tick(st, tx);
    changed |= thread::fade(st, now);
    changed |= image::tick(st, now, tx);
    changed |= system::reveal(st, tx);
    changed |= system::retry(st, now, tx);
    if home::first_lists_landed(st) {
        system_panel::prefetch(st);
    }
    changed |= system_panel::tick(st, now, tx);
    changed |= answers::reveal(st, tx);
    changed |= search::tick(st, now, tx);
    channel::gate(st);
    changed |= channel::uncover(st);
    changed |= channel::dwell(st, now, tx);
    changed |= channel::seek(st, tx);
    changed |= needs::tick(st, now, tx);
    changed |= pages::tick(st, now, tx);
    changed |= measure::step(st, now, tx);
    #[cfg(target_os = "macos")]
    if home::nav_now(st).is_some()
        && let Some(timing) = &st.app_measure
    {
        timing.borrow_mut().home_ready();
    }
    #[cfg(target_os = "macos")]
    {
        changed |= app_measure::step(st, now, tx);
    }
    crate::ended::tick(name(st.top()));
    mac::sync(st);
    changed |= shelf::sync(st);
    changed |= sheet::sync(st);
    changed |= placement::sync(st);
    if home::pulled(st) {
        changed |= home::pull_read(st);
    }
    changed |= home::title_moved(st);
    changed |= channel::pulled(st);
    changed |= thread::pulled(st);
    changed |= recent::pulled(st);
    changed |= home::open_kept(st);
    match st.due {
        Some(due) if now >= due => {
            // With no Home to read for (the address screen), the deadline still moves on.
            st.due = Some(now + home::EVERY);
            // A Mac left open past midnight, on a wake-up Home already has.
            daily_speed::send(st);
            changed |= home::tick(st);
            changed |= channel::tick(st);
            changed |= system::tick(st);
            changed |= answers::tick(st);
            changed |= ticket::tick(st);
            changed |= session::tick(st);
            changed |= reports::tick(st);
            changed |= sheet::tick(st);
            changed |= placement::tick(st);
            changed |= shelf::tick(st);
            changed |= tickets::tick(st);
            changed |= recent::tick(st);
        }
        None => st.due = Some(now + home::EVERY),
        Some(_) => {}
    }
    // The thread on top reads on a quicker schedule than the lists, and one under another
    // screen reads nothing until it is on top again (console-api.md, Refresh).
    if thread::uncover(st) {
        st.thread_due = Some(now + thread::EVERY);
        changed = true;
    }
    if thread(st.conversation_top()) || matches!(st.top(), Screen::Ticket(_)) {
        match st.thread_due {
            Some(due) if now >= due => {
                st.thread_due = Some(now + thread::EVERY);
                changed |= thread::tick(st);
                changed |= ticket::comments::tick(st);
            }
            None => st.thread_due = Some(now + thread::EVERY),
            Some(_) => {}
        }
        if let Some(due) = st.thread_due {
            tx.wake_at(due);
        }
    } else {
        st.thread_due = None;
    }
    if let Some(due) = st.due {
        tx.wake_at(due);
    }
    let shown = st.code_copied.len();
    st.code_copied.retain(|c| now < c.until);
    changed |= st.code_copied.len() != shown;
    for c in &st.code_copied {
        tx.wake_at(c.until);
    }
    match &st.notice {
        Some((_, until)) if now >= *until => {
            st.notice = None;
            changed = true;
        }
        Some((_, until)) => tx.wake_at(*until),
        None => {}
    }
    changed
}
