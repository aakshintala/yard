//! The iPhone's photo library: PhotosUI's `PHPickerViewController`, for one image or for photos
//! to attach, and UIKit's `UIDocumentPickerViewController` for files to attach, reached through
//! the Objective-C runtime. A PNG or WebP comes as it is; any other photo, HEIC among them, comes
//! through the platform's own conversion to JPEG.

use std::cell::{Cell, RefCell};
use std::sync::{Mutex, OnceLock};

use block2::{Block, RcBlock};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, AnyProtocol, ClassBuilder, NSObject, Sel};
use objc2::{ClassType, msg_send, sel};
use objc2_foundation::{NSError, NSString, NSURL};
use rune::AppHandle;

use super::{From, Picked, PickedFiles};

#[link(name = "PhotosUI", kind = "framework")]
unsafe extern "C" {}

/// What runs with the answer, on any thread.
type Done = Box<dyn FnOnce(Picked) + Send>;

/// What runs with the files picked, on any thread.
type FilesDone = Box<dyn FnOnce(PickedFiles) + Send>;

thread_local! {
    /// How many files the Files picker that is up may give: it cannot be limited, so what it
    /// gave is counted before any is read.
    static DOCUMENTS_MOST: Cell<usize> = const { Cell::new(0) };
    /// The files pickers' delegate while one is up, and what runs with the answer.
    static FILES: RefCell<Option<(Retained<AnyObject>, FilesDone)>> = const { RefCell::new(None) };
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

/// Opens the photo library for up to `most` photos, or the Files picker for any number of
/// files; `done` lands the answer through `handle`.
pub fn pick_files<S: 'static>(
    handle: AppHandle<S>,
    from: From,
    most: usize,
    done: impl FnOnce(&mut S, PickedFiles, &mut rune::Tx) + Send + 'static,
) {
    let finish: FilesDone = Box::new(move |picked| handle.update(move |s, tx| done(s, picked, tx)));
    // SAFETY: as in `pick`; the document picker's selectors are UIKit's.
    let shown = unsafe {
        match from {
            From::Photos => present_photos(finish, most),
            From::Files => present_documents(finish, most),
        }
    };
    if let Err(finish) = shown {
        finish(Err("The picker could not open".into()));
    }
}

unsafe fn present_photos(finish: FilesDone, most: usize) -> Result<(), FilesDone> {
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
        let _: () = msg_send![&*config, setSelectionLimit: most as isize];
        let filter: Option<Retained<AnyObject>> = msg_send![filter_class, imagesFilter];
        let _: () = msg_send![&*config, setFilter: filter.as_deref()];
        let alloc: Allocated<AnyObject> = msg_send![picker_class, alloc];
        let picker: Option<Retained<AnyObject>> = msg_send![alloc, initWithConfiguration: &*config];
        let Some(picker) = picker else {
            return Err(finish);
        };
        let delegate: Retained<AnyObject> = msg_send![photos_class(), new];
        let _: () = msg_send![&*picker, setDelegate: &*delegate];
        FILES.with(|p| *p.borrow_mut() = Some((delegate, finish)));
        let _: () = msg_send![
            &*top,
            presentViewController: &*picker,
            animated: true,
            completion: None::<&Block<dyn Fn()>>
        ];
    }
    Ok(())
}

unsafe fn present_documents(finish: FilesDone, most: usize) -> Result<(), FilesDone> {
    let Some(top) = (unsafe { top_controller() }) else {
        return Err(finish);
    };
    let Some(class) = AnyClass::get(c"UIDocumentPickerViewController") else {
        return Err(finish);
    };
    unsafe {
        let item = NSString::from_str("public.item");
        let types = objc2_foundation::NSArray::from_retained_slice(&[item]);
        let alloc: Allocated<AnyObject> = msg_send![class, alloc];
        // `UIDocumentPickerModeImport`: the picker copies each file where the app can read it.
        let picker: Option<Retained<AnyObject>> =
            msg_send![alloc, initWithDocumentTypes: &*types, inMode: 0isize];
        let Some(picker) = picker else {
            return Err(finish);
        };
        let _: () = msg_send![&*picker, setAllowsMultipleSelection: true];
        let delegate: Retained<AnyObject> = msg_send![documents_class(), new];
        let _: () = msg_send![&*picker, setDelegate: &*delegate];
        DOCUMENTS_MOST.with(|m| m.set(most));
        FILES.with(|p| *p.borrow_mut() = Some((delegate, finish)));
        let _: () = msg_send![
            &*top,
            presentViewController: &*picker,
            animated: true,
            completion: None::<&Block<dyn Fn()>>
        ];
    }
    Ok(())
}

/// Answers `picker:didFinishPicking:` for photos to attach.
fn photos_class() -> &'static AnyClass {
    static CLASS: OnceLock<&'static AnyClass> = OnceLock::new();
    CLASS.get_or_init(|| {
        let mut builder = ClassBuilder::new(c"YardPhotosPickerDelegate", NSObject::class())
            .expect("the class is defined once");
        if let Some(protocol) = AnyProtocol::get(c"PHPickerViewControllerDelegate") {
            builder.add_protocol(protocol);
        }
        // SAFETY: the signature is the protocol's: the picker and an array of results.
        unsafe {
            builder.add_method(
                sel!(picker:didFinishPicking:),
                photos_picked as unsafe extern "C-unwind" fn(_, _, _, _),
            );
        }
        builder.register()
    })
}

/// Answers the document picker's pick and cancel.
fn documents_class() -> &'static AnyClass {
    static CLASS: OnceLock<&'static AnyClass> = OnceLock::new();
    CLASS.get_or_init(|| {
        let mut builder = ClassBuilder::new(c"YardDocumentPickerDelegate", NSObject::class())
            .expect("the class is defined once");
        if let Some(protocol) = AnyProtocol::get(c"UIDocumentPickerDelegate") {
            builder.add_protocol(protocol);
        }
        // SAFETY: the signatures are the protocol's.
        unsafe {
            builder.add_method(
                sel!(documentPicker:didPickDocumentsAtURLs:),
                documents_picked as unsafe extern "C-unwind" fn(_, _, _, _),
            );
            builder.add_method(
                sel!(documentPickerWasCancelled:),
                documents_cancelled as unsafe extern "C-unwind" fn(_, _, _),
            );
        }
        builder.register()
    })
}

unsafe extern "C-unwind" fn documents_picked(
    _this: &NSObject,
    _sel: Sel,
    _picker: *mut AnyObject,
    urls: *mut AnyObject,
) {
    let Some((_delegate, done)) = FILES.with(|p| p.borrow_mut().take()) else {
        return;
    };
    let mut paths = Vec::new();
    unsafe {
        if let Some(urls) = urls.as_ref() {
            let n: usize = msg_send![urls, count];
            for i in 0..n {
                let url: Retained<NSURL> = msg_send![urls, objectAtIndex: i];
                if let Some(p) = url.path() {
                    paths.push(std::path::PathBuf::from(p.to_string()));
                }
            }
        }
    }
    done(super::read_within(&paths, DOCUMENTS_MOST.with(Cell::get)));
}

unsafe extern "C-unwind" fn documents_cancelled(
    _this: &NSObject,
    _sel: Sel,
    _picker: *mut AnyObject,
) {
    if let Some((_delegate, done)) = FILES.with(|p| p.borrow_mut().take()) {
        done(Ok(Vec::new()));
    }
}

/// The photos picked, each read off the main thread as the library hands it over; `done` runs
/// once the last has come.
unsafe extern "C-unwind" fn photos_picked(
    _this: &NSObject,
    _sel: Sel,
    picker: *mut AnyObject,
    results: *mut AnyObject,
) {
    let Some((_delegate, done)) = FILES.with(|p| p.borrow_mut().take()) else {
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
        let n: usize = match results.as_ref() {
            Some(results) => msg_send![results, count],
            None => 0,
        };
        if n == 0 {
            return done(Ok(Vec::new()));
        }
        type Got = Vec<Option<Result<(String, Vec<u8>), String>>>;
        let got: std::sync::Arc<Mutex<(Got, Option<FilesDone>)>> =
            std::sync::Arc::new(Mutex::new(((0..n).map(|_| None).collect(), Some(done))));
        let results = &*results;
        for i in 0..n {
            let item: Retained<AnyObject> = msg_send![results, objectAtIndex: i];
            let provider: Option<Retained<AnyObject>> = msg_send![&*item, itemProvider];
            let got = std::sync::Arc::clone(&got);
            let land = move |one: Result<(String, Vec<u8>), String>| {
                let Ok(mut g) = got.lock() else {
                    return;
                };
                g.0[i] = Some(one);
                if g.0.iter().all(Option::is_some)
                    && let Some(done) = g.1.take()
                {
                    let all = std::mem::take(&mut g.0).into_iter().flatten().collect();
                    drop(g);
                    done(all);
                }
            };
            let Some(provider) = provider else {
                land(Err("That photo could not be read".into()));
                continue;
            };
            let has = |uti: &str| -> bool {
                let uti = NSString::from_str(uti);
                msg_send![&*provider, hasItemConformingToTypeIdentifier: &*uti]
            };
            let (uti, ext) = if has("public.png") {
                ("public.png", "png")
            } else if has("org.webmproject.webp") {
                ("org.webmproject.webp", "webp")
            } else {
                ("public.jpeg", "jpg")
            };
            let suggested: Option<Retained<NSString>> = msg_send![&*provider, suggestedName];
            let name = format!(
                "{}.{ext}",
                suggested.map_or_else(|| format!("photo-{}", i + 1), |s| s.to_string())
            );
            let slot = Mutex::new(Some(land));
            let block = RcBlock::new(move |url: *mut NSURL, _error: *mut NSError| {
                let Some(land) = slot.lock().ok().and_then(|mut s| s.take()) else {
                    return;
                };
                let path = url.as_ref().and_then(|u| u.path());
                land(match path {
                    Some(path) => std::fs::read(path.to_string())
                        .map(|bytes| (name.clone(), bytes))
                        .map_err(|e| format!("That photo could not be read: {e}")),
                    None => Err("That photo could not be read".into()),
                });
            });
            let uti = NSString::from_str(uti);
            let _: Option<Retained<AnyObject>> = msg_send![
                &*provider,
                loadFileRepresentationForTypeIdentifier: &*uti,
                completionHandler: &*block
            ];
        }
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
