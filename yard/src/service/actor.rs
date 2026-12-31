//! Who is asking: the actor yardd resolves for each request from the socket
//! peer's uid and the token the request carries, never from an argument.
//!
//! Holds: The actor per request (peer uid, token).
//!
//! Edit it for: Who is asking (design: `docs/design/identities.md`).

use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;

use ring::rand::{SecureRandom, SystemRandom};

use crate::config::{BARE_TOKEN_ROLES, Config};
use crate::store::{Store, StoreError, Token};

pub use crate::values::authority::Actor;

mod relay;
pub(crate) use relay::{resolve_relay, resolve_relay_cleanup};

/// The token a request presented.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Presented {
    None,
    /// Live, and bound to the peer's uid when bound at all.
    Valid(Box<Token>),
    /// Unknown, expired, revoked, or bound to another uid.
    Bad,
    /// A lane token that is not valid, or a live role token whose role has
    /// left the config. Refused as `unauthorized` under every `enforce`
    /// value: a lane's token dies with its claim, or at `yard lane stop`,
    /// whatever the mode (D-159-1). So is a role session's token that is bound
    /// to an account and came from another one (t-1999): it is handed out as
    /// that account's alone.
    Retired,
}

impl Presented {
    /// A token that is not valid: the answer is `unauthorized`.
    pub(crate) fn is_rejected(&self) -> bool {
        matches!(self, Presented::Bad | Presented::Retired)
    }
}

/// The actor and the token behind it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Caller {
    pub(crate) actor: Actor,
    pub(crate) token: Presented,
}

pub(crate) use crate::values::authority::role_of;

/// Resolve the caller: peer uid `own` is admin; otherwise a valid token's
/// identity; otherwise `uid:<peer>`. A valid token is marked used. A row
/// carrying a bare name of the old team is read as `role:<name>`; a role
/// token whose role left `config` is not valid.
pub(crate) fn resolve(
    store: &Store,
    config: &Config,
    token: Option<&str>,
    peer: u32,
    own: u32,
) -> Result<Caller, StoreError> {
    let presented = match token {
        None => Presented::None,
        Some(token) => match store.token_by_hash(&hash(token))?.map(|mut row| {
            if BARE_TOKEN_ROLES.contains(&row.identity.as_str()) {
                row.identity = format!("role:{}", row.identity);
            }
            row
        }) {
            Some(row) if row.scope.get("relay").is_some() => Presented::Retired,
            // Retirement is a fact about the role, not the peer: a retired
            // role's token is refused from any uid.
            Some(row)
                if row.live(store.now())
                    && role_of(&row.identity).is_some_and(|role| config.grants(role).is_none()) =>
            {
                Presented::Retired
            }
            Some(row)
                if row.live(store.now())
                    && row.bind_uid.is_none_or(|uid| uid == peer)
                    && claim_holds(store, &row)?
                    && store.token_used(row.id, &format!("socket:{peer}"))? =>
            {
                Presented::Valid(Box::new(row))
            }
            // A session's token bound to an account, from any other.
            Some(row)
                if row.activation_id.is_some() && row.bind_uid.is_some_and(|uid| uid != peer) =>
            {
                Presented::Retired
            }
            // A lane token that is revoked, expired or whose claim is gone.
            Some(row) if row.claim_gen.is_some() => Presented::Retired,
            _ => Presented::Bad,
        },
    };
    let actor = match (&presented, peer == own) {
        (_, true) => Actor::Admin,
        (Presented::Valid(row), false) => Actor::Identity(row.identity.clone()),
        _ => Actor::Uid(peer),
    };
    Ok(Caller {
        actor,
        token: presented,
    })
}

/// Resolve a caller of the network API from its bearer token alone: no uid
/// counts, so the caller is never admin. Only a live lane, worker, reviewer,
/// activation or owner token is accepted; a role token, a token bound to a
/// uid, and anything not live are `None`, under every `enforce` value
/// (identities.md, section 1). The use is recorded as `net:<from>`.
pub(crate) fn resolve_bearer(
    store: &Store,
    token: &str,
    from: &str,
) -> Result<Option<Caller>, StoreError> {
    resolve_bearer_using(store, token, |id| {
        store.token_used(id, &format!("net:{from}"))
    })
}

/// The same network authentication for a deploy-refused write, without
/// recording use or completing a rotation, even for a worker token.
pub(crate) fn resolve_bearer_unmarked(
    store: &Store,
    token: &str,
) -> Result<Option<Caller>, StoreError> {
    resolve_bearer_using(store, token, |id| {
        Ok(store.usable_token_identity(id)?.is_some())
    })
}

fn resolve_bearer_using(
    store: &Store,
    token: &str,
    used: impl FnOnce(i64) -> Result<bool, StoreError>,
) -> Result<Option<Caller>, StoreError> {
    let Some(row) = store.token_by_hash(&hash(token))? else {
        return Ok(None);
    };
    // A lane's, a worker's, a reviewer job's, or a running activation's,
    // which is what an activation's job on `yardd`'s own host reaches it
    // with. Or the owner's sessions', which run `yard job run` from
    // wherever the owner works (t-1211).
    let job = matches!(
        Kind::of(&row.identity),
        Some(Kind::Lane | Kind::Worker | Kind::Reviewer | Kind::Helper | Kind::Owner)
    ) || row.activation_id.is_some();
    // The review worker's token is for the socket only (identities.md,
    // section 1), so it is refused here whatever it is bound to.
    let review_worker = row.identity == crate::store::REVIEW_WORKER;
    let network = job
        && !review_worker
        && row.scope.get("relay").is_none()
        && row.bind_uid.is_none()
        && row.live(store.now());
    if !network || !claim_holds(store, &row)? || !used(row.id)? {
        return Ok(None);
    }
    Ok(Some(Caller {
        actor: Actor::Identity(row.identity.clone()),
        token: Presented::Valid(Box::new(row)),
    }))
}

/// Whether a lane token's claim still stands: a lane token lives as long as
/// the claim it was issued under, so a ticket with no live claim, or a newer
/// one, kills it (identities.md, section 2). A reviewer job's token is bound
/// the same way, and dies too when the job its scope names has ended
/// (`docs/design/pipeline.md`, section 2). Any other token has no claim.
/// Both transports check it, so a token is refused alike on each.
fn claim_holds(store: &Store, row: &Token) -> Result<bool, StoreError> {
    match (Kind::of(&row.identity), row.ticket, row.claim_gen) {
        (Some(Kind::Lane), Some(ticket), Some(generation)) => {
            Ok(store.live_claim_gen(ticket)? == Some(generation))
        }
        (Some(Kind::Reviewer), Some(ticket), Some(generation)) => {
            let job = row.scope.get("job").and_then(|job| job.as_str());
            Ok(store.live_claim_gen(ticket)? == Some(generation)
                && match job {
                    Some(job) => store.job_running(job)?,
                    None => false,
                })
        }
        (Some(Kind::Reviewer), _, _) => Ok(false),
        // A `--slot` helper's token dies with its job.
        (Some(Kind::Helper), _, _) => match row.scope.get("job").and_then(|job| job.as_str()) {
            Some(job) => store.job_running(job),
            None => Ok(false),
        },
        _ => Ok(true),
    }
}

/// [`resolve`] for a request with no token: needs no store.
pub(crate) fn resolve_without_token(peer: u32, own: u32) -> Caller {
    let actor = match peer == own {
        true => Actor::Admin,
        false => Actor::Uid(peer),
    };
    Caller {
        actor,
        token: Presented::None,
    }
}

pub use crate::local_effects::hash;

/// A new token of `kind`: `yard_<kind>_` and 32 random bytes in base32.
pub fn generate(kind: Kind) -> Result<String, ring::error::Unspecified> {
    let mut bytes = [0_u8; 32];
    SystemRandom::new().fill(&mut bytes)?;
    Ok(format!("yard_{}_{}", kind.word(), base32(&bytes)))
}

/// RFC 4648 base32, lowercase, unpadded.
fn base32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut out = String::new();
    let (mut buffer, mut bits) = (0_u32, 0);
    for byte in bytes {
        buffer = (buffer << 8) | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(char::from(ALPHABET[((buffer >> bits) & 31) as usize]));
        }
    }
    if bits > 0 {
        out.push(char::from(ALPHABET[((buffer << (5 - bits)) & 31) as usize]));
    }
    out
}

/// What a token is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Role,
    Worker,
    Lane,
    /// A reviewer job's: `job end` on its own job and nothing else.
    Reviewer,
    /// A `--slot` helper job's: `yard slot` for its own job and nothing
    /// else (harness.md section 1).
    Helper,
    /// The owner's sessions': `yard job run`, `wait` and `kill` on its own
    /// jobs, and the reads a role has; no role authority (t-1211).
    Owner,
}

/// The identity of the owner-held token, which admin issues with
/// `yard token issue --identity owner` (identities.md, section 1). Not the
/// console's passkey owner, though both are named `owner` in figures.
pub(crate) const OWNER_IDENTITY: &str = "owner";

impl Kind {
    pub(crate) fn word(self) -> &'static str {
        match self {
            Kind::Role => "role",
            Kind::Worker => "worker",
            Kind::Lane => "lane",
            Kind::Reviewer => "reviewer",
            Kind::Helper => "helper",
            Kind::Owner => "owner",
        }
    }

    /// The kind of an identity's tokens, or None for a name no token has.
    pub(crate) fn of(identity: &str) -> Option<Kind> {
        match identity {
            _ if role_of(identity).is_some_and(role_name) => Some(Kind::Role),
            _ if identity.strip_prefix("worker:").is_some_and(host_name) => Some(Kind::Worker),
            _ if identity.starts_with("lane:") => Some(Kind::Lane),
            _ if identity.starts_with("reviewer:") => Some(Kind::Reviewer),
            _ if identity.starts_with("helper:") => Some(Kind::Helper),
            OWNER_IDENTITY => Some(Kind::Owner),
            _ => None,
        }
    }
}

/// A role name in `role:<name>`: lowercase letters, digits, `-` and `_`,
/// as the config holds role names to.
fn role_name(role: &str) -> bool {
    !role.is_empty()
        && role
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

/// A host name in `worker:<host>`: letters, digits, `-`, `_` and `.`.
fn host_name(host: &str) -> bool {
    !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub use crate::local_effects::own_uid;

/// The effective uid of the process at the other end of `stream`.
#[cfg(target_os = "linux")]
pub(crate) fn peer_uid(stream: &UnixStream) -> std::io::Result<u32> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` and `len` are valid for writes of the sizes given.
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &raw mut len,
        )
    };
    match result {
        0 => Ok(cred.uid),
        _ => Err(std::io::Error::last_os_error()),
    }
}

/// The effective uid of the process at the other end of `stream`.
#[cfg(not(target_os = "linux"))]
pub(crate) fn peer_uid(stream: &UnixStream) -> std::io::Result<u32> {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: `uid` and `gid` are valid for writes.
    let result = unsafe { libc::getpeereid(stream.as_raw_fd(), &raw mut uid, &raw mut gid) };
    match result {
        0 => Ok(uid),
        _ => Err(std::io::Error::last_os_error()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_peer_uid_of_a_connection_from_this_process_is_its_own() {
        let dir = crate::testing::temp_path("peer");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.sock");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let client = UnixStream::connect(&path).unwrap();
        let (server, _) = listener.accept().unwrap();
        assert_eq!(peer_uid(&server).unwrap(), own_uid());
        assert_eq!(peer_uid(&client).unwrap(), own_uid());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_token_names_its_kind_and_carries_256_random_bits() {
        let token = generate(Kind::Worker).unwrap();
        let body = token.strip_prefix("yard_worker_").unwrap();
        assert_eq!(body.len(), 52);
        assert_ne!(token, generate(Kind::Worker).unwrap());
        assert_eq!(base32(b"foobar"), "mzxw6ytboi");
        assert_eq!(hash("abc").len(), 64);
    }

    #[test]
    fn a_lane_token_is_valid_only_under_the_claim_it_was_issued_for() {
        use crate::service::tokens::LaneTokens;
        use crate::store::testing::{store, ticket};
        use std::time::Duration;

        let (store, clock) = store();
        let id = ticket(&store, "work", &[]).id;
        let lease = Duration::from_secs(60);
        let issued = LaneTokens::default();
        // No claim, no token.
        assert_eq!(issued.for_ticket(&store, id).unwrap(), None);

        store.claim(id, "run@host", lease).unwrap();
        let token = issued.for_ticket(&store, id).unwrap().unwrap();
        assert!(token.starts_with("yard_lane_"));
        // One token serves the claim's many calls.
        assert_eq!(issued.for_ticket(&store, id).unwrap(), Some(token.clone()));
        let caller = resolve_bearer(&store, &token, "10.0.0.2:1")
            .unwrap()
            .unwrap();
        assert_eq!(caller.actor, Actor::Identity(format!("lane:{id}")));

        // Released: dead. A new claim, even at the same clock reading, is a
        // new generation: the old token stays dead and a new one is issued.
        store.release_claim(id, "run@host").unwrap();
        assert!(
            resolve_bearer(&store, &token, "10.0.0.2:1")
                .unwrap()
                .is_none()
        );
        store.claim(id, "run@host", lease).unwrap();
        assert!(
            resolve_bearer(&store, &token, "10.0.0.2:1")
                .unwrap()
                .is_none()
        );
        let next = issued.for_ticket(&store, id).unwrap().unwrap();
        assert_ne!(next, token);
        assert!(
            resolve_bearer(&store, &next, "10.0.0.2:1")
                .unwrap()
                .is_some()
        );

        // A lapsed lease kills it too.
        clock.advance(lease);
        assert!(
            resolve_bearer(&store, &next, "10.0.0.2:1")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_stopped_lane_is_issued_no_token_until_it_is_unparked() {
        use crate::service::tokens::LaneTokens;
        use crate::store::testing::{store, ticket};
        use std::time::Duration;

        let (store, _) = store();
        let id = ticket(&store, "work", &[]).id;
        let issued = LaneTokens::default();
        store
            .claim(id, "run@host", Duration::from_secs(60))
            .unwrap();
        let token = issued.for_ticket(&store, id).unwrap().unwrap();

        // A stop keeps the claim and revokes the token. A git call that reaches
        // `yardd` after it, as the lane's remote worker does, gets none.
        crate::dispatcher::park_stopped(&store, id, "flywheel", "stuck".to_string()).unwrap();
        assert!(store.is_claimed(id).unwrap());
        assert!(
            resolve_bearer(&store, &token, "10.0.0.2:1")
                .unwrap()
                .is_none()
        );
        assert_eq!(issued.for_ticket(&store, id).unwrap(), None);
        assert!(store.live_tokens().unwrap().is_empty());

        // The unpark lifts the stop: the lane's next call gets a fresh token.
        store.unpark(id, "flywheel", || Ok(())).unwrap();
        let fresh = issued.for_ticket(&store, id).unwrap().unwrap();
        assert_ne!(fresh, token);
        assert!(
            resolve_bearer(&store, &fresh, "10.0.0.2:1")
                .unwrap()
                .is_some()
        );
    }

    /// D-1708-1: an old row's bare "surveyor" is read as `role:surveyor`:
    /// refused as retired once no `[roles]` table names it, valid while one
    /// does.
    #[test]
    fn a_bare_name_token_is_refused_once_the_config_names_no_such_role() {
        use crate::store::NewToken;
        let (store, _) = crate::store::testing::store();
        let new = NewToken {
            identity: "surveyor".to_string(),
            hash: hash("yard_old"),
            scope: serde_json::json!({}),
            bind_uid: None,
            ticket: None,
            claim_gen: None,
            expires_at: None,
        };
        store.issue_token(&new, "admin").unwrap();
        let (peer, own) = (own_uid() + 1, own_uid());
        let over_socket = |text: &str| {
            let config = Config::parse(text, std::path::Path::new("")).unwrap();
            resolve(&store, &config, Some("yard_old"), peer, own).unwrap()
        };

        let named = over_socket(&crate::config::testing::full("yard.db"));
        assert_eq!(named.actor, Actor::Identity("role:surveyor".to_string()));

        let chief = crate::config::testing::only("yard.db", "chief") + "\n[roles.chief]\n";
        let retired = over_socket(&chief);
        assert!(matches!(retired.token, Presented::Retired));
        assert_eq!(retired.actor, Actor::Uid(peer));
    }

    #[test]
    fn the_socket_refuses_a_lane_token_whose_claim_has_ended() {
        use crate::service::tokens::LaneTokens;
        use crate::store::testing::{store, ticket};
        use std::time::Duration;

        let (store, clock) = store();
        let config = Config::parse(
            &crate::config::testing::full("yard.db"),
            std::path::Path::new(""),
        )
        .unwrap();
        let (peer, own) = (own_uid() + 1, own_uid());
        let id = ticket(&store, "work", &[]).id;
        let lease = Duration::from_secs(60);
        let issued = LaneTokens::default();
        let over_socket = |token: &str| {
            resolve(&store, &config, Some(token), peer, own)
                .unwrap()
                .actor
        };

        store.claim(id, "run@host", lease).unwrap();
        let token = issued.for_ticket(&store, id).unwrap().unwrap();
        assert_eq!(over_socket(&token), Actor::Identity(format!("lane:{id}")));

        // Released, then claimed again: the old token is dead on the socket.
        store.release_claim(id, "run@host").unwrap();
        assert_eq!(over_socket(&token), Actor::Uid(peer));
        store.claim(id, "run@host", lease).unwrap();
        assert_eq!(over_socket(&token), Actor::Uid(peer));
        let next = issued.for_ticket(&store, id).unwrap().unwrap();
        assert_eq!(over_socket(&next), Actor::Identity(format!("lane:{id}")));

        // So is a token whose lease ran out.
        clock.advance(lease);
        assert_eq!(over_socket(&next), Actor::Uid(peer));
    }

    #[test]
    fn a_role_records_its_bare_name() {
        let role = Actor::Identity("role:coordinator".to_string());
        assert_eq!(role.name(), "coordinator");
        assert_eq!(Actor::Identity("lane:t-1".to_string()).name(), "lane:t-1");
    }

    #[test]
    fn only_role_worker_lane_and_owner_names_have_a_kind() {
        for (name, kind) in [
            ("role:surveyor", Some(Kind::Role)),
            ("role:coordinator", Some(Kind::Role)),
            ("surveyor", None),
            ("role:", None),
            ("role:A b", None),
            ("worker:mac", Some(Kind::Worker)),
            ("worker:review", Some(Kind::Worker)),
            ("lane:t-1", Some(Kind::Lane)),
            ("helper:t-0-helper-1-2", Some(Kind::Helper)),
            ("worker:", None),
            ("worker:a b", None),
            ("owner", Some(Kind::Owner)),
            ("owner:x", None),
            ("admin", None),
        ] {
            assert_eq!(Kind::of(name), kind, "{name}");
        }
    }

    /// D-1211-1, 1: admin issues an `owner` token with no uid bound; it is
    /// taken over the network as the identity `owner`, and refused when
    /// revoked. A bound one is refused at issue.
    #[test]
    fn an_owner_token_is_issued_unbound_and_taken_over_the_network() {
        use crate::cli::TokenCommand;
        use crate::service::tokens::token_command;
        use crate::store::testing::store;

        let (store, _clock) = store();
        let text = crate::config::testing::full("yard.db");
        let config = Config::parse(&text, std::path::Path::new("")).unwrap();
        let admin = Caller {
            actor: Actor::Admin,
            token: Presented::None,
        };
        let issue = |bind_uid| TokenCommand::Issue {
            identity: OWNER_IDENTITY.to_string(),
            bind_uid,
            expires_days: None,
        };
        let bound = token_command(&issue(Some(501)), &admin, &store, &config).unwrap_err();
        assert!(bound.to_string().contains("not bound to a uid"), "{bound}");
        let issued = token_command(&issue(None), &admin, &store, &config).unwrap();
        let token = issued.text.trim();
        assert!(token.starts_with("yard_"), "{token}");
        let caller = resolve_bearer(&store, token, "10.0.0.2:1")
            .unwrap()
            .unwrap();
        assert_eq!(caller.actor, Actor::Identity(OWNER_IDENTITY.to_string()));

        // Only admin issues one.
        let owner = token_command(&issue(None), &caller, &store, &config).unwrap_err();
        assert!(owner.to_string().contains("only admin"), "{owner}");

        let revoke = TokenCommand::Revoke {
            id: None,
            identity: Some(OWNER_IDENTITY.to_string()),
            all: false,
        };
        token_command(&revoke, &admin, &store, &config).unwrap();
        assert!(
            resolve_bearer(&store, token, "10.0.0.2:1")
                .unwrap()
                .is_none()
        );
    }

    /// The review worker's token is for the socket only, so the network
    /// refuses it; an ordinary worker's token is taken on both transports
    /// (identities.md, section 1).
    #[test]
    fn the_review_worker_token_is_refused_over_the_network_and_taken_on_the_socket() {
        use crate::cli::TokenCommand;
        use crate::service::tokens::token_command;
        use crate::store::testing::store;

        let (store, _clock) = store();
        let text = crate::config::testing::full("yard.db");
        let config = Config::parse(&text, std::path::Path::new("")).unwrap();
        let admin = Caller {
            actor: Actor::Admin,
            token: Presented::None,
        };
        let issue = |identity: &str| TokenCommand::Issue {
            identity: identity.to_string(),
            bind_uid: None,
            expires_days: None,
        };
        let review = token_command(&issue("worker:review"), &admin, &store, &config).unwrap();
        let review = review.text.trim().to_string();
        let mac = token_command(&issue("worker:mac"), &admin, &store, &config).unwrap();
        let mac = mac.text.trim().to_string();

        assert!(
            resolve_bearer(&store, &review, "10.0.0.2:1")
                .unwrap()
                .is_none()
        );
        assert!(
            resolve_bearer(&store, &mac, "10.0.0.2:1")
                .unwrap()
                .is_some()
        );

        let own = own_uid();
        let peer = own + 1;
        let caller = resolve(&store, &config, Some(&review), peer, own).unwrap();
        assert_eq!(caller.actor, Actor::Identity("worker:review".to_string()));
        let caller = resolve(&store, &config, Some(&mac), peer, own).unwrap();
        assert_eq!(caller.actor, Actor::Identity("worker:mac".to_string()));
    }

    /// The chief's long-lived role token is usable only on its account's socket.
    #[test]
    fn the_chiefs_role_token_is_bound_to_its_account() {
        let (store, _) = crate::store::testing::store();
        let text = crate::config::testing::only("yard.db", "chief")
            + "\n[roles.chief]\nchief = true\nactivations = false\n";
        let config = Config::parse(&text, std::path::Path::new("")).unwrap();
        let own = own_uid();
        let (account, other) = (own + 1, own + 2);
        store
            .issue_token(
                &crate::store::NewToken {
                    identity: "role:chief".to_string(),
                    hash: hash("chief-token"),
                    scope: serde_json::json!({}),
                    bind_uid: Some(account),
                    ticket: None,
                    claim_gen: None,
                    expires_at: None,
                },
                "admin",
            )
            .unwrap();
        let accepted = resolve(&store, &config, Some("chief-token"), account, own).unwrap();
        assert_eq!(accepted.actor, Actor::Identity("role:chief".to_string()));
        let refused = resolve(&store, &config, Some("chief-token"), other, own).unwrap();
        assert_eq!(refused.actor, Actor::Uid(other));
        assert!(refused.token.is_rejected());
        assert!(
            resolve_bearer(&store, "chief-token", "10.0.0.2:1")
                .unwrap()
                .is_none()
        );
    }

    /// A session token bound to its role's account is accepted from that uid
    /// on the socket and nowhere else; an unbound one is taken from any uid
    /// and over the network, as before (identities.md section 3, A Unix user
    /// per role).
    #[test]
    fn a_session_token_bound_to_an_account_is_accepted_from_it_on_the_socket_only() {
        let (store, _) = crate::store::testing::store();
        let text = crate::config::testing::full("yard.db");
        let config = Config::parse(&text, std::path::Path::new("")).unwrap();
        let activation = crate::store::testing::running_activation(&store, "surveyor");
        let own = own_uid();
        let (account, other) = (own + 1, own + 2);
        for (token, bound) in [("bound", Some(account)), ("unbound", None)] {
            store
                .issue_activation_token_for(
                    activation,
                    "surveyor",
                    &hash(token),
                    crate::types::Timestamp(i64::MAX),
                    bound,
                )
                .unwrap();
            let row = store.token_by_hash(&hash(token)).unwrap().unwrap();
            assert_eq!(row.bind_uid, bound);
            assert_eq!(row.activation_id, Some(activation));
        }
        let role = Actor::Identity("role:surveyor".to_string());
        let socket = |token: &str, peer| resolve(&store, &config, Some(token), peer, own).unwrap();
        let network = |token: &str| resolve_bearer(&store, token, "10.0.0.2:1").unwrap();

        let refused = socket("bound", other);
        assert_eq!(refused.token, Presented::Retired);
        assert_eq!(refused.actor, Actor::Uid(other));
        assert!(network("bound").is_none());
        // Neither refusal counts as a use.
        let row = store.token_by_hash(&hash("bound")).unwrap().unwrap();
        assert_eq!(row.last_used_at, None);
        let accepted = socket("bound", account);
        assert!(matches!(accepted.token, Presented::Valid(_)));
        assert_eq!(accepted.actor, role);

        for peer in [account, other] {
            assert_eq!(socket("unbound", peer).actor, role);
        }
        assert_eq!(network("unbound").unwrap().actor, role);
    }
}
