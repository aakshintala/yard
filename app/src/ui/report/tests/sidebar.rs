//! Chart labels stay over their bars after resizing the sidebar.

use super::*;

#[test]
fn thirty_day_values_align_with_their_bars_with_a_narrow_sidebar() {
    let fake = Arc::new(Fake::console());
    let mut rt = list(&fake, (1000.0, 900.0));
    let [x, y, w, h] = rect(&rt, "left-handle");
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.pointer_down(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_move(x - 120.0, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(x - 120.0, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.widths.left(), 180.0);
    range(&mut rt, "range-30d");
    show(&mut rt, "chart-flow-box");
    let day = rect(&rt, "flow-day-12");
    let value = rect(&rt, "flow-value-12-1");
    let (offset, bar) = week::bar_at(day[2], 1, 0, 1, 2);
    let center = day[0] + offset + bar / 2.0;
    assert!((value[0] + value[2] / 2.0 - center).abs() <= 2.0,
        "value {value:?} is not over its filed bar in {day:?}");
}
