//! `yard owner`: the admin side of the owner's passkeys
//! (`docs/design/identities.md`, section 4). `enroll` prints a one-time code
//! the owner types into the console's enrol page; `revoke` ends a passkey.
//! Admin only, under every `enforce` value.

use std::time::Duration;

use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};

use super::actor::{Actor, Caller};
use crate::cli::{CliError, Output, OwnerCommand};
use crate::store::Store;
use crate::types::Timestamp;

/// How long an enrolment code is good for.
pub(crate) const CODE_LIFE: Duration = Duration::from_secs(10 * 60);

/// SHA-256 as lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    digest(&SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// What the store keeps of an enrolment code: the hash of its letters and
/// digits in lowercase, so the hyphens and the case it is typed with do not
/// matter.
pub(crate) fn code_hash(code: &str) -> String {
    let code: String = code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    sha256_hex(code.as_bytes())
}

/// A new code: 80 random bits as `xxxxx-xxxxx-xxxxx-xxxxx` in hex.
fn new_code() -> Result<String, CliError> {
    let mut bytes = [0_u8; 10];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| CliError::Service("the system gave no random bytes".to_string()))?;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let groups: Vec<&str> = (0..4).map(|n| &hex[n * 5..n * 5 + 5]).collect();
    Ok(groups.join("-"))
}

/// Run a `yard owner` command as `caller`.
pub(crate) fn owner_command(
    command: &OwnerCommand,
    caller: &Caller,
    store: &Store,
) -> Result<Output, CliError> {
    if caller.token.is_rejected() {
        return Err(CliError::Service("unauthorized".to_string()));
    }
    if caller.actor != Actor::Admin {
        return Err(CliError::Service(
            "only admin manages the owner's passkeys".to_string(),
        ));
    }
    let actor = caller.actor.name();
    let output = |value: serde_json::Value, text: String| Output {
        value,
        text,
        code: 0,
        raw: false,
        notes: Vec::new(),
    };
    match command {
        OwnerCommand::Enroll { label } => {
            let label = label.trim();
            if label.is_empty() || label.chars().count() > 64 {
                return Err(CliError::Usage(
                    "--label is a few words, at most 64 characters".to_string(),
                ));
            }
            let code = new_code()?;
            let expires_at = Timestamp(store.now().0 + CODE_LIFE.as_millis() as i64);
            store.new_enrolment(&code_hash(&code), label, expires_at, &actor)?;
            let text = format!(
                "{code}\nType this code into the console's /enrol page within 10 minutes. \
                 It works once."
            );
            Ok(output(
                serde_json::json!({"code": code, "label": label, "expires_at": expires_at.0}),
                text,
            ))
        }
        OwnerCommand::List => {
            let credentials = store.owner_credentials()?;
            let text = credentials
                .iter()
                .map(|c| {
                    let used = c
                        .last_used_at
                        .map_or("never".to_string(), |at| at.0.to_string());
                    format!(
                        "{} {} created {} last used {used}",
                        c.id, c.label, c.created_at.0
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            Ok(output(serde_json::to_value(credentials)?, text))
        }
        OwnerCommand::Revoke { id } => match store.revoke_owner_credential(*id, &actor)? {
            true => Ok(output(
                serde_json::json!({"revoked": id}),
                format!("revoked passkey {id}"),
            )),
            false => Err(CliError::Service(format!("passkey {id} is not live"))),
        },
    }
}

/// `yard push rotate` (console-api.md, Amendment 2026-12-05 (9)): a new key
/// pair for notifications, and every subscribed device removed. Admin only.
/// The key's private half is in no output.
pub(crate) fn push_command(
    command: &crate::cli::PushCommand,
    caller: &Caller,
    store: &Store,
    config: &crate::config::Config,
) -> Result<Output, CliError> {
    if caller.token.is_rejected() {
        return Err(CliError::Service("unauthorized".to_string()));
    }
    if caller.actor != Actor::Admin {
        return Err(CliError::Service(
            "only admin rotates the push key".to_string(),
        ));
    }
    match command {
        crate::cli::PushCommand::Rotate => {
            let removed = crate::push::rotate(config, store, &caller.actor.name())
                .map_err(CliError::Service)?;
            let key = crate::push::PushKey::open(&crate::push::key_path(config))
                .map_err(|error| CliError::Service(format!("the push key: {error}")))?;
            Ok(Output {
                value: serde_json::json!({
                    "fingerprint": key.fingerprint(),
                    "removed": removed,
                }),
                text: format!(
                    "A new push key, {}; {removed} device(s) removed: each turns notifications on again",
                    key.fingerprint()
                ),
                code: 0,
                raw: false,
                notes: Vec::new(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::actor::Presented;
    use super::*;
    use crate::ports::clock::fake::FakeClock;

    fn caller(actor: Actor) -> Caller {
        Caller {
            actor,
            token: Presented::None,
        }
    }

    #[test]
    fn enroll_prints_a_code_once_and_the_store_keeps_only_its_hash() {
        let store = Store::in_memory(Arc::new(FakeClock::new(Timestamp(1_000)))).unwrap();
        let command = OwnerCommand::Enroll {
            label: " phone ".to_string(),
        };
        let output = owner_command(&command, &caller(Actor::Admin), &store).unwrap();
        let code = output.value["code"].as_str().unwrap();
        assert_eq!(code.len(), 23, "{code}");
        assert_eq!(output.value["expires_at"], 1_000 + 600_000);
        assert!(output.text.starts_with(code));
        // The code as typed, in capitals and without hyphens, is the same code.
        let typed = code.replace('-', " ").to_uppercase();
        assert_eq!(
            store.live_enrolment(&code_hash(&typed)).unwrap().as_deref(),
            Some("phone")
        );
        assert_eq!(store.live_enrolment(code).unwrap(), None);
        let again = owner_command(&command, &caller(Actor::Admin), &store).unwrap();
        assert_ne!(again.value["code"], output.value["code"]);
    }

    #[test]
    fn only_admin_enrols_lists_and_revokes() {
        let store = Store::in_memory(Arc::new(FakeClock::new(Timestamp(1_000)))).unwrap();
        let enroll = OwnerCommand::Enroll {
            label: "phone".to_string(),
        };
        let commands = [enroll, OwnerCommand::List, OwnerCommand::Revoke { id: 1 }];
        for actor in [Actor::Identity("flywheel".to_string()), Actor::Uid(501)] {
            for command in &commands {
                let error = owner_command(command, &caller(actor.clone()), &store).unwrap_err();
                assert!(error.to_string().contains("only admin"), "{error}");
            }
        }
        let bad = Caller {
            actor: Actor::Admin,
            token: Presented::Bad,
        };
        let error = owner_command(&OwnerCommand::List, &bad, &store).unwrap_err();
        assert!(error.to_string().contains("unauthorized"), "{error}");
    }

    #[test]
    fn revoke_ends_a_live_passkey_and_refuses_one_that_is_not() {
        let store = Store::in_memory(Arc::new(FakeClock::new(Timestamp(1_000)))).unwrap();
        let admin = caller(Actor::Admin);
        store
            .new_enrolment("h", "phone", Timestamp(9_000), "admin")
            .unwrap();
        let credential = store
            .finish_enrolment("h", "cred", "{}", 0)
            .unwrap()
            .unwrap();
        let list = owner_command(&OwnerCommand::List, &admin, &store).unwrap();
        assert!(list.text.contains("phone"), "{}", list.text);
        assert_eq!(list.value[0].get("passkey"), None);
        let revoke = OwnerCommand::Revoke { id: credential.id };
        assert_eq!(
            owner_command(&revoke, &admin, &store).unwrap().text,
            format!("revoked passkey {}", credential.id)
        );
        let error = owner_command(&revoke, &admin, &store).unwrap_err();
        assert!(error.to_string().contains("is not live"), "{error}");
        let empty = owner_command(&OwnerCommand::List, &admin, &store).unwrap();
        assert_eq!(empty.value, serde_json::json!([]));
        let blank = OwnerCommand::Enroll {
            label: "  ".to_string(),
        };
        assert!(matches!(
            owner_command(&blank, &admin, &store),
            Err(CliError::Usage(_))
        ));
    }

    /// `yard push rotate`: admin only; a new key, every device removed, and
    /// no private byte in what it prints.
    #[test]
    fn push_rotate_is_admins_and_makes_a_new_key_and_removes_every_device() {
        let dir = crate::testing::TempDir::new("owner", "push-rotate");
        let config =
            crate::config::Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
        let store =
            Store::open(&config.database, Arc::new(FakeClock::new(Timestamp(1_000)))).unwrap();
        let path = crate::push::key_path(&config);
        let key = crate::push::PushKey::open(&path).unwrap();
        let old = key.fingerprint();
        store
            .add_push_device(
                "https://web.push.apple.com/a",
                "k",
                "a",
                "phone",
                &crate::push::binding(&config, &key),
                "owner",
            )
            .unwrap();
        let rotate = crate::cli::PushCommand::Rotate;
        let error = push_command(
            &rotate,
            &caller(Actor::Identity("flywheel".into())),
            &store,
            &config,
        )
        .unwrap_err();
        assert!(error.to_string().contains("only admin"), "{error}");
        let output = push_command(&rotate, &caller(Actor::Admin), &store, &config).unwrap();
        assert_eq!(output.value["removed"], 1);
        assert_ne!(output.value["fingerprint"], old);
        assert!(store.push_devices().unwrap().is_empty());
        let private = std::fs::read(&path).unwrap();
        let hex: String = private.iter().map(|b| format!("{b:02x}")).collect();
        let shown = format!("{}{}", output.text, output.value);
        assert!(!shown.contains(&hex));
        use base64::Engine as _;
        assert!(
            !shown.contains(&base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&private))
        );
    }
}
