//! Swipe-to-reply and shared swipe commitment.

use super::*;

/// Points a finger travels right for the swipe to reply: the haptic fires there, and a release
/// past it replies (app.md, Thread and post controls; D-1017-1).
pub(in crate::ui) const SWIPE_COMMIT: f32 = 64.0;
/// A release moving right at this many points a second replies whatever the distance (a flick)…
pub(in crate::ui) const SWIPE_FLICK_SPEED: f32 = 600.0;
/// …once the finger has travelled this far right.
pub(in crate::ui) const SWIPE_FLICK_MIN: f32 = 16.0;

/// Whether a release `travel` points along a swipe's way, moving that way at `speed` points a
/// second, commits it: past [`SWIPE_COMMIT`], or a flick (D-1017-1). Needs you's swipe left to
/// dismiss, the finger's and the Mac trackpad's, commits by the same test (D-1145-1).
pub(in crate::ui) fn swipe_commits(travel: f32, speed: f32) -> bool {
    travel >= SWIPE_COMMIT || (travel >= SWIPE_FLICK_MIN && speed >= SWIPE_FLICK_SPEED)
}

/// The haptic a swipe gives where it commits.
pub(in crate::ui) fn swipe_haptic(tx: &mut Tx) {
    tx.haptic(Haptic::Impact(ImpactStrength::Medium));
}

/// The swipe right to reply on the iPhone, in place of Rune's full swipe, which commits only past
/// a share of the row's width and never on a flick. Its long press opens the row's menu.
pub(super) fn swipe_to_reply(at: At, child: El) -> El {
    fn acts(st: &mut State) -> &mut SwipeState<At> {
        &mut st.acts.swipe
    }
    let reply_to = move |st: &mut State, tx: &mut Tx| reply(st, at, tx);
    swipe_commit(child, at, SwipeSide::Leading, acts, reply_to)
        // A held finger is a secondary press on the element that owns the touch, now this one:
        // it opens the row's menu as Rune's row would.
        .on_secondary_press(move |st: &mut State, p: PointerPress, _: &mut Tx| {
            drop(st.acts.swipe.open_context_menu(at, [p.x, p.y]));
        })
}

/// A finger's swipe that commits in one motion, around `child`, the row of Rune's `SwipeRow`
/// `id` bound to `swipe`: right for `SwipeSide::Leading` (swipe to reply), left for
/// `SwipeSide::Trailing` (Needs you's Dismiss, D-1145-1). It claims a finger's horizontal drag
/// before Rune's row does, so a mouse and a mostly vertical drag (the list's scroll) are left as
/// they were. While the finger moves the row slides open by as much, showing the side's action
/// under it; a release that [`swipe_commits`] runs `commit`, and any other springs back with
/// nothing done. The drag counts only while horizontal, travel at least twice as wide as tall.
/// `Drag::data` holds 1 while past the commit point, so the haptic fires once there.
pub(in crate::ui) fn swipe_commit<Id: Clone + PartialEq + 'static>(
    child: El,
    id: Id,
    side: SwipeSide,
    swipe: fn(&mut State) -> &mut SwipeState<Id>,
    commit: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    // Physical, not logical: a swipe to reply is a finger moving right in any layout direction
    // (D-1017-1), and a swipe to dismiss one moving left.
    let way = match side {
        SwipeSide::Leading => 1.0,
        SwipeSide::Trailing => -1.0,
    };
    el().w_full()
        .min_w(0.0)
        .child(child)
        .touch_drag_axis(true)
        .claims_drag_axis(true)
        .drag_threshold(f32::INFINITY)
        .on_drag(move |st: &mut State, d: &mut Drag, tx: &mut Tx| {
            if !d.touch() {
                return;
            }
            let travel = way * d.dx;
            let level = d.dx.abs() >= 2.0 * d.dy.abs();
            match d.phase {
                Phase::Down => d.data = 0.0,
                Phase::Move => {
                    let open = if level {
                        travel.clamp(0.0, d.w.max(0.0))
                    } else {
                        0.0
                    };
                    let row = swipe(st);
                    drop(match open > 0.0 {
                        true => row.step(SwipeEvent::Open {
                            id: id.clone(),
                            side,
                            width: open,
                        }),
                        false => row.close_row(id.clone()),
                    });
                    let past = level && travel >= SWIPE_COMMIT;
                    if past && d.data == 0.0 {
                        swipe_haptic(tx);
                    }
                    d.data = if past { 1.0 } else { 0.0 };
                }
                Phase::Up => {
                    drop(swipe(st).close_row(id.clone()));
                    let speed = way * d.velocity()[0];
                    if !d.cancelled() && level && swipe_commits(travel, speed) {
                        if d.data == 0.0 {
                            swipe_haptic(tx);
                        }
                        commit(st, tx);
                    }
                }
            }
        })
}
