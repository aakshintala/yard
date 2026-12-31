//! A split check run as two jobs (ci-throughput.md section 5, D-862-1): the
//! build job runs `check_build` alone under the check's key, in its build
//! slot, and leaves its archive outside the slot's directory; the gate then
//! frees the build slot, takes a test slot and starts the test job,
//! `<key>-test`, which runs `check_test` alone in the test slot's own
//! checkout. Waits on and the result of the check's key read the test job
//! once it exists, so the conductor sees one check. Edited for how the two
//! halves hand off; the whole check stays in `runner.rs` and `launch.rs`.

use super::*;
use crate::ports::job_runner::split::{self, ARCHIVE_FILE, CheckPhase, CheckSplit};

impl LiveJobRunner {
    /// The command of one half of a split check under `key` (the check's
    /// key, its rerun's, or its test job's): `check_build` writing the
    /// archive, or `check_test` reading it with `{source}` the checkout
    /// `cwd` and the test slot's threads as `NEXTEST_TEST_THREADS`. The
    /// archive is the check's, whichever run asks.
    pub(super) fn phase_command(
        &self,
        key: &str,
        dir: &Path,
        cwd: &Path,
        split: &CheckSplit,
        phase: CheckPhase,
        check: &CheckOrder,
    ) -> Result<Command, PortError> {
        let archives = self.archive_dir(key);
        let filled = split.filled_at(&archives.join(ARCHIVE_FILE), cwd);
        match phase {
            CheckPhase::Build => {
                fs::create_dir_all(&archives).map_err(io_failed(&archives))?;
                let shell = ["-c".to_string(), filled.build];
                self.check_command_for(key, dir, cwd, &shell, check)
            }
            CheckPhase::Test { threads } => {
                let shell = ["-c".to_string(), filled.test];
                let mut command = self.check_command_for(key, dir, cwd, &shell, check)?;
                if let Some(threads) = threads {
                    command.env("NEXTEST_TEST_THREADS", threads.to_string());
                }
                Ok(command)
            }
        }
    }

    /// Where the archive of the split check that `key` belongs to is kept,
    /// from its build to the end of its test job.
    pub(super) fn archive_dir(&self, key: &str) -> PathBuf {
        split::archive_dir(&self.config.check_tmp, split::check_of(key))
    }

    /// Whether the check `key` ran its build alone and it exited 0, with no
    /// test job yet: the gate's cue to take a test slot.
    pub(super) fn build_awaits_test(&self, key: &str) -> bool {
        self.builds_alone(key)
            && self.started_test(key).is_none()
            && fs::read_to_string(self.dir(key).join("exit")).is_ok_and(|exit| exit.trim() == "0")
    }

    /// The test job of the check `key`, once it was started.
    pub(super) fn started_test(&self, key: &str) -> Option<String> {
        let test = split::test_key(key);
        self.dir(&test).join("lock").exists().then_some(test)
    }

    /// The test slot the test job of the check `key` runs in, when it was
    /// started and has not ended.
    pub(super) fn running_test_slot(&self, key: &str) -> Option<u32> {
        let test = self.started_test(key)?;
        // The slot's checkout is in use until the test job's rerun and base
        // run have ended too, not only the first run. Between them, as while
        // the check waits for a new token after a restart, its `base-wait`
        // says the wait is not over.
        let running = |key: String| {
            let dir = self.dir(&key);
            dir.join("lock").exists() && !dir.join("exit").exists()
        };
        let busy = [test.clone(), rerun_key(&test), base_key(&test)]
            .into_iter()
            .any(running)
            || self.dir(&test).join(BASE_WAIT).exists();
        if !busy {
            return None;
        }
        self.recorded_order(&test).ok().flatten()?.slot
    }

    /// Start the test job of the check `key`, whose build passed, in test
    /// slot `slot`: its order is the check's, marked [`CheckPhase::Test`],
    /// with the check's token. A check whose token this runner lost in a
    /// restart starts none until it is given a new one
    /// ([`JobRunner::give_token`]), and nothing is written before. Started
    /// once.
    pub(super) fn start_test_job(
        &self,
        key: &str,
        slot: u32,
        threads: Option<u32>,
    ) -> Result<(), PortError> {
        let test = split::test_key(key);
        let dir = self.dir(&test);
        if dir.join("lock").exists() {
            return Ok(());
        }
        if self.lost_token(key) {
            return Err(failed(format!(
                "check {key} has no lane token since the runner restarted: its tests wait for one"
            )));
        }
        let mut order = self
            .recorded_order(key)?
            .ok_or_else(|| failed(format!("check {key} recorded no order")))?;
        let mut check = order
            .check
            .clone()
            .ok_or_else(|| failed(format!("the order for check {key} has no check")))?;
        check.phase = Some(CheckPhase::Test { threads });
        order.check = Some(check.clone());
        order.slot = Some(slot);
        let token = self.lane_token(key);
        order.token = token.clone();
        if !dir.exists() {
            self.write_order(&test, &order)?;
        }
        if let Some(token) = &token {
            let mut tokens = self.tokens.lock().unwrap_or_else(PoisonError::into_inner);
            tokens.insert(test.clone(), token.clone());
        }
        let rev = order.head.as_ref().map(|head| head.0.clone());
        let (cwd, check, slot) = self.ready_slot(&test, &order, &check, rev.as_deref())?;
        // Where the test slot's checkout is, so its supervisor samples the size.
        let _ = fs::write(
            dir.join(supervise::CHECKOUT),
            cwd.as_os_str().as_encoded_bytes(),
        );
        let mut command = self.whole_check_command(&test, &dir, &cwd, None, &check)?;
        // The test job uses its check's tools.
        self.tools_env(&mut command, &self.dir(key), &[]);
        let command = self.with_lane_token(command, token.as_ref())?;
        self.spawn_in_slot(&dir, command, slot)
    }

    /// Remove the archive of the check `key`: its test job has ended, or its
    /// build failed or was stopped.
    pub(super) fn drop_archive(&self, key: &str) {
        let archives = self.archive_dir(key);
        if archives.exists()
            && let Err(error) = supervise::remove_tree(&archives)
        {
            eprintln!("yardd: removing {}: {error}", archives.display());
        }
    }
}

impl LiveJobRunner {
    /// Whether the check `key` stands still for want of a lane token: the
    /// one it was launched with went with an earlier runner, and its next
    /// run, a rerun, a base run or its test job, has not started.
    pub(super) fn wants_token(&self, key: &str) -> bool {
        self.marked_token_lost(key) || (self.build_awaits_test(key) && self.lost_token(key))
    }

    /// Whether the wait on the check `key` ended early for want of a token:
    /// its dir or its test job's holds [`TOKEN_LOST`].
    pub(super) fn marked_token_lost(&self, key: &str) -> bool {
        [key.to_string(), split::test_key(key)]
            .iter()
            .any(|key| self.dir(key).join(TOKEN_LOST).exists())
    }

    /// Hold `token` for the check `key` and its test job, in memory only, and
    /// take back their [`TOKEN_LOST`]: the next wait goes on from where the
    /// last one stopped.
    pub(super) fn take_token(&self, key: &str, token: LaneToken) -> Result<(), PortError> {
        let test = split::test_key(key);
        let mut keys = vec![key.to_string()];
        if self.dir(&test).is_dir() {
            keys.push(test);
        }
        {
            let mut tokens = self.tokens.lock().unwrap_or_else(PoisonError::into_inner);
            for key in &keys {
                tokens.insert(key.clone(), token.clone());
            }
        }
        keys.iter()
            .try_for_each(|key| remove_if_present(&self.dir(key).join(TOKEN_LOST)))
    }

    /// Whether this build cannot read the order of the check `key`, as one
    /// another build of yard wrote may be, or one that is gone: what its exit
    /// means is not known, so it counts as lost and runs again (t-2330). A
    /// check stopped before it started never had one to read.
    pub(super) fn order_unread(&self, key: &str) -> bool {
        !matches!(self.recorded_order(key), Ok(Some(_)))
            && !read(&self.dir(key).join("lock"))
                .is_ok_and(|lock| lock.is_some_and(|lock| lock.trim() == STOPPED))
    }

    /// Whether the check `key` runs its build alone.
    pub(super) fn builds_alone(&self, key: &str) -> bool {
        self.recorded_check_order(key)
            .is_ok_and(|check| check.phase == Some(CheckPhase::Build))
    }
}
