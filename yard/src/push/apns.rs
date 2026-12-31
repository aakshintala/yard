//! Notifications to the Yard app through Apple's push service (app.md,
//! Notifications; D-301-1).
//!
//! - [`Settings::load`]: the four `[console] apns_*` settings and the key
//!   file. While a setting is unset, or the key file is readable by its
//!   group or others (save a root-owned credential, see [`mode_allows`]),
//!   nothing goes to the app and [`Settings::load`] gives
//!   the one line the Notifications sheet and System show. The line names
//!   settings, never the key's path or contents.
//! - [`Tokens`]: the signed token each request carries, renewed
//!   [`TOKEN_RENEW`] after it was made: Apple refuses a token renewed more
//!   often than every 20 minutes and one older than an hour.
//! - [`request`]: the request to the push host the device's `environment`
//!   names. Apple's servers carry its payload unencrypted, so it holds the
//!   role's name, one of two fixed lines, the thread's id, the name of a
//!   record to confirm, the id of the registration it is sent to and the
//!   Needs you count as the badge, and nothing else: never a title, a post's
//!   text or a command.
//! - [`check_key`], [`seal`]: a device that registered a key (app.md,
//!   Encrypted notifications; D-311-1) is also sent `{title, card_id,
//!   origin, subtitle, text}` encrypted to it by HPKE (RFC 9180, the `hpke`
//!   crate), with `mutable-content` so its extension shows them. `text`, the
//!   start of the message, is cut further where the payload would pass
//!   [`PAYLOAD_MAX_BYTES`]. With no key, when sealing fails, or when the
//!   payload is over with no text left to cut, it is the role-only one alone.

use std::path::Path;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair as _};
use serde_json::json;

use super::text::cut_words;
use super::{Notice, TEST_TITLE, Why};
use crate::config::Config;
use crate::types::Timestamp;

/// Apple's push host for an app installed from a store-signed build.
pub(crate) const PRODUCTION_HOST: &str = "api.push.apple.com";
/// Apple's push host for an app signed for development.
pub(crate) const SANDBOX_HOST: &str = "api.sandbox.push.apple.com";
/// The words of every notification to the app but the test's (D-301-1).
pub(crate) const NEEDS_YOU_LINE: &str = "needs you";
/// How long a signed token is used before a new one is made: inside the 20
/// to 60 minutes Apple takes.
pub(crate) const TOKEN_RENEW: Duration = Duration::from_secs(40 * 60);
/// The settings that must all be set, in the order the sheet names them.
pub(crate) const SETTINGS: [&str; 4] =
    ["apns_key_file", "apns_key_id", "apns_team_id", "apns_topic"];
/// The longest device token taken, in hex digits.
const TOKEN_MAX_HEX: usize = 200;
/// The most bytes Apple takes in a notification's payload.
pub(crate) const PAYLOAD_MAX_BYTES: usize = 4096;
/// HPKE's info string for a notification's plaintext (D-311-1).
pub(crate) const HPKE_INFO: &[u8] = b"yard notification v1";

/// HPKE base mode, DHKEM(P-256, HKDF-SHA256), HKDF-SHA256, AES-128-GCM.
pub(crate) type Kem = hpke::kem::DhP256HkdfSha256;
pub(crate) type Kdf = hpke::kdf::HkdfSha256;
pub(crate) type Aead = hpke::aead::AesGcm128;
/// A device's public key, as HPKE takes it.
pub(crate) type DeviceKey = <Kem as hpke::Kem>::PublicKey;

/// Check a device key as the app hands it over: a P-256 public key, the
/// raw uncompressed X9.63 point (65 bytes), in standard base64.
pub(crate) fn check_key(key: &str) -> Result<DeviceKey, String> {
    use hpke::Deserializable as _;
    let refused = || "key is the device's P-256 public key, raw X9.63 in base64".to_string();
    let bytes = STANDARD.decode(key.trim()).map_err(|_| refused())?;
    DeviceKey::from_bytes(&bytes).map_err(|_| refused())
}

/// What a keyed device is sent beside the role-only alert: the encapsulated
/// key and the ciphertext, each in standard base64.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Sealed {
    pub(crate) enc: String,
    pub(crate) ct: String,
}

/// `{title, card_id, origin}` of `notice` encrypted to `key` (D-311-1), with
/// `text` and `subtitle` where it has them (D-1505-1). The title is the
/// thread's or, with none, the one the console's notification shows; the card
/// id is the thread's id as a string, or null with no thread; the origin is
/// this console's `[console] origin` as a browser writes it, or null with none
/// (D-1124-2), naming the console that sent the notification. An app from
/// before `text` shows the title as it did.
///
/// `text` is the start of the message. Empty, the app leaves the fixed line as
/// it came. `subtitle` is the thread's title, left out when it repeats the role
/// or the start of the body (the text, or with none the fixed line), so no line
/// shows twice.
pub(crate) fn seal(key: &str, notice: &Notice, origin: Option<&str>) -> Result<Sealed, String> {
    use hpke::Serializable as _;
    let key = check_key(key)?;
    let mut plain = json!({
        "title": notice.title,
        "card_id": notice.thread.map(|thread| thread.to_string()),
        "origin": origin.map(|o| crate::config::canonical_origin(o).map_or_else(|| o.to_owned(), |(origin, _)| origin)),
    });
    if let Some(text) = &notice.text {
        plain["text"] = json!(text);
        if let Some(subtitle) = shown(notice).0 {
            plain["subtitle"] = json!(subtitle);
        }
    }
    let plain = plain.to_string();
    let (enc, ct) = hpke::single_shot_seal::<Aead, Kdf, Kem>(
        &hpke::OpModeS::Base,
        &key,
        HPKE_INFO,
        plain.as_bytes(),
        b"",
    )
    .map_err(|error| format!("encrypting to the device's key: {error:?}"))?;
    Ok(Sealed {
        enc: STANDARD.encode(enc.to_bytes()),
        ct: STANDARD.encode(ct),
    })
}

/// The subtitle, if any, and the body an app shows under the role's name once
/// it has opened `notice`'s sealed part ([`seal`]).
pub(crate) fn shown(notice: &Notice) -> (Option<&str>, &str) {
    let Some(text) = &notice.text else {
        return (None, &notice.title);
    };
    let body = match text.is_empty() {
        true => line(notice),
        false => text,
    };
    let subtitle = notice
        .subtitle
        .as_deref()
        .filter(|subtitle| !repeats(subtitle, &notice.role, body));
    (subtitle, body)
}

/// Whether `subtitle` is the role's name or the start of `body`, compared
/// without case and outer spaces. A title cut with "…" is compared without it.
fn repeats(subtitle: &str, role: &str, body: &str) -> bool {
    let fold = |line: &str| line.trim().to_lowercase();
    let subtitle = fold(subtitle);
    subtitle == fold(role) || fold(body).starts_with(subtitle.trim_end_matches('…').trim_end())
}

/// The push host a device registered under `environment` is reached at.
pub(crate) fn host_for(environment: &str) -> Option<&'static str> {
    match environment {
        "sandbox" => Some(SANDBOX_HOST),
        "production" => Some(PRODUCTION_HOST),
        _ => None,
    }
}

/// Check a device token as the app hands it over: hex digits, an even count
/// of them, at most [`TOKEN_MAX_HEX`].
pub(crate) fn check_token(token: &str) -> Result<(), String> {
    let hex = !token.is_empty()
        && token.len() <= TOKEN_MAX_HEX
        && token.len().is_multiple_of(2)
        && token.bytes().all(|byte| byte.is_ascii_hexdigit());
    match hex {
        true => Ok(()),
        false => Err(format!(
            "token is the device's push token in hex, at most {TOKEN_MAX_HEX} digits"
        )),
    }
}

/// Whether a key file with `mode`, owned by uid `owner`, may be read (t-1422).
/// Every file needs no group or other bits. A file directly in the
/// credentials directory that root owns is the exception: systemd gives a
/// `User=` service its `LoadCredential=` file that way, and the ACL that lets
/// the service read it shows in the group bits (0440). Such a file is taken
/// while others have no access and group cannot write.
pub(crate) fn mode_allows(mode: u32, owner: u32, in_credentials: bool) -> bool {
    let mode = mode & 0o777;
    if in_credentials && owner == 0 {
        return mode & 0o007 == 0 && mode & 0o020 == 0;
    }
    mode & 0o077 == 0
}

/// The key that signs every token. Its `Debug` shows nothing of it.
pub(crate) struct ApnsKey {
    pair: EcdsaKeyPair,
}

impl std::fmt::Debug for ApnsKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ApnsKey(..)")
    }
}

impl ApnsKey {
    /// The key in the file at `path`, an Apple `.p8` file, with
    /// `$CREDENTIALS_DIRECTORY` as the directory systemd loads credentials
    /// into. See [`open_in`].
    pub(crate) fn open(path: &Path) -> Result<ApnsKey, String> {
        let dir = std::env::var_os("CREDENTIALS_DIRECTORY").map(std::path::PathBuf::from);
        ApnsKey::open_in(path, dir.as_deref())
    }

    /// [`ApnsKey::open`] with `credentials` as `$CREDENTIALS_DIRECTORY`. A file
    /// its group or others can read is not loaded, unless [`mode_allows`]
    /// accepts it for being a root-owned credential. The error is the
    /// sheet's line and names neither the path nor what the file holds.
    pub(crate) fn open_in(path: &Path, credentials: Option<&Path>) -> Result<ApnsKey, String> {
        use std::os::unix::fs::MetadataExt as _;
        ApnsKey::open_owned(path, credentials, |meta| meta.uid())
    }

    /// [`ApnsKey::open_in`], with `owner` giving the file's owner: a test that
    /// does not run as root cannot make a root-owned file.
    pub(super) fn open_owned(
        path: &Path,
        credentials: Option<&Path>,
        owner: impl Fn(&std::fs::Metadata) -> u32,
    ) -> Result<ApnsKey, String> {
        use std::os::unix::fs::PermissionsExt as _;
        let refused = |why: &str| format!("Push to the app is off: [console] apns_key_file {why}");
        let meta = std::fs::metadata(path).map_err(|_| refused("cannot be read"))?;
        let in_credentials = credentials.is_some_and(|dir| path.parent() == Some(dir));
        if !mode_allows(meta.permissions().mode(), owner(&meta), in_credentials) {
            return Err(refused(
                "can be read by its group or others: make it readable by yardd alone (chmod 600)",
            ));
        }
        let text = std::fs::read_to_string(path).map_err(|_| refused("cannot be read"))?;
        ApnsKey::from_pem(&text).ok_or_else(|| refused("does not hold an Apple push key"))
    }

    fn from_pem(text: &str) -> Option<ApnsKey> {
        let body: String = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.starts_with("-----"))
            .collect();
        let der = STANDARD.decode(body).ok()?;
        let rng = ring::rand::SystemRandom::new();
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der, &rng).ok()?;
        Some(ApnsKey { pair })
    }

    fn public(&self) -> &[u8] {
        self.pair.public_key().as_ref()
    }

    /// A token for `key_id` of `team_id`, made at `at` (RFC 7519, ES256).
    fn sign(&self, key_id: &str, team_id: &str, at: Timestamp) -> Result<String, String> {
        let header = json!({ "alg": "ES256", "kid": key_id }).to_string();
        let claims = json!({ "iss": team_id, "iat": at.0.div_euclid(1000) }).to_string();
        let input = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header),
            URL_SAFE_NO_PAD.encode(claims)
        );
        let signature = self
            .pair
            .sign(&ring::rand::SystemRandom::new(), input.as_bytes())
            .map_err(|_| "signing the push token failed".to_string())?;
        Ok(format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature)))
    }
}

/// The four settings, all set, and the key they name.
#[derive(Debug)]
pub(crate) struct Settings {
    pub(crate) key: ApnsKey,
    pub(crate) key_id: String,
    pub(crate) team_id: String,
    pub(crate) topic: String,
}

impl Settings {
    /// The settings in `config`, or the line that says why push to the app
    /// is off: the unset settings by name, or why the key file was refused.
    pub(crate) fn load(config: &Config) -> Result<Settings, String> {
        let console = config.console.as_ref();
        let set = |value: Option<&String>| value.filter(|value| !value.trim().is_empty()).cloned();
        let file = console.and_then(|console| console.apns_key_file.clone());
        let key_id = set(console.and_then(|console| console.apns_key_id.as_ref()));
        let team_id = set(console.and_then(|console| console.apns_team_id.as_ref()));
        let topic = set(console.and_then(|console| console.apns_topic.as_ref()));
        let unset: Vec<&str> = SETTINGS
            .iter()
            .zip([
                file.is_none(),
                key_id.is_none(),
                team_id.is_none(),
                topic.is_none(),
            ])
            .filter_map(|(name, unset)| unset.then_some(*name))
            .collect();
        let (Some(file), Some(key_id), Some(team_id), Some(topic)) = (file, key_id, team_id, topic)
        else {
            return Err(format!(
                "Push to the app is off: set {} in [console]",
                unset.join(", ")
            ));
        };
        Ok(Settings {
            key: ApnsKey::open(&file)?,
            key_id,
            team_id,
            topic,
        })
    }
}

/// Why push to the app is off, for the sheet: the line, and whether it is
/// the key file that was refused, which System shows too. `None` while
/// every setting is set and the key loads.
pub(crate) fn off(config: &Config) -> Option<(String, bool)> {
    let line = Settings::load(config).err()?;
    let refused = line.contains("[console] apns_key_file");
    Some((line, refused))
}

/// Why push to the app is off, for `yardd`'s status and so `yard doctor`
/// (D-1422-1): as [`off`], but the key file is tried whatever the other
/// settings are, and its refusal comes first. [`off`] names the unset
/// settings without trying the key.
pub(crate) fn off_or_key_refused(config: &Config) -> Option<(String, bool)> {
    let file = config.console.as_ref()?.apns_key_file.as_ref();
    match file.and_then(|file| ApnsKey::open(file).err()) {
        Some(line) => Some((line, true)),
        None => off(config),
    }
}

/// The token in use, kept until [`TOKEN_RENEW`] has passed or the key, its
/// id or the team changes.
#[derive(Default)]
pub(crate) struct Tokens {
    held: Option<Held>,
}

struct Held {
    public: Vec<u8>,
    key_id: String,
    team_id: String,
    made_at: Timestamp,
    token: String,
}

impl Tokens {
    /// The token for `settings` at `now`, made anew when the held one is due.
    pub(crate) fn token(&mut self, settings: &Settings, now: Timestamp) -> Result<String, String> {
        let renew = i64::try_from(TOKEN_RENEW.as_millis()).unwrap_or(i64::MAX);
        if let Some(held) = &self.held
            && held.public == settings.key.public()
            && held.key_id == settings.key_id
            && held.team_id == settings.team_id
            && (0..renew).contains(&(now.0 - held.made_at.0))
        {
            return Ok(held.token.clone());
        }
        let token = settings
            .key
            .sign(&settings.key_id, &settings.team_id, now)?;
        self.held = Some(Held {
            public: settings.key.public().to_vec(),
            key_id: settings.key_id.clone(),
            team_id: settings.team_id.clone(),
            made_at: now,
            token: token.clone(),
        });
        Ok(token)
    }
}

/// The fixed line `notice` says in the app: the test's or "needs you" (D-301-1). Never a title.
pub(crate) fn line(notice: &Notice) -> &'static str {
    match notice.why {
        Why::Test => TEST_TITLE,
        Why::NeedsYou | Why::Alert | Why::Reply => NEEDS_YOU_LINE,
    }
}

/// The bytes Apple carries to the device: the role's name, the fixed line,
/// the Needs you count as the badge, `device`, the id of the registration it
/// is sent to, the thread's id when there is one and, for a record to confirm,
/// its name as `confirm`, and nothing else in the clear. A press with
/// `confirm` opens that card in Needs you; one with neither that nor a thread
/// opens the app at home. By `device` the app tells a press on this console's
/// notification from another's: a thread's id or a record's name means
/// something only to the console that sent it. Both ids are strings: the app
/// reads a press through `rune-notify`, which keeps only the string values of
/// a notification's user info. With `sealed`, the encrypted title and card id
/// ride along as `ct` and `enc` with `mutable-content`.
pub(crate) fn payload(
    notice: &Notice,
    badge: usize,
    device: i64,
    sealed: Option<&Sealed>,
) -> Vec<u8> {
    let mut payload = json!({
        "aps": { "alert": { "title": notice.role, "body": line(notice) }, "badge": badge },
        "device": device.to_string(),
    });
    if let Some(thread) = notice.thread {
        payload["thread"] = json!(thread.to_string());
    }
    if let Some(record) = &notice.confirm {
        payload["confirm"] = json!(record);
    }
    if let Some(sealed) = sealed {
        payload["aps"]["mutable-content"] = json!(1);
        payload["ct"] = json!(sealed.ct);
        payload["enc"] = json!(sealed.enc);
    }
    payload.to_string().into_bytes()
}

/// What one request to Apple's push service needs beside the notice.
pub(crate) struct To<'a> {
    /// The device's token, in hex.
    pub(crate) device: &'a str,
    /// The id of the device's registration (`push_subscriptions.id`), which
    /// the app was given when it registered.
    pub(crate) id: i64,
    /// `sandbox` or `production`, as the device registered.
    pub(crate) environment: &'a str,
    /// The device's key, when it registered one: the title is sealed to it.
    pub(crate) key: Option<&'a str>,
    /// `[console] origin`: sealed with the title, naming this console (D-1124-2).
    pub(crate) origin: Option<&'a str>,
    /// `[console] push_hosts`: the host must be one of them.
    pub(crate) hosts: &'a [String],
    pub(crate) topic: &'a str,
    pub(crate) token: &'a str,
    pub(crate) badge: usize,
    /// Seconds the notification is worth delivering.
    pub(crate) ttl: u64,
    pub(crate) now: Timestamp,
}

/// The payload for `to`, its message cut until the whole is within
/// [`PAYLOAD_MAX_BYTES`]. Where it is over with no message left to cut, as
/// with a very long origin, the role-only payload, nothing sealed.
fn fitted(to: &To<'_>, notice: &Notice) -> Vec<u8> {
    let mut notice = notice.clone();
    loop {
        let sealed = to.key.and_then(|key| {
            seal(key, &notice, to.origin)
                .inspect_err(|why| {
                    eprintln!("yardd: notifications: {why}; sent the role-only line")
                })
                .ok()
        });
        let body = payload(&notice, to.badge, to.id, sealed.as_ref());
        let over = body.len().saturating_sub(PAYLOAD_MAX_BYTES);
        match &notice.text {
            Some(text) if over > 0 && !text.is_empty() => {
                // Base64 writes 3 bytes of the message as 4.
                let max = text.len().saturating_sub(over * 3 / 4 + 8);
                notice.text = Some(cut_words(text, max));
            }
            _ if over > 0 => return payload(&notice, to.badge, to.id, None),
            _ => return body,
        }
    }
}

/// The HTTP/2 request that carries `notice` to one device. A newer
/// notification for a thread replaces the older on the device. A key that
/// cannot be sealed to sends the role-only payload, and says so in the log
/// without the key.
pub(crate) fn request(
    to: &To<'_>,
    notice: &Notice,
) -> Result<ureq::http::Request<Vec<u8>>, String> {
    check_token(to.device)?;
    let host = host_for(to.environment).ok_or_else(|| {
        format!(
            "environment {:?} is not sandbox or production",
            to.environment
        )
    })?;
    if !to.hosts.iter().any(|listed| listed == host) {
        return Err(format!("{host} is not one of [console] push_hosts"));
    }
    let expires = to.now.0.div_euclid(1000) + i64::try_from(to.ttl).unwrap_or(0);
    let priority = match notice.why {
        Why::Test => "10",
        _ => "5",
    };
    let mut builder = ureq::http::Request::post(format!("https://{host}/3/device/{}", to.device))
        .version(ureq::http::Version::HTTP_2)
        .header("authorization", format!("bearer {}", to.token))
        .header("apns-topic", to.topic)
        .header("apns-push-type", "alert")
        .header("apns-priority", priority)
        .header("apns-expiration", expires.to_string())
        .header("content-type", "application/json");
    if let Some(thread) = notice.thread {
        builder = builder.header("apns-collapse-id", format!("thread-{thread}"));
    }
    builder
        .body(fitted(to, notice))
        .map_err(|error| format!("building the push: {error}"))
}
