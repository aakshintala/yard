//! Timing for the inspection-only viewer. `on_frame_drawn` is submission-side, not scanout.
//! A poll requests the next scroll position; only drawn callbacks contribute intervals.

use std::time::Instant;

use rune::ScrollPos;
use serde_json::{Value, json};

pub(super) struct Measure {
    start: Instant,
    scrolling: bool,
    previous_ms: Option<f64>,
    slowest_ms: f64,
    intervals: usize,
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
            slowest_ms: 0.0,
            intervals: 0,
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
        if let Some(previous) = self.previous_ms {
            self.slowest_ms = self.slowest_ms.max(ms - previous);
            self.intervals += 1;
        } else {
            lines.push(json!({"event": "first_draw", "ms": ms, "signal": "frame_drawn"}));
        }
        self.previous_ms = Some(ms);
        if !self.scrolling {
            self.done = true;
        } else if pos.max[1] > 0.0 && pos.viewport[1] > 0.0 {
            if pos.offset[1] >= pos.max[1] - 0.5 && self.intervals > 0 {
                self.done = true;
                self.target = None;
                lines.push(json!({"event": "scroll", "ms": self.slowest_ms,
                    "intervals": self.intervals, "signal": "frame_drawn"}));
            } else {
                // Half a viewport per drawn frame, so every portion of the list is visited.
                self.target = Some((pos.offset[1] + pos.viewport[1] * 0.5).min(pos.max[1]));
            }
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_load_to_first_draw_and_slowest_interval_only_after_reaching_bottom() {
        let mut m = Measure::new(true);
        let mut pos = ScrollPos::default();
        pos.max = [0.0, 200.0];
        pos.viewport = [1100.0, 200.0];
        assert_eq!(
            m.drawn_at(42.0, pos),
            vec![json!({
                "event": "first_draw", "ms": 42.0, "signal": "frame_drawn"
            })]
        );
        assert_eq!(m.target, Some(100.0));
        pos.offset[1] = 100.0;
        assert!(m.drawn_at(58.0, pos).is_empty());
        assert_eq!(m.target, Some(200.0));
        assert!(m.active());
        pos.offset[1] = 200.0;
        assert_eq!(
            m.drawn_at(90.0, pos),
            vec![json!({
                "event": "scroll", "ms": 32.0, "intervals": 2, "signal": "frame_drawn"
            })]
        );
        assert!(!m.active());
        assert!(m.drawn_at(200.0, pos).is_empty());
        assert_eq!(m.target, None);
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
