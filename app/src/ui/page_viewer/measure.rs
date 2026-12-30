//! Timing for the inspection-only viewer. `on_frame_drawn` is submission-side, not scanout.
//! A poll requests the next scroll position; only drawn callbacks contribute intervals.

use std::time::Instant;

use rune::ScrollPos;
use serde_json::{Value, json};

pub(super) struct Measure {
    start: Instant,
    scrolling: bool,
    previous_ms: Option<f64>,
    previous_offset: Option<f32>,
    requested: Option<f32>,
    intervals: Vec<Value>,
    disturbed: bool,
    done: bool,
    pub target: Option<f32>,
}

impl Measure {
    /// Called immediately before loading the source, not at process launch or GPU prewarm.
    pub fn new(scrolling: bool) -> Self {
        Self {
            start: Instant::now(),
            scrolling,
            previous_ms: None,
            previous_offset: None,
            requested: None,
            intervals: Vec::new(),
            disturbed: false,
            done: false,
            target: None,
        }
    }

    pub fn set_scrolling(&mut self, scrolling: bool) {
        self.scrolling = scrolling;
    }

    pub fn active(&self) -> bool {
        !self.done
    }

    pub fn take_target(&mut self) -> Option<f32> {
        let target = self.target.take();
        if target.is_some() {
            self.requested = target;
        }
        target
    }

    pub fn drawn(&mut self, pos: ScrollPos) {
        let ms = self.start.elapsed().as_secs_f64() * 1000.0;
        for line in self.drawn_at(ms, pos) {
            eprintln!("yard-page-measure {line}");
        }
    }

    fn drawn_at(&mut self, ms: f64, pos: ScrollPos) -> Vec<Value> {
        if self.done {
            return Vec::new();
        }
        let mut lines = Vec::new();
        let offset = pos.offset[1];
        if let Some(previous) = self.previous_ms {
            self.intervals
                .push(json!({"ms": ms - previous, "offset": offset}));
            if self
                .previous_offset
                .is_some_and(|previous_offset| (offset - previous_offset).abs() > 0.5)
                && self
                    .requested
                    .is_none_or(|target| (offset - target).abs() > 0.5)
            {
                self.disturbed = true;
            }
        } else {
            lines.push(json!({"event": "first_draw", "ms": ms, "signal": "frame_drawn"}));
        }
        self.previous_ms = Some(ms);
        self.previous_offset = Some(offset);
        if !self.scrolling {
            self.done = true;
        } else if pos.max[1] > 0.0 && pos.viewport[1] > 0.0 {
            if offset >= pos.max[1] - 0.5 && !self.intervals.is_empty() {
                self.done = true;
                self.target = None;
                lines.push(json!({"event": "scroll", "intervals": self.intervals,
                    "disturbed": self.disturbed, "signal": "frame_drawn"}));
            } else {
                self.target = Some((offset + 40.0).min(pos.max[1]));
            }
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_every_interval_and_accepts_a_frame_at_previous_offset() {
        let mut m = Measure::new(true);
        let mut pos = ScrollPos::default();
        pos.max = [0.0, 100.0];
        pos.viewport = [1100.0, 200.0];
        assert_eq!(
            m.drawn_at(42.0, pos),
            vec![json!({
                "event": "first_draw", "ms": 42.0, "signal": "frame_drawn"
            })]
        );
        assert_eq!(m.take_target(), Some(40.0));
        assert!(m.drawn_at(58.0, pos).is_empty());
        assert_eq!(m.take_target(), Some(40.0));
        pos.offset[1] = 40.0;
        assert!(m.drawn_at(90.0, pos).is_empty());
        assert_eq!(m.take_target(), Some(80.0));
        pos.offset[1] = 80.0;
        assert!(m.drawn_at(100.0, pos).is_empty());
        assert_eq!(m.take_target(), Some(100.0));
        pos.offset[1] = 100.0;
        assert_eq!(
            m.drawn_at(120.0, pos),
            vec![json!({
                "event": "scroll", "intervals": [
                    {"ms": 16.0, "offset": 0.0}, {"ms": 32.0, "offset": 40.0},
                    {"ms": 10.0, "offset": 80.0}, {"ms": 20.0, "offset": 100.0}
                ], "disturbed": false, "signal": "frame_drawn"
            })]
        );
        assert!(!m.active());
        assert!(m.drawn_at(200.0, pos).is_empty());
        assert_eq!(m.target, None);
    }

    #[test]
    fn foreign_offset_marks_run_disturbed() {
        let mut m = Measure::new(true);
        let mut pos = ScrollPos::default();
        pos.max = [0.0, 80.0];
        pos.viewport = [1100.0, 200.0];
        m.drawn_at(0.0, pos);
        assert_eq!(m.take_target(), Some(40.0));
        pos.offset[1] = 20.0;
        m.drawn_at(16.0, pos);
        pos.offset[1] = 60.0;
        m.drawn_at(32.0, pos);
        pos.offset[1] = 80.0;
        assert_eq!(m.drawn_at(48.0, pos)[0]["disturbed"], true);
    }

    #[test]
    fn one_page_stops_after_first_draw_and_missing_scroll_geometry_never_claims_success() {
        let mut single = Measure::new(false);
        assert_eq!(single.drawn_at(7.0, ScrollPos::default())[0]["ms"], 7.0);
        assert!(!single.active());
        let mut ten = Measure::new(true);
        assert_eq!(ten.drawn_at(7.0, ScrollPos::default()).len(), 1);
        assert!(ten.drawn_at(23.0, ScrollPos::default()).is_empty());
        assert!(ten.active());
        assert_eq!(ten.target, None);
    }
}
