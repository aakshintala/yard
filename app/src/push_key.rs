//! The notification key (app.md, Encrypted notifications; D-311-1): the P-256 key pair whose
//! public half the app sends as `key` with its subscription, and the rule the notification
//! extension follows to show the thread's title and the message `yardd` sealed to it. Plain Rust, so both rules
//! are tested on any host; where the private half is kept is a [`Store`], the Keychain on a
//! device (`platform/keychain.rs`).
//!
//! The extension (`src/bin/notify.rs`) includes this file by path rather than linking the app's
//! library, so it links none of Rune.

use std::sync::{Mutex, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use hpke::{Deserializable as _, Kem as _, Serializable as _};

/// The info string `yardd` seals under.
#[cfg_attr(not(any(target_os = "macos", target_os = "ios")), allow(dead_code))]
pub(crate) const INFO: &[u8] = b"yard notification v1";

type Kem = hpke::kem::DhP256HkdfSha256;
#[cfg_attr(not(any(target_os = "macos", target_os = "ios")), allow(dead_code))]
type Kdf = hpke::kdf::HkdfSha256;
#[cfg_attr(not(any(target_os = "macos", target_os = "ios")), allow(dead_code))]
type Aead = hpke::aead::AesGcm128;
type PrivateKey = <Kem as hpke::Kem>::PrivateKey;

/// The store could not be read or written.
#[derive(Debug)]
pub(crate) struct Unavailable;

/// Where the private half is kept: the Keychain group the app and its extension share.
pub(crate) trait Store {
    /// The private half, `None` when none is kept; `Err` when the store could not be read, which
    /// is not the same as empty (a locked device, a missing entitlement).
    fn get(&self) -> Result<Option<Vec<u8>>, Unavailable>;
    /// Keeps `key` in place of any earlier one.
    fn put(&self, key: &[u8]) -> Result<(), Unavailable>;
}

/// The public half to send as `key`: the raw X9.63 point in standard base64. The pair is made the
/// first time and kept, so each later call gives the same key. `None` when the store cannot be
/// read, or the new pair cannot be kept: a key whose private half is lost could never be opened,
/// so none is sent and the device gets the role-only line. A kept key that does not parse is
/// replaced. One at a time: the subscription is sent from more than one place (the system's
/// permission answer and the push address each send it, on a worker apiece), and two that both found the
/// store empty would each make a pair, the later replacing the first's private half after the
/// first's public half was sent.
pub(crate) fn public(store: &dyn Store) -> Option<String> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let kept = store.get().ok()?;
    if let Some(sk) = kept.as_deref().and_then(|b| PrivateKey::from_bytes(b).ok()) {
        return Some(STANDARD.encode(Kem::sk_to_pk(&sk).to_bytes()));
    }
    let (sk, pk) = Kem::gen_keypair();
    store.put(&sk.to_bytes()).ok()?;
    Some(STANDARD.encode(pk.to_bytes()))
}

/// What `yardd` sealed: the thread's title, the card the notification is about, the origin of
/// the console that sent it (D-1124-2), which the buttons write to and no other, and the start of
/// the message with the subtitle to show over it (D-1505-1).
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[cfg_attr(not(any(target_os = "macos", target_os = "ios")), allow(dead_code))]
pub(crate) struct Sealed {
    pub(crate) title: String,
    pub(crate) card_id: Option<String>,
    #[serde(default)]
    pub(crate) origin: Option<String>,
    /// The thread's title, when it is not said by the role or the text already. Sent only with
    /// `text`.
    #[serde(default)]
    pub(crate) subtitle: Option<String>,
    /// The start of the message: empty when there is nothing to say, none from a `yardd` from
    /// before it and on the test.
    #[serde(default)]
    pub(crate) text: Option<String>,
}

/// What the extension shows for a notification whose user info holds `ct` and `enc`: what was
/// sealed, or `None`, which leaves the role-only line as it came. `None` with no `ct` or `enc` (an
/// old subscription, a device that sent no key), no key kept or one that cannot be read, or a
/// sealed text that does not open or parse.
#[cfg_attr(not(any(target_os = "macos", target_os = "ios")), allow(dead_code))]
pub(crate) fn open(ct: Option<&str>, enc: Option<&str>, store: &dyn Store) -> Option<Sealed> {
    let (ct, enc) = (STANDARD.decode(ct?).ok()?, STANDARD.decode(enc?).ok()?);
    let sk = PrivateKey::from_bytes(&store.get().ok()??).ok()?;
    let enc = <Kem as hpke::Kem>::EncappedKey::from_bytes(&enc).ok()?;
    let plain =
        hpke::single_shot_open::<Aead, Kdf, Kem>(&hpke::OpModeR::Base, &sk, &enc, INFO, &ct, b"")
            .ok()?;
    serde_json::from_slice(&plain).ok()
}

/// The notification as the extension edits it: the user info `yardd` sent, and the body and card
/// id shown. The extension gives the system's content (`src/bin/notify.rs`); a test gives its own.
#[cfg_attr(not(any(target_os = "macos", target_os = "ios")), allow(dead_code))]
pub(crate) trait Content {
    /// The string in the user info under `key`; `None` when there is none or it is not a string.
    fn info(&self, key: &str) -> Option<String>;
    /// Sets the line under the title.
    fn set_subtitle(&mut self, subtitle: &str);
    /// Replaces the body.
    fn set_body(&mut self, body: &str);
    /// Adds `key` to the user info with `value`, keeping what else is there.
    fn set_info(&mut self, key: &str, value: &str);
}

/// What the extension does to a notification: when its `ct` opens under the key in `store`, the
/// body becomes the start of the message, under the subtitle if it names one, and the card id and
/// console origin, if it names them, join the user info, and this gives `true`. The title stays
/// the role's name. With no `text` the body becomes the thread's title, and with an empty one the
/// line stays as it came, under the subtitle. When nothing opens the notification is left as it came, the role-only
/// line (D-1152-1).
#[cfg_attr(not(any(target_os = "macos", target_os = "ios")), allow(dead_code))]
pub(crate) fn present(content: &mut dyn Content, store: &dyn Store) -> bool {
    let (ct, enc) = (content.info("ct"), content.info("enc"));
    let Some(sealed) = open(ct.as_deref(), enc.as_deref(), store) else {
        return false;
    };
    match sealed.text.as_deref() {
        None => content.set_body(&sealed.title),
        Some(text) => {
            if !text.is_empty() {
                content.set_body(text);
            }
            if let Some(subtitle) = &sealed.subtitle {
                content.set_subtitle(subtitle);
            }
        }
    }
    if let Some(card) = &sealed.card_id {
        content.set_info("card_id", card);
    }
    if let Some(origin) = &sealed.origin {
        content.set_info("origin", origin);
    }
    true
}

/// A store in memory, for the tests of this file and of the subscription that uses the key.
#[cfg(test)]
pub(crate) mod memory {
    use super::{Store, Unavailable};
    use std::sync::Mutex;

    #[derive(Default)]
    pub(crate) struct Memory {
        pub(crate) key: Mutex<Option<Vec<u8>>>,
        pub(crate) unreadable: bool,
        pub(crate) full: bool,
        /// Sleeps in `get` while empty, so that callers overlap.
        pub(crate) slow: bool,
        pub(crate) puts: Mutex<u32>,
    }

    impl Store for Memory {
        fn get(&self) -> Result<Option<Vec<u8>>, Unavailable> {
            if self.unreadable {
                return Err(Unavailable);
            }
            let kept = self.key.lock().unwrap().clone();
            if self.slow && kept.is_none() {
                std::thread::sleep(std::time::Duration::from_millis(30));
            }
            Ok(kept)
        }
        fn put(&self, key: &[u8]) -> Result<(), Unavailable> {
            if self.full {
                return Err(Unavailable);
            }
            *self.puts.lock().unwrap() += 1;
            *self.key.lock().unwrap() = Some(key.to_vec());
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::memory::Memory;
    use super::*;

    fn puts(store: &Memory) -> u32 {
        *store.puts.lock().unwrap()
    }

    /// Seals as `yardd` does (`yard/src/push/apns.rs`, `seal`).
    fn seal(key: &str, plain: &str) -> (String, String) {
        let pk = <Kem as hpke::Kem>::PublicKey::from_bytes(&STANDARD.decode(key).unwrap()).unwrap();
        let (enc, ct) = hpke::single_shot_seal::<Aead, Kdf, Kem>(
            &hpke::OpModeS::Base,
            &pk,
            INFO,
            plain.as_bytes(),
            b"",
        )
        .unwrap();
        (STANDARD.encode(ct), STANDARD.encode(enc.to_bytes()))
    }

    #[test]
    fn the_key_is_made_once_and_the_same_public_half_is_given_after() {
        let store = Memory::default();
        let first = public(&store).unwrap();
        let raw = STANDARD.decode(&first).unwrap();
        assert_eq!((raw.len(), raw[0]), (65, 4), "raw uncompressed X9.63 point");
        assert_eq!(public(&store).as_deref(), Some(first.as_str()));
        assert_eq!(puts(&store), 1);
    }

    #[test]
    fn no_key_is_sent_when_the_store_cannot_be_read_or_kept() {
        let unreadable = Memory {
            unreadable: true,
            ..Memory::default()
        };
        assert_eq!(public(&unreadable), None);
        assert_eq!(puts(&unreadable), 0, "an unreadable key is never replaced");
        let full = Memory {
            full: true,
            ..Memory::default()
        };
        assert_eq!(public(&full), None);
    }

    #[test]
    fn a_kept_key_that_does_not_parse_is_replaced() {
        let store = Memory::default();
        *store.key.lock().unwrap() = Some(vec![0; 32]);
        assert!(public(&store).is_some());
        assert_eq!(puts(&store), 1);
        assert_ne!(store.key.lock().unwrap().as_deref(), Some(&[0u8; 32][..]));
    }

    #[test]
    fn what_yardd_sealed_to_the_key_opens_to_its_title_and_card() {
        let store = Memory::default();
        let key = public(&store).unwrap();
        let (ct, enc) = seal(&key, r#"{"title":"Fix the flaky test","card_id":"42"}"#);
        assert_eq!(
            open(Some(&ct), Some(&enc), &store),
            Some(Sealed {
                title: "Fix the flaky test".into(),
                card_id: Some("42".into()),
                origin: None,
                subtitle: None,
                text: None
            })
        );
        let (ct, enc) = seal(&key, r#"{"title":"Test notification","card_id":null}"#);
        assert_eq!(open(Some(&ct), Some(&enc), &store).unwrap().card_id, None);
    }

    #[test]
    fn the_role_only_line_stays_when_anything_is_missing_or_does_not_open() {
        let store = Memory::default();
        let key = public(&store).unwrap();
        let (ct, enc) = seal(&key, r#"{"title":"T","card_id":"1"}"#);
        // An old subscription: no ct or enc.
        assert_eq!(open(None, None, &store), None);
        assert_eq!(open(Some(&ct), None, &store), None);
        // No key kept, or one that cannot be read.
        assert_eq!(open(Some(&ct), Some(&enc), &Memory::default()), None);
        let unreadable = Memory {
            unreadable: true,
            ..Memory::default()
        };
        assert_eq!(open(Some(&ct), Some(&enc), &unreadable), None);
        // Sealed to another key.
        let other = Memory::default();
        public(&other).unwrap();
        assert_eq!(open(Some(&ct), Some(&enc), &other), None);
        // Tampered, not base64, or not the JSON yardd seals.
        let mut bad = STANDARD.decode(&ct).unwrap();
        bad[0] ^= 1;
        assert_eq!(open(Some(&STANDARD.encode(bad)), Some(&enc), &store), None);
        assert_eq!(open(Some("not base64!"), Some(&enc), &store), None);
        let (ct, enc) = seal(&key, "plain text");
        assert_eq!(open(Some(&ct), Some(&enc), &store), None);
    }

    #[test]
    fn subscriptions_that_overlap_on_the_first_time_send_the_one_key_that_is_kept() {
        let store = Memory {
            slow: true,
            ..Memory::default()
        };
        let sent: Vec<Option<String>> = std::thread::scope(|s| {
            let each: Vec<_> = (0..6).map(|_| s.spawn(|| public(&store))).collect();
            each.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert!(sent[0].is_some());
        assert!(sent.iter().all(|k| *k == sent[0]), "{sent:?}");
        assert_eq!(puts(&store), 1, "the pair is made once");
        let kept = store.key.lock().unwrap().clone().unwrap();
        let sk = PrivateKey::from_bytes(&kept).unwrap();
        assert_eq!(
            sent[0].as_deref(),
            Some(STANDARD.encode(Kem::sk_to_pk(&sk).to_bytes()).as_str()),
            "the key sent is the kept private half's"
        );
    }

    /// A notification's content with its user info, subtitle and body.
    #[derive(Default)]
    struct Fake {
        info: std::collections::HashMap<String, String>,
        body: Option<String>,
        subtitle: Option<String>,
        /// What the notification's category is; the extension leaves it as it came.
        category: Option<String>,
    }

    impl Content for Fake {
        fn info(&self, key: &str) -> Option<String> {
            self.info.get(key).cloned()
        }
        fn set_subtitle(&mut self, subtitle: &str) {
            self.subtitle = Some(subtitle.into());
        }
        fn set_body(&mut self, body: &str) {
            self.body = Some(body.into());
        }
        fn set_info(&mut self, key: &str, value: &str) {
            self.info.insert(key.into(), value.into());
        }
    }

    fn arrived(key: &str, plain: &str) -> Fake {
        let (ct, enc) = seal(key, plain);
        Fake {
            info: [("ct", ct), ("enc", enc), ("thread", "9".into())]
                .map(|(k, v)| (k.to_owned(), v))
                .into(),
            body: None,
            subtitle: None,
            category: Some("other".into()),
        }
    }

    #[test]
    fn a_notification_that_opens_shows_the_title_and_carries_the_card_id() {
        let store = Memory::default();
        let key = public(&store).unwrap();
        let mut content = arrived(
            &key,
            r#"{"title":"Fix the flaky test","card_id":"42","origin":"https://box.example"}"#,
        );
        assert!(present(&mut content, &store));
        assert_eq!(content.body.as_deref(), Some("Fix the flaky test"));
        assert_eq!(content.info("card_id").as_deref(), Some("42"));
        assert_eq!(
            content.info("origin").as_deref(),
            Some("https://box.example"),
            "the console that sent it (D-1124-2)"
        );
        assert_eq!(
            content.category.as_deref(),
            Some("other"),
            "left as it came"
        );
        assert_eq!(
            content.info("thread").as_deref(),
            Some("9"),
            "the rest stays"
        );
        assert_eq!(content.subtitle, None, "no `text`: as before");
        // A title with no card.
        let mut content = arrived(&key, r#"{"title":"T","card_id":null}"#);
        assert!(present(&mut content, &store));
        assert_eq!(content.body.as_deref(), Some("T"));
        assert_eq!(content.info("card_id"), None);
        assert_eq!(content.info("origin"), None);
    }

    #[test]
    fn a_notification_with_text_shows_the_thread_under_the_role_and_the_message() {
        let store = Memory::default();
        let key = public(&store).unwrap();
        let mut content = arrived(
            &key,
            r#"{"title":"Docs","card_id":"42","subtitle":"Docs","text":"Ready to ship."}"#,
        );
        assert!(present(&mut content, &store));
        assert_eq!(content.subtitle.as_deref(), Some("Docs"));
        assert_eq!(content.body.as_deref(), Some("Ready to ship."));
        assert_eq!(content.info("card_id").as_deref(), Some("42"));
        // `yardd` left the subtitle out.
        let mut content = arrived(
            &key,
            r#"{"title":"Ship it?","card_id":"42","text":"Ship it?"}"#,
        );
        assert!(present(&mut content, &store));
        assert_eq!(content.subtitle, None);
        assert_eq!(content.body.as_deref(), Some("Ship it?"));
        // Nothing to say: the line stays as it came under the thread's title, and a press
        // still knows the card.
        let mut content = arrived(
            &key,
            r#"{"title":"Docs","card_id":"42","subtitle":"Release notes","text":""}"#,
        );
        assert!(present(&mut content, &store));
        assert_eq!(
            (content.subtitle.as_deref(), content.body.as_deref()),
            (Some("Release notes"), None)
        );
        assert_eq!(content.info("card_id").as_deref(), Some("42"));
    }

    #[test]
    fn a_notification_that_does_not_open_is_left_as_it_came() {
        let store = Memory::default();
        let key = public(&store).unwrap();
        let mut sealed = arrived(&key, r#"{"title":"T","card_id":"1"}"#);
        // Sealed to a key this device does not hold.
        let other = Memory::default();
        public(&other).unwrap();
        assert!(!present(&mut sealed, &other));
        assert_eq!(sealed.body, None, "no key that opens it");
        assert_eq!(sealed.category.as_deref(), Some("other"), "left as it came");
        // Garbled.
        assert_eq!(sealed.subtitle, None);
        sealed.info.get_mut("ct").unwrap().insert(0, '!');
        assert!(!present(&mut sealed, &store));
        assert_eq!(sealed.body, None);
        assert_eq!(sealed.info.get("card_id"), None);
        assert_eq!(sealed.category.as_deref(), Some("other"), "left as it came");
        // No key kept, or one the store can not read.
        for store in [
            Memory::default(),
            Memory {
                unreadable: true,
                ..Memory::default()
            },
        ] {
            let mut content = arrived(&key, r#"{"title":"T","card_id":"1"}"#);
            assert!(!present(&mut content, &store));
            assert_eq!(content.body, None);
            assert_eq!(content.category.as_deref(), Some("other"));
        }
        // An old subscription: nothing sealed at all.
        let mut old = Fake::default();
        assert!(!present(&mut old, &store));
        assert_eq!((old.body, old.info.len()), (None, 0));
    }
}
