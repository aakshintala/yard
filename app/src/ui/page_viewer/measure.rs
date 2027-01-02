//! Timing for the inspection-only viewer: Mac submission callbacks and iOS frame polls.
//! Neither signal verifies on-screen presentation.

use std::time::Instant;

use rune::ScrollPos;
use serde_json::{Value, json};

#[cfg(target_os = "ios")]
use crate::platform::page_refresh::Request;
#[cfg(all(test, not(target_os = "ios")))]
struct Request;
#[cfg(all(test, not(target_os = "ios")))]
impl Request {
    fn start() -> Option<Self> {
        Some(Self)
    }
}

// The request is attempted once, before the first scroll step, and is never remade.
#[cfg(any(target_os = "ios", test))]
#[derive(Default)]
struct Steady {
    attempted: bool,
    held_throughout: bool,
    request: Option<Request>,
}

#[cfg(any(target_os = "ios", test))]
impl Steady {
    fn begin(&mut self, start: impl FnOnce() -> Option<Request>) {
        if !self.attempted {
            self.attempted = true;
            self.request = start();
            self.held_throughout = self.request.is_some();
        }
    }

    fn stop(&mut self, disturbed: bool) {
        self.request = None;
        if disturbed {
            self.held_throughout = false;
        }
    }
}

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
    #[cfg(any(target_os = "ios", test))]
    cpu_start: Option<u64>,
    #[cfg(any(target_os = "ios", test))]
    first_view: bool,
    #[cfg(any(target_os = "ios", test))]
    cpu_scroll: CpuScroll,
    #[cfg(any(target_os = "ios", test))]
    trace_scroll: TraceScroll,
    #[cfg(any(target_os = "ios", test))]
    steady: Steady,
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
            #[cfg(all(test, not(target_os = "ios")))]
            cpu_start: None,
            #[cfg(any(target_os = "ios", test))]
            first_view: true,
            #[cfg(any(target_os = "ios", test))]
            cpu_scroll: CpuScroll::default(),
            #[cfg(any(target_os = "ios", test))]
            trace_scroll: TraceScroll::default(),
            #[cfg(any(target_os = "ios", test))]
            steady: Steady::default(),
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

    #[cfg(any(target_os = "ios", test))]
    fn milestone_at(&self, stage: &str, cpu: Option<u64>) -> Value {
        let ms = self
            .cpu_start
            .zip(cpu)
            .and_then(|(start, end)| end.checked_sub(start))
            .map(|ns| ns as f64 / 1_000_000.0);
        json!({"event": "cpu_first_draw", "stage": stage, "cpu_ms": ms})
    }

    #[cfg(target_os = "ios")]
    pub fn milestone(&self, stage: &str) {
        eprintln!(
            "yard-page-measure {}",
            self.milestone_at(stage, crate::platform::device::thread_cpu_ns())
        );
    }

    #[cfg(any(target_os = "ios", test))]
    fn view_start_at(&mut self, cpu: Option<u64>) -> Option<Value> {
        if !self.first_view {
            return None;
        }
        self.first_view = false;
        Some(self.milestone_at("view_start", cpu))
    }

    #[cfg(target_os = "ios")]
    pub fn view_start(&mut self) -> bool {
        if !self.first_view {
            return false;
        }
        if let Some(record) = self.view_start_at(crate::platform::device::thread_cpu_ns()) {
            eprintln!("yard-page-measure {record}");
            true
        } else {
            false
        }
    }

    #[cfg(target_os = "ios")]
    pub fn ready(&mut self) {
        let ms = self.start.elapsed().as_secs_f64() * 1000.0;
        for line in self.ready_with_cpu_at(ms, crate::platform::device::thread_cpu_ns()) {
            eprintln!("yard-page-measure {line}");
        }
    }

    #[cfg(any(target_os = "ios", test))]
    fn ready_with_cpu_at(&mut self, ms: f64, cpu: Option<u64>) -> Vec<Value> {
        let mut lines = vec![self.milestone_at("ready", cpu)];
        lines.extend(self.ready_at(ms));
        lines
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
        let unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|time| time.as_secs_f64() * 1000.0);
        for line in self.poll_frame_with_trace_at(
            ms,
            pos,
            crate::platform::device::thread_cpu_ns(),
            unix_ms,
        ) {
            eprintln!("yard-page-measure {line}");
        }
    }

    #[cfg(any(target_os = "ios", test))]
    fn poll_frame_with_trace_at(
        &mut self,
        ms: f64,
        pos: ScrollPos,
        cpu: Option<u64>,
        unix_ms: Option<f64>,
    ) -> Vec<Value> {
        if self.ready && !self.done && pos.max[1] > 0.0 && pos.viewport[1] > 0.0 {
            self.cpu_scroll.sample(pos.offset[1], cpu);
            self.trace_scroll.sample(pos.offset[1], ms, unix_ms);
        }
        let mut lines = self.poll_frame_at(ms, pos);
        if lines.iter().any(|line| line["event"] == "scroll") {
            lines.push(json!({"event": "cpu_scroll", "disturbed": self.disturbed, "steps": self.cpu_scroll.steps}));
            lines.push(json!({"event": "trace_scroll", "disturbed": self.disturbed, "anchors": self.trace_scroll.anchors}));
        }
        lines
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
                self.steady.stop(true);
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
            self.steady.stop(self.disturbed);
            return vec![json!({"event": "scroll", "intervals": self.intervals,
                "disturbed": self.disturbed, "signal": "ui_frame_poll",
                "steady_120hz_held": self.steady.held_throughout})];
        }
        if !self.disturbed {
            self.steady.begin(Request::start);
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
struct TraceScroll {
    offset: Option<f32>,
    anchors: Vec<Value>,
}

#[cfg(any(target_os = "ios", test))]
impl TraceScroll {
    fn sample(&mut self, offset: f32, elapsed_ms: f64, unix_ms: Option<f64>) {
        if self.offset.is_some_and(|old| (offset - old).abs() <= 0.5) {
            return;
        }
        self.offset = Some(offset);
        self.anchors
            .push(json!({"offset": offset, "elapsed_ms": elapsed_ms, "unix_ms": unix_ms}));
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

    // Linux cannot compile the iOS-only module. These commas prevent objc2's deprecated
    // comma-less syntax from breaking the inspection build's warnings-as-errors check on iOS.
    #[test]
    fn phone_display_link_messages_use_supported_objc_syntax() {
        let source = include_str!("../../platform/page_refresh.rs");
        assert!(source.contains("displayLinkWithTarget: &*target, selector:"));
        assert!(source.contains("addToRunLoop: &*run_loop, forMode:"));
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn phone_request_lasts_only_for_an_undisturbed_scroll() {
        for disturbed in [false, true] {
            let mut m = Measure::new(true);
            let mut pos = ScrollPos::default();
            pos.max = [0.0, 80.0];
            pos.viewport = [300.0, 200.0];
            m.ready_at(0.0);
            assert!(m.steady.request.is_none());
            m.poll_frame_at(1.0, pos);
            assert!(m.steady.request.is_some());
            assert_eq!(m.take_target(), Some(40.0));
            pos.offset[1] = if disturbed { 20.0 } else { 40.0 };
            m.poll_frame_at(2.0, pos);
            assert_eq!(m.steady.request.is_some(), !disturbed);
            m.take_target();
            pos.offset[1] = if disturbed { 60.0 } else { 80.0 };
            let mut result = m.poll_frame_at(3.0, pos);
            if disturbed {
                assert!(m.steady.request.is_none());
                m.take_target();
                pos.offset[1] = 80.0;
                result = m.poll_frame_at(4.0, pos);
            }
            assert!(m.steady.request.is_none());
            assert_eq!(result[0]["steady_120hz_held"], !disturbed);
        }
        let mut unsupported = Measure::new(true);
        unsupported.steady.begin(|| None);
        let mut pos = ScrollPos::default();
        pos.max = [0.0, 80.0];
        pos.viewport = [300.0, 200.0];
        unsupported.ready_at(0.0);
        unsupported.poll_frame_at(1.0, pos);
        assert_eq!(unsupported.take_target(), Some(40.0));
        pos.offset[1] = 40.0;
        unsupported.poll_frame_at(2.0, pos);
        assert_eq!(unsupported.take_target(), Some(80.0));
        pos.offset[1] = 80.0;
        let result = unsupported.poll_frame_at(3.0, pos);
        assert!(unsupported.steady.request.is_none());
        assert_eq!(result[0]["steady_120hz_held"], false);
    }

    #[test]
    fn phone_cpu_milestones_report_elapsed_or_unknown_and_view_only_once() {
        let mut m = Measure::new(false);
        m.cpu_start = Some(1_000_000);
        assert_eq!(
            m.milestone_at("load_end", Some(3_500_000)),
            json!({"event": "cpu_first_draw", "stage": "load_end", "cpu_ms": 2.5})
        );
        assert_eq!(
            m.view_start_at(Some(4_000_000)),
            Some(json!({"event": "cpu_first_draw", "stage": "view_start", "cpu_ms": 3.0}))
        );
        assert_eq!(m.view_start_at(Some(5_000_000)), None);
        assert_eq!(
            m.milestone_at("view_end", None),
            json!({"event": "cpu_first_draw", "stage": "view_end", "cpu_ms": null})
        );
        assert_eq!(
            m.milestone_at("view_end", Some(999_999))["cpu_ms"],
            Value::Null
        );
        assert_eq!(
            m.ready_with_cpu_at(42.0, Some(7_000_000)),
            vec![
                json!({"event": "cpu_first_draw", "stage": "ready", "cpu_ms": 6.0}),
                json!({"event": "first_draw", "ms": 42.0, "signal": "ui_frame_poll"}),
            ]
        );
        m.cpu_start = None;
        assert_eq!(
            m.milestone_at("load_end", Some(3_000_000))["cpu_ms"],
            Value::Null
        );
    }

    #[test]
    fn phone_cpu_scroll_record_includes_repeated_polls_missing_clock_and_disturbance() {
        let mut m = Measure::new(true);
        let mut pos = ScrollPos::default();
        pos.max = [0.0, 140.0];
        pos.viewport = [300.0, 200.0];
        m.ready_at(1.0);
        assert!(
            m.poll_frame_with_trace_at(10.0, pos, Some(1_000_000), Some(1000.0))
                .is_empty()
        );
        assert_eq!(m.take_target(), Some(40.0));
        assert!(
            m.poll_frame_with_trace_at(20.0, pos, Some(2_000_000), Some(1010.0))
                .is_empty()
        );
        assert_eq!(m.take_target(), Some(40.0));
        pos.offset[1] = 40.0;
        assert!(
            m.poll_frame_with_trace_at(30.0, pos, Some(4_500_000), Some(1020.0))
                .is_empty()
        );
        assert_eq!(m.take_target(), Some(80.0));
        pos.offset[1] = 60.0;
        assert!(
            m.poll_frame_with_trace_at(40.0, pos, None, Some(1030.0))
                .is_empty()
        );
        assert_eq!(m.take_target(), Some(100.0));
        pos.offset[1] = 100.0;
        assert!(
            m.poll_frame_with_trace_at(50.0, pos, Some(9_000_000), Some(1040.0))
                .is_empty()
        );
        assert_eq!(m.take_target(), Some(140.0));
        pos.offset[1] = 140.0;
        let records = m.poll_frame_with_trace_at(60.0, pos, Some(10_000_000), Some(1050.0));
        assert_eq!(
            records,
            vec![
                json!({"event": "scroll", "signal": "ui_frame_poll", "disturbed": true, "steady_120hz_held": false,
                "intervals": [{"ms": 20.0, "offset": 40.0}, {"ms": 10.0, "offset": 100.0}, {"ms": 10.0, "offset": 140.0}]}),
                json!({"event": "cpu_scroll", "disturbed": true, "steps": [
                    {"offset": 40.0, "cpu_ms": 3.5}, {"offset": 60.0, "cpu_ms": null},
                    {"offset": 100.0, "cpu_ms": null}, {"offset": 140.0, "cpu_ms": 1.0}
                ]}),
                json!({"event": "trace_scroll", "disturbed": true, "anchors": [
                    {"offset": 0.0, "elapsed_ms": 10.0, "unix_ms": 1000.0},
                    {"offset": 40.0, "elapsed_ms": 30.0, "unix_ms": 1020.0},
                    {"offset": 60.0, "elapsed_ms": 40.0, "unix_ms": 1030.0},
                    {"offset": 100.0, "elapsed_ms": 50.0, "unix_ms": 1040.0},
                    {"offset": 140.0, "elapsed_ms": 60.0, "unix_ms": 1050.0}
                ]}),
            ]
        );
        assert!(
            m.poll_frame_with_trace_at(70.0, pos, Some(11_000_000), Some(1060.0))
                .is_empty()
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
        m.poll_frame_with_trace_at(10.0, pos, Some(1_000_000), Some(1_000.0));
        assert_eq!(m.take_target(), Some(40.0));
        m.poll_frame_with_trace_at(20.0, pos, Some(2_000_000), Some(1_010.0));
        assert_eq!(m.take_target(), Some(40.0));
        pos.offset[1] = 40.0;
        m.poll_frame_with_trace_at(30.0, pos, Some(4_500_000), Some(1_020.0));
        assert_eq!(m.take_target(), Some(80.0));
        pos.offset[1] = 80.0;
        assert_eq!(
            m.poll_frame_with_trace_at(46.0, pos, Some(5_500_000), None),
            vec![
                json!({"event": "scroll", "signal": "ui_frame_poll", "disturbed": false, "steady_120hz_held": true,
                    "intervals": [{"ms": 20.0, "offset": 40.0}, {"ms": 16.0, "offset": 80.0}]}),
                json!({"event": "cpu_scroll", "disturbed": false, "steps": [
                    {"offset": 40.0, "cpu_ms": 3.5}, {"offset": 80.0, "cpu_ms": 1.0}
                ]}),
                json!({"event": "trace_scroll", "disturbed": false, "anchors": [
                    {"offset": 0.0, "elapsed_ms": 10.0, "unix_ms": 1000.0},
                    {"offset": 40.0, "elapsed_ms": 30.0, "unix_ms": 1020.0},
                    {"offset": 80.0, "elapsed_ms": 46.0, "unix_ms": null}
                ]}),
            ]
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
            "disturbed": true, "steady_120hz_held": false, "intervals": [{"ms": 20.0, "offset": 40.0},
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
