//! The test slots of one host (ci-throughput.md section 5): a split check's
//! `check_test` runs in one, apart from the build slots, once its build has
//! passed and freed its build slot. Their guards (CPU, the repo's
//! `test_mem_gb` and `test_free_gb`), the checks launched to build alone,
//! and the build slot each ticket last used, which its next build prefers.
//! Edited for who takes a test slot and when; the build slots stay in
//! `slots.rs`.

use super::*;

/// The test slots of a host, kept with its build slots under one lock, so a
/// guard reads both pools' promises at once.
#[derive(Default)]
pub(in crate::service::gate) struct TestPool {
    /// `[hosts.<h>] test_slots`; 0 runs a split check whole in its build
    /// slot.
    cap: u32,
    /// `[hosts.<h>] test_slot_threads`, passed as `NEXTEST_TEST_THREADS`.
    threads: Option<u32>,
    /// The checks holding a test slot, by key, each with its number, from
    /// 1, and what it was promised.
    held: HashMap<String, (u32, Need)>,
    /// The checks launched to build alone, by handle, each with its key and
    /// need: each asks for a test slot when its build passes. In memory;
    /// after a restart `reserve_unfinished` marks the checks it finds
    /// waiting for tests again, and restores the test slot of each it finds
    /// testing ([`BuildSlots::restore_test`]).
    split: HashMap<JobHandle, (String, Need)>,
}

impl TestPool {
    /// Live split checks, including the gap between their build and tests.
    pub(super) fn needs(&self) -> impl Iterator<Item = &Need> {
        self.held
            .values()
            .map(|(_, need)| need)
            .chain(self.split.values().map(|(_, need)| need))
    }

    /// The keys of the checks holding a test slot.
    pub(super) fn keys(&self) -> impl Iterator<Item = &String> {
        self.held.keys()
    }

    /// Give back the test slot `key` holds; whether it held one.
    pub(super) fn free(&mut self, key: &str) -> bool {
        self.split.retain(|_, (held, _)| held != key);
        self.held.remove(key).is_some()
    }

    /// The memory and disk the checks in test slots were promised.
    pub(super) fn promised(&self) -> (u64, u64) {
        self.held.values().fold((0, 0), |(mem, disk), (_, need)| {
            (mem + need.test_mem_mb, disk + need.test_disk_gb)
        })
    }

    fn lowest_free(&self) -> u32 {
        (1..)
            .find(|number| !self.held.values().any(|(held, _)| held == number))
            .unwrap_or(1)
    }
}

impl Taken {
    /// What holds a split check's tests from a test slot now, or `None`
    /// when one is free to it: the pool full, or the host unread, past its
    /// CPU ceiling, or short of the repo's `test_mem_gb` or `test_free_gb`
    /// over what is promised to builds and tests running.
    fn test_held(&self, need: &Need) -> Option<HeldBack> {
        if self.tests.held.len() >= self.tests.cap as usize {
            return Some(HeldBack::TestsFull {
                cap: self.tests.cap,
            });
        }
        let test = |why: HeldBack| Some(HeldBack::Test { why: Box::new(why) });
        if self.restoring {
            return test(HeldBack::Restoring);
        }
        if self.unread {
            return test(HeldBack::Unread);
        }
        let gauges = self.gauges.as_ref()?;
        if let Some(why) = gauges.passed(Limit::Cpu) {
            return test(HeldBack::Guard {
                limit: Limit::Cpu,
                why,
            });
        }
        let (tests_mem, tests_disk) = self.tests.promised();
        if need.test_mem_mb > 0
            && let Some(memory) = gauges.memory
        {
            let builds: u64 = self.keys.values().map(|held| held.mem_mb).sum();
            let have_mb = memory.avail_mb.saturating_sub(builds + tests_mem);
            let need_mb = need.test_mem_mb + gauges.floor_mb();
            if have_mb < need_mb {
                return test(HeldBack::Memory { have_mb, need_mb });
            }
        }
        if need.test_disk_gb > 0
            && let Some(disk) = gauges.lanes_disk()
        {
            let builds: u64 = self.keys.values().map(|held| held.disk_gb).sum();
            let have_gb = disk.free_gb.saturating_sub(builds + tests_disk);
            let need_gb = need.test_disk_gb + disk.min_free_gb;
            if have_gb < need_gb {
                return test(HeldBack::Disk { have_gb, need_gb });
            }
        }
        None
    }

    /// The build slot a build needing `need` takes: the one its ticket's
    /// last build used, when it is free, since its directory holds most of
    /// that build; else the lowest free. It never waits for its own.
    pub(super) fn preferred_free(&self, need: &Need) -> u32 {
        need.ticket
            .and_then(|ticket| self.last_slot.get(&ticket).copied())
            .filter(|number| !self.numbers.values().any(|held| held == number))
            .unwrap_or_else(|| self.lowest_free())
    }
}

impl BuildSlots {
    /// Set the host's test slots and the threads each gets.
    pub(crate) fn set_test_caps(&self, cap: u32, threads: Option<u32>) {
        let mut taken = self.lock();
        taken.tests.cap = cap;
        taken.tests.threads = threads;
        self.changed.notify_all();
    }

    /// The host's test slots: 0 runs a split check whole in its build slot.
    pub(crate) fn test_cap(&self) -> u32 {
        self.lock().tests.cap
    }

    /// The `NEXTEST_TEST_THREADS` a test slot's `check_test` gets.
    pub(crate) fn test_threads(&self) -> Option<u32> {
        self.lock().tests.threads
    }

    /// The check `key`, launched under `handle`, builds alone: when its
    /// build passes it asks for a test slot needing `need`.
    pub(in crate::service) fn mark_split(&self, handle: &JobHandle, key: &str, need: Need) {
        let mut taken = self.lock();
        taken
            .tests
            .split
            .insert(handle.clone(), (key.to_string(), need));
    }

    /// A split check found running after a restart is in its test half, in
    /// test slot `number`: hold the slot for it as before the restart, with
    /// what it was promised, so no other check takes its checkout.
    pub(crate) fn restore_test(&self, handle: &JobHandle, key: &str, number: u32, need: Need) {
        let mut taken = self.lock();
        taken
            .tests
            .split
            .insert(handle.clone(), (key.to_string(), need.clone()));
        taken.tests.held.insert(key.to_string(), (number, need));
    }

    /// The key and need of the split check under `handle`: its handle's
    /// own name, needing nothing, for one launched before a restart.
    pub(in crate::service) fn split_of(&self, handle: &JobHandle) -> (String, Need) {
        let taken = self.lock();
        match taken.tests.split.get(handle) {
            Some(split) => split.clone(),
            None => (handle.0.clone(), Need::default()),
        }
    }

    /// Take a test slot for the check `key`, waiting at most `bound` while
    /// one is full or a guard holds it, with `noted` told each new cause.
    /// The slot's number, from 1, or what held it at the bound. A key that
    /// holds one already has it again.
    pub(in crate::service) fn take_test(
        &self,
        key: &str,
        need: &Need,
        bound: Duration,
        noted: &dyn Fn(&HeldBack),
    ) -> Result<u32, HeldBack> {
        let deadline = Instant::now() + bound;
        let mut cause = None;
        let mut taken = self.lock();
        loop {
            if let Some((number, _)) = taken.tests.held.get(key) {
                return Ok(*number);
            }
            let Some(why) = taken.test_held(need) else {
                let number = taken.tests.lowest_free();
                taken
                    .tests
                    .held
                    .insert(key.to_string(), (number, need.clone()));
                self.changed.notify_all();
                return Ok(number);
            };
            if let HeldBack::Test { why } = &why
                && let HeldBack::Guard { limit, .. } = why.as_ref()
            {
                taken.guarded.entry(*limit).or_default().extend(need.ticket);
            }
            if cause != Some(why.cause()) {
                cause = Some(why.cause());
                drop(taken);
                noted(&why);
                taken = self.lock();
                continue;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(why);
            }
            taken = self
                .changed
                .wait_timeout(taken, left.min(Duration::from_millis(250)))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// The number of the test slot `key` holds.
    #[cfg(test)]
    pub(crate) fn test_number(&self, key: &str) -> Option<u32> {
        self.lock().tests.held.get(key).map(|(number, _)| *number)
    }

    /// The split check under `handle` ended: free its test slot.
    pub(in crate::service::gate) fn end_split(&self, handle: &JobHandle) {
        let mut taken = self.lock();
        let key = taken.tests.split.remove(handle).map(|(key, _)| key);
        let freed = [key.as_deref(), Some(handle.0.as_str())]
            .into_iter()
            .flatten()
            .any(|key| taken.tests.held.remove(key).is_some());
        if freed {
            self.changed.notify_all();
        }
    }

    /// Free the test slot `key` holds, and forget its split.
    pub(in crate::service::gate) fn free_test(&self, key: &str) {
        if self.lock().tests.free(key) {
            self.changed.notify_all();
        }
    }
}
