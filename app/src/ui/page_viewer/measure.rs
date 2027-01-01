//! Timing for the inspection-only viewer: Mac submission callbacks and iOS frame polls.
//! Neither signal verifies on-screen presentation.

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
    #[cfg(any(target_os = "ios", test))]
    ready: bool,
    #[cfg(target_os = "ios")]
    cpu_start: Option<u64>,
    #[cfg(target_os = "ios")]
    first_view: bool,
    #[cfg(target_os = "ios")]
    cpu_scroll: CpuScroll,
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
            #[cfg(any(target_os = "ios", test))]
            ready: false,
            #[cfg(target_os = "ios")]
            cpu_start: crate::platform::device::thread_cpu_ns(),
            #[cfg(target_os = "ios")]
            first_view: true,
            #[cfg(target_os = "ios")]
            cpu_scroll: CpuScroll::default(),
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

    #[cfg(target_os = "ios")]
    pub fn milestone(&self, stage: &str) {
        let ms = self
            .cpu_start
            .zip(crate::platform::device::thread_cpu_ns())
            .and_then(|(start, end)| end.checked_sub(start))
            .map(|ns| ns as f64 / 1_000_000.0);
        eprintln!(
            "yard-page-measure {}",
            json!({"event": "cpu_first_draw", "stage": stage, "cpu_ms": ms})
        );
    }

    #[cfg(target_os = "ios")]
    pub fn view_start(&mut self) -> bool {
        if !self.first_view {
            return false;
        }
        self.first_view = false;
        self.milestone("view_start");
        true
    }

    #[cfg(target_os = "ios")]
    pub fn ready(&mut self) {
        self.milestone("ready");
        let ms = self.start.elapsed().as_secs_f64() * 1000.0;
        for line in self.ready_at(ms) {
            eprintln!("yard-page-measure {line}");
        }
    }

    #[cfg(any(target_os = "ios", test))]
    fn ready_at(&mut self, ms: f64) -> Vec<Value> {
        if self.ready || self.done {
            return Vec::new();
        }
        self.ready = true;
        if !self.scrolling {
            self.done = true;
        }
        vec![json!({"event": "first_draw", "ms": ms, "signal": "ui_frame_poll"})]
    }

    #[cfg(target_os = "ios")]
    pub fn poll_frame(&mut self, pos: ScrollPos) {
        let ms = self.start.elapsed().as_secs_f64() * 1000.0;
        if self.ready && !self.done && pos.max[1] > 0.0 && pos.viewport[1] > 0.0 {
            self.cpu_scroll
                .sample(pos.offset[1], crate::platform::device::thread_cpu_ns());
        }
        for line in self.poll_frame_at(ms, pos) {
            eprintln!("yard-page-measure {line}");
            if line["event"] == "scroll" {
                eprintln!(
                    "yard-page-measure {}",
                    json!({"event": "cpu_scroll", "disturbed": self.disturbed, "steps": self.cpu_scroll.steps})
                );
            }
        }
    }

    #[cfg(any(target_os = "ios", test))]
    fn poll_frame_at(&mut self, ms: f64, pos: ScrollPos) -> Vec<Value> {
        if !self.ready || self.done || pos.max[1] <= 0.0 || pos.viewport[1] <= 0.0 {
            return Vec::new();
        }
        let offset = pos.offset[1];
        if let Some(previous) = self.previous_offset {
            if (offset - previous).abs() <= 0.5 {
                self.target = self.requested;
                return Vec::new();
            }
            if self
                .requested
                .is_none_or(|target| (offset - target).abs() > 0.5)
            {
                self.disturbed = true;
            } else if let Some(previous_ms) = self.previous_ms {
                self.intervals
                    .push(json!({"ms": ms - previous_ms, "offset": offset}));
            }
        }
        self.previous_ms = Some(ms);
        self.previous_offset = Some(offset);
        if offset >= pos.max[1] - 0.5 && !self.intervals.is_empty() {
            self.done = true;
            self.target = None;
            return vec![json!({"event": "scroll", "intervals": self.intervals,
                "disturbed": self.disturbed, "signal": "ui_frame_poll"})];
        }
        self.target = Some((offset + 40.0).min(pos.max[1]));
        Vec::new()
    }

    #[cfg(not(target_os = "ios"))]
    pub fn drawn(&mut self, pos: ScrollPos) {
        let ms = self.start.elapsed().as_secs_f64() * 1000.0;
        for line in self.drawn_at(ms, pos) {
            eprintln!("yard-page-measure {line}");
        }
    }

    #[cfg(any(not(target_os = "ios"), test))]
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

#[cfg(any(target_os = "ios", test))]
#[derive(Default)]
struct CpuScroll {
    offset: Option<f32>,
    cpu: Option<u64>,
    steps: Vec<Value>,
}

#[cfg(any(target_os = "ios", test))]
impl CpuScroll {
    // Keep the baseline through repeated polls: the next reached offset includes all work
    // since the last reached offset, not merely work since the most recent idle poll.
    fn sample(&mut self, offset: f32, cpu: Option<u64>) {
        if self.offset.is_some_and(|old| (offset - old).abs() <= 0.5) {
            return;
        }
        if self.offset.is_some() {
            let ms = self
                .cpu
                .zip(cpu)
                .and_then(|(a, b)| b.checked_sub(a))
                .map(|ns| ns as f64 / 1_000_000.0);
            self.steps.push(json!({"offset": offset, "cpu_ms": ms}));
        }
        self.offset = Some(offset);
        self.cpu = cpu;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_steps_include_repeated_polls_and_report_missing_clock() {
        let mut cpu = CpuScroll::default();
        cpu.sample(0.0, Some(1_000_000));
        cpu.sample(0.0, Some(2_000_000));
        cpu.sample(40.0, Some(4_500_000));
        cpu.sample(80.0, None);
        cpu.sample(120.0, Some(9_000_000));
        cpu.sample(160.0, Some(10_000_000));
        assert_eq!(
            cpu.steps,
            vec![
                json!({"offset": 40.0, "cpu_ms": 3.5}),
                json!({"offset": 80.0, "cpu_ms": null}),
                json!({"offset": 120.0, "cpu_ms": null}),
                json!({"offset": 160.0, "cpu_ms": 1.0}),
            ]
        );
    }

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
    fn phone_scroll_completes_without_counting_repeated_offsets() {
        let mut m = Measure::new(true);
        let mut pos = ScrollPos::default();
        pos.max = [0.0, 80.0];
        pos.viewport = [300.0, 200.0];
        m.ready_at(1.0);
        m.poll_frame_at(10.0, pos);
        assert_eq!(m.take_target(), Some(40.0));
        m.poll_frame_at(20.0, pos);
        assert_eq!(m.take_target(), Some(40.0));
        pos.offset[1] = 40.0;
        m.poll_frame_at(30.0, pos);
        assert_eq!(m.take_target(), Some(80.0));
        pos.offset[1] = 80.0;
        assert_eq!(
            m.poll_frame_at(46.0, pos),
            vec![json!({
                "event": "scroll", "signal": "ui_frame_poll", "disturbed": false,
                "intervals": [{"ms": 20.0, "offset": 40.0}, {"ms": 16.0, "offset": 80.0}]
            })]
        );
    }

    #[test]
    fn phone_polls_count_only_reached_targets_and_mark_foreign_offsets() {
        let mut m = Measure::new(true);
        let mut pos = ScrollPos::default();
        pos.max = [0.0, 120.0];
        pos.viewport = [300.0, 200.0];
        assert!(m.poll_frame_at(1.0, pos).is_empty());
        assert_eq!(m.ready_at(10.0)[0]["signal"], "ui_frame_poll");
        assert!(m.poll_frame_at(20.0, pos).is_empty());
        assert_eq!(m.take_target(), Some(40.0));
        assert!(m.poll_frame_at(30.0, pos).is_empty());
        assert_eq!(m.take_target(), Some(40.0));
        pos.offset[1] = 40.0;
        assert!(m.poll_frame_at(40.0, pos).is_empty());
        assert_eq!(m.take_target(), Some(80.0));
        pos.offset[1] = 60.0;
        assert!(m.poll_frame_at(50.0, pos).is_empty());
        assert_eq!(m.take_target(), Some(100.0));
        pos.offset[1] = 100.0;
        assert!(m.poll_frame_at(60.0, pos).is_empty());
        assert_eq!(m.take_target(), Some(120.0));
        pos.offset[1] = 120.0;
        let result = m.poll_frame_at(80.0, pos);
        assert_eq!(
            result[0],
            json!({"event": "scroll", "signal": "ui_frame_poll",
            "disturbed": true, "intervals": [{"ms": 20.0, "offset": 40.0},
            {"ms": 10.0, "offset": 100.0}, {"ms": 20.0, "offset": 120.0}]})
        );
        assert!(!m.active());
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
