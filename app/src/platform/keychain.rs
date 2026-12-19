//! The notification key's private half in the Keychain (app.md, Encrypted notifications): a
//! generic password in the access group the app and its notification extension both list in
//! `keychain-access-groups` (`install.py`, `entitlements`), so the extension reads what the app
//! wrote. It can be read after the first unlock since a restart and never leaves the device, so
//! the extension opens a notification that arrives while the iPhone is locked.
//!
//! The extension (`src/bin/notify.rs`) includes this file by path, as it does `push_key.rs`.

use security_framework::access_control::{ProtectionMode, SecAccessControl};
use security_framework::base::Error;
use security_framework::passwords::{self, PasswordOptions};

use crate::push_key::{Store, Unavailable};

/// The Keychain item: its service and account.
const SERVICE: &str = "yard-notification-key";
const ACCOUNT: &str = "p256";
/// `errSecItemNotFound`.
const NOT_FOUND: i32 = -25300;

/// The Keychain as the key's [`Store`]. The item goes to the app's default access
/// group, the first of its `keychain-access-groups`, which the app and the extension share.
pub struct Keychain;

impl Keychain {
    fn options() -> PasswordOptions {
        let mut o = PasswordOptions::new_generic_password(SERVICE, ACCOUNT);
        o.set_access_synchronized(Some(false));
        o
    }
}

impl Store for Keychain {
    fn get(&self) -> Result<Option<Vec<u8>>, Unavailable> {
        match passwords::generic_password(Self::options()) {
            Ok(key) => Ok(Some(key)),
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(_) => Err(Unavailable),
        }
    }

    fn put(&self, key: &[u8]) -> Result<(), Unavailable> {
        // Delete first: an update would keep the earlier item's protection.
        match passwords::delete_generic_password_options(Self::options()) {
            Ok(()) => {}
            Err(e) if e.code() == NOT_FOUND => {}
            Err(_) => return Err(Unavailable),
        }
        let mut o = Self::options();
        let access = SecAccessControl::create_with_protection(
            Some(ProtectionMode::AccessibleAfterFirstUnlockThisDeviceOnly),
            0,
        )
        .map_err(|_: Error| Unavailable)?;
        o.set_access_control(access);
        passwords::set_generic_password_options(key, o).map_err(|_| Unavailable)
    }
}
