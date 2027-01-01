//! What a rented host needs before a machine is made for it.
//!
//! Holds: the checks of each `[rentals.<name>]`, of `[network]` and of each
//! `[hosts.<name>.rented]`. They only read: none makes a machine or a join
//! key, and no line shows what a key file holds.
//!
//! Edit it for: what `yard doctor` says of a rented setup.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use super::{Check, key_file};
use crate::config::Config;
use crate::ports::network::PrivateNetwork;
use crate::ports::rental::{Failure, Rental};

/// Added to `worker_lease_secs` for a machine's deadline (`machines.md`,
/// section 5).
const AFTER_LEASE_SECS: u64 = 600;
/// A name no machine has, looked up only to see that the network answers.
const NO_DEVICE: &str = "yard-doctor-check";

/// The services the checks ask, by their name in the config.
struct Services {
    rentals: BTreeMap<String, Arc<dyn Rental>>,
    network: Option<Arc<dyn PrivateNetwork>>,
}

pub(super) fn checks(config: &Config) -> Vec<Check> {
    let live = |name: &String| {
        let rental = crate::service::rental_for(config, name)?;
        Some((name.clone(), Arc::new(rental) as Arc<dyn Rental>))
    };
    let services = Services {
        rentals: config.rentals.keys().filter_map(live).collect(),
        network: crate::service::private_network(config)
            .map(|network| Arc::new(network) as Arc<dyn PrivateNetwork>),
    };
    checks_with(config, &services)
}

fn checks_with(config: &Config, services: &Services) -> Vec<Check> {
    let mut checks = Vec::new();
    if config.hosts.values().any(|host| host.rented.is_some()) {
        checks.push(Check::new(
            "[client] url for rented hosts",
            config.client.url.as_ref().map(|_| ()).ok_or_else(|| {
                "set [client] url to yardd's network API address reachable from the rented host"
                    .into()
            }),
        ));
    }
    for (name, rental) in &config.rentals {
        let table = format!("[rentals.{name}]");
        let key = key_check(&table, rental.key_file());
        let service = usable(&key, services.rentals.get(name));
        checks.push(key);
        let answers = format!("{table} answers");
        let deadline = format!("worker_lease_secs within {table}'s longest deadline");
        let price = |host: &str| format!("[hosts.{host}.rented] price");
        let hosts: Vec<_> = config
            .hosts
            .iter()
            .filter_map(|(host, settings)| Some((host, settings.rented.as_ref()?)))
            .filter(|(_, rented)| rented.rental == *name)
            .collect();
        let asked = service.map(|service| (service, service.longest_deadline()));
        let (service, longest) = match asked {
            Some((service, Ok(longest))) => (service, longest),
            unanswered => {
                // One fault, said once; the lines that hang on it only note it.
                let why = match unanswered {
                    Some((_, Err(failure))) => {
                        checks.push(Check::new(answers, Err(said(&failure))));
                        "the service did not answer"
                    }
                    _ => {
                        checks.push(unseen(answers, "its key can't be read"));
                        "its key can't be read"
                    }
                };
                checks.push(unseen(deadline, why));
                checks.extend(hosts.iter().map(|(host, _)| unseen(price(host), why)));
                continue;
            }
        };
        checks.push(Check::new(answers, Ok(())));
        checks.push(Check::new(
            deadline,
            lease_fits(config.service.worker_lease_secs, longest),
        ));
        for (host, rented) in hosts {
            let read = match service.price_details(&rented.size) {
                Ok(stated) if stated.hourly.is_none() => {
                    Err(format!("no hourly price is stated for {}", rented.size))
                }
                Ok(stated) if stated.stopped_monthly.is_none() => {
                    Err("no price is stated for a stopped machine".into())
                }
                Ok(_) => Ok(()),
                Err(failure) => Err(said(&failure)),
            };
            checks.push(Check::new(price(host), read));
        }
    }
    if let Some(network) = &config.network {
        let key = key_check("[network]", network.key_file());
        let service = usable(&key, services.network.as_ref());
        checks.push(key);
        checks.push(match service {
            Some(service) => Check::new(
                "[network] answers",
                service
                    .find(NO_DEVICE)
                    .map(drop)
                    .map_err(|failure| said(&failure)),
            ),
            None => unseen("[network] answers", "its key can't be read"),
        });
    }
    checks
}

/// `service`, when the check of its key passed and saw the key.
fn usable<'a, T: ?Sized>(key: &Check, service: Option<&'a Arc<T>>) -> Option<&'a T> {
    let read = key.problem.is_none() && key.note.is_none();
    service.filter(|_| read).map(Arc::as_ref)
}

fn unseen(name: impl Into<String>, why: &str) -> Check {
    Check {
        note: Some(format!("cannot check: {why}")),
        ..Check::new(name, Ok(()))
    }
}

fn said(failure: &Failure) -> String {
    match failure {
        Failure::Refused(why) => format!("the service refused: {why}"),
        Failure::Busy(_) => "the service is busy; try again in a minute".into(),
        Failure::Gone => "the service does not know what was asked for".into(),
        Failure::NoAnswer => "the service did not answer".into(),
    }
}

fn lease_fits(lease: u64, longest: Option<u64>) -> Result<(), String> {
    let Some(longest) = longest else {
        return Err("the service states no longest deadline".into());
    };
    match lease.saturating_add(AFTER_LEASE_SECS) <= longest {
        true => Ok(()),
        false => Err(format!(
            "a machine's deadline is worker_lease_secs and 10 minutes more, and this account \
             allows at most {longest} seconds; set worker_lease_secs to {} or less",
            longest.saturating_sub(AFTER_LEASE_SECS)
        )),
    }
}

fn key_check(table: &str, path: Option<PathBuf>) -> Check {
    let name = format!("{table} key");
    match path {
        Some(path) => Check::new(name, key_file(&path)),
        None => unseen(name, "credential directory is not available to doctor"),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::config::testing;
    use crate::ports::network::fake::Fake as FakeNetwork;
    use crate::ports::rental::Limits;
    use crate::ports::rental::fake::Fake;

    const ANSWERS: &str = "[rentals.boat] answers";
    const LEASE: &str = "worker_lease_secs within [rentals.boat]'s longest deadline";
    const PRICE: &str = "[hosts.rented-1.rented] price";

    /// A rented setup with nothing wrong: both keys and both services.
    struct Setup {
        dir: PathBuf,
        config: Config,
        fake: Arc<Fake>,
        network: Arc<FakeNetwork>,
    }

    fn setup(name: &str) -> Setup {
        let dir = super::super::tests::temp_dir(name);
        let text = testing::full("yard.db").replace(
            "[service]\n",
            "[service]\nworker_listen = \"127.0.0.1:7879\"\n",
        ) + "\n[rentals.boat]\nkind = \"boat\"\nkey_path = \"boat.key\"\n[network]\nkind = \"tailscale\"\ntag = \"tag:yard-rented\"\nkey_path = \"network.key\"\n[hosts.rented-1]\nlanes = 1\nbuilds = 1\n[hosts.rented-1.rented]\nrental = \"boat\"\nsize = \"default\"\nmonthly_limit_usd = 40\n";
        let mut config = Config::parse(&text, &dir).unwrap();
        config.client.url = Some("https://yard.example.com".into());
        let fake = Arc::new(Fake::default());
        fake.set_terms(Some(0.0), Some("$20 a month"));
        let setup = Setup {
            dir,
            config,
            fake,
            network: Arc::default(),
        };
        setup.key("boat.key", 0o600);
        setup.key("network.key", 0o400);
        setup
    }

    impl Setup {
        fn key(&self, name: &str, mode: u32) {
            let path = self.dir.join(name);
            let _ = fs::remove_file(&path);
            fs::write(&path, "secret-content").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        }

        fn checks(&self) -> Vec<Check> {
            let services = Services {
                rentals: [("boat".into(), self.fake.clone() as Arc<dyn Rental>)].into(),
                network: Some(self.network.clone()),
            };
            checks_with(&self.config, &services)
        }

        /// The one line that is wrong, as its name and its words.
        fn fault(&self) -> (String, String) {
            let mut faults = self
                .checks()
                .into_iter()
                .filter_map(|check| Some((check.name, check.problem?)));
            let fault = faults.next().expect("a fault");
            assert_eq!(faults.next(), None);
            assert!(!fault.1.contains("secret-content"));
            fault
        }
    }

    #[test]
    fn a_rented_setup_with_nothing_wrong_passes_every_line() {
        let checks = setup("rented-good").checks();
        let names: Vec<_> = checks.iter().map(|check| check.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "[client] url for rented hosts",
                "[rentals.boat] key",
                ANSWERS,
                LEASE,
                PRICE,
                "[network] key",
                "[network] answers"
            ]
        );
        for check in &checks {
            assert_eq!((&check.problem, &check.note), (&None, &None), "{check:?}");
        }
    }

    #[test]
    fn rented_hosts_need_a_client_url_but_other_hosts_do_not() {
        let mut setup = setup("rented-client-url");
        setup.config.client.url = None;
        let checks = setup.checks();
        let check = checks
            .iter()
            .find(|check| check.name == "[client] url for rented hosts")
            .unwrap();
        assert!(check.problem.as_deref().unwrap().contains("[client] url"));
        setup.config.hosts.clear();
        assert!(
            setup
                .checks()
                .iter()
                .all(|check| check.name != "[client] url for rented hosts")
        );
    }

    #[test]
    fn a_key_others_can_read_or_that_is_missing_is_the_one_fault() {
        let setup = setup("rented-keys");
        for (file, table) in [("boat.key", "[rentals.boat]"), ("network.key", "[network]")] {
            setup.key(file, 0o644);
            let (name, problem) = setup.fault();
            assert_eq!(name, format!("{table} key"));
            assert!(problem.contains(file) && problem.contains("mode 644"));
            fs::remove_file(setup.dir.join(file)).unwrap();
            assert_eq!(setup.fault().0, format!("{table} key"));
            let checks = setup.checks();
            let answers = checks
                .iter()
                .find(|check| check.name == format!("{table} answers"));
            assert!(answers.unwrap().note.is_some(), "it is not said to answer");
            setup.key(file, 0o600);
        }
    }

    #[test]
    fn a_service_that_does_not_answer_is_named_once() {
        let setup = setup("rented-answers");
        let refused = Failure::Refused("key expired; make a new key".into());
        setup.fake.set_limits(Err(refused));
        let (name, problem) = setup.fault();
        assert_eq!(name, ANSWERS);
        assert!(problem.contains("make a new key"));
        setup.fake.set_limits(Ok(Limits {
            hours_remaining: None,
            period_end: None,
            hourly_dollars: Some(0.036),
        }));
        setup.network.silence();
        assert_eq!(setup.fault().0, "[network] answers");
    }

    #[test]
    fn a_price_the_service_does_not_state_is_a_fault_of_the_host() {
        let setup = setup("rented-price");
        setup.fake.hide_price(true);
        let (name, problem) = setup.fault();
        assert_eq!(name, PRICE);
        assert!(problem.contains("default"));
        setup.fake.hide_price(false);
        setup.fake.set_terms(None, None);
        assert_eq!(setup.fault().0, PRICE);
    }

    #[test]
    fn a_lease_too_long_for_the_account_says_what_to_set() {
        let mut setup = setup("rented-lease");
        setup.config.service.worker_lease_secs = 7_200;
        setup.fake.allow_deadline(7_200);
        let (name, problem) = setup.fault();
        assert_eq!(name, LEASE);
        assert!(problem.contains("6600 or less"), "{problem}");
        setup.config.service.worker_lease_secs = 6_600;
        assert!(setup.checks().iter().all(|check| check.problem.is_none()));
    }
}
