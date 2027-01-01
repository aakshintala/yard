//! The machine new work of a role with a list runs on, and why it waits
//! (`docs/design/role-machines.md`, section 1).

use std::cell::RefCell;
use std::collections::BTreeMap;

use super::*;
use crate::activations::host_fit::HostNow;
use crate::activations::tick_on;
use crate::config::{Enforce, HostKind, RoleMachine};

const LIST: [&str; 3] = ["one", "two", "three"];

/// A role that needs linux and lists three machines, each of which fits.
pub(super) struct Listed {
    pub(super) h: Harness,
    now: RefCell<BTreeMap<&'static str, (HostNow, Option<HostKind>)>>,
}

pub(super) fn listed(max_parallel: u32) -> Listed {
    let mut h = harness(&format!(
        "max_parallel = {max_parallel}\nimprove_every_hours = 0"
    ));
    h.config.identity.enforce = Enforce::On;
    h.config.harness.get_mut("claude").unwrap().carries_env = true;
    let host = h.config.hosts.values().next().unwrap().clone();
    let role = h.config.roles.as_mut().unwrap().get_mut(ROLE).unwrap();
    role.hosts = Some(LIST.map(str::to_string).to_vec());
    role.needs = vec![HostKind::Linux];
    for name in LIST {
        h.config.hosts.insert(name.to_string(), host.clone());
        let machine = RoleMachine {
            account: "yard-role".to_string(),
            uid: 12001,
            runner: "/run/yard-role/runner.sock".into(),
            policy_digest: "a".repeat(64),
        };
        role.machines.insert(name.to_string(), machine);
    }
    h.store.set_routing(h.config.park_routing()).unwrap();
    h.jobs.hold(true);
    let now = HostNow {
        connected: true,
        unread: false,
        memory: None,
        down_since: None,
    };
    let fits = LIST.map(|name| (name, (now.clone(), Some(HostKind::Linux))));
    Listed {
        h,
        now: RefCell::new(fits.into()),
    }
}

impl Listed {
    pub(super) fn tick(&self) -> Vec<i64> {
        let facts = |host: &str| self.now.borrow()[host].clone();
        tick_on(&self.h.store, &self.h.config, &self.h.jobs, &facts).unwrap()
    }

    pub(super) fn connected(&self, host: &'static str, connected: bool) {
        self.now.borrow_mut().get_mut(host).unwrap().0.connected = connected;
    }

    /// `host` is down from now on.
    pub(super) fn down(&self, host: &'static str) {
        let mut now = self.now.borrow_mut();
        let now = &mut now.get_mut(host).unwrap().0;
        (now.connected, now.down_since) = (false, Some(self.h.store.now().0));
    }

    pub(super) fn back(&self, host: &'static str) {
        let mut now = self.now.borrow_mut();
        let now = &mut now.get_mut(host).unwrap().0;
        (now.connected, now.down_since) = (true, None);
    }

    pub(super) fn full(&self, host: &'static str, full: bool) {
        let memory = full.then(|| "low memory".to_string());
        self.now.borrow_mut().get_mut(host).unwrap().0.memory = memory;
    }

    pub(super) fn runs(&self, host: &'static str, kind: Option<HostKind>) {
        self.now.borrow_mut().get_mut(host).unwrap().1 = kind;
    }

    /// The newest run, of a new thread, or of the thread `root`.
    pub(super) fn thread(&self, root: Option<i64>) -> (i64, i64) {
        let post = self.h.post("owner", ROLE, PostKind::Post, root);
        (root.unwrap_or(post), self.h.rows().last().unwrap().id)
    }

    pub(super) fn host(&self, id: i64) -> Option<String> {
        self.h.store.placed(id).unwrap().map(|placed| placed.host)
    }

    pub(super) fn hold(&self, host: &str) {
        let sql =
            "INSERT OR REPLACE INTO activation_hosts (host, failures, held) VALUES (?1, 3, 1)";
        crate::store::testing::connection(&self.h.store)
            .execute(sql, [host])
            .unwrap();
    }
}

/// Every reason to pass over the first choice sends the work to the second,
/// and with none it goes to the first.
#[test]
fn new_work_goes_to_the_first_machine_of_the_list_that_can_take_it() {
    type Skip = fn(&mut Listed);
    let skips: [(&str, Skip); 7] = [
        ("one", |_| {}),
        ("two", |l| l.connected("one", false)),
        ("two", |l| l.full("one", true)),
        ("two", |l| l.runs("one", Some(HostKind::Mac))),
        ("two", |l| l.hold("one")),
        // "one" in hex ends the key its tool is asked about by.
        ("two", |l| l.h.jobs.unaskable_by("-6f6e65", "not ready")),
        ("two", |l| {
            l.h.config.hosts.get_mut("one").unwrap().role_sessions = Some(0);
        }),
    ];
    for (n, (host, skip)) in skips.into_iter().enumerate() {
        let mut l = listed(3);
        skip(&mut l);
        let (_, id) = l.thread(None);
        assert_eq!(l.tick(), [id], "case {n}: {:?}", l.h.row(id).held);
        assert_eq!(l.host(id).as_deref(), Some(host), "case {n}");
    }
}

/// Work no listed machine can take says why of each, runs nowhere, and holds
/// back no thread that has its machine; it is placed when one frees up.
#[test]
fn work_no_listed_machine_can_take_waits_with_each_reason_and_blocks_no_other() {
    let l = listed(1);
    let (root, first) = l.thread(None);
    assert_eq!(l.tick(), [first]);
    l.h.post(ROLE, "", PostKind::Post, Some(root));
    l.h.jobs.hold(false);
    l.tick();
    assert_eq!(l.h.row(first).state, ActivationState::Ended);
    l.h.jobs.hold(true);

    l.full("one", true);
    l.connected("two", false);
    l.runs("three", None);
    let (_, waits) = l.thread(None);
    let (_, back) = l.thread(Some(root));
    // The returning thread keeps its machine though that is full, and the
    // role's one place, which the waiting work asked for first.
    assert_eq!(l.tick(), [back]);
    assert_eq!(l.host(back).as_deref(), Some("one"));
    let why = "waits for a machine: one: low memory; two: it is not connected; \
               three: its system is not known and the role needs linux";
    assert_eq!(l.h.row(waits).held.as_deref(), Some(why));
    assert_eq!(l.host(waits), None);
    let read = l.h.store.activation_machines(&l.h.row(waits)).unwrap();
    assert_eq!(read["selected_host"], json!(null));
    assert_eq!(read["blocking_reason"], json!(why));

    // A free machine does not lift the role's limit, which counts them all.
    l.connected("two", true);
    assert_eq!(l.tick(), Vec::<i64>::new());
    assert_eq!(l.h.row(waits).held, None);
    l.h.store.stop_activation(back).unwrap();
    assert_eq!(l.tick(), [waits]);
    assert_eq!(l.host(waits).as_deref(), Some("two"));
}

/// Work that waited goes by the config there is when it starts.
#[test]
fn waiting_work_takes_the_default_once_its_role_has_no_list() {
    let mut l = listed(1);
    for host in LIST {
        l.connected(host, false);
    }
    let (_, id) = l.thread(None);
    assert_eq!(l.tick(), Vec::<i64>::new());
    let role = l.h.config.roles.as_mut().unwrap().get_mut(ROLE).unwrap();
    (role.hosts, role.needs) = (None, Vec::new());
    l.h.store.set_routing(l.h.config.park_routing()).unwrap();
    l.h.jobs.hold(false);
    l.tick();
    let here = l.h.config.service.host.clone();
    assert_eq!(l.host(id), Some(here));
}
