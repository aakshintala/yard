//! Who is asking: the actor yardd resolves for each request from the socket
//! peer's uid and the token the request carries, never from an argument.

use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;

use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};

use crate::store::{Store, StoreError, Token};

/// Who a request runs as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Actor {
    /// The owner, proved by a passkey on the console. The socket never
    /// resolves to it.
    Owner,
    /// The peer runs as yardd's own uid.
    Admin,
    /// A live token's identity: `surveyor`, `worker:mac`, `lane:t-1`.
    Identity(String),
    /// Another uid with no valid token. No rule counts it.
    Uid(u32),
}

impl Actor {
    /// The name records carry.
    pub fn name(&self) -> String {
        match self {
            Actor::Owner => "owner".to_string(),
            Actor::Admin => "admin".to_string(),
            Actor::Identity(name) => name.clone(),
            Actor::Uid(uid) => format!("uid:{uid}"),
        }
    }
}

/// The token a request presented.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Presented {
    None,
    /// Live, and bound to the peer's uid when bound at all.
    Valid(Box<Token>),
    /// Unknown, expired, revoked, or bound to another uid.
    Bad,
}

/// The actor and the token behind it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    pub actor: Actor,
    pub token: Presented,
}

/// Resolve the caller: peer uid `own` is admin; otherwise a valid token's
/// identity; otherwise `uid:<peer>`. A valid token is marked used.
pub fn resolve(
    store: &Store,
    token: Option<&str>,
    peer: u32,
    own: u32,
) -> Result<Caller, StoreError> {
    let presented = match token {
        None => Presented::None,
        Some(token) => match store.token_by_hash(&hash(token))? {
            Some(row)
                if row.live(store.now())
                    && row.bind_uid.is_none_or(|uid| uid == peer)
                    && store.token_used(row.id, &format!("socket:{peer}"))? =>
            {
                Presented::Valid(Box::new(row))
            }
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

/// [`resolve`] for a request with no token: needs no store.
pub fn resolve_without_token(peer: u32, own: u32) -> Caller {
    let actor = match peer == own {
        true => Actor::Admin,
        false => Actor::Uid(peer),
    };
    Caller {
        actor,
        token: Presented::None,
    }
}

/// SHA-256 of a token, as lowercase hex: what the store keeps.
pub fn hash(token: &str) -> String {
    digest(&SHA256, token.as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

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
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Role => "role",
            Kind::Worker => "worker",
            Kind::Lane => "lane",
        }
    }

    /// The kind of an identity's tokens, or None for a name no token has.
    pub fn of(identity: &str) -> Option<Kind> {
        match identity {
            "surveyor" | "flywheel" | "switchyard" => Some(Kind::Role),
            _ if identity.strip_prefix("worker:").is_some_and(host_name) => Some(Kind::Worker),
            _ if identity.starts_with("lane:") => Some(Kind::Lane),
            _ => None,
        }
    }
}

/// A host name in `worker:<host>`: letters, digits, `-`, `_` and `.`.
fn host_name(host: &str) -> bool {
    !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// yardd's own effective uid.
pub fn own_uid() -> u32 {
    // SAFETY: geteuid takes nothing and cannot fail.
    unsafe { libc::geteuid() }
}

/// The effective uid of the process at the other end of `stream`.
#[cfg(target_os = "linux")]
pub fn peer_uid(stream: &UnixStream) -> std::io::Result<u32> {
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
pub fn peer_uid(stream: &UnixStream) -> std::io::Result<u32> {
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
        let dir = std::env::temp_dir().join(format!("yard-peer-{}", std::process::id()));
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
    fn only_role_worker_and_lane_names_have_a_kind() {
        for (name, kind) in [
            ("surveyor", Some(Kind::Role)),
            ("switchyard", Some(Kind::Role)),
            ("worker:mac", Some(Kind::Worker)),
            ("worker:review", Some(Kind::Worker)),
            ("lane:t-1", Some(Kind::Lane)),
            ("worker:", None),
            ("worker:a b", None),
            ("owner", None),
            ("admin", None),
        ] {
            assert_eq!(Kind::of(name), kind, "{name}");
        }
    }
}
