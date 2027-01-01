//! In-memory private network for contract tests.
use super::*;
use std::sync::Mutex;

#[derive(Default)]
struct Data {
    devices: Vec<Device>,
    next: u64,
    lose_remove: bool,
    removes: usize,
    silent: bool,
}
#[derive(Default)]
pub struct Fake {
    data: Mutex<Data>,
}
impl Fake {
    fn lock(&self) -> std::sync::MutexGuard<'_, Data> {
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Look-ups get no answer from here on.
    pub fn silence(&self) {
        self.lock().silent = true;
    }
    pub fn insert(&self, device: Device) {
        self.lock().devices.push(device);
    }
    /// How often `remove` was called.
    pub fn removes(&self) -> usize {
        self.lock().removes
    }
    pub fn lose_next_remove_answer(&self) {
        self.lock().lose_remove = true;
    }
}
impl PrivateNetwork for Fake {
    fn join_key(&self) -> Result<JoinKey> {
        let mut d = self.lock();
        d.next += 1;
        Ok(JoinKey::new(format!("fake-key-{}", d.next)))
    }
    fn find(&self, name: &str) -> Result<Vec<Device>> {
        if self.lock().silent {
            return Err(Failure::NoAnswer);
        }
        Ok(self
            .lock()
            .devices
            .iter()
            .filter(|d| d.name == name)
            .cloned()
            .collect())
    }
    fn remove(&self, id: &str) -> Result<()> {
        let mut d = self.lock();
        d.removes += 1;
        let before = d.devices.len();
        d.devices.retain(|device| device.id != id);
        if before == d.devices.len() {
            return Err(Failure::Gone);
        }
        if std::mem::take(&mut d.lose_remove) {
            Err(Failure::NoAnswer)
        } else {
            Ok(())
        }
    }
}
