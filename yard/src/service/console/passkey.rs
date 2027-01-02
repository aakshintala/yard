//! The owner's passkey on the console (`docs/design/identities.md`, section
//! 4): enrolment with a one-time code, sign-in to a session, and the two
//! tiers of writes. A session write runs with a live session alone. A
//! one-use write (a keep-list answer, `pause`, `resume`, each button) also
//! needs a challenge issued to that session for exactly that request,
//! consumed in the write's own transaction. With `[console] signed_writes`
//! on, it carries a passkey assertion over that challenge; off, it carries
//! the challenge's id and no assertion. A read under `/api/` wants a reader
//! ([`Console::reader`]): a session, or a bearer whose scope reaches it.
//!
//! The routes here are under `/auth/`, outside `/api/`, so signing in and
//! asking for a challenge are not writes. The WebAuthn checks are the
//! library's: signature, origin, relying party, user verification and the
//! counter.

use crate::StoreConfig;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};
use webauthn_rs::prelude::{
    AuthenticationResult, Passkey, PasskeyAuthentication, PasskeyRegistration, PublicKeyCredential,
    RegisterPublicKeyCredential, Url, Uuid, Webauthn, WebauthnBuilder,
};

use super::writes::{Refusal, Target};
use super::{Answer, Console};
use crate::config;
use crate::service::actor::{Actor, Kind};
use crate::service::owner::{code_hash, sha256_hex};
use crate::store::{Consumed, OwnerCredential, PostKind, QuestionBody, Store, StoreError};
use crate::types::Timestamp;

/// The request header that carries a write's assertion: the browser's
/// `PublicKeyCredential` as JSON, in standard base64.
pub(crate) const ASSERTION_HEADER: &str = "x-yard-assertion";

/// The request header that carries a one-use write's challenge id when
/// `[console] signed_writes` is off.
pub(crate) const CHALLENGE_HEADER: &str = "x-yard-challenge";

/// The cookie that names a session. Its value is 32 random bytes; the store
/// keeps only their SHA-256.
pub(crate) const SESSION_COOKIE: &str = "yard_session";

/// How long a challenge waits for its assertion.
pub(crate) const CHALLENGE_LIFE: Duration = Duration::from_secs(120);

/// The action a sign-in challenge is issued for: no request hashes to it.
const SIGN_IN: &str = "sign-in";

/// The WebAuthn user handle of the one owner. It names nobody.
const OWNER: Uuid = Uuid::from_u128(0x7961_7264_6f77_6e65_7200_0000_0000_0001);

/// The relying party the config names: `None` without `rp_id`. `origin`
/// must be `https`, or `http` on `localhost`, the two places a browser offers
/// WebAuthn, and `rp_id` must be its host or a parent domain of it.
pub(crate) fn relying_party(console: &config::Console) -> Result<Option<Webauthn>, String> {
    let (rp_id, origin) = match (&console.rp_id, &console.origin) {
        (None, _) => return Ok(None),
        (Some(rp_id), Some(origin)) => (rp_id, origin),
        (Some(_), None) => return Err("[console] rp_id needs [console] origin".into()),
    };
    if console.session_days == 0 {
        return Err("[console] session_days must be at least 1".into());
    }
    let url = Url::parse(origin).map_err(|error| format!("[console] origin {origin}: {error}"))?;
    let secure =
        url.scheme() == "https" || (url.scheme() == "http" && url.host_str() == Some("localhost"));
    if !secure {
        return Err(format!(
            "[console] origin {origin} is not a secure context: \
             use https, or http://localhost"
        ));
    }
    WebauthnBuilder::new(rp_id, &url)
        .and_then(|builder| builder.rp_name("Yard").build())
        .map(Some)
        .map_err(|_| {
            format!("[console] rp_id {rp_id} is not the host of origin {origin} or a parent of it")
        })
}

/// The relying party a sign-in for a token is checked against: the one
/// [`relying_party`] builds, also allowing `https://<rp_id>` with no port,
/// the origin Apple's platform writes for an app tied to the domain
/// (`docs/design/app.md`, Sign-in). `None` while `[console] app_ids` is
/// unset, so only the app's sign-in, and only once it is named, takes it.
pub(crate) fn app_relying_party(console: &config::Console) -> Option<Webauthn> {
    if console.app_ids.is_empty() {
        return None;
    }
    let rp_id = console.rp_id.as_ref()?;
    let origin = Url::parse(console.origin.as_ref()?).ok()?;
    let app = Url::parse(&format!("https://{rp_id}")).ok()?;
    WebauthnBuilder::new(rp_id, &origin)
        .and_then(|builder| builder.rp_name("Yard").append_allowed_origin(&app).build())
        .ok()
}

/// What kind of authenticator holds a stored passkey, from the transports
/// it reported at enrolment: `built_in` when they include `internal`,
/// `separate` for any others (a phone over `hybrid` included), `unknown`
/// when none are stored.
pub(crate) fn kind(passkey: &str) -> &'static str {
    let passkey: Value = serde_json::from_str(passkey).unwrap_or(Value::Null);
    match passkey["cred"]["transports"].as_array() {
        Some(transports) if transports.iter().any(|t| t == "internal") => "built_in",
        Some(transports) if !transports.is_empty() => "separate",
        _ => "unknown",
    }
}

/// SHA-256, as hex, of the request an assertion is for: its method, its
/// target and its body, byte for byte.
pub(crate) fn action_hash(method: &str, target: &str, body: &[u8]) -> String {
    let mut action = format!("{method}\n{target}\n").into_bytes();
    action.extend_from_slice(body);
    sha256_hex(&action)
}

fn base64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn is_json(content_type: Option<&str>) -> bool {
    content_type
        .and_then(|value| value.split(';').next())
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"))
}

/// 401 with no live session.
pub(super) fn sign_in(detail: &str) -> Refusal {
    Refusal::coded(401, "sign_in", detail)
}

/// 401 for a signed write with no valid assertion.
fn assertion_required(detail: &str) -> Refusal {
    Refusal::coded(401, "assertion_required", detail)
}

/// 401 for a one-use write with no valid challenge, with
/// `[console] signed_writes` off.
fn challenge_required(detail: &str) -> Refusal {
    Refusal::coded(401, "challenge_required", detail)
}

const USED: &str = "the passkey challenge has expired or was used: try again";
const SPENT: &str = "the challenge has expired or was used: try again";
const UNVERIFIED: &str = "the passkey assertion did not verify";

/// A verified assertion whose challenge is not yet consumed: what
/// [`Store::consume_challenge`] needs.
pub(super) struct Signature {
    challenge: String,
    action_hash: String,
    session_hash: Option<String>,
    pub(super) credential: OwnerCredential,
    /// What the assertion changes in the stored passkey.
    result: AuthenticationResult,
}

impl Signature {
    /// Consume the challenge, in the caller's transaction, and apply the
    /// assertion to the passkey as it is stored in that transaction, not
    /// as it was when the assertion was checked: two assertions checked
    /// against one stored passkey each update the one the other left.
    pub(super) fn consume(
        &self,
        store: &Store,
        refuse: fn(&str) -> Refusal,
    ) -> Result<(), Refusal> {
        let consumed = store.joined(|| {
            let stored = store
                .owner_credentials()?
                .into_iter()
                .find(|credential| credential.id == self.credential.id);
            let Some(stored) = stored else {
                return Ok::<_, Refusal>(Consumed::Refused);
            };
            let mut passkey: Passkey = serde_json::from_str(&stored.passkey)?;
            passkey.update_credential(&self.result);
            // The library compared the counter with the one the challenge
            // was issued with; the store compares it with the one it holds.
            Ok(store.consume_challenge(
                &self.challenge,
                &self.action_hash,
                self.session_hash.as_deref(),
                self.credential.id,
                &serde_json::to_string(&passkey)?,
                self.result.counter(),
            )?)
        })?;
        match consumed {
            Consumed::Done => Ok(()),
            Consumed::Gone => Err(refuse(USED)),
            Consumed::Refused => {
                eprintln!(
                    "yardd: console passkey: passkey {} is revoked or its counter did not go up",
                    self.credential.id
                );
                Err(refuse(UNVERIFIED))
            }
        }
    }
}

/// What a one-use write consumes in its own transaction.
enum OneUse {
    /// A verified assertion, with `[console] signed_writes` on.
    Signed(Signature),
    /// A challenge with no assertion, with it off: its id and the hash of
    /// the request it was issued for.
    Challenge { id: String, action_hash: String },
}

/// A write let past the tiers: the passkey it is recorded under, and for a
/// one-use write what to consume in the write's transaction.
pub(super) struct Admitted {
    pub(crate) label: String,
    /// The hash of the session the write came in, checked again in the
    /// write's transaction.
    session_hash: String,
    one_use: Option<OneUse>,
}

impl Admitted {
    /// Read the admitting session's credential inside the write transaction.
    pub(super) fn credential(&self, store: &Store) -> Result<i64, Refusal> {
        Ok(store
            .session(&self.session_hash)?
            .ok_or_else(|| sign_in("sign in with your passkey"))?
            .credential)
    }

    pub(crate) fn signed(&self) -> bool {
        matches!(self.one_use, Some(OneUse::Signed(_)))
    }

    /// Run `write` in one transaction with checking the session is still
    /// live and consuming a signed write's challenge, and record the post it
    /// made with the passkey's label and whether it was signed. A logout or
    /// revocation that commits after [`Console::admit`] stops the write.
    /// Only the request whose delete returned the challenge runs the write;
    /// anything refused rolls all of it back.
    pub(crate) fn run(
        &self,
        store: &Store,
        write: impl FnOnce() -> Result<(Value, Option<i64>), Refusal>,
    ) -> Result<Value, Refusal> {
        // A refusal that commits (a 409 `confirm`) keeps the challenge
        // consumed and writes nothing else.
        store
            .atomically(|| {
                if store.session(&self.session_hash)?.is_none() {
                    return Err(sign_in("sign in with your passkey"));
                }
                match &self.one_use {
                    Some(OneUse::Signed(signature)) => {
                        signature.consume(store, assertion_required)?
                    }
                    Some(OneUse::Challenge { id, action_hash })
                        if !store.consume_bare_challenge(
                            id,
                            action_hash,
                            &self.session_hash,
                        )? =>
                    {
                        return Err(challenge_required(SPENT));
                    }
                    Some(OneUse::Challenge { .. }) | None => {}
                }
                let (value, post) = match write() {
                    Ok(done) => done,
                    Err(refusal) if refusal.commits() => return Ok(Err(refusal)),
                    Err(refusal) => return Err(refusal),
                };
                if let Some(post) = post {
                    store.record_owner_write(post, &self.label, self.signed())?;
                }
                Ok(Ok(value))
            })
            .and_then(|done| done)
    }
}

/// A session cookie's value or a bare challenge's id: 32 random bytes in
/// base64url.
pub(super) fn new_session_value() -> Result<String, Refusal> {
    let mut bytes = [0u8; 32];
    SystemRandom::new().fill(&mut bytes).map_err(|_| {
        eprintln!("yardd: console passkey: the system gave no random bytes");
        Refusal::new(500, "Internal Server Error")
    })?;
    Ok(base64url(&bytes))
}

/// Fixed passkey write routes, without their `/auth/` prefix.
pub(super) const AUTH_ROUTES: [&str; 10] = [
    "enrol/options",
    "enrol",
    "login/options",
    "login",
    "logout",
    "challenge",
    "approve/start",
    "approve/options",
    "approve",
    "collect",
];

impl Console {
    fn webauthn(&self) -> Option<Webauthn> {
        // The service checked the config at start, so an error here is none.
        self.config
            .get()
            .console
            .as_ref()
            .and_then(|console| relying_party(console).ok().flatten())
    }

    fn app_webauthn(&self) -> Option<Webauthn> {
        self.config
            .get()
            .console
            .as_ref()
            .and_then(app_relying_party)
    }

    pub(super) fn store(&self) -> Result<Store, StoreError> {
        Store::open_configured(&self.config.get(), self.clock.clone())
    }

    pub(super) fn session_days(&self) -> u32 {
        self.config
            .get()
            .console
            .as_ref()
            .map_or(7, |c| c.session_days)
    }

    pub(super) fn signed_writes(&self) -> bool {
        self.config
            .get()
            .console
            .as_ref()
            .is_some_and(|c| c.signed_writes)
    }

    /// Whether a write to `path` is one-use: an answer to a question whose
    /// `keep_list` is set, and every write that is not a reply, a close, a
    /// note or an answer (the buttons, pause and resume). An answer that
    /// channel opens and edits, a thread, placing, muting and renaming are
    /// session writes.
    fn signed_tier(store: &Store, path: &str, _body: &[u8]) -> Result<bool, StoreError> {
        // Notifications (Amendment (9)) change what reaches the owner's
        // devices, like a mute: a session's write.
        if super::push::routed(path) || path == "/api/owner-availability" {
            return Ok(false);
        }
        let id = match Target::of(path) {
            Some(
                Target::Reply(_)
                // A note that closes a question approves nothing
                // (console-api.md, Writes).
                | Target::Close(_)
                | Target::Edit(_)
                | Target::Note(_)
                // A comment is talk on a ticket and approves nothing.
                | Target::Comment(_)
                | Target::TicketEdit(_)
                | Target::TicketPriority(_)
                | Target::TicketMilestone(_)
                | Target::TicketLabels(_)
                | Target::Retract(_)
                | Target::End(_)
                | Target::Open
                | Target::Work(_)
                | Target::Works
                | Target::AppReport
                | Target::AppSpeed
                | Target::Place(_)
                | Target::Subscribe(_)
                | Target::Unsubscribe(_)
                // Hiding a channel changes what the owner sees, like an
                // unsubscribe.
                | Target::Hidden(_)
                // Dismissing alerts changes what Needs you counts, and
                // resolves nothing (console-api.md, Needs you, Dismiss).
                | Target::Dismiss
                // The shelf: anyone may put, pin or remove (console-api.md,
                // The channel's shelf).
                | Target::Shelve(_)
                | Target::ShelveDirect(_)
                | Target::ShelfPin(_)
                | Target::ShelfItem(_)
                | Target::Unshelve(_)
                | Target::Seen(_) | Target::Unread(_)
                // Mark all read: many `seen` writes at once.
                | Target::SeenIn(_)
                | Target::Title(_)
                | Target::Model(_)
                | Target::Picture
                | Target::Files
                | Target::File(_)
                | Target::React(_)
                | Target::Unreact(_)
                // The owner's settings and passkeys: session writes
                // (console-api.md, Amendment 13).
                | Target::Settings
                | Target::Passkey(_),
            ) => return Ok(false),
            // Confirming a pending record approves a keep-list item: the
            // tier of an answer to a keep-list question.
            // Where a role runs is the owner's choice, and a move stops work.
            Some(
                Target::SkillSet
                | Target::Unpark(_)
                | Target::ParkMove(_)
                | Target::Confirm(_)
                | Target::RoleHost(_)
                | Target::RoleMove(_)
                | Target::TicketHold(_)
                | Target::TicketClose(_),
            ) => return Ok(true),
            Some(Target::Answer(id)) => id,
            None => return Ok(true),
        };
        let Ok(id) = id.parse::<i64>() else {
            return Ok(false);
        };
        let keep_list = |post: &crate::store::Post| {
            post.kind == PostKind::Question
                && QuestionBody::parse(&post.body).is_ok_and(|q| q.keep_list)
        };
        // A question inside a thread carries its own `keep_list`.
        match store.post(id) {
            Ok(post) if post.kind == PostKind::Question => return Ok(keep_list(&post)),
            Ok(_) => {}
            Err(StoreError::NoPost(_)) => return Ok(false),
            Err(error) => return Err(error),
        }
        match store.topic(id) {
            Ok(topic) => Ok(keep_list(&topic.root)),
            Err(StoreError::NoPost(_) | StoreError::NotInTopic(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Whether a bearer token is a live console session: 401 `sign_in`
    /// when it is not, whatever else it may be (a role's or a worker's
    /// token is not one).
    pub(super) fn live(&self, token: &str) -> Result<(), Refusal> {
        match self.store()?.session(&sha256_hex(token.as_bytes()))? {
            Some(_) => Ok(()),
            None => Err(sign_in(
                "the bearer token is not a live session: sign in again",
            )),
        }
    }

    /// Whether a read under `/api/` has a reader (console-api.md, "Every
    /// read wants a reader"): the owner's live session, as a cookie or a
    /// bearer, or a running activation's token, reads everything. Any other
    /// token the network API takes (a lane's, a reviewer job's, a worker's)
    /// is 403 `forbidden`: a job reads through the CLI and its brief, and on
    /// the console only the session log, whose routes resolve the bearer
    /// themselves (D-1187-1). 401 `sign_in` with no credential, or with one
    /// that is no live session or token.
    pub(super) fn reader(&self, bearer: Option<&str>, cookie: Option<&str>) -> Result<(), Refusal> {
        let Some(token) = bearer.or(cookie) else {
            return Err(sign_in("sign in, or send a bearer token"));
        };
        let store = self.store()?;
        if store.session(&sha256_hex(token.as_bytes()))?.is_some() {
            return Ok(());
        }
        let Some(token) = bearer else {
            return Err(sign_in("sign in with your passkey"));
        };
        match crate::service::actor::resolve_bearer(&store, token, "console")? {
            None => Err(sign_in(
                "the bearer token is not a live session or token: sign in again",
            )),
            // A running activation's token is its role's: `role:<name>`.
            Some(caller)
                if matches!(&caller.actor, Actor::Identity(identity)
                    if Kind::of(identity) == Some(Kind::Role)) =>
            {
                Ok(())
            }
            Some(_) => Err(Refusal::coded(
                403,
                "forbidden",
                "this token reads only the session log of its own ticket",
            )),
        }
    }

    /// Let a write through only with what its tier needs: a live session,
    /// and for a one-use write a challenge issued to that session for
    /// exactly this request, with an assertion over it when
    /// `[console] signed_writes` is on. 401 `sign_in`, `assertion_required`
    /// or `challenge_required` otherwise. Nothing is consumed here: the
    /// write consumes the challenge in its own transaction
    /// ([`Admitted::run`]).
    pub(super) fn admit(&self, request: &super::Request<'_>) -> Result<Admitted, Refusal> {
        let webauthn = self
            .webauthn()
            .ok_or_else(|| sign_in("Yard has no passkey set up, so it takes no writes"))?;
        let store = self.store()?;
        let session_hash = request.session.map(|value| sha256_hex(value.as_bytes()));
        let session = match &session_hash {
            Some(hash) => store.session(hash)?,
            None => None,
        };
        let (Some(session), Some(session_hash)) = (session, session_hash) else {
            return Err(sign_in("sign in with your passkey"));
        };
        if !Self::signed_tier(&store, request.path, request.body)? {
            return Ok(Admitted {
                label: session.label,
                session_hash,
                one_use: None,
            });
        }
        if !self.signed_writes() {
            let id = request.challenge.ok_or_else(|| {
                challenge_required("this needs a one-use challenge from /auth/challenge")
            })?;
            let waiting = store
                .challenge(id)?
                .ok_or_else(|| challenge_required(SPENT))?;
            let action = action_hash(request.method, request.target, request.body);
            if waiting.action_hash != action {
                return Err(challenge_required("the challenge is for another request"));
            }
            if waiting.session_hash.as_deref() != Some(session_hash.as_str()) {
                return Err(challenge_required(
                    "the challenge was issued to another session",
                ));
            }
            return Ok(Admitted {
                label: session.label,
                session_hash,
                one_use: Some(OneUse::Challenge {
                    id: id.to_string(),
                    action_hash: action,
                }),
            });
        }
        let assertion = request
            .assertion
            .ok_or_else(|| assertion_required("this needs your passkey"))?;
        let unreadable = || assertion_required("the passkey assertion could not be read");
        let assertion = STANDARD.decode(assertion).map_err(|_| unreadable())?;
        let assertion: PublicKeyCredential =
            serde_json::from_slice(&assertion).map_err(|_| unreadable())?;
        let action = action_hash(request.method, request.target, request.body);
        let signature = self.verify(
            &store,
            &webauthn,
            &assertion,
            &action,
            Some(&session_hash),
            assertion_required,
        )?;
        Ok(Admitted {
            label: signature.credential.label.clone(),
            session_hash,
            one_use: Some(OneUse::Signed(signature)),
        })
    }

    /// Check `assertion` against its waiting challenge, which must be for
    /// `action` and issued to `session_hash`'s session, and against the
    /// stored passkey. Consumes nothing.
    pub(super) fn verify(
        &self,
        store: &Store,
        webauthn: &Webauthn,
        assertion: &PublicKeyCredential,
        action: &str,
        session_hash: Option<&str>,
        refuse: fn(&str) -> Refusal,
    ) -> Result<Signature, Refusal> {
        let unreadable = || refuse("the passkey assertion could not be read");
        let client: Value = serde_json::from_slice(&assertion.response.client_data_json)
            .map_err(|_| unreadable())?;
        let challenge = client["challenge"].as_str().ok_or_else(unreadable)?;
        // Every outcome past this point names the origin the assertion
        // carried, so the owner can read what a device sends (t-522).
        let refused = |why: &str| {
            eprintln!(
                "yardd: console passkey: assertion refused: {why} (its origin: {})",
                client["origin"]
            );
        };
        let waiting = store.challenge(challenge)?.ok_or_else(|| {
            refused(USED);
            refuse(USED)
        })?;
        if waiting.action_hash != action {
            refused("it is for another request");
            return Err(refuse("the passkey assertion is for another request"));
        }
        if waiting.session_hash.as_deref() != session_hash {
            refused("its challenge was issued to another session");
            return Err(refuse(
                "the passkey challenge was issued to another session",
            ));
        }
        let state: PasskeyAuthentication = serde_json::from_str(&waiting.state)?;
        let result = webauthn
            .finish_passkey_authentication(assertion, &state)
            .map_err(|error| {
                refused(&error.to_string());
                refuse(UNVERIFIED)
            })?;
        eprintln!(
            "yardd: console passkey: assertion accepted (its origin: {})",
            client["origin"]
        );
        let id = base64url(result.cred_id().as_ref());
        let credential = store
            .owner_credentials()?
            .into_iter()
            .find(|credential| credential.credential_id == id)
            .ok_or_else(|| refuse("that passkey is revoked"))?;
        Ok(Signature {
            challenge: challenge.to_string(),
            action_hash: action.to_string(),
            session_hash: session_hash.map(str::to_string),
            credential,
            result,
        })
    }

    /// The `/auth/` routes: `origin`, read by `GET`; and `enrol/options`,
    /// `enrol`, `login/options`, `login`, `logout`, `challenge`, and an app's
    /// approval ([`super::approve`]).
    pub(super) fn auth(&self, route: &str, request: &super::Request<'_>) -> Answer {
        if route == "origin" {
            return self.origin(request.method);
        }
        if !AUTH_ROUTES.contains(&route) {
            return Answer::error(404, true);
        }
        if request.method != "POST" {
            let mut answer = Answer::error(405, true);
            answer.allow = Some("POST");
            return answer;
        }
        // A page on another origin cannot send JSON without a preflight,
        // which yardd never grants.
        if !is_json(request.content_type) {
            return Answer::error(415, true);
        }
        let Some(webauthn) = self.webauthn() else {
            return Refusal::new(
                404,
                "Yard has no passkey set up: [console] rp_id and origin are not set",
            )
            .answer();
        };
        let Ok(body) = serde_json::from_slice::<Value>(request.body) else {
            return Answer::error(400, true);
        };
        let session = request.session.map(|value| sha256_hex(value.as_bytes()));
        let done = match route {
            "enrol/options" => self.enrol_options(&webauthn, &body),
            // The app's enrolment comes from `https://<rp_id>`, as its
            // sign-in does (`docs/design/app.md`, Sign-in); the one-time code
            // still gates it.
            "enrol" => self.enrol(self.app_webauthn().as_ref().unwrap_or(&webauthn), &body),
            "login/options" => self.login_options(&webauthn),
            "login" => return self.login(&webauthn, &body),
            "logout" => return self.logout(session.as_deref(), request.bearer),
            "approve/start" => self.approve_start(&body),
            "approve/options" => self.approve_options(&webauthn, &body),
            "approve" => self.approve(&webauthn, &body),
            "collect" => self.collect(&body),
            _ => self.challenge(&webauthn, &body, session.as_deref()),
        };
        match done {
            Ok(value) => Answer::json(200, &value),
            Err(refusal) => refusal.answer(),
        }
    }

    /// `GET /auth/origin`: `[console] origin`, or null, so a page opened at
    /// another address can say where passkeys work. Needs no session.
    fn origin(&self, method: &str) -> Answer {
        if method != "GET" && method != "HEAD" {
            let mut answer = Answer::error(405, true);
            answer.allow = Some("GET, HEAD");
            return answer;
        }
        let config = self.config.get();
        let origin = config.console.as_ref().and_then(|c| c.origin.as_deref());
        let origin = origin.map(|origin| {
            config::canonical_origin(origin).map_or(origin.to_string(), |(origin, _)| origin)
        });
        Answer::json(200, &json!({ "origin": origin }))
    }

    /// `{"code"}`: the options the browser creates the passkey with.
    fn enrol_options(&self, webauthn: &Webauthn, body: &Value) -> Result<Value, Refusal> {
        let dead = || Refusal::new(401, "that code is not valid, or it has expired");
        let hash = code_hash(body["code"].as_str().ok_or_else(|| bad("code"))?);
        let store = self.store()?;
        store.live_enrolment(&hash)?.ok_or_else(dead)?;
        let mut registered = Vec::new();
        for credential in store.owner_credentials()? {
            let passkey: Passkey = serde_json::from_str(&credential.passkey)?;
            registered.push(passkey.cred_id().clone());
        }
        let (options, state) = webauthn
            .start_passkey_registration(OWNER, crate::store::OWNER, "Yard owner", Some(registered))
            .map_err(internal)?;
        store
            .begin_enrolment(&hash, &serde_json::to_string(&state)?)?
            .ok_or_else(dead)?;
        Ok(serde_json::to_value(options)?)
    }

    /// `{"code", "credential"}`: check what the browser made and store its
    /// public key, using up the code.
    fn enrol(&self, webauthn: &Webauthn, body: &Value) -> Result<Value, Refusal> {
        let dead = || Refusal::new(401, "that code is not valid, or it has expired");
        let hash = code_hash(body["code"].as_str().ok_or_else(|| bad("code"))?);
        let created: RegisterPublicKeyCredential =
            serde_json::from_value(body["credential"].clone()).map_err(|_| bad("credential"))?;
        let store = self.store()?;
        let state = store.enrolment_state(&hash)?.ok_or_else(dead)?;
        let state: PasskeyRegistration = serde_json::from_str(&state)?;
        let passkey = webauthn
            .finish_passkey_registration(&created, &state)
            .map_err(|error| {
                eprintln!("yardd: console passkey: registration refused: {error}");
                Refusal::new(400, "the passkey did not verify")
            })?;
        let id = base64url(passkey.cred_id().as_ref());
        if store
            .owner_credentials()?
            .iter()
            .any(|credential| credential.credential_id == id)
        {
            return Err(Refusal::new(409, "that passkey is already registered"));
        }
        // The counter the new credential starts at, as the library keeps it.
        let mut passkey = serde_json::to_value(&passkey)?;
        // The library keeps the transports only from an attestation it
        // checks, and a passkey sends none; keep what the browser reported,
        // a hint the System page shows and no security property.
        if passkey["cred"]["transports"].is_null()
            && let Some(transports) = &created.response.transports
        {
            passkey["cred"]["transports"] = serde_json::to_value(transports)?;
        }
        let sign_count = passkey["cred"]["counter"]
            .as_u64()
            .and_then(|count| u32::try_from(count).ok())
            .ok_or_else(|| Refusal::new(500, "Internal Server Error"))?;
        let credential = store
            .finish_enrolment(&hash, &id, &passkey.to_string(), sign_count)?
            .ok_or_else(dead)?;
        Ok(json!({
            "ok": true,
            "text": format!("Passkey registered: {}", credential.label),
        }))
    }

    /// Request options over a fresh challenge for `action`, issued to
    /// `session` (`None` for a sign-in).
    pub(super) fn issue(
        &self,
        webauthn: &Webauthn,
        action: &str,
        session: Option<&str>,
    ) -> Result<Value, Refusal> {
        let store = self.store()?;
        let mut passkeys = Vec::new();
        for credential in store.owner_credentials()? {
            passkeys.push(serde_json::from_str::<Passkey>(&credential.passkey)?);
        }
        if passkeys.is_empty() {
            return Err(Refusal::new(
                409,
                "no passkey is registered: enrol one with yard owner enroll",
            ));
        }
        let (options, state) = webauthn
            .start_passkey_authentication(&passkeys)
            .map_err(internal)?;
        let challenge = base64url(options.public_key.challenge.as_ref());
        let expires = Timestamp(self.clock.now().0 + CHALLENGE_LIFE.as_millis() as i64);
        let state = serde_json::to_string(&state)?;
        match store.new_challenge(&challenge, action, session, &state, expires)? {
            true => Ok(serde_json::to_value(options)?),
            false => Err(Refusal::new(
                503,
                "too many passkey challenges are waiting: try again in two minutes",
            )),
        }
    }

    /// `{}`: the options the browser signs in with.
    fn login_options(&self, webauthn: &Webauthn) -> Result<Value, Refusal> {
        self.issue(webauthn, SIGN_IN, None)
    }

    /// `{"credential", "token"?}`: check the sign-in assertion, consume its
    /// challenge and start a session in one transaction, and set its
    /// cookie. With `"token": true` the session is answered as `token`, with
    /// `expires_at`, for `Authorization: Bearer`, and no cookie is set.
    fn login(&self, webauthn: &Webauthn, body: &Value) -> Answer {
        let as_token = match body.get("token") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(token)) => *token,
            Some(_) => return bad("token as true or false").answer(),
        };
        let signed_in = || -> Result<(String, String, Timestamp), Refusal> {
            let assertion: PublicKeyCredential = serde_json::from_value(body["credential"].clone())
                .map_err(|_| bad("credential"))?;
            let refuse = |detail: &str| Refusal::new(401, detail);
            let store = self.store()?;
            // Only a sign-in for a token may come from the app's origin.
            let app = as_token.then(|| self.app_webauthn()).flatten();
            let webauthn = app.as_ref().unwrap_or(webauthn);
            let signature = self.verify(&store, webauthn, &assertion, SIGN_IN, None, refuse)?;
            let value = new_session_value()?;
            let days = i64::from(self.session_days());
            let expires = Timestamp(self.clock.now().0 + days * 86_400_000);
            store.atomically(|| {
                signature.consume(&store, refuse)?;
                store.new_session(
                    &sha256_hex(value.as_bytes()),
                    signature.credential.id,
                    expires,
                )?;
                Ok::<_, Refusal>(())
            })?;
            Ok((value, signature.credential.label, expires))
        };
        match signed_in() {
            Ok((value, label, expires)) if as_token => Answer::json(
                200,
                &json!({
                    "ok": true,
                    "text": format!("Signed in with {label}"),
                    "token": value,
                    "expires_at": expires.0,
                }),
            ),
            Ok((value, label, _)) => {
                let mut answer = Answer::json(
                    200,
                    &json!({ "ok": true, "text": format!("Signed in with {label}") }),
                );
                let age = u64::from(self.session_days()) * 86_400;
                answer.cookie = Some(format!(
                    "{SESSION_COOKIE}={value}; Path=/; Max-Age={age}; HttpOnly; Secure; \
                     SameSite=Strict"
                ));
                answer
            }
            Err(refusal) => refusal.answer(),
        }
    }

    /// End the session the cookie or bearer token names, and clear the
    /// cookie when the session came as one.
    fn logout(&self, session: Option<&str>, bearer: bool) -> Answer {
        if let Some(hash) = session
            && let Err(error) = self.store().and_then(|store| store.end_session(hash))
        {
            return Refusal::from(error).answer();
        }
        let mut answer = Answer::json(200, &json!({ "ok": true, "text": "Signed out" }));
        if bearer {
            return answer;
        }
        answer.cookie = Some(format!(
            "{SESSION_COOKIE}=; Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Strict"
        ));
        answer
    }

    /// `{"method", "path", "body"}`: a challenge for that one write, issued
    /// to the caller's session, for [`CHALLENGE_LIFE`]. `path` is the
    /// request target, query included. With `[console] signed_writes` on,
    /// the WebAuthn request options and `"assertion": true`; off,
    /// `{"id", "assertion": false}`, the id for `X-Yard-Challenge`.
    fn challenge(
        &self,
        webauthn: &Webauthn,
        body: &Value,
        session: Option<&str>,
    ) -> Result<Value, Refusal> {
        let text = |name: &str| body[name].as_str().ok_or_else(|| bad(name));
        let action = action_hash(text("method")?, text("path")?, text("body")?.as_bytes());
        let live = match session {
            Some(hash) => self.store()?.session(hash)?.is_some(),
            None => false,
        };
        if !live {
            return Err(sign_in("sign in with your passkey"));
        }
        if self.signed_writes() {
            let mut options = self.issue(webauthn, &action, session)?;
            options["assertion"] = json!(true);
            return Ok(options);
        }
        let id = new_session_value()?;
        let expires = Timestamp(self.clock.now().0 + CHALLENGE_LIFE.as_millis() as i64);
        match self
            .store()?
            .new_challenge(&id, &action, session, "", expires)?
        {
            true => Ok(json!({ "id": id, "assertion": false })),
            false => Err(Refusal::new(
                503,
                "too many challenges are waiting: try again in two minutes",
            )),
        }
    }
}

pub(super) fn bad(field: &str) -> Refusal {
    Refusal::new(400, format!("the body needs {field}"))
}

fn internal(error: webauthn_rs::prelude::WebauthnError) -> Refusal {
    eprintln!("yardd: console passkey: {error}");
    Refusal::new(500, "Internal Server Error")
}
