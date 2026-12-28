//! The App's JWT: RS256 over `iat`, `exp` and `iss`, signed with the App's
//! private key, which is read from its file here and goes nowhere else.

use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::rand::SystemRandom;
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use serde_json::json;

use super::failed;
use crate::ports::PortError;
use crate::ports::clock::Clock;

/// A JWT for `app_id`, valid from a minute ago (GitHub's clock may lag) for
/// nine minutes (GitHub allows ten). The time is read after the key is, just
/// before signing: a slow key read must not leave the claims already expired.
///
/// Errors name the App (`name`, `agents` or `reviewer`) and the kind of
/// failure, never the key's contents or its path: they reach the ticket's
/// record, which lanes read. The path and the OS error go to stderr, which
/// only the operator reads.
pub(crate) fn jwt(
    name: &str,
    app_id: u64,
    key_path: &Path,
    clock: &dyn Clock,
) -> Result<String, PortError> {
    let refuse = |why: &str| failed(format!("the key for the {name} App: {why}"));
    let pem = std::fs::read_to_string(key_path).map_err(|error| {
        eprintln!(
            "yard: cannot read the key file {} for the {name} App: {error}",
            key_path.display()
        );
        refuse("cannot read the key file")
    })?;
    let key = private_key(&pem).map_err(refuse)?;

    let seconds = clock.now().0 / 1_000;
    let header = json!({ "alg": "RS256", "typ": "JWT" });
    let claims = json!({ "iat": seconds - 60, "exp": seconds + 540, "iss": app_id.to_string() });
    let signed = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let mut signature = vec![0; key.public().modulus_len()];
    key.sign(
        &RSA_PKCS1_SHA256,
        &SystemRandom::new(),
        signed.as_bytes(),
        &mut signature,
    )
    .map_err(|_| refuse("signing failed"))?;
    Ok(format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

/// Whether [`jwt`] could sign with a key file holding these bytes: what
/// `yardd` asks of a key at start. The answer never quotes them.
pub(crate) fn check_key(pem: &[u8]) -> Result<(), &'static str> {
    let pem = std::str::from_utf8(pem).map_err(|_| "not a PEM file")?;
    private_key(pem).map(drop)
}

/// The key in a PEM file's text, or what is wrong with it.
fn private_key(pem: &str) -> Result<RsaKeyPair, &'static str> {
    let der = pem_body(pem).ok_or("not a PEM file")?;
    RsaKeyPair::from_der(&der)
        .or_else(|_| RsaKeyPair::from_pkcs8(&der))
        .map_err(|_| "not an RSA private key ring accepts")
}

/// The DER bytes between a PEM file's `BEGIN` and `END` lines.
fn pem_body(pem: &str) -> Option<Vec<u8>> {
    let body: String = pem
        .lines()
        .skip_while(|line| !line.starts_with("-----BEGIN "))
        .skip(1)
        .take_while(|line| !line.starts_with("-----END "))
        .map(str::trim)
        .collect();
    STANDARD.decode(body).ok().filter(|der| !der.is_empty())
}
