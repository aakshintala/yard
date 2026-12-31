//! Configuration tests for opt-in check machines.

use super::*;

#[test]
fn rented_hosts_load_and_refuse_bad_settings() {
    let base = testing::full("yard.db").replace(
        "[service]\n",
        "[service]\nworker_listen = \"127.0.0.1:7879\"\n",
    );
    let account = "\n[rentals.boat]\nkind = \"boat\"\nkey_path = \"boat.key\"\n";
    let network = "\n[network]\nkind = \"tailscale\"\ntag = \"tag:yard-rented\"\nkey_path = \"network.key\"\n";
    let host = "\n[hosts.rented-1]\nlanes = 2\nbuilds = 1\n[hosts.rented-1.rented]\nrental = \"boat\"\nsize = \"default\"\nmonthly_limit_usd = 40\n";
    let text = base.clone() + account + network + host;
    let parse = |s: &str| Config::parse(s, Path::new("config"));
    let config = parse(&text).unwrap();
    assert_eq!(
        config.hosts["rented-1"]
            .rented
            .as_ref()
            .unwrap()
            .idle_minutes,
        20
    );
    assert!(config.remote("rented-1"));
    let shared = crate::service::Shared::new(1);
    shared.workers.note_sent(
        "rented-1",
        crate::ports::job_runner::remote::WorkerSent {
            refused: Some("refused".into()),
            ..Default::default()
        },
    );
    assert!(!crate::dispatcher::connected(&config, &shared, "rented-1"));
    let clock = std::sync::Arc::new(crate::ports::clock::fake::FakeClock::new(
        crate::types::Timestamp(1000),
    ));
    let scratch = crate::testing::TempDir::new("rentals", "host");
    let store = crate::store::Store::open(&scratch.path().join("yard.db"), clock).unwrap();
    assert_eq!(
        crate::service::hosts::down_since(&store, &config, &shared, "rented-1").unwrap(),
        None
    );
    crate::service::hosts::alert_down(&store, &config, &shared, i64::MAX);
    assert!(
        store
            .open_card_or_legacy("host rented-1", None)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        config.network.as_ref().unwrap().key_path.as_deref(),
        Some(Path::new("config/network.key"))
    );
    let absent = parse(&base).unwrap();
    assert!(absent.network.is_none());
    assert!(absent.hosts.values().all(|host| host.rented.is_none()));
    for (bad, expected) in [
        (text.replace(network, ""), "[network]"),
        (
            text.replace("worker_listen = \"127.0.0.1:7879\"\n", ""),
            "worker_listen",
        ),
        (
            text.replace("rental = \"boat\"", "rental = \"missing\""),
            "unknown rental",
        ),
        (
            text.replace("kind = \"tailscale\"", "kind = \"other\""),
            "unknown kind",
        ),
        (
            text.replace("kind = \"boat\"", "kind = \"other\""),
            "unknown kind",
        ),
        (
            text.replace("key_path = \"network.key\"", "key_credential = \"../bad\""),
            "key_credential",
        ),
        (text.replace("key_path = \"network.key\"", ""), "key_path"),
        (
            text.replace(
                "key_path = \"network.key\"",
                "key_path = \"network.key\"\nkey_credential = \"key\"",
            ),
            "key_path",
        ),
        (
            text.replace(
                "builds = 1\n[hosts.rented-1.rented]",
                "builds = 1\nworker_token = \"worker\"\n[hosts.rented-1.rented]",
            ),
            "worker_token",
        ),
        (
            text.replace("monthly_limit_usd = 40\n", ""),
            "monthly_limit_usd",
        ),
        (
            text.replace("monthly_limit_usd = 40", "monthly_limit_usd = 0"),
            "monthly_limit_usd",
        ),
        (
            text.replace(
                "monthly_limit_usd = 40",
                "monthly_limit_usd = 40\nidle_minutes = 0",
            ),
            "idle_minutes",
        ),
        (
            text.replace(
                "size = \"default\"\nmonthly_limit_usd",
                "size = \"\"\nmonthly_limit_usd",
            ),
            "size",
        ),
        (
            text.replace("[hosts.rented-1]", "[hosts.lane-host]")
                .replace("[hosts.rented-1.rented]", "[hosts.lane-host.rented]")
                .replace("[hosts.lane-host]\nlanes = 2\nbuilds = 1\n", ""),
            "own host",
        ),
        (
            text.replace(
                "tag = \"tag:yard-rented\"",
                "tag = \"tag:yard-rented\"\ntypo = 1",
            ),
            "unknown field",
        ),
    ] {
        let error = parse(&bad).unwrap_err().to_string();
        assert!(error.contains(expected), "expected {expected}: {error}");
    }
}

#[test]
fn check_machines_defaults_and_validation() {
    let base = testing::full("yard.db");
    let parse = |extra: &str| Config::parse(&(base.clone() + extra), Path::new("config"));
    let absent = parse("").unwrap();
    assert!(!absent.check_machines.enabled);
    assert!(absent.rentals.is_empty());
    assert_eq!(absent.check_machines.machines, 1);
    assert_eq!(absent.check_machines.size, "default");
    assert_eq!(absent.check_machines.timeout_mins, 40);
    assert_eq!(absent.check_machines.need_free_gb, 32);
    assert!(absent.check_machines.env.is_empty());

    let account = "\n[rentals.boat]\nkind = \"boat\"\nkey_path = \"keys/boat\"\n";
    let check = "\n[check_machines]\nenabled = true\nrental = \"boat\"\nrepos = [\"example/widgets\"]\nmonthly_limit_usd = 25.5\nsetup_script = \"setup-check-machine.sh\"\n";
    let config = parse(&(account.to_owned() + check)).unwrap();
    assert_eq!(
        config.rentals["boat"].key_path.as_deref(),
        Some(Path::new("config/keys/boat"))
    );
    assert_eq!(
        config.check_machines.setup_script.as_deref(),
        Some(Path::new("config/setup-check-machine.sh"))
    );
    assert_eq!(config.check_machines.monthly_limit_usd.unwrap().0, 25.5);
    let configured = parse(
        &(account.to_owned()
            + check
            + "env = [\"FIBER_CHECK_DISK_FLOORS=ci\"]\nneed_free_gb = 48\n"),
    )
    .unwrap();
    assert_eq!(
        configured.check_machines.env,
        ["FIBER_CHECK_DISK_FLOORS=ci"]
    );
    assert_eq!(configured.check_machines.need_free_gb, 48);
    let repo = configured.repos.get("example/widgets").unwrap();
    assert!(
        !configured
            .repo_check_env(repo)
            .iter()
            .any(|e| e.starts_with("FIBER_CHECK_DISK_FLOORS="))
    );
    for extra in [
        "need_free_gb = 0",
        "env = [\"BAD\"]",
        "env = [\"=x\"]",
        "env = [\"1BAD=x\"]",
        "env = [\"BAD-NAME=x\"]",
    ] {
        assert!(
            parse(&(account.to_owned() + check + extra)).is_err(),
            "accepted {extra}"
        );
    }
    let credential = account.replace("key_path = \"keys/boat\"", "key_credential = \"boat-key\"");
    assert!(parse(&(credential + check)).is_ok());
    for invalid in [
        check.to_string(),
        check.replace("rental = \"boat\"\n", ""),
        account.replace("key_path = \"keys/boat\"\n", "") + check,
        account.replace(
            "key_path = \"keys/boat\"",
            "key_path = \"keys/boat\"\ntypo = 1",
        ) + check,
        account.to_owned() + &check.replace("rental = \"boat\"", "rental = \"missing\""),
        account.to_owned() + &check.replace("monthly_limit_usd = 25.5\n", ""),
        account.to_owned() + &check.replace("25.5", "0.0"),
        account.to_owned() + &check.replace("example/widgets", "example/missing"),
        account.to_owned() + &check.replace("setup-check-machine.sh", "../setup.sh"),
        account.to_owned() + &check.replace("enabled = true", "enabled = true\ntypo = 1"),
        account.replace("kind = \"boat\"", "kind = \"other\"") + check,
        account.replace("key_path = \"keys/boat\"", "key_credential = \"../key\"") + check,
        account.replace(
            "key_path = \"keys/boat\"",
            "key_path = \"keys/boat\"\nkey_credential = \"boat-key\"",
        ) + check,
    ] {
        assert!(parse(&invalid).is_err(), "accepted {invalid}");
    }
}
