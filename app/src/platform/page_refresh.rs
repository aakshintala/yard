//! An inspection-only iPhone display-link request. It asks for 120 Hz; it does not prove that
//! the display actually refreshed at that rate. Construct and drop on the main thread.

use std::sync::OnceLock;

use objc2::encode::{Encode, Encoding};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, ClassBuilder, NSObject, Sel};
use objc2::{ClassType, msg_send, sel};

#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {}

#[link(name = "Foundation", kind = "framework")]
unsafe extern "C" {
    static NSRunLoopCommonModes: *const AnyObject;
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FrameRateRange {
    minimum: f32,
    maximum: f32,
    preferred: f32,
}

// SAFETY: CAFrameRateRange is a C struct of these three floats, in this order.
unsafe impl Encode for FrameRateRange {
    const ENCODING: Encoding = Encoding::Struct(
        "CAFrameRateRange",
        &[f32::ENCODING, f32::ENCODING, f32::ENCODING],
    );
}

pub(crate) struct Request(Retained<AnyObject>);

impl Request {
    pub(crate) fn start() -> Option<Self> {
        let screen_class = AnyClass::get(c"UIScreen")?;
        let link_class = AnyClass::get(c"CADisplayLink")?;
        let loop_class = AnyClass::get(c"NSRunLoop")?;
        // SAFETY: these UIKit and QuartzCore selectors and their types are Apple's APIs. This
        // function runs in the viewer's UI poll on the main thread. The target is retained by the
        // display link, and the link is retained here until invalidated.
        unsafe {
            let screen: Option<Retained<AnyObject>> = msg_send![screen_class, mainScreen];
            let screen = screen?;
            let maximum: isize = msg_send![&*screen, maximumFramesPerSecond];
            if maximum < 120 {
                return None;
            }
            let target: Retained<AnyObject> = msg_send![target_class(), new];
            let link: Option<Retained<AnyObject>> =
                msg_send![link_class, displayLinkWithTarget: &*target, selector: sel!(tick:)];
            let link = link?;
            let supports: bool =
                msg_send![&*link, respondsToSelector: sel!(setPreferredFrameRateRange:)];
            if !supports {
                return None;
            }
            let range = FrameRateRange {
                minimum: 120.0,
                maximum: 120.0,
                preferred: 120.0,
            };
            let _: () = msg_send![&*link, setPreferredFrameRateRange: range];
            let run_loop: Option<Retained<AnyObject>> = msg_send![loop_class, mainRunLoop];
            let run_loop = run_loop?;
            let _: () = msg_send![&*link, addToRunLoop: &*run_loop, forMode: NSRunLoopCommonModes];
            Some(Self(link))
        }
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        // SAFETY: the retained display link is valid and is dropped on the UI thread.
        unsafe {
            let _: () = msg_send![&*self.0, invalidate];
        }
    }
}

fn target_class() -> &'static AnyClass {
    static CLASS: OnceLock<&'static AnyClass> = OnceLock::new();
    CLASS.get_or_init(|| {
        let mut builder = ClassBuilder::new(c"YardPageDisplayLinkTarget", NSObject::class())
            .expect("the class is defined once");
        // SAFETY: CADisplayLink calls this selector with itself as the sole argument.
        unsafe {
            builder.add_method(sel!(tick:), tick as unsafe extern "C-unwind" fn(_, _, _));
        }
        builder.register()
    })
}

unsafe extern "C-unwind" fn tick(_this: &NSObject, _sel: Sel, _link: &AnyObject) {}
