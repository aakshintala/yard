//! Apple's own daily reports on the app, from MetricKit's `MXMetricManager`, reached through the
//! Objective-C runtime. Only the figures of [`Report`] are read, through the framework's typed
//! properties, never its JSON, whose form Apple does not document. What is kept of a report, and
//! which ones count, is `crate::speed` (app.md, "Daily speed figures").
//!
//! The system delivers reports on iOS 13 and later and macOS 26 and later; subscribing on an
//! earlier Mac is harmless and brings none.

use std::sync::OnceLock;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, AnyProtocol, ClassBuilder, NSObject, Sel};
use objc2::{ClassType, msg_send, sel};
use objc2_foundation::NSArray;

use crate::speed::Report;

#[link(name = "MetricKit", kind = "framework")]
unsafe extern "C" {}

type Deliver = Box<dyn Fn(Vec<Report>) + Send + Sync>;

/// Where reports go: set once, before the subscriber exists.
static DELIVER: OnceLock<Deliver> = OnceLock::new();

/// Asks for reports for as long as the process runs. `deliver` is called on a background queue.
pub(super) fn subscribe(deliver: Deliver) {
    let Some(class) = AnyClass::get(c"MXMetricManager") else {
        return;
    };
    if DELIVER.set(deliver).is_err() {
        return;
    }
    // SAFETY: the selectors and types are the framework's. The subscriber is never freed, so the
    // manager may hold it however it likes.
    unsafe {
        let manager: Option<Retained<AnyObject>> = msg_send![class, sharedManager];
        let Some(manager) = manager else { return };
        let subscriber: Retained<AnyObject> = msg_send![subscriber_class(), new];
        let _: () = msg_send![&*manager, addSubscriber: &*subscriber];
        std::mem::forget(subscriber);
    }
}

/// A class of our own that takes the metric reports. The protocol's diagnostic reports, which
/// hold call stacks, are optional and not taken.
fn subscriber_class() -> &'static AnyClass {
    static CLASS: OnceLock<&'static AnyClass> = OnceLock::new();
    CLASS.get_or_init(|| {
        let mut builder = ClassBuilder::new(c"YardMetricSubscriber", NSObject::class())
            .expect("the class is defined once");
        if let Some(protocol) = AnyProtocol::get(c"MXMetricManagerSubscriber") {
            builder.add_protocol(protocol);
        }
        // SAFETY: the signature is the protocol's.
        unsafe {
            builder.add_method(
                sel!(didReceiveMetricPayloads:),
                received as unsafe extern "C-unwind" fn(_, _, _),
            );
        }
        builder.register()
    })
}

unsafe extern "C-unwind" fn received(
    _this: &NSObject,
    _sel: Sel,
    payloads: *mut NSArray<AnyObject>,
) {
    // SAFETY: the system passes an array of `MXMetricPayload`, alive for the call.
    let reports = unsafe {
        let Some(payloads) = payloads.as_ref() else {
            return;
        };
        payloads.to_vec().iter().map(|p| report(p)).collect()
    };
    if let Some(deliver) = DELIVER.get() {
        deliver(reports);
    }
}

/// One `MXMetricPayload`. A group the system did not report is left out.
unsafe fn report(payload: &AnyObject) -> Report {
    unsafe {
        let begin: Option<Retained<AnyObject>> = msg_send![payload, timeStampBegin];
        let end: Option<Retained<AnyObject>> = msg_send![payload, timeStampEnd];
        let cpu: Option<Retained<AnyObject>> = msg_send![payload, cpuMetrics];
        let memory: Option<Retained<AnyObject>> = msg_send![payload, memoryMetrics];
        let animation: Option<Retained<AnyObject>> = msg_send![payload, animationMetrics];
        let launch: Option<Retained<AnyObject>> = msg_send![payload, applicationLaunchMetrics];
        let hang: Option<Retained<AnyObject>> =
            msg_send![payload, applicationResponsivenessMetrics];
        Report {
            begin: millis(begin),
            end: millis(end),
            cpu_ms: cpu.and_then(|m| {
                let time: Option<Retained<AnyObject>> = msg_send![&*m, cumulativeCPUTime];
                milliseconds(&*time?)
            }),
            peak_bytes: memory.and_then(|m| {
                let peak: Option<Retained<AnyObject>> = msg_send![&*m, peakMemoryUsage];
                let class = AnyClass::get(c"NSUnitInformationStorage")?;
                let bytes: Option<Retained<AnyObject>> = msg_send![class, bytes];
                converted(&*peak?, &*bytes?)
            }),
            hitch_ratio: animation.and_then(|m| {
                // From iOS and macOS 26 only.
                let has: bool = msg_send![&*m, respondsToSelector: sel!(hitchTimeRatio)];
                if !has {
                    return None;
                }
                let ratio: Option<Retained<AnyObject>> = msg_send![&*m, hitchTimeRatio];
                Some(msg_send![&*ratio?, doubleValue])
            }),
            launches: launch.map_or_else(Vec::new, |m| {
                buckets(msg_send![&*m, histogrammedTimeToFirstDraw])
            }),
            hangs: hang.map_or_else(Vec::new, |m| {
                buckets(msg_send![&*m, histogrammedApplicationHangTime])
            }),
        }
    }
}

/// An `NSDate` in milliseconds since 1970.
unsafe fn millis(date: Option<Retained<AnyObject>>) -> i64 {
    date.map_or(0, |d| {
        let seconds: f64 = unsafe { msg_send![&*d, timeIntervalSince1970] };
        (seconds * 1000.0).round() as i64
    })
}

/// An `NSMeasurement` in `unit`, or nothing when it is of another kind: converting that raises.
unsafe fn converted(measurement: &AnyObject, unit: &AnyObject) -> Option<f64> {
    unsafe {
        let can: bool = msg_send![measurement, canBeConvertedToUnit: unit];
        if !can {
            return None;
        }
        let made: Option<Retained<AnyObject>> =
            msg_send![measurement, measurementByConvertingToUnit: unit];
        Some(msg_send![&*made?, doubleValue])
    }
}

unsafe fn milliseconds(measurement: &AnyObject) -> Option<f64> {
    unsafe {
        let class = AnyClass::get(c"NSUnitDuration")?;
        let unit: Option<Retained<AnyObject>> = msg_send![class, milliseconds];
        converted(measurement, &*unit?)
    }
}

/// Each bucket of an `MXHistogram` of durations: where it starts, in milliseconds, and its count.
unsafe fn buckets(histogram: Option<Retained<AnyObject>>) -> Vec<(f64, u64)> {
    let mut found = Vec::new();
    unsafe {
        let all: Option<Retained<AnyObject>> =
            histogram.and_then(|h| msg_send![&*h, bucketEnumerator]);
        let Some(all) = all else { return found };
        loop {
            let next: Option<Retained<AnyObject>> = msg_send![&*all, nextObject];
            let Some(bucket) = next else { return found };
            let start: Option<Retained<AnyObject>> = msg_send![&*bucket, bucketStart];
            let count: usize = msg_send![&*bucket, bucketCount];
            if let Some(start) = start.and_then(|s| milliseconds(&s)) {
                found.push((start, count as u64));
            }
        }
    }
}
