//! The iPhone's photo library: PhotosUI's `PHPickerViewController`, for one image, reached
//! through the Objective-C runtime. A PNG or WebP comes as it is; any other photo, HEIC among
//! them, comes through the platform's own conversion to JPEG.

use std::cell::RefCell;
use std::sync::{Mutex, OnceLock};

use block2::{Block, RcBlock};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, AnyProtocol, ClassBuilder, NSObject, Sel};
use objc2::{ClassType, msg_send, sel};
use objc2_foundation::{NSError, NSString, NSURL};
use rune::AppHandle;

use super::Picked;

#[link(name = "PhotosUI", kind = "framework")]
unsafe extern "C" {}

/// What runs with the answer, on any thread.
type Done = Box<dyn FnOnce(Picked) + Send>;

thread_local! {
    /// The picker's delegate, held while the picker is up (the picker holds it weakly), and
    /// what runs with the answer. The main thread's only.
    static PENDING: RefCell<Option<(Retained<AnyObject>, Done)>> = const { RefCell::new(None) };
}

/// Opens the photo library over the app; `done` lands the answer through `handle`.
pub fn pick<S: 'static>(handle: AppHandle<S>, done: fn(&mut S, Picked)) {
    let finish: Done = Box::new(move |picked| handle.update(move |s, _| done(s, picked)));
    // SAFETY: called on the main thread from a press; every class and selector is PhotosUI's
    // or UIKit's, with the types their headers give.
    if let Err(finish) = unsafe { present(finish) } {
        finish(Err("The photo library could not open".into()));
    }
}

unsafe fn present(finish: Done) -> Result<(), Done> {
    let Some(top) = (unsafe { top_controller() }) else {
        return Err(finish);
    };
    let (Some(config_class), Some(filter_class), Some(picker_class)) = (
        AnyClass::get(c"PHPickerConfiguration"),
        AnyClass::get(c"PHPickerFilter"),
        AnyClass::get(c"PHPickerViewController"),
    ) else {
        return Err(finish);
    };
    unsafe {
        let config: Retained<AnyObject> = msg_send![config_class, new];
        let _: () = msg_send![&*config, setSelectionLimit: 1isize];
        let filter: Option<Retained<AnyObject>> = msg_send![filter_class, imagesFilter];
        let _: () = msg_send![&*config, setFilter: filter.as_deref()];
        let alloc: Allocated<AnyObject> = msg_send![picker_class, alloc];
        let picker: Option<Retained<AnyObject>> = msg_send![alloc, initWithConfiguration: &*config];
        let Some(picker) = picker else {
            return Err(finish);
        };
        let delegate: Retained<AnyObject> = msg_send![delegate_class(), new];
        let _: () = msg_send![&*picker, setDelegate: &*delegate];
        PENDING.with(|p| *p.borrow_mut() = Some((delegate, finish)));
        let _: () = msg_send![
            &*top,
            presentViewController: &*picker,
            animated: true,
            completion: None::<&Block<dyn Fn()>>
        ];
    }
    Ok(())
}

/// The view controller drawn on top: the key window's root, or what it has presented.
unsafe fn top_controller() -> Option<Retained<AnyObject>> {
    unsafe {
        let app: Option<Retained<AnyObject>> =
            msg_send![AnyClass::get(c"UIApplication")?, sharedApplication];
        let window: Option<Retained<AnyObject>> = msg_send![&*app?, keyWindow];
        let mut top: Retained<AnyObject> = {
            let root: Option<Retained<AnyObject>> = msg_send![&*window?, rootViewController];
            root?
        };
        loop {
            let next: Option<Retained<AnyObject>> = msg_send![&*top, presentedViewController];
            match next {
                Some(n) => top = n,
                None => return Some(top),
            }
        }
    }
}

/// A class of our own that answers `picker:didFinishPicking:`.
fn delegate_class() -> &'static AnyClass {
    static CLASS: OnceLock<&'static AnyClass> = OnceLock::new();
    CLASS.get_or_init(|| {
        let mut builder = ClassBuilder::new(c"YardPicturePickerDelegate", NSObject::class())
            .expect("the class is defined once");
        if let Some(protocol) = AnyProtocol::get(c"PHPickerViewControllerDelegate") {
            builder.add_protocol(protocol);
        }
        // SAFETY: the signature is the protocol's: the picker and an array of results.
        unsafe {
            builder.add_method(
                sel!(picker:didFinishPicking:),
                finished as unsafe extern "C-unwind" fn(_, _, _, _),
            );
        }
        builder.register()
    })
}

unsafe extern "C-unwind" fn finished(
    _this: &NSObject,
    _sel: Sel,
    picker: *mut AnyObject,
    results: *mut AnyObject,
) {
    let Some((_delegate, done)) = PENDING.with(|p| p.borrow_mut().take()) else {
        return;
    };
    unsafe {
        if let Some(picker) = picker.as_ref() {
            let _: () = msg_send![
                picker,
                dismissViewControllerAnimated: true,
                completion: None::<&Block<dyn Fn()>>
            ];
        }
        let first: Option<Retained<AnyObject>> = match results.as_ref() {
            Some(results) => msg_send![results, firstObject],
            None => None,
        };
        let Some(first) = first else {
            return done(Ok(None));
        };
        let provider: Option<Retained<AnyObject>> = msg_send![&*first, itemProvider];
        let Some(provider) = provider else {
            return done(Err("That photo could not be read".into()));
        };
        let has = |uti: &str| -> bool {
            let uti = NSString::from_str(uti);
            msg_send![&*provider, hasItemConformingToTypeIdentifier: &*uti]
        };
        let uti = if has("public.png") {
            "public.png"
        } else if has("org.webmproject.webp") {
            "org.webmproject.webp"
        } else {
            "public.jpeg"
        };
        // The file lasts only until the handler returns: it is read there, off the main thread.
        let slot = Mutex::new(Some(done));
        let block = RcBlock::new(move |url: *mut NSURL, error: *mut NSError| {
            let Some(done) = slot.lock().ok().and_then(|mut s| s.take()) else {
                return;
            };
            let path = url.as_ref().and_then(|u| u.path());
            let picked = match path {
                Some(path) => std::fs::read(path.to_string())
                    .map(Some)
                    .map_err(|e| format!("That photo could not be read: {e}")),
                None => Err(match error.as_ref() {
                    Some(e) => {
                        format!("That photo could not be read: {}", e.localizedDescription())
                    }
                    None => "That photo could not be read".into(),
                }),
            };
            done(picked);
        });
        let uti = NSString::from_str(uti);
        let _: Option<Retained<AnyObject>> = msg_send![
            &*provider,
            loadFileRepresentationForTypeIdentifier: &*uti,
            completionHandler: &*block
        ];
    }
}
