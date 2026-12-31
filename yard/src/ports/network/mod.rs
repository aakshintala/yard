//! Private-network facts and operations for rented machines.
//! Adapters issue a single-use, ten-minute, preapproved, non-ephemeral key
//! tagged `tag:yard-rented`, find devices and remove an identified device.

pub mod fake;
pub mod tailscale;

pub use crate::values::rental::{Failure, Result};

/// A join credential. It must never be rendered in logs or test failures.
#[derive(Clone, PartialEq, Eq)]
pub struct JoinKey(String);
impl JoinKey {
    pub fn new(value: String) -> Self {
        Self(value)
    }
    pub fn expose(&self) -> &str {
        &self.0
    }
}
impl std::fmt::Debug for JoinKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}
impl std::fmt::Display for JoinKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
}

/// Each adapter must bound every call; a lost answer may have taken effect.
pub trait PrivateNetwork: Send + Sync {
    fn join_key(&self) -> Result<JoinKey>;
    fn find(&self, name: &str) -> Result<Vec<Device>>;
    fn remove(&self, id: &str) -> Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;
    mod tailscale_tests;
    fn shared(port: &dyn PrivateNetwork, setup: impl FnOnce() -> Device) {
        let key = port.join_key().unwrap();
        assert!(!format!("{key:?} {key}").contains(key.expose()));
        assert!(port.find("missing").unwrap().is_empty());
        assert_eq!(port.remove("missing"), Err(Failure::Gone));
        let device = setup();
        assert!(port.find(&device.name).unwrap().contains(&device));
        assert_eq!(port.remove(&device.id), Ok(()));
        assert!(!port.find(&device.name).unwrap().contains(&device));
        assert_eq!(port.remove(&device.id), Err(Failure::Gone));
    }
    #[test]
    fn fake_contract() {
        let fake = fake::Fake::default();
        shared(&fake, || {
            let device = Device {
                id: "shared-one".into(),
                name: "shared-host".into(),
            };
            fake.insert(device.clone());
            device
        });
        fake.insert(Device {
            id: "one".into(),
            name: "host".into(),
        });
        assert_eq!(fake.find("host").unwrap().len(), 1);
        fake.lose_next_remove_answer();
        assert_eq!(fake.remove("one"), Err(Failure::NoAnswer));
        assert!(fake.find("host").unwrap().is_empty());
        assert_eq!(fake.remove("one"), Err(Failure::Gone));
    }
}
