//! The notification key (app.md, Encrypted notifications; D-311-1): the P-256 key pair whose
//! public half the app sends as `key` with its subscription, and the rule the notification
//! extension follows to show the thread's title `yardd` sealed to it. Plain Rust, so both rules
//! are tested on any host; where the private half is kept is a [`Store`], the Keychain on a
//! device (`platform/keychain.rs`).
//!
//! The extension (`src/bin/notify.rs`) includes this file by path rather than linking the app's
//! library, so it links none of Rune.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use hpke::{Deserializable as _, Kem as _, Serializable as _};

/// The info string `yardd` seals under.
pub const INFO: &[u8] = b"yard notification v1";

type Kem = hpke::kem::DhP256HkdfSha256;
type Kdf = hpke::kdf::HkdfSha256;
type Aead = hpke::aead::AesGcm128;
type PrivateKey = <Kem as hpke::Kem>::PrivateKey;

/// The store could not be read or written.
#[derive(Debug)]
pub struct Unavailable;

/// Where the private half is kept: the Keychain group the app and its extension share.
pub trait Store {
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
/// replaced.
pub fn public(store: &dyn Store) -> Option<String> {
    let kept = store.get().ok()?;
    if let Some(sk) = kept.as_deref().and_then(|b| PrivateKey::from_bytes(b).ok()) {
        return Some(STANDARD.encode(Kem::sk_to_pk(&sk).to_bytes()));
    }
    let (sk, pk) = Kem::gen_keypair();
    store.put(&sk.to_bytes()).ok()?;
    Some(STANDARD.encode(pk.to_bytes()))
}

/// What `yardd` sealed: the title to show and the card the notification is about.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct Sealed {
    pub title: String,
    pub card_id: Option<String>,
}

/// What the extension shows for a notification whose user info holds `ct` and `enc`: what was
/// sealed, or `None`, which leaves the role-only line as it came. `None` with no `ct` or `enc` (an
/// old subscription, a device that sent no key), no key kept or one that cannot be read, or a
/// sealed text that does not open or parse.
pub fn open(ct: Option<&str>, enc: Option<&str>, store: &dyn Store) -> Option<Sealed> {
    let (ct, enc) = (STANDARD.decode(ct?).ok()?, STANDARD.decode(enc?).ok()?);
    let sk = PrivateKey::from_bytes(&store.get().ok()??).ok()?;
    let enc = <Kem as hpke::Kem>::EncappedKey::from_bytes(&enc).ok()?;
    let plain =
        hpke::single_shot_open::<Aead, Kdf, Kem>(&hpke::OpModeR::Base, &sk, &enc, INFO, &ct, b"")
            .ok()?;
    serde_json::from_slice(&plain).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    struct Memory {
        key: RefCell<Option<Vec<u8>>>,
        unreadable: bool,
        full: bool,
        puts: Cell<u32>,
    }

    impl Store for Memory {
        fn get(&self) -> Result<Option<Vec<u8>>, Unavailable> {
            if self.unreadable {
                return Err(Unavailable);
            }
            Ok(self.key.borrow().clone())
        }
        fn put(&self, key: &[u8]) -> Result<(), Unavailable> {
            if self.full {
                return Err(Unavailable);
            }
            self.puts.set(self.puts.get() + 1);
            *self.key.borrow_mut() = Some(key.to_vec());
            Ok(())
        }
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
        assert_eq!(store.puts.get(), 1);
    }

    #[test]
    fn no_key_is_sent_when_the_store_cannot_be_read_or_kept() {
        let unreadable = Memory {
            unreadable: true,
            ..Memory::default()
        };
        assert_eq!(public(&unreadable), None);
        assert_eq!(
            unreadable.puts.get(),
            0,
            "an unreadable key is never replaced"
        );
        let full = Memory {
            full: true,
            ..Memory::default()
        };
        assert_eq!(public(&full), None);
    }

    #[test]
    fn a_kept_key_that_does_not_parse_is_replaced() {
        let store = Memory::default();
        *store.key.borrow_mut() = Some(vec![0; 32]);
        assert!(public(&store).is_some());
        assert_eq!(store.puts.get(), 1);
        assert_ne!(store.key.borrow().as_deref(), Some(&[0u8; 32][..]));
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
                card_id: Some("42".into())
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
}
