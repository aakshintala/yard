//! Configuration tests for opt-in check machines.

use super::*;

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
