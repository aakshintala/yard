//! The device's passkey on the Mac and the iPhone: AuthenticationServices'
//! `ASAuthorizationPlatformPublicKeyCredentialProvider`, reached through the Objective-C runtime.
//! The device lets the app use a passkey for the console's host only when that host's
//! `apple-app-site-association` names the app (app.md, Sign-in). The same prompt signs in and
//! makes a new passkey from a one-time code (app.md, Enrol with a code).

use std::cell::RefCell;
use std::sync::{Mutex, OnceLock, mpsc};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, AnyProtocol, ClassBuilder, NSObject, Sel};
use objc2::{ClassType, msg_send, sel};
use objc2_foundation::{NSArray, NSData, NSError, NSString};
use rune::AppHandle;
use serde_json::{Value, json};

use super::{Passkey, PasskeyError};

#[link(name = "AuthenticationServices", kind = "framework")]
unsafe extern "C" {
    static ASAuthorizationPublicKeyCredentialUserVerificationPreferenceRequired: &'static NSString;
}

/// `ASAuthorizationErrorCanceled`: the owner closed the prompt.
const CANCELED: isize = 1001;

type Answer = mpsc::Sender<Result<Value, PasskeyError>>;
type OnMain = Box<dyn Fn(Box<dyn FnOnce() + Send>) + Send>;
/// The controller, its delegate, and where the answer goes.
type Pending = (Retained<AnyObject>, Retained<AnyObject>, Answer);

thread_local! {
    /// The controller and its delegate, held while the prompt is up (the controller holds its
    /// delegate weakly), and where the answer goes. The main thread's only.
    static PENDING: RefCell<Option<Pending>> =
        const { RefCell::new(None) };
}

/// This device's passkey, asked for on the UI thread.
pub(crate) struct Device(Mutex<OnMain>);

impl Device {
    pub(crate) fn new<S: 'static>(handle: AppHandle<S>) -> Device {
        Device(Mutex::new(Box::new(move |f| {
            handle.update(move |_, _| f())
        })))
    }
}

/// What the prompt is asked for: an assertion over a challenge, or a new passkey.
enum Ask {
    Get {
        challenge: Vec<u8>,
        allowed: Vec<Vec<u8>>,
    },
    Create {
        challenge: Vec<u8>,
        name: String,
        user: Vec<u8>,
    },
}

/// A base64url field of `options`, decoded.
fn bytes_of(value: &Value) -> Option<Vec<u8>> {
    value
        .as_str()
        .and_then(|c| URL_SAFE_NO_PAD.decode(c.trim_end_matches('=')).ok())
}

impl Device {
    /// Puts the prompt up for `ask` on the UI thread and waits for the owner's answer.
    fn ask(&self, rp: String, ask: Ask) -> Result<Value, PasskeyError> {
        let (tx, rx) = mpsc::channel();
        (self.0.lock().unwrap())(Box::new(move || {
            // SAFETY: on the main thread; every class and selector is AuthenticationServices',
            // with the types its headers give.
            if let Err(tx) = unsafe { perform(&rp, &ask, tx) } {
                let _ = tx.send(Err(PasskeyError::Failed(
                    "the passkey prompt could not open".into(),
                )));
            }
        }));
        rx.recv().unwrap_or_else(|_| {
            Err(PasskeyError::Failed(
                "the passkey prompt closed with no answer".into(),
            ))
        })
    }
}

impl Passkey for Device {
    fn get(&self, options: &Value) -> Result<Value, PasskeyError> {
        let failed = |why: &str| PasskeyError::Failed(why.into());
        let rp = options["rpId"]
            .as_str()
            .ok_or_else(|| failed("Yard sent no relying party"))?
            .to_owned();
        let challenge =
            bytes_of(&options["challenge"]).ok_or_else(|| failed("Yard sent no challenge"))?;
        let allowed: Vec<Vec<u8>> = options["allowCredentials"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| bytes_of(&c["id"]))
            .collect();
        self.ask(rp, Ask::Get { challenge, allowed })
    }

    fn create(&self, options: &Value) -> Result<Value, PasskeyError> {
        let failed = |why: &str| PasskeyError::Failed(why.into());
        let rp = options["rp"]["id"]
            .as_str()
            .ok_or_else(|| failed("Yard sent no relying party"))?
            .to_owned();
        let challenge =
            bytes_of(&options["challenge"]).ok_or_else(|| failed("Yard sent no challenge"))?;
        let user = bytes_of(&options["user"]["id"]).ok_or_else(|| failed("Yard sent no user"))?;
        let name = options["user"]["name"]
            .as_str()
            .unwrap_or("Yard")
            .to_owned();
        self.ask(
            rp,
            Ask::Create {
                challenge,
                name,
                user,
            },
        )
    }
}

unsafe fn perform(rp: &str, ask: &Ask, tx: Answer) -> Result<(), Answer> {
    let (Some(provider_class), Some(descriptor_class), Some(controller_class)) = (
        AnyClass::get(c"ASAuthorizationPlatformPublicKeyCredentialProvider"),
        AnyClass::get(c"ASAuthorizationPlatformPublicKeyCredentialDescriptor"),
        AnyClass::get(c"ASAuthorizationController"),
    ) else {
        return Err(tx);
    };
    unsafe {
        let rp = NSString::from_str(rp);
        let alloc: Allocated<AnyObject> = msg_send![provider_class, alloc];
        let provider: Option<Retained<AnyObject>> =
            msg_send![alloc, initWithRelyingPartyIdentifier: &*rp];
        let Some(provider) = provider else {
            return Err(tx);
        };
        let request: Option<Retained<AnyObject>> = match ask {
            Ask::Get { challenge, .. } => {
                let challenge = NSData::with_bytes(challenge);
                msg_send![&*provider, createCredentialAssertionRequestWithChallenge: &*challenge]
            }
            Ask::Create {
                challenge,
                name,
                user,
            } => {
                let challenge = NSData::with_bytes(challenge);
                let name = NSString::from_str(name);
                let user = NSData::with_bytes(user);
                msg_send![
                    &*provider,
                    createCredentialRegistrationRequestWithChallenge: &*challenge,
                    name: &*name,
                    userID: &*user
                ]
            }
        };
        let Some(request) = request else {
            return Err(tx);
        };
        let required = ASAuthorizationPublicKeyCredentialUserVerificationPreferenceRequired;
        let _: () = msg_send![&*request, setUserVerificationPreference: required];
        let allowed: &[Vec<u8>] = match ask {
            Ask::Get { allowed, .. } => allowed,
            Ask::Create { .. } => &[],
        };
        let descriptors: Vec<Retained<AnyObject>> = allowed
            .iter()
            .filter_map(|id| {
                let id = NSData::with_bytes(id);
                let alloc: Allocated<AnyObject> = msg_send![descriptor_class, alloc];
                let made: Option<Retained<AnyObject>> =
                    msg_send![alloc, initWithCredentialID: &*id];
                made
            })
            .collect();
        if !descriptors.is_empty() {
            let list = NSArray::from_retained_slice(&descriptors);
            let _: () = msg_send![&*request, setAllowedCredentials: &*list];
        }
        let requests = NSArray::from_retained_slice(&[request]);
        let alloc: Allocated<AnyObject> = msg_send![controller_class, alloc];
        let controller: Option<Retained<AnyObject>> =
            msg_send![alloc, initWithAuthorizationRequests: &*requests];
        let Some(controller) = controller else {
            return Err(tx);
        };
        let delegate: Retained<AnyObject> = msg_send![delegate_class(), new];
        let _: () = msg_send![&*controller, setDelegate: &*delegate];
        let _: () = msg_send![&*controller, setPresentationContextProvider: &*delegate];
        // One prompt at a time: one still up is answered as failed.
        let before = PENDING.with(|p| p.borrow_mut().replace((controller.clone(), delegate, tx)));
        if let Some((_, _, tx)) = before {
            let _ = tx.send(Err(PasskeyError::Failed(
                "another passkey prompt started".into(),
            )));
        }
        let _: () = msg_send![&*controller, performRequests];
    }
    Ok(())
}

/// A class of our own that takes the controller's answer and gives it the window to show over.
fn delegate_class() -> &'static AnyClass {
    static CLASS: OnceLock<&'static AnyClass> = OnceLock::new();
    CLASS.get_or_init(|| {
        let mut builder = ClassBuilder::new(c"YardPasskeyDelegate", NSObject::class())
            .expect("the class is defined once");
        for name in [
            c"ASAuthorizationControllerDelegate",
            c"ASAuthorizationControllerPresentationContextProviding",
        ] {
            if let Some(protocol) = AnyProtocol::get(name) {
                builder.add_protocol(protocol);
            }
        }
        // SAFETY: each signature is the protocol's.
        unsafe {
            builder.add_method(
                sel!(authorizationController:didCompleteWithAuthorization:),
                completed as unsafe extern "C-unwind" fn(_, _, _, _),
            );
            builder.add_method(
                sel!(authorizationController:didCompleteWithError:),
                failed as unsafe extern "C-unwind" fn(_, _, _, _),
            );
            builder.add_method(
                sel!(presentationAnchorForAuthorizationController:),
                anchor as unsafe extern "C-unwind" fn(_, _, _) -> _,
            );
        }
        builder.register()
    })
}

fn answer(result: Result<Value, PasskeyError>) {
    if let Some((_, _, tx)) = PENDING.with(|p| p.borrow_mut().take()) {
        let _ = tx.send(result);
    }
}

unsafe extern "C-unwind" fn completed(
    _this: &NSObject,
    _sel: Sel,
    _controller: *mut AnyObject,
    authorization: *mut AnyObject,
) {
    let made = unsafe { authorization.as_ref().and_then(|a| credential(a)) };
    answer(made.ok_or_else(|| PasskeyError::Failed("the device gave no passkey".into())));
}

unsafe extern "C-unwind" fn failed(
    _this: &NSObject,
    _sel: Sel,
    _controller: *mut AnyObject,
    error: *mut NSError,
) {
    let why = match unsafe { error.as_ref() } {
        Some(e) if e.code() == CANCELED => PasskeyError::Cancelled,
        Some(e) => PasskeyError::Failed(e.localizedDescription().to_string()),
        None => PasskeyError::Failed("the passkey prompt failed".into()),
    };
    answer(Err(why));
}

/// The window the prompt shows over: the key window.
unsafe extern "C-unwind" fn anchor(
    _this: &NSObject,
    _sel: Sel,
    _controller: *mut AnyObject,
) -> *mut AnyObject {
    let window: Option<Retained<AnyObject>> = unsafe {
        #[cfg(target_os = "macos")]
        let app: Option<Retained<AnyObject>> =
            AnyClass::get(c"NSApplication").and_then(|class| msg_send![class, sharedApplication]);
        #[cfg(target_os = "ios")]
        let app: Option<Retained<AnyObject>> =
            AnyClass::get(c"UIApplication").and_then(|class| msg_send![class, sharedApplication]);
        app.and_then(|app| msg_send![&*app, keyWindow])
    };
    window.map_or(std::ptr::null_mut(), Retained::autorelease_return)
}

/// The assertion, or the new passkey, as `PublicKeyCredential.toJSON()` gives it, each field
/// base64url.
unsafe fn credential(authorization: &AnyObject) -> Option<Value> {
    unsafe {
        let made: Option<Retained<AnyObject>> = msg_send![authorization, credential];
        let made = made?;
        let bytes =
            |data: Option<Retained<NSData>>| data.map(|d| URL_SAFE_NO_PAD.encode(d.to_vec()));
        let registration: bool = msg_send![&*made, respondsToSelector: sel!(rawAttestationObject)];
        if registration {
            let id = bytes(msg_send![&*made, credentialID])?;
            let client = bytes(msg_send![&*made, rawClientDataJSON])?;
            let attestation = bytes(msg_send![&*made, rawAttestationObject])?;
            // The platform's own passkey: built into this device, as a browser reports it.
            return Some(json!({
                "id": id,
                "rawId": id,
                "type": "public-key",
                "authenticatorAttachment": "platform",
                "clientExtensionResults": {},
                "response": {
                    "clientDataJSON": client,
                    "attestationObject": attestation,
                    "transports": ["internal"],
                },
            }));
        }
        let assertion: bool = msg_send![&*made, respondsToSelector: sel!(rawAuthenticatorData)];
        if !assertion {
            return None;
        }
        let id = bytes(msg_send![&*made, credentialID])?;
        let client = bytes(msg_send![&*made, rawClientDataJSON])?;
        let data = bytes(msg_send![&*made, rawAuthenticatorData])?;
        let signature = bytes(msg_send![&*made, signature])?;
        let user = bytes(msg_send![&*made, userID]);
        Some(json!({
            "id": id,
            "rawId": id,
            "type": "public-key",
            "authenticatorAttachment": "platform",
            "clientExtensionResults": {},
            "response": {
                "clientDataJSON": client,
                "authenticatorData": data,
                "signature": signature,
                "userHandle": user,
            },
        }))
    }
}
